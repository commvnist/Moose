#!/bin/sh
# Installs a Moose server on this machine:
#
#   curl -fsSLO https://github.com/commvnist/Moose/releases/latest/download/install.sh
#   sudo sh install.sh chat.example.org
#
# It needs Linux on a 64-bit PC (x86-64) with systemd, Docker 25 or newer with
# Compose, curl and ssh-keygen, and a name that leads to the machine.
#
# This script only fetches moose-host, the program that installs the server and
# looks after it, checks that Moose's release keys signed it, and starts it with
# the words it was given. From then on it is there as `sudo moose`.
#
#   install.sh <domain> [NAME=value]...       a new server
#   install.sh restore [<backup>|<folder>]    a new server from a backup
#   install.sh import <file>|-                one that comes from another machine:
#       ssh old-machine sudo moose export --close - | sudo sh install.sh import -
#
# MOOSE_SOURCE=<folder> or <address> takes the release from there, not from Moose's page,
# and MOOSE_SOURCE=built:<folder> trusts what its owner built there: see
# docs/self-hosting.md.

# All is in functions, and the last line starts it: of a script that was cut off
# on its way nothing runs.
set -eu

# An older release than this script's is refused: somebody may be serving it for
# a weakness that was mended since.
OWN_VERSION=0.19.0
RELEASES=https://github.com/commvnist/Moose/releases
PROGRAM=moose-host-linux-amd64
# The same lines as in deploy/release-signers.
SIGNERS='
# Needed: 1
releases@moose namespaces="git,moose-release" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN8+Jg/CYpprK1fN+DpYk7j0f6tQ25aHpBWLiE3JAdbv Moose releases
'

stop() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

# What moose-host and the server need. moose-host looks at the rest itself.
look_at_machine() {
    [ "$(id -u)" = 0 ] || stop "this needs root. Put sudo before it: sudo sh install.sh ..."
    [ "$(uname -s) $(uname -m)" = "Linux x86_64" ] \
        || stop "Moose's server runs on Linux on a 64-bit PC (x86-64), and this is $(uname -s) on $(uname -m)."
    [ -d /run/systemd/system ] || stop "this machine doesn't run systemd, and Moose needs it to look after the server."
    for needed in curl ssh-keygen sha256sum docker; do
        command -v "$needed" > /dev/null 2>&1 && continue
        case "$needed" in
            docker) stop "Moose runs in Docker, and there is none here. To install it: https://docs.docker.com/engine/install" ;;
            ssh-keygen) stop "ssh-keygen is missing, which checks who signed the release. It is in the package openssh-client." ;;
            *) stop "$needed is missing. Install the package with it first." ;;
        esac
    done
    version="$(docker version --format '{{.Server.Version}}' 2> /dev/null < /dev/null)" \
        || stop "Docker doesn't answer. Is it started? sudo systemctl start docker"
    case "${version%%.*}" in
        '' | *[!0-9]*) stop "Docker gives no version that says anything: $version" ;;
    esac
    [ "${version%%.*}" -ge 25 ] || stop "Docker here is $version, and Moose needs 25 or newer."
    docker compose version > /dev/null 2>&1 < /dev/null \
        || stop "Docker has no Compose here. It is in the package docker-compose-plugin."
}

# Puts a file of the newest release into $work, at most so many bytes of it.
fetch() { # fetch <name> <most bytes>
    case "${MOOSE_SOURCE:-}" in
        '' | https://* | http://*)
            page="${MOOSE_SOURCE:-$RELEASES/latest/download}"
            curl -fsSL --retry 3 --connect-timeout 20 --speed-limit 1000 --speed-time 60 \
                --max-filesize "$2" -o "$work/$1" "${page%/}/$1" < /dev/null \
                || stop "couldn't get $1 from $page. Is this machine online? Try again later."
            ;;
        /*)
            [ -f "$MOOSE_SOURCE/$1" ] || stop "$MOOSE_SOURCE has no $1, so there is no release in it."
            cp -- "$MOOSE_SOURCE/$1" "$work/$1"
            ;;
        *) stop "MOOSE_SOURCE is an address, a folder from / on, or built: and one." ;;
    esac
    [ "$(wc -c < "$work/$1")" -le "$2" ] || stop "$1 is larger than such a file ever is."
}

# Whether as many of Moose's keys as needed signed SHA256SUMS, each another one.
check_signatures() {
    printf '%s\n' "$SIGNERS" | grep '^releases@moose ' > "$work/signers"
    case "$SIGNERS" in
        *'# Needed: 1
'*) signatures="SHA256SUMS.sig" ;;
        *'# Needed: 2
'*) signatures="SHA256SUMS.sig SHA256SUMS.sig2" ;;
        *) stop "this script doesn't say how many keys sign a release." ;;
    esac
    by="" count=0
    for signature in $signatures; do
        fetch "$signature" 100000
        said="$(ssh-keygen -Y verify -f "$work/signers" -I releases@moose -n moose-release \
            -s "$work/$signature" < "$work/SHA256SUMS" 2> /dev/null)" \
            || stop "SHA256SUMS isn't signed by Moose's release key, so nothing of it is used. Don't install from there."
        key="$(printf '%s\n' "$said" | sed -n 's/.* key \(SHA256:[^ ]*\)$/\1/p')"
        [ -n "$key" ] || stop "ssh-keygen doesn't say whose signature it is."
        case " $by " in *" $key "*) stop "both signatures are by one key, and it takes two." ;; esac
        by="$by $key" count=$((count + 1))
    done
    [ "$count" -ge 1 ] || stop "nobody signed this release."
}

# Whether a fetched file is the one that the signed list names, once.
check_sum() { # check_sum <name>
    listed="$(awk -v f="$1" 'substr($0, 65) == "  " f { print substr($0, 1, 64) }' "$work/SHA256SUMS")"
    [ "${#listed}" = 64 ] || stop "the release names no $1, or more than one."
    [ "$(sha256sum < "$work/$1" | cut -d ' ' -f 1)" = "$listed" ] \
        || stop "$1 isn't the one that was signed. It may have been cut off on its way: try again."
}

# Whether the first version is older than the second.
is_older() { # is_older <version> <version>
    [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -t . -k 1,1n -k 2,2n -k 3,3n | head -n 1)" = "$1" ]
}

get_release() {
    fetch SHA256SUMS 1000000
    check_signatures
    fetch RELEASE 1000000
    check_sum RELEASE
    version="$(sed -n '1s/^Moose v//p' "$work/RELEASE")"
    printf '%s\n' "$version" | grep -Eqx '[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}' || stop "the release names no version."
    ! is_older "$version" "$OWN_VERSION" \
        || stop "this is the release $version, and the script is of $OWN_VERSION. Somebody may be keeping newer ones from you: look at $RELEASES"
    printf 'Getting moose-host of Moose %s, signed by %s\n' "$version" "${by# }" >&2
    fetch "$PROGRAM" 200000000
    check_sum "$PROGRAM"
}

main() {
    case "${1:-}" in
        '' | -h | --help | help)
            cat >&2 <<'HELP'
To install a Moose server: sudo sh install.sh chat.example.org
From a backup:             sudo sh install.sh restore <folder> --key-file <file>
From another machine:      ssh old-machine sudo moose export --close - | sudo sh install.sh import -
HELP
            [ $# -gt 0 ] || exit 2
            exit 0
            ;;
        install | restore | import) ;;
        -*) stop "the server's name comes first: sudo sh install.sh chat.example.org" ;;
        *.*) set -- install "$@" ;;
        *) stop "$1 is no name of a server, like chat.example.org" ;;
    esac
    look_at_machine
    umask 077
    # Not in /tmp: programs may not start from there.
    work="$(mktemp -d /var/lib/moose-install.XXXXXX)"
    trap 'rm -rf "$work"' EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    case "${MOOSE_SOURCE:-}" in
        built:/*)
            # Its owner built it, so there is no one else to ask about it.
            built="${MOOSE_SOURCE#built:}"
            [ -f "$built/$PROGRAM" ] || stop "$built has no $PROGRAM. In the source, run: docker build --target built -o $built -f deploy/Dockerfile ."
            cp -- "$built/$PROGRAM" "$work/$PROGRAM"
            ;;
        *) get_release ;;
    esac
    chmod 0700 "$work/$PROGRAM"
    # It goes on with the same place, unless the words name another.
    source=""
    case " $* " in *" MOOSE_SOURCE="*) ;; *) [ -z "${MOOSE_SOURCE:-}" ] || source="MOOSE_SOURCE=$MOOSE_SOURCE" ;; esac
    unset MOOSE_SOURCE
    # It reads what comes by stdin, and asks at the terminal.
    ended=0
    "$work/$PROGRAM" "$@" ${source:+"$source"} || ended=$?
    exit "$ended"
}

main "$@"
