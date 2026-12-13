#!/bin/sh
# Installs a ComVOIP server, or updates one.
#
#   curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s chat.example.org
#   sudo sh /opt/comvoip/install.sh --update
#
# Needs Docker with Compose, DNS for the domain pointing at this machine,
# and ports 80, 443, 7881 and UDP 7882 free here and open to the internet.
# Prints the link that makes whoever opens it the server's owner.
#
# Settings, all optional:
#   COMVOIP_DIR     where the stack lives (default /opt/comvoip)
#   COMVOIP_IMAGE   the server image (default ghcr.io/commvnist/comvoip:latest)
#   COMVOIP_SOURCE  where compose.yaml, Caddyfile and livekit.yaml come from: a URL or a
#                   folder (default this repository's deploy folder on GitHub)
#   COMVOIP_TLS     public (default) or internal, Caddy's own CA, for tests
#   COMVOIP_PULL    never: use images already on this machine (for tests)
#   COMVOIP_PUBLIC_IP  the address clients send call media to (default the
#                   address the domain points at); kept in .env, where it
#                   can be changed too
#
# In .env after installing: COMVOIP_PROCESSES, how many server processes
# share the load (default 1); run --update after changing it.

set -eu

DIR="${COMVOIP_DIR:-/opt/comvoip}"
SOURCE="${COMVOIP_SOURCE:-https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy}"
TLS="${COMVOIP_TLS:-public}"

say() { printf '%s\n' "$*"; }
fail() { printf 'ComVOIP: %s\n' "$*" >&2; exit 1; }

compose() { (cd "$DIR" && docker compose "$@"); }

need_docker() {
    command -v docker >/dev/null 2>&1 \
        || fail "Docker isn't installed. Install it (https://docs.docker.com/engine/install/), then run this again."
    docker info >/dev/null 2>&1 \
        || fail "Docker isn't running, or this user can't use it. Start Docker, or run this as root, then run this again."
    docker compose version >/dev/null 2>&1 \
        || fail "Docker Compose isn't installed. Install the Compose plugin, then run this again."
    command -v curl >/dev/null 2>&1 || fail "curl isn't installed. Install it, then run this again."
    existing="$DIR"
    while [ ! -e "$existing" ]; do existing="$(dirname "$existing")"; done
    [ -w "$existing" ] || fail "This user can't write to $DIR. Run this with sudo, or set COMVOIP_DIR to a folder you own."
}

# Adds any setting .env lacks (a first install, or one a newer version
# needs), keeping the rest; the file is readable only by its owner.
ensure_env() {
    # Kept once found, unless given again.
    ip="$(sed -n 's/^COMVOIP_PUBLIC_IP=//p' "$DIR/.env" 2>/dev/null || true)"
    if [ -n "${COMVOIP_PUBLIC_IP:-}" ] || [ -z "$ip" ]; then
        ip="$(public_ip "$1")" || exit 1
    fi
    umask 077
    touch "$DIR/.env"
    has() { grep -q "^$1=" "$DIR/.env"; }
    {
        cat "$DIR/.env"
        # A file edited without a final newline would join the next line.
        [ -z "$(tail -c1 "$DIR/.env")" ] || echo
        has COMVOIP_DOMAIN || printf 'COMVOIP_DOMAIN=%s\n' "$1"
        has POSTGRES_PASSWORD || printf 'POSTGRES_PASSWORD=%s\n' "$(random_hex)"
        has COMVOIP_TLS || printf 'COMVOIP_TLS=%s\n' "$TLS"
        has LIVEKIT_API_SECRET || printf 'LIVEKIT_API_SECRET=%s\n' "$(random_hex)"
        has COMVOIP_MEDIA_MAX_GB || printf 'COMVOIP_MEDIA_MAX_GB=%s\n' "$(media_cap)"
        if [ -n "${COMVOIP_IMAGE:-}" ] && ! has COMVOIP_IMAGE; then
            printf 'COMVOIP_IMAGE=%s\n' "$COMVOIP_IMAGE"
        fi
    } | grep -v '^COMVOIP_PUBLIC_IP=' > "$DIR/.env.new"
    printf 'COMVOIP_PUBLIC_IP=%s\n' "$ip" >> "$DIR/.env.new"
    mv "$DIR/.env.new" "$DIR/.env"
}

# How many gigabytes of files members may store: half the space free now
# where Docker keeps its volumes (at least 1), so files never fill the disk
# the database writes to. Raise COMVOIP_MEDIA_MAX_GB in .env to allow more.
media_cap() {
    root="$(docker info -f '{{.DockerRootDir}}' 2>/dev/null || true)"
    [ -d "$root" ] || root="$DIR"
    free_kb="$(df -Pk "$root" 2>/dev/null | awk 'NR == 2 { print $4 }')"
    case "$free_kb" in
        ''|*[!0-9]*) echo 20; return ;;
    esac
    gb=$((free_kb * 1024 / 2000000000))
    [ "$gb" -ge 1 ] || gb=1
    echo "$gb"
}

# Where clients send call media: COMVOIP_PUBLIC_IP, else the address the
# domain points at, IPv4 if it has one. A loopback or private address
# (a hosts file naming this machine, say) would reach no one outside.
public_ip() {
    ip="${COMVOIP_PUBLIC_IP:-}"
    why="COMVOIP_PUBLIC_IP is $ip"
    if [ -z "$ip" ]; then
        ip="$(getent ahostsv4 "$1" 2>/dev/null | awk 'NR == 1 { print $1 }')"
        [ -n "$ip" ] || ip="$(getent hosts "$1" 2>/dev/null | awk 'NR == 1 { print $1 }')"
        [ -n "$ip" ] || fail "$1 doesn't resolve. Point an A record for $1 at this machine, then run this again."
        why="$1 resolves to $ip here (this machine's hosts file may name it)"
    fi
    if [ "$TLS" != internal ]; then
        case "$ip" in
            127.* | 10.* | 192.168.* | 169.254.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].* | ::1 | [fF][cCdD]* | [fF][eE]80:*)
                fail "$why, which callers outside can't reach. Run this again with COMVOIP_PUBLIC_IP set to this machine's public address." ;;
        esac
    fi
    printf '%s' "$ip"
}

PORTS_NEEDED="ComVOIP needs ports 80 and 443 for HTTPS, and 7881 and UDP 7882 for calls"

# Calls need 7881 and UDP 7882 free: checked by holding them, as an
# update that adds calls to a server installed without them does.
check_call_ports() {
    docker rm -f comvoip-port-check >/dev/null 2>&1 || true
    if ! err="$(docker run -d --rm --name comvoip-port-check -p 7881:7881 -p 7882:7882/udp caddy:2 \
        caddy respond --listen :80 ok 2>&1 >/dev/null)"; then
        docker rm -f comvoip-port-check >/dev/null 2>&1 || true
        fail "Something on this machine already uses port 7881 or UDP port 7882. Stop it ($PORTS_NEEDED), then run this again. Docker said: $(printf '%s\n' "$err" | head -n 1)"
    fi
    docker rm -f comvoip-port-check >/dev/null 2>&1 || true
}

fetch() { # fetch <name>: copies compose.yaml, Caddyfile, livekit.yaml or install.sh into $DIR
    if [ -d "$SOURCE" ]; then
        cp "$SOURCE/$1" "$DIR/$1.new"
    else
        curl -fsSL "$SOURCE/$1" -o "$DIR/$1.new" || fail "Couldn't download $1 from $SOURCE."
    fi
    mv "$DIR/$1.new" "$DIR/$1"
}

random_hex() { od -An -N32 -tx1 /dev/urandom | tr -d ' \n'; }

# The domain must resolve, and reach this machine on port 80, before
# anything starts: a temporary responder answers with a fresh token.
check_dns() {
    domain="$1"
    getent hosts "$domain" >/dev/null 2>&1 \
        || fail "$domain doesn't resolve yet. Point an A record (and AAAA, if this machine has IPv6) for $domain at this machine, wait a few minutes, then run this again."
    docker image inspect caddy:2 >/dev/null 2>&1 || docker pull -q caddy:2 >/dev/null 2>&1 \
        || fail "Couldn't download Caddy from Docker Hub. Check this machine's internet connection, then run this again."
    # Holding every port also shows they're free.
    token="$(random_hex)"
    # A responder left by an interrupted run would hold the ports.
    docker rm -f comvoip-dns-check >/dev/null 2>&1 || true
    # 7881 answers too, so the call address can be tried below.
    if ! err="$(docker run -d --rm --name comvoip-dns-check -p 80:80 -p 443:443 \
        -p 7881:80 -p 7882:7882/udp caddy:2 \
        caddy respond --listen :80 "$token" 2>&1 >/dev/null)"; then
        docker rm -f comvoip-dns-check >/dev/null 2>&1 || true
        fail "Something on this machine already uses port 80, 443, 7881 or UDP port 7882. Stop it ($PORTS_NEEDED), then run this again. Docker said: $(printf '%s\n' "$err" | head -n 1)"
    fi
    seen=""
    i=0
    while [ "$i" -lt 10 ]; do
        seen="$(curl -fsS --connect-timeout 3 --max-time 5 "http://$domain/" 2>/dev/null || true)"
        [ "$seen" = "$token" ] && break
        i=$((i + 1))
        sleep 1
    done
    [ "$seen" = "$token" ] || {
        docker rm -f comvoip-dns-check >/dev/null 2>&1 || true
        fail "$domain doesn't reach this machine on port 80. Check that its DNS record points here and that a firewall allows ports 80 and 443 (and 7881 and UDP 7882 for calls), then run this again."
    }
    # The call address, tried from here: only a warning, since a router
    # may not let a machine reach its own public address.
    ip="$(public_ip "$domain")" || { docker rm -f comvoip-dns-check >/dev/null 2>&1 || true; exit 1; }
    case "$ip" in *:*) url="http://[$ip]:7881/" ;; *) url="http://$ip:7881/" ;; esac
    if [ "$(curl -fsS --connect-timeout 3 --max-time 5 "$url" 2>/dev/null || true)" != "$token" ]; then
        say "Warning: $ip (where calls will be sent) didn't reach this machine on port 7881."
        say "If $domain's DNS goes through a proxy (such as Cloudflare's), calls won't work:"
        say "set COMVOIP_PUBLIC_IP to this machine's own public address. Otherwise check"
        say "that a firewall allows TCP 7881 and UDP 7882."
    fi
    docker rm -f comvoip-dns-check >/dev/null 2>&1 || true
}

wait_https() {
    insecure=""
    [ "$TLS" = internal ] && insecure="-k"
    i=0
    while [ "$i" -lt 60 ]; do
        # shellcheck disable=SC2086
        curl -fsS $insecure --max-time 5 "https://$1/healthz" >/dev/null 2>&1 && return 0
        i=$((i + 1))
        sleep 2
    done
    fail "The server started, but https://$1 didn't answer within 2 minutes. See 'cd $DIR && docker compose logs caddy'."
}

show_claim_link() {
    status=0
    link="$(compose exec -T comvoipd comvoipd claim-link 2>/dev/null)" || status=$?
    case "$status" in
        0)
            say ""
            say "Your server is ready. Open this link to set it up and become its owner:"
            say ""
            say "    $link"
            say ""
            say "The link works once. For a new one, run the same install command again."
            say ""
            say "Calls need TCP port 7881 and UDP port 7882 open to this machine. If a"
            say "firewall sits in front of it (a cloud provider's security group, a"
            say "router), allow both there."
            ;;
        3) say "Your server is running at https://$1 and is already set up." ;;
        *) fail "The server is running but couldn't make a setup link. See 'cd $DIR && docker compose logs comvoipd'." ;;
    esac
}

pull() { # pull [--policy missing]
    [ "${COMVOIP_PULL:-}" = never ] && return 0
    compose pull --quiet "$@" >/dev/null 2>&1
}

start() {
    compose up -d --wait --wait-timeout 180 >/dev/null \
        || fail "The server didn't start. See 'cd $DIR && docker compose logs'."
}

case "${1:-}" in
    "" | -h | --help)
        say "Usage: install.sh <domain>    install a ComVOIP server at https://<domain>"
        say "       install.sh --update    update an installed server"
        exit 0
        ;;
    --update)
        need_docker
        [ -f "$DIR/.env" ] || fail "No ComVOIP server is installed in $DIR."
        # A server installed before calls holds nothing on their ports yet.
        [ -n "$(compose ps -q livekit 2>/dev/null)" ] || check_call_ports
        fetch compose.yaml
        fetch Caddyfile
        fetch livekit.yaml
        fetch install.sh
        domain="$(sed -n 's/^COMVOIP_DOMAIN=//p' "$DIR/.env")"
        ensure_env "$domain"
        pull || fail "Couldn't download the update. The server keeps running its current version; try again later."
        start
        say "Updated. The server is running at https://$domain"
        exit 0
        ;;
esac

domain="$(printf '%s' "$1" | tr 'A-Z' 'a-z')"
case "$domain" in
    *[!a-z0-9.-]* | .* | *. | *..* | "" ) fail "'$1' isn't a domain name. Use the name people will reach the server at, like chat.example.org." ;;
esac

need_docker
if [ -f "$DIR/.env" ]; then
    installed="$(sed -n 's/^COMVOIP_DOMAIN=//p' "$DIR/.env")"
    [ "$installed" = "$domain" ] \
        || fail "A server for $installed is already installed in $DIR. Use COMVOIP_DIR for another one."
    # A run after an install that stopped part way finishes it.
    ensure_env "$domain"
    say "Starting the server..."
    # Only what's missing: a newer image may need a newer compose.yaml,
    # which only --update brings.
    pull --policy missing || fail "Couldn't download the server. Check this machine's internet connection, then run this again."
    start
    wait_https "$domain"
    show_claim_link "$domain"
    exit 0
fi

say "Checking that $domain points at this machine..."
check_dns "$domain"

mkdir -p "$DIR"
fetch compose.yaml
fetch Caddyfile
fetch livekit.yaml
fetch install.sh
ensure_env "$domain"

say "Downloading and starting the server..."
pull || fail "Couldn't download the server. Check this machine's internet connection, then run this again."
start
say "Waiting for its HTTPS certificate..."
wait_https "$domain"
show_claim_link "$domain"
