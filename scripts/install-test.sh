#!/bin/sh
# Installs Moose on this machine as a self-hoster would, from this
# checkout, and removes it again. Needs root (Docker, /etc/hosts) and
# free ports 80, 443, 7881 and UDP 7882.
#
# It uses the names a real server has and deletes what is under them at its
# end, so it runs only on a machine without a server or anything left of one.
set -eu
cd "$(dirname "$0")/.."

# Nothing is set up or cleaned up before this. A Docker that doesn't answer
# ends the script here too, rather than passing for one that holds nothing.
containers="$(docker ps -aq --filter label=com.docker.compose.project=moose)"
volumes="$(docker volume ls -q)"
volumes="$(printf '%s\n' "$volumes" | grep '^moose_' || :)"
found=""
[ -z "$containers" ] || found="$found
  Docker containers of the project moose"
[ -z "$volumes" ] || found="$found
  the Docker volumes $(printf '%s' "$volumes" | tr '\n' ' ')"
[ ! -e /opt/moose ] || found="$found
  the folder /opt/moose"
for f in /usr/local/bin/moose /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service; do
    ! grep -qs 'install\.sh' "$f" || found="$found
  $f"
done
if [ -n "$found" ]; then
    cat >&2 <<EOF
This machine has a Moose server, or what is left of one:$found

This test would delete that server, with its messages and files. Nothing was
changed. Run it on a machine that never had a server.

Only if you know that all of it is from an earlier run of this test that was
cut off, clear it with these. On a server, they delete everything for good:
  docker compose -p moose down -v
  docker volume rm -f moose_postgres moose_media moose_caddy_data moose_caddy_config
  rm -f /usr/local/bin/moose /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.*
EOF
    exit 1
fi

DOMAIN=chat.moose.test
WORK="$(mktemp -d)"
cleanup() {
    rm -f "$WORK/full"
    umount "$WORK/stack" 2>/dev/null || true
    ! grep -q ' /etc/cron.d tmpfs ' /proc/mounts || umount /etc/cron.d
    for stack in none away stack new old; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    # Also when a test left .env without a setting compose.yaml requires.
    docker compose -p moose down -v >/dev/null 2>&1 || true
    docker rm -f moose-dns-check moose-port-check moose-test-port >/dev/null 2>&1 || true
    docker rm -fv test-echo test-front test-h3 test-friend test-friend-db >/dev/null 2>&1 || true
    docker network rm test-friends >/dev/null 2>&1 || true
    # By name: by its id, the image under test would go with it.
    docker images --format '{{.Repository}}:{{.Tag}}' | grep -e '^moose-backup:' -e '^moose-release:' | xargs -r docker rmi >/dev/null 2>&1 || true
    docker rmi moose:test-next moose:test-broken moose:test-old moose-good:latest >/dev/null 2>&1 || true
    sed -i "/ $DOMAIN\$/d; / away.moose.test\$/d" /etc/hosts
    forget_moose
    rm -rf "$WORK"
}
# The moose command and nightly backups a server of this test set up.
forget_moose() {
    ! grep -qs "$WORK/" /usr/local/bin/moose || rm -f /usr/local/bin/moose
    for f in /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service; do
        grep -qs "$WORK/" "$f" || continue
        [ ! -d /run/systemd/system ] || systemctl disable --now moose-backup.timer >/dev/null 2>&1 || true
        rm -f /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service /etc/systemd/system/moose-backup.timer
    done
}
trap cleanup EXIT
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; exit 1; fi; }

# MOOSE_TEST_IMAGE names an image to test (the release build, say);
# without it, the host's release binary is put in one.
IMAGE="${MOOSE_TEST_IMAGE:-}"
if [ -z "$IMAGE" ]; then
    cargo build --release --quiet -p moose-server
    docker build --quiet --target prebuilt -f deploy/Dockerfile -t moose:test . >/dev/null
    IMAGE=moose:test
fi

CADDY="$(sed -n 's/^ *image: *\(caddy:.*\)$/\1/p' deploy/compose.yaml)"

export MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$PWD/deploy" MOOSE_TLS=internal MOOSE_PULL=never

# A domain that doesn't resolve: told so, and nothing starts.
if MOOSE_DIR="$WORK/none" sh deploy/install.sh nowhere.moose.invalid > "$WORK/out1" 2>&1; then
    echo "FAIL unresolved domain accepted"; exit 1
fi
check "unresolved domain is explained" "grep -q \"doesn't resolve yet\" '$WORK/out1'"
check "nothing started for it" "[ -z \"\$(docker ps -q --filter name=moose)\" ] && [ ! -e '$WORK/none/.env' ]"

# A domain that resolves elsewhere: told so, and nothing is left running.
echo "192.0.2.1 away.moose.test" >> /etc/hosts
if MOOSE_DIR="$WORK/away" sh deploy/install.sh away.moose.test > "$WORK/out0" 2>&1; then
    echo "FAIL a domain pointing elsewhere accepted"; exit 1
fi
sed -i '/ away.moose.test$/d' /etc/hosts
check "a domain pointing elsewhere is explained" "grep -q \"doesn't reach this machine\" '$WORK/out0'"
check "nothing left running for it" "[ -z \"\$(docker ps -q --filter name=moose)\" ] && [ ! -e '$WORK/away/.env' ]"

echo "127.0.0.1 $DOMAIN" >> /etc/hosts

# Port 443 already taken: told so, and nothing is left running.
docker run -d --rm --name moose-test-port -p 443:80 "$CADDY" caddy respond --listen :80 busy >/dev/null
if MOOSE_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/outp" 2>&1; then
    echo "FAIL a taken port accepted"; exit 1
fi
docker rm -f moose-test-port >/dev/null
check "a taken port is explained" "grep -q 'already uses port 443 (the Docker container moose-test-port)' '$WORK/outp'"
check "nothing started for it either" "[ -z \"\$(docker ps -q --filter name=moose)\" ] && [ ! -e '$WORK/none/.env' ]"

# The call port (UDP 7882) taken: told so too.
docker run -d --rm --name moose-test-port -p 7882:80/udp "$CADDY" caddy respond --listen :80 busy >/dev/null
if MOOSE_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/outu" 2>&1; then
    echo "FAIL a taken call port accepted"; exit 1
fi
docker rm -f moose-test-port >/dev/null
check "a taken call port is explained" "grep -q 'already uses UDP port 7882 (the' '$WORK/outu' && [ ! -e '$WORK/none/.env' ]"

# A public install whose domain resolves to a loopback address here (as a
# hosts file naming the machine makes it) would send calls nowhere.
if MOOSE_DIR="$WORK/none" MOOSE_TLS=public sh deploy/install.sh "$DOMAIN" > "$WORK/outl" 2>&1; then
    echo "FAIL a loopback call address accepted"; exit 1
fi
check "a loopback call address is explained" "grep -q \"callers outside can't reach\" '$WORK/outl' && grep -q MOOSE_PUBLIC_IP '$WORK/outl'"
check "nothing left for it" "[ -z \"\$(docker ps -q --filter name=moose)\" ] && [ ! -e '$WORK/none/.env' ]"

# A responder left running by an interrupted install doesn't block the next.
docker run -d --rm --name moose-dns-check -p 80:80 -p 443:443 "$CADDY" caddy respond --listen :80 stale >/dev/null

# A resolving domain: installed, served over HTTPS, and a claim link shown.
MOOSE_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out2" 2>&1 || { cat "$WORK/out2"; exit 1; }
check "claim link printed" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out2'"
check "the script is kept for updates" "[ -f '$WORK/stack/install.sh' ]"
check "secrets file is private" "[ \"\$(stat -c %a '$WORK/stack/.env')\" = 600 ]"
check "healthz over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "the server raised its limit on open files" "(cd '$WORK/stack' && docker compose exec -T moosed cat /proc/1/limits) | awk '/^Max open files/ {exit \$4 != \$5}'"
check "websocket upgrade through caddy" "curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' https://$DOMAIN/v1/gateway | grep -q 101"
check "no part of the server holds rights it doesn't name" "[ -z \"\$(docker ps -q --filter label=com.docker.compose.project=moose | xargs docker inspect -f '{{.HostConfig.CapDrop}} {{.HostConfig.SecurityOpt}} {{gt .HostConfig.Memory 0}}' | grep -vxF '[ALL] [no-new-privileges:true] true')\" ]"
check "valkey saves nothing, and keeps no list of slow commands" "[ \"\$(for of in save appendonly slowlog-log-slower-than; do docker exec moose-valkey-1 valkey-cli config get \$of; done | tr '\n' ' ')\" = 'save  appendonly no slowlog-log-slower-than -1 ' ]"
check "only the server reaches the database" "! docker exec moose-caddy-1 nc -zw2 postgres 5432 2>/dev/null && ! docker exec moose-livekit-1 nc -zw2 postgres 5432 2>/dev/null && [ \"\$(docker network inspect -f '{{.Internal}} {{len .Containers}}' moose_database)\" = 'true 2' ]"
check "calls' ports and firewall are explained" "grep -q 'UDP port 7882 open' '$WORK/out2'"
check "livekit answers through caddy" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"
check "livekit keys and address are set" "grep -Eq '^LIVEKIT_API_SECRET=[0-9a-f]{64}\$' '$WORK/stack/.env' && grep -qx 'MOOSE_PUBLIC_IP=127.0.0.1' '$WORK/stack/.env'"
check "the server is told where calls are" "(cd '$WORK/stack' && docker compose exec -T moosed env) | grep -qx 'MOOSE_LIVEKIT_URL=wss://$DOMAIN/livekit'"
check "a media cap is set from the disk" "grep -Eq '^MOOSE_MEDIA_MAX_GB=[1-9][0-9]*\$' '$WORK/stack/.env'"
# moosed starts only once it has written a probe file there, so the
# healthz check above also shows the volume is writable.
check "the media volume belongs to the server's user" "[ \"\$(cd '$WORK/stack' && docker compose exec -T moosed stat -c %u /var/lib/moose/media)\" = 10001 ]"
first="$(grep -Eo 'claim#[a-z2-9]+' "$WORK/out2")"

# With the server and LiveKit away, Caddy logs each request it couldn't
# hand on: the reason, but neither who asked nor the address they asked
# for, which ends in a webhook's secret or carries a call's token.
(cd "$WORK/stack" && docker compose stop -t 1 moosed livekit >/dev/null 2>&1)
curl -sk -o /dev/null -A secret-agent -d hello "https://$DOMAIN/v1/hooks/42/secret-hook" || true
curl -sk -o /dev/null -A secret-agent "https://$DOMAIN/livekit/rtc/v1?access_token=secret-token" || true
curl -sk -o /dev/null --http1.1 -A secret-agent -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "https://$DOMAIN/livekit/rtc?access_token=secret-token" || true
check "a browser gets a waiting page while the server is away, and an app the bare status" "[ \"\$(curl -sk -H 'Accept: text/html,*/*' -w '%{http_code}' https://$DOMAIN/ | grep -c -e 'Back in a moment</h1>' -e '</html>503')\" = 2 ] && [ \"\$(curl -sk -w '%{http_code}' https://$DOMAIN/v1/server)\" = 503 ]"
(cd "$WORK/stack" && docker compose logs --no-log-prefix caddy > "$WORK/caddy.log" 2>&1 && docker compose start livekit moosed >/dev/null 2>&1)
check "caddy logs what it couldn't hand on, and why" "grep '\"method\":\"POST\"' '$WORK/caddy.log' | grep -q 'no upstreams available' && grep '\"method\":\"GET\"' '$WORK/caddy.log' | grep -q 'lookup livekit\|dial tcp'"
check "caddy logs its certificate" "grep -q 'certificate obtained successfully' '$WORK/caddy.log'"
check "caddy's log names no address, secret or token" "! grep -Eq 'secret-|remote_|client_ip|User-Agent|\"uri\"' '$WORK/caddy.log'"

# Running it again shows a fresh link while the server isn't set up, and
# downloads nothing it already has (the test image exists only here).
MOOSE_DIR="$WORK/stack" MOOSE_PULL= sh deploy/install.sh "$DOMAIN" > "$WORK/out3" 2>&1
second="$(grep -Eo 'claim#[a-z2-9]+' "$WORK/out3")"
check "a second run shows a new link" "[ -n '$second' ] && [ '$first' != '$second' ]"

# A server stopped part way: running the command again finishes the
# install and shows a link, never "already set up".
(cd "$WORK/stack" && docker compose stop moosed >/dev/null 2>&1)
MOOSE_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out3b" 2>&1 || { cat "$WORK/out3b"; exit 1; }
check "a rerun after a stop shows a link" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out3b'"

# Another domain into the same folder is refused.
if MOOSE_DIR="$WORK/stack" sh deploy/install.sh other.moose.test > "$WORK/out4" 2>&1; then
    echo "FAIL second domain accepted"; exit 1
fi
check "a second domain is refused" "grep -q 'already has a server, for $DOMAIN' '$WORK/out4'"
if MOOSE_DIR="$WORK/none" sh deploy/install.sh other.moose.test > "$WORK/out4b" 2>&1; then
    echo "FAIL a second server accepted"; exit 1
fi
check "a second server on the machine is refused" "grep -q 'already has a server, for $DOMAIN' '$WORK/out4b' && [ ! -e '$WORK/none' ]"

# An update that can't download says so, and the server keeps running.
if MOOSE_DIR="$WORK/stack" MOOSE_PULL=always sh "$WORK/stack/install.sh" --update > "$WORK/out5a" 2>&1; then
    echo "FAIL an update without its download reported success"; exit 1
fi
check "a failed download is explained" "grep -q \"Couldn't download the server. Docker said: \" '$WORK/out5a'"
check "healthz after a failed update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A second server process is configuration only: both join the fan-out,
# and Caddy serves through them.
echo MOOSE_PROCESSES=2 >> "$WORK/stack/.env"
(cd "$WORK/stack" && docker compose up -d --wait --wait-timeout 180 >/dev/null 2>&1) \
    || { (cd "$WORK/stack" && docker compose logs moosed | tail -40); exit 1; }
check "two server processes run" "[ \"\$(cd '$WORK/stack' && docker compose ps -q moosed | wc -l)\" = 2 ]"
processes() {
    (cd "$WORK/stack" && docker compose exec -T valkey sh -c \
        'valkey-cli zcard "$(valkey-cli --scan --pattern "moose:*:processes" | head -n 1)"')
}
# Each process registers at its first beat, within 5 seconds.
check "both share events through valkey" "for i in \$(seq 20); do [ \"\$(processes)\" = 2 ] && exit 0; sleep 1; done; processes; exit 1"
check "healthz through either" "for i in 1 2 3 4 5 6; do curl -fsSk https://$DOMAIN/healthz >/dev/null || exit 1; done"
check "websocket through either" "for i in 1 2 3 4; do curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' --max-time 3 https://$DOMAIN/v1/gateway | grep -q 101 || exit 1; done"
# An update to a server whose call ports are taken (as one installed
# before calls may find them) says so before changing anything.
(cd "$WORK/stack" && docker compose stop livekit >/dev/null 2>&1)
docker run -d --rm --name moose-test-port -p 7882:80/udp "$CADDY" caddy respond --listen :80 busy >/dev/null
if MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outq" 2>&1; then
    echo "FAIL an update onto taken call ports reported success"; exit 1
fi
docker rm -f moose-test-port >/dev/null
check "taken call ports stop an update" "grep -q 'already uses UDP port 7882 (the' '$WORK/outq'"
check "healthz after the refused update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Updating keeps the server running, and adds a missing setting to a
# .env edited without a final newline without joining its last line.
pw="$(sed -n 's/^POSTGRES_PASSWORD=//p' "$WORK/stack/.env")"
grep -v -e '^MOOSE_TLS=' -e '^POSTGRES_PASSWORD=' -e '^LIVEKIT_API_SECRET=' -e '^MOOSE_MEDIA_MAX_GB=' "$WORK/stack/.env" > "$WORK/env"
# A media cap the operator set by hand is kept; a server installed before
# attachments gets one.
echo 'MOOSE_MAX_FILE_MB=50' >> "$WORK/env"
printf 'POSTGRES_PASSWORD=%s' "$pw" >> "$WORK/env"
cat "$WORK/env" > "$WORK/stack/.env"
# An address the operator set by hand.
sed -i 's/^MOOSE_PUBLIC_IP=.*/MOOSE_PUBLIC_IP=198.51.100.7/' "$WORK/stack/.env"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out5" 2>&1 || { cat "$WORK/out5"; exit 1; }
check "update reports the server" "grep -q 'Updated' '$WORK/out5'"

# Another program called moose stays as it is, and people are told what to
# type instead. Once it is gone, the command takes its name.
if grep -qs "$WORK/" /usr/local/bin/moose; then
    printf '%s\n' '#!/bin/sh' "echo another program, for $WORK/" > /usr/local/bin/moose
fi
cp /usr/local/bin/moose "$WORK/theirs"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outm" 2>&1 || { cat "$WORK/outm"; exit 1; }
check "another program called moose is left alone" "cmp -s /usr/local/bin/moose '$WORK/theirs'"
check "the server's own command is named instead" "grep -q 'use: sudo $WORK/stack/moose\$' '$WORK/outm' && '$WORK/stack/moose' help | grep -q 'sudo $WORK/stack/moose doctor'"
if grep -q "$WORK/" "$WORK/theirs"; then
    rm /usr/local/bin/moose
    MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outm" 2>&1 || { cat "$WORK/outm"; exit 1; }
    check "the command is moose where the name is free" "moose help | grep -q 'sudo moose doctor'"
fi
check "healthz after update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "update keeps the last line of .env" "grep -qx 'POSTGRES_PASSWORD=$pw' '$WORK/stack/.env' && grep -qx 'MOOSE_TLS=internal' '$WORK/stack/.env'"
check "update adds livekit keys a server installed before calls lacks" "grep -q '^LIVEKIT_API_SECRET=' '$WORK/stack/.env'"
check "update keeps two server processes" "[ \"\$(cd '$WORK/stack' && docker compose ps -q moosed | wc -l)\" = 2 ]"
check "update adds a media cap a server installed before files lacks" "grep -Eq '^MOOSE_MEDIA_MAX_GB=[1-9][0-9]*\$' '$WORK/stack/.env'"
sed -i 's/^MOOSE_MEDIA_MAX_GB=.*/MOOSE_MEDIA_MAX_GB=3/' "$WORK/stack/.env"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out5c" 2>&1 || { cat "$WORK/out5c"; exit 1; }
check "update keeps a media cap set in .env" "grep -qx 'MOOSE_MEDIA_MAX_GB=3' '$WORK/stack/.env'"
check "the server is told the file limits" "(cd '$WORK/stack' && docker compose exec -T moosed env) | grep -qx 'MOOSE_MAX_FILE_MB=50'"
check "update keeps a call address set in .env" "grep -qx 'MOOSE_PUBLIC_IP=198.51.100.7' '$WORK/stack/.env'"

# A call address given again (as the install's warning about DNS proxies
# says to) replaces the one kept.
MOOSE_DIR="$WORK/stack" MOOSE_PUBLIC_IP=203.0.113.9 sh "$WORK/stack/install.sh" --update > "$WORK/out6" 2>&1 || { cat "$WORK/out6"; exit 1; }
check "a given call address replaces the kept one" "grep -qx 'MOOSE_PUBLIC_IP=203.0.113.9' '$WORK/stack/.env'"
check "livekit runs after the update" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"

# An update backs up only when it brings something other than what runs.
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6c" 2>&1 || { cat "$WORK/out6c"; exit 1; }
check "an update that brings nothing says so, and takes no backup" "grep -q 'Nothing changed' '$WORK/out6c' && ! grep -q 'Backup taken' '$WORK/out6c'"
newest() { ls -d "$WORK/stack/backups"/*Z | tail -n 1; }
cp -r deploy "$WORK/src"
printf '%s\n' ':8099 {' 'respond changed' '}' '# changed' >> "$WORK/src/Caddyfile"
MOOSE_SOURCE="$WORK/src" MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6a" 2>&1 || { cat "$WORK/out6a"; exit 1; }
changed_caddyfile() { (cd "$WORK/stack" && docker compose exec -T caddy wget -qO- http://127.0.0.1:8099/ 2>/dev/null) | grep -qx changed; }
check "caddy runs with the Caddyfile the update brought" changed_caddyfile
# One that reads well but that Caddy can't run by (an address not here).
caddy_since() { docker inspect -f '{{.Id}} {{.State.StartedAt}}' "$(cd "$WORK/stack" && docker compose ps -q caddy)"; }
since="$(caddy_since)"
cp -r "$WORK/src" "$WORK/src-bound"
printf '%s\n' ':8098 {' 'bind 203.0.113.9' '}' >> "$WORK/src-bound/Caddyfile"
if MOOSE_SOURCE="$WORK/src-bound" MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6h" 2>&1; then
    echo "FAIL an update with a Caddyfile that can't run reported success"; exit 1
fi
check "caddy goes on as it was when it can't run by a new Caddyfile" "[ \"\$(caddy_since)\" = '$since' ] && changed_caddyfile && ! grep -q 203.0.113.9 '$WORK/stack/Caddyfile'"
check "an update backs up the database and which image ran" "[ -s '$(newest)/postgres.dump' ] && [ -s '$(newest)/image' ] && (cd '$(newest)' && sha256sum -c --quiet SHA256SUMS)"
check "the stack's files stay readable to its containers" "[ \"\$(stat -c %a '$WORK/stack/Caddyfile' '$WORK/stack/livekit.yaml' '$WORK/stack/compose.yaml' | sort -u)\" = 644 ]"
check "backups are readable only by root" "[ \"\$(stat -c %a '$WORK/stack/backups')\" = 700 ]"

# A setting that can't work is refused before anything changes. (Compose
# would take MOOSE_IMAGE from the environment; the script keeps to .env.)
if MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" set MOOSE_BOTS=maybe > "$WORK/out6d" 2>&1; then
    echo "FAIL a setting that can't work was accepted"; exit 1
fi
check "a setting that can't work is explained, and not kept" "grep -q 'MOOSE_BOTS is invalid' '$WORK/out6d' && ! grep -q '^MOOSE_BOTS=' '$WORK/stack/.env'"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" set MOOSE_BOTS=yes > "$WORK/out6e" 2>&1 || { cat "$WORK/out6e"; exit 1; }
check "a setting changed reaches the server" "(cd '$WORK/stack' && docker compose exec -T moosed env) | grep -qx 'MOOSE_BOTS=yes'"

# An update to a version that passes every check and then doesn't start
# goes back by itself to the one that ran.
cat > "$WORK/moosed" <<'EOF'
#!/bin/sh
case "${1:-}" in
    version) echo "moosed 9.9.9" ;;
    check-config) ;;
    *) echo "moosed: error: broken on purpose" >&2; exit 1 ;;
esac
EOF
printf 'FROM %s\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\n' "$IMAGE" | docker build --quiet -t moose:test-broken -f - "$WORK" >/dev/null
ran="$(docker image inspect -f '{{.Id}}' "$IMAGE")"
if MOOSE_IMAGE=moose:test-broken MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6f" 2>&1; then
    echo "FAIL an update that doesn't start reported success"; exit 1
fi
check "an update that doesn't start says why" "grep -q 'back on .* and runs' '$WORK/out6f' && grep -q 'broken on purpose' '$WORK/out6f'"
runs() { docker inspect -f '{{.Image}}' "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)"; }
check "what ran before runs again" "[ \"\$(runs)\" = '$ran' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A change cut off half way (a power cut) is taken back by the next run.
cp deploy/Caddyfile "$WORK/stack/Caddyfile"
date > "$WORK/stack/.changing"
MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$WORK/src" MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6g" 2>&1 || { cat "$WORK/out6g"; exit 1; }
check "a change cut off half way is taken back" "grep -q 'cut off half way' '$WORK/out6g' && grep -qx '# changed' '$WORK/stack/Caddyfile' && [ ! -e '$WORK/stack/.changing' ]"

# An update to another image (the test image, relabelled), and back.
printf 'FROM %s\nLABEL moose.test=next\n' "$IMAGE" | docker build --quiet -t moose:test-next - >/dev/null
MOOSE_IMAGE=moose:test-next MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6b" 2>&1 || { cat "$WORK/out6b"; exit 1; }
check "an update brings the new image" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' moose:test-next)\" ]"
check "caddy runs with that update's Caddyfile, which is the first again" "! changed_caddyfile"
if MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback nosuch > "$WORK/out7b" 2>&1; then
    echo "FAIL a rollback to a backup that isn't there reported success"; exit 1
fi
check "a rollback to a backup that isn't there is refused" "grep -q 'no backup nosuch' '$WORK/out7b'"
unset MOOSE_IMAGE
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback > "$WORK/out7" 2>&1 || { cat "$WORK/out7"; exit 1; }
check "a rollback runs the image from before" "[ \"\$(runs)\" = '$ran' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "a rollback gives caddy its Caddyfile back" changed_caddyfile
MOOSE_SOURCE='' MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out8" 2>&1 || { cat "$WORK/out8"; exit 1; }
check "an update after a rollback stays, and says how to go on" "[ \"\$(runs)\" = '$ran' ] && grep -q 'update --newest' '$WORK/out8'"
# Nor does it take a build its owner gives it, by either command, until told to.
for given in --update "$DOMAIN"; do
    if MOOSE_IMAGE=moose:test-next MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$given" > "$WORK/out8c" 2>&1; then
        echo "FAIL a build given to $given after a rollback was taken"; exit 1
    fi
    check "a build given to $given after a rollback is refused, with how to go on" "[ \"\$(runs)\" = '$ran' ] && grep -q 'update --newest' '$WORK/out8c' && ! grep -q moose:test-next '$WORK/stack/.env'"
done
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update --newest > "$WORK/out8b" 2>&1 || { cat "$WORK/out8b"; exit 1; }
check "update --newest follows new versions again" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' moose:test-next)\" ]"

# A backup put back: what it held is there, what came after is gone, and
# what there was is kept first. One that was damaged is refused.
query() { docker exec "$(cd "$WORK/stack" && docker compose ps -q postgres)" psql -U moose -d moose -Atqc "$1"; }
note() { query "INSERT INTO server_settings VALUES ('note', '$1') ON CONFLICT (name) DO UPDATE SET value = excluded.value"; }
echo sealed > "$WORK/file" && docker cp -q "$WORK/file" "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1):/var/lib/moose/media/kept"
note before
sleep 1 # a backup's name is its second
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" backup > "$WORK/outb" 2>&1 || { cat "$WORK/outb"; exit 1; }
backup="$(newest)"
check "a backup holds the database, files and secrets" "[ -s '$backup/postgres.dump' ] && [ -s '$backup/files/kept' ] && [ \"\$(stat -c %a '$backup/.env')\" = 600 ]"
check "a backup runs each night" "[ -e /etc/cron.d/moose-backup ] || [ -e /etc/systemd/system/moose-backup.timer ]"
note after
(cd "$WORK/stack" && docker compose exec -T moosed rm -f /var/lib/moose/media/kept)
ids="$(query "SELECT last_value FROM messages_id_seq")"
cp -a "$backup" "$WORK/damaged" && echo x >> "$WORK/damaged/postgres.dump"
if MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$WORK/damaged" --yes > "$WORK/outb2" 2>&1; then
    echo "FAIL a damaged backup was put back"; exit 1
fi
check "a damaged backup is refused" "grep -q 'is damaged' '$WORK/outb2' && [ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = after ]"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3" 2>&1 || { cat "$WORK/outb3"; exit 1; }
check "a restore brings the database and files back" "[ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ] && (cd '$WORK/stack' && docker compose exec -T moosed cat /var/lib/moose/media/kept) | grep -qx sealed"
check "a restore moves the encryption groups' steps on" "[ \"\$(query \"SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'\")\" = true ]"
check "a restore moves message numbers on" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt $((ids + 16000000)) ]"
# Put in place by hand, as when it moves to another machine: only asked about.
query "ALTER TABLE server_settings RENAME TO old; CREATE TABLE server_settings (LIKE old INCLUDING ALL); INSERT INTO server_settings SELECT * FROM old; DROP TABLE old" > /dev/null
moved() { query "SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'"; }
does_here() { moose_here "$@" > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }; }
moose_here() { MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$@"; }
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && moose_here start > /dev/null
check "a database put in place by hand is asked about" "[ \"\$(moved)\" = false ] && moose_here doctor | grep -q 'moose restored yes'"
moose_here restored no > /dev/null
check "one that was only moved is left alone" "[ -z \"\$(moved)\" ] && ! moose_here doctor | grep -q 'moose restored yes'"
moose_here restored yes > "$WORK/outr" 2>&1 || { cat "$WORK/outr"; exit 1; }
check "one that went back has its groups' steps moved on" "[ \"\$(moved)\" = true ]"
first="$(query 'SELECT last_value FROM messages_id_seq')"
kept="$(newest)"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3b" 2>&1 || { cat "$WORK/outb3b"; exit 1; }
check "the same backup put back twice doesn't number messages alike" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt '$first' ]"
check "a restore keeps what there was" "grep -q 'To take this restore back: sudo .*moose restore $(basename "$kept")' '$WORK/outb3' && [ '$kept' != '$backup' ]"
check "healthz after a restore" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Members who send files and delete them again: the backups may keep a
# quarter of the 3 GB files may take, so two of these three, besides the
# newest backup's own.
media="$(docker volume inspect -f '{{.Mountpoint}}' moose_media)"
for n in 1 2 3 4; do
    fallocate -l 300M "$media/deleted$n"
    moose_here backup > "$WORK/outk" 2>&1 || { cat "$WORK/outk"; exit 1; }
    rm "$media/deleted$n"
    [ "$n" != 1 ] || oldest="$(newest)"
    sleep 1
done
check "old backups give up deleted files past their share, oldest first" "[ ! -e '$oldest/files' ] && [ -s '$oldest/postgres.dump' ] && [ \"\$(ls -d '$WORK'/stack/backups/*Z/files/deleted* | wc -l)\" = 3 ] && [ -f '$(newest)/files/deleted4' ]"
check "doctor says how much they hold" "moose_here doctor | grep -q 'Backups hold 600 MB of files that members deleted'"
moose_here restore "$(basename "$oldest")" --yes > "$WORK/outk2" 2>&1 || { cat "$WORK/outk2"; exit 1; }
check "a restore says when a backup's files weren't kept" "grep -q \"weren't kept in this backup.* 1 aren't on this server\" '$WORK/outk2' && curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Encrypted backups. This test types at a terminal of its own: `asks` waits
# until the script asks there, and `types` answers then. Ctrl-C works there, which
# a shell has its background ignore.
at_terminal() { # at_terminal <command of moose>
    rm -f "$WORK/typed" && mkfifo "$WORK/typed" && : > "$WORK/screen" && seen=1
    MOOSE_DIR="$WORK/stack" env --default-signal=INT,QUIT script -qefc "sh '$WORK/stack/install.sh' $1" "$WORK/screen" < "$WORK/typed" > /dev/null 2>&1 &
    terminal=$!
    exec 7> "$WORK/typed"
}
# What it showed, without a key.
show_screen() { sed 's/AGE-SECRET-KEY-[0-9A-Za-z-]*/(a key)/g' "$WORK/screen"; }
asks() { # asks <what>
    i=0
    until tail -c "+$seen" "$WORK/screen" | grep -aqF "$1"; do
        i=$((i + 1))
        [ "$i" -lt 600 ] && kill -0 "$terminal" 2>/dev/null || { show_screen; echo "FAIL the terminal wasn't asked: $1"; exit 1; }
        sleep 0.2
    done
}
types() { # types <what it asks> <answer>
    asks "$1"
    seen=$(($(stat -c %s "$WORK/screen") + 1))
    printf '%s\n' "$2" >&7
}
shown_key() { grep -ao 'AGE-SECRET-KEY-PQ-1[0-9A-Z]*' "$WORK/screen" | head -n 1; }
ends() { exec 7>&-; wait "$terminal"; }
bad_key=AGE-SECRET-KEY-PQ-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ
of_note() { query "SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'"; }
cp -a "$backup" "$WORK/plain"
rm -rf "$WORK"/stack/backups/*Z

# A backup by the script of 0.9.2, which is to be read and encrypted too.
repo() { git -c safe.directory="$PWD" "$@"; }
last_readable=d9411af3a47c0674763e0d7f11bef61ef9765841e4b9462681f0bc3637790dd8
repo cat-file -e "$last_readable" 2>/dev/null || repo fetch -q --depth=1 https://github.com/commvnist/Moose "$last_readable"
repo show "$last_readable:deploy/install.sh" > "$WORK/readable.sh"
note findme-092
MOOSE_DIR="$WORK/stack" sh "$WORK/readable.sh" backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
by_092="$(newest)"
cp -a "$by_092" "$WORK/by-092"
sleep 1
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
hurt="$(newest)"
printf x >> "$hurt/postgres.dump"
sleep 1

# An update at a terminal offers a key, but waits for nobody: others get their
# turn meanwhile, and without an answer it ends well.
at_terminal update
asks "Do it now?"
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
rm -rf "$(newest)"
types "Do it now?" ""
ends || { show_screen; echo "FAIL an update failed as no key was wanted"; exit 1; }
mkdir "$WORK/stand-in"
printf '%s\n' '#!/bin/sh' 'shift 4' "exec $(command -v timeout) --foreground 2 \"\$@\"" > "$WORK/stand-in/timeout"
chmod +x "$WORK/stand-in/timeout"
# Also after a change of version, which Ctrl-C can't cut off half way.
(export MOOSE_IMAGE=moose:test-next; at_terminal update; asks "Do it now?"; printf '\003' >&7; asks "Stopped. The server runs"; ! ends) || exit 1
check "Ctrl-C leaves the question about a key after a new version" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' moose:test-next)\" ]"
(export PATH="$WORK/stand-in:$PATH" MOOSE_IMAGE="$IMAGE"; at_terminal update; asks "Do it now?"; asks "To do it later: "; wait "$terminal") || { show_screen; echo "FAIL an update failed as nobody answered"; exit 1; }
rm "$WORK/stand-in/timeout"
check "an update goes on where nobody answers about a key" "grep -aq 'To do it later: ' '$WORK/screen' && [ ! -e '$WORK/stack/backup-recipient' ] && [ ! -e '$WORK/stack/next' ]"

# No key without its owner showing that they have it.
if setsid -w sh -c "MOOSE_DIR='$WORK/stack' sh '$WORK/stack/install.sh' backup-key" > "$WORK/oute" 2>&1 < /dev/null; then echo "FAIL a key was set without a terminal"; exit 1; fi
check "a key takes a terminal" "grep -q 'needs a terminal' '$WORK/oute' && [ ! -e '$WORK/stack/backup-recipient' ]"
at_terminal backup-key
types "Press Enter" ""
for n in 1 2 3; do types "Paste the key back" "$bad_key"; done
if ends; then echo "FAIL a key was set that its owner doesn't have"; exit 1; fi
check "a key its owner can't give back isn't used" "grep -aq 'No key was set' '$WORK/screen' && [ ! -e '$WORK/stack/backup-recipient' ] && [ -e '$by_092/postgres.dump' ] && moose_here doctor | grep -q \"Backups aren't encrypted\""
at_terminal backup-key
types "Press Enter" ""
types "Paste the key back" "$bad_key"
key="$(shown_key)"
types "Paste the key back" "$key"
ends || { show_screen; echo "FAIL a key given back wasn't set"; exit 1; }
check "the key is shown once and not when it's pasted" "[ \"\$(grep -ac '$key' '$WORK/screen')\" = 1 ]"
key_id="$(sed -n '1s/.* //p' "$WORK/stack/backup-recipient")"
check "a key given back is used, and the older backups are encrypted" "[ ! -e '$by_092/postgres.dump' ] && [ ! -e '$by_092/.env' ] && (cd '$by_092' && sha256sum -c --quiet SHA256SUMS) && ! ls -A '$by_092' | grep -q part && moose_here doctor | grep -q 'encrypted with the key made on .*, id $key_id'"
check "a damaged one is left alone and told of" "[ -e '$hurt/postgres.dump' ] && [ ! -e '$hurt/env.age' ] && grep -aq '$(basename "$hurt") is damaged' '$WORK/screen' && moose_here doctor | grep -q '1 older backup here is still readable'"
rm -rf "$hurt"

# Nothing readable is written while a backup is made, and none is in it.
note findme-new
( while [ -d "$WORK" ] && [ ! -e "$WORK/enough" ]; do ls -A "$WORK"/stack/backups/*.part 2>/dev/null || :; ps -eo args 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; done > "$WORK/names" ) &
watching=$!
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
touch "$WORK/enough" && wait "$watching"
sealed="$(newest)"
check "no readable database, settings or key show while a backup is made" "grep -qx postgres.dump.age '$WORK/names' && ! grep -qx -e postgres.dump -e .env '$WORK/names' && ! grep -q AGE-SECRET '$WORK/names'"
db_password="$(sed -n 's/^POSTGRES_PASSWORD=//p' "$WORK/stack/.env")"
in_the_clear() { grep -rlaF -e PGDMP -e findme -e "$DOMAIN" -e "$db_password" "$1"; }
check "a copy of an encrypted backup tells nothing" "[ -n \"\$(in_the_clear '$WORK/by-092')\" ] && [ -s '$sealed/files.list' ] && ! in_the_clear '$sealed'"
opens() { printf '%s\n' "$key" | docker run --rm -i --network none -v "$WORK/stack/.age/age:/age:ro" -v "$sealed:/backup:ro" "$CADDY" /age -d -i - "/backup/$1"; }
check "age alone opens it with the key" "opens postgres.dump.age | head -c 5 | grep -qx PGDMP && opens env.age | cmp -s - '$WORK/stack/.env'"

# Encrypting cut off before the sums changed, and after.
cp -a "$WORK/by-092" "$WORK/stack/backups/20260101T000000Z"
echo cut > "$WORK/stack/backups/20260101T000000Z/postgres.dump.age"
cp -a "$by_092" "$WORK/stack/backups/20260102T000000Z"
cp -a "$WORK/by-092/postgres.dump" "$WORK/by-092/.env" "$WORK/stack/backups/20260102T000000Z"
moose_here restore 20260101T000000Z --yes > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; echo "FAIL a backup that wasn't wholly encrypted yet isn't put back"; exit 1; }
check "a backup that wasn't wholly encrypted yet is still put back" "[ \"\$(of_note)\" = findme-092 ]"
rm -rf "$WORK"/stack/backups/2026010?T000000Z
for n in 1 2; do # today's, or they would be deleted as old
    cut="$WORK/stack/backups/$(date -u -d "$n minutes ago" +%Y%m%dT%H%M%SZ)"
    cp -a "$WORK/by-092" "$cut"
    if [ "$n" = 1 ]; then echo cut > "$cut/postgres.dump.age"; else cp -a "$by_092/." "$cut"; fi
    echo "$cut" > "$WORK/cut$n"
done
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
whole() { [ ! -e "$1/postgres.dump" ] && [ ! -e "$1/.env" ] && (cd "$1" && sha256sum -c --quiet SHA256SUMS) && printf '%s\n' "$key" | "$WORK/stack/.age/age" -d -i - "$1/postgres.dump.age" | cmp -s - "$WORK/by-092/postgres.dump"; }
check "the next backup goes on with encrypting that was cut off" "whole \"\$(cat '$WORK/cut1')\" && whole \"\$(cat '$WORK/cut2')\""

# What can go wrong as one is written: never one that is short or readable.
no_backup() { # no_backup <what> <why>
    before="$(ls "$WORK/stack/backups")"
    if (PATH="$WORK/stand-in:$PATH"; moose_here backup) > "$WORK/oute" 2>&1; then echo "FAIL a backup was made with $1"; exit 1; fi
    check "with $1 no backup is made" "grep -q \"$2\" '$WORK/oute' && [ \"\$(ls '$WORK/stack/backups')\" = '$before' ]"
}
mv "$WORK/stack/.age/age" "$WORK/age"
printf '%s\n' '#!/bin/sh' "case \"\$*\" in *-d*|--version) exec '$WORK/age' \"\$@\" ;; esac" "'$WORK/age' \"\$@\" > '$WORK/short'" "[ \"\$(stat -c %s '$WORK/short')\" -lt 20000 ] && exec cat '$WORK/short'" "head -c -20 '$WORK/short'" > "$WORK/stack/.age/age"
chmod +x "$WORK/stack/.age/age"
no_backup "an encrypted database cut short on the disk" "can't be read back"
mv "$WORK/age" "$WORK/stack/.age/age"
docker="$(command -v docker)"
printf '%s\n' '#!/bin/sh' "case \"\$*\" in *' pg_dump '*) '$docker' \"\$@\"; echo 'pg_dump: error: no room' >&2; exit 1 ;; esac" "exec '$docker' \"\$@\"" > "$WORK/stand-in/docker"
chmod +x "$WORK/stand-in/docker"
no_backup "a pg_dump that fails at its end" "Couldn't back up the database. pg_dump: error: no room"
rm "$WORK/stand-in/docker"
cp "$WORK/stack/backup-recipient" "$WORK/recipient"
sed -i '2s/qq*/p/' "$WORK/stack/backup-recipient"
no_backup "a damaged public half" "is damaged, so backups can't be encrypted"
: > "$WORK/stack/backup-recipient"
no_backup "an empty public half" "is damaged, so backups can't be encrypted"
started="$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)"
if moose_here restore "$WORK/by-092" --yes > "$WORK/oute" 2>&1; then echo "FAIL a restore began that can't keep what there was"; exit 1; fi
check "nor is one put back, and the server isn't stopped for it" "grep -q 'is damaged, so backups can.t be encrypted.*Nothing was changed' '$WORK/oute' && [ \"\$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)\" = '$started' ]"
cp "$WORK/recipient" "$WORK/stack/backup-recipient"
rm -r "$WORK/stack/.age"
sleep 1
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "age is taken from the server image again when it's gone" "[ -x '$WORK/stack/.age/age' ] && [ -s '$(newest)/env.age' ]"

cp "$WORK/stack/.age/age" "$WORK/age"
echo >> "$WORK/stack/.age/age"
moose_here update > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "an update brings its image's age" "cmp -s '$WORK/age' '$WORK/stack/.age/age' && [ ! -e '$WORK/stack/.age.part' ]"

# Putting one back: only with its key, and only if all of it is there.
note findme-later
stays() { # stays <what> <why> <folder> [<key>]
    printf '%s\n' "${4:-$key}" > "$WORK/keyfile"
    if moose_here restore "$3" --yes --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1; then echo "FAIL $1 was put back"; exit 1; fi
    check "$1 isn't put back" "grep -q \"$2\" '$WORK/oute' && grep -q 'Nothing was changed' '$WORK/oute' && [ \"\$(of_note)\" = findme-later ]"
}
stays "an encrypted backup with another key" "doesn't open this backup. It needs the one made on .*, id $key_id" "$sealed" "$bad_key"
cp -a "$sealed" "$WORK/flipped"
size="$(stat -c %s "$sealed/postgres.dump.age")"
printf '\377\377' | dd of="$WORK/flipped/postgres.dump.age" bs=1 seek=$((size - 40)) conv=notrunc 2>/dev/null
stays "an encrypted backup with changed bytes" "is damaged" "$WORK/flipped"
rm "$WORK/flipped/SHA256SUMS"
stays "one whose sums are gone too" "couldn't be loaded" "$WORK/flipped"
# Cut where one of age's parts ends, so each that is left is whole.
start="$(grep -abo '^--- .*' "$sealed/postgres.dump.age" | head -n 1 | awk -F: '{ print $1 + length($0) - length($1) + 16 }')"
cp "$sealed/postgres.dump.age" "$WORK/flipped/postgres.dump.age"
truncate -s $((start + (size - start - 1) / 65552 * 65552)) "$WORK/flipped/postgres.dump.age"
stays "an encrypted backup cut short" "couldn't be loaded" "$WORK/flipped"
# age says no only at its end, after PostgreSQL had all it needs.
mv "$WORK/stack/.age/age" "$WORK/age"
printf '%s\n' '#!/bin/sh' "'$WORK/age' \"\$@\" || exit" 'case "$*" in *postgres.dump.age) exit 1 ;; esac' > "$WORK/stack/.age/age"
chmod +x "$WORK/stack/.age/age"
stays "an encrypted backup age doesn't find whole" "couldn't be loaded" "$sealed"
mv "$WORK/age" "$WORK/stack/.age/age"
if setsid -w sh -c "MOOSE_DIR='$WORK/stack' sh '$WORK/stack/install.sh' restore '$sealed' --yes" > "$WORK/oute" 2>&1 < /dev/null; then echo "FAIL an encrypted backup was put back without a key"; exit 1; fi
check "without a terminal it says how to give the key" "grep -q -- '--key-file' '$WORK/oute' && [ \"\$(of_note)\" = findme-later ]"
at_terminal "restore $(basename "$sealed")"
types "Paste its key (made on" "$bad_key"
types "Paste its key (made on" "$key"
types "Type yes" yes
ends || { show_screen; echo "FAIL a backup wasn't put back with its key"; exit 1; }
check "an encrypted backup is put back with its key, which isn't shown" "[ \"\$(of_note)\" = findme-new ] && ! grep -aq '$key' '$WORK/screen' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "what there was before is kept encrypted" "[ -s '$(newest)/postgres.dump.age' ] && [ ! -e '$(newest)/postgres.dump' ]"
moose_here restore "$WORK/by-092" --yes > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "a backup of 0.9.2 is put back without a key" "[ \"\$(of_note)\" = findme-092 ]"

# The script of 0.9.2 leaves the encrypted ones alone.
kept="$(ls "$WORK/stack/backups")"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/readable.sh" backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "0.9.2's script deletes no encrypted backup" "for b in \$(echo '$kept'); do [ -s \"$WORK/stack/backups/\$b/postgres.dump.age\" ] || exit 1; done"
rm -rf "$(newest)"

printf '%s\n' "$key" > "$WORK/keyfile"
moose_here backup-key check --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "a key can be tried" "grep -q 'opens the newest encrypted backup' '$WORK/oute'"
at_terminal "backup-key new"
types "Press Enter" ""
other_key="$(shown_key)"
types "Paste the key back" "$other_key"
ends || { show_screen; echo "FAIL no other key was set"; exit 1; }
if moose_here backup-key check --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1; then echo "FAIL the old key opens a new backup"; exit 1; fi
check "another key is used at once, and the older backups keep theirs" "[ '$key' != '$other_key' ] && grep -aq 'open only with the key of then' '$WORK/screen' && [ \"\$(cat '$(newest)/key')\" = \"\$(sed -n '1s/^# //p' '$WORK/stack/backup-recipient')\" ] && [ \"\$(sed 's/.* //' '$sealed/key')\" = '$key_id' ]"
check "no key is in the server's folder" "! grep -rqaF -e '$key' -e '$other_key' '$WORK/stack' '$WORK/names'"
backup="$WORK/plain"

# Private mode. What a stranger gets is compared with what a plain Caddy gives
# whose site is one empty page, with the time of the one here: each path the server has a route for, and
# those of the web app and LiveKit, asked in every way.
door="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$door" > "$WORK/doors"
# Another real server, friend, which this one lists in a network, as it does a
# stand-in for an old one, old, and one that is never there, off. Between them is
# test-front, as no other has an address on the internet here.
between="$(docker network inspect bridge -f '{{(index .IPAM.Config 0).Gateway}}')"
cat > "$WORK/front" <<EOF
{
	admin off
	auto_https off
}
:8095 {
	header Content-Type application/json
	respond \`{"code":"NOT_FOUND","message":"","reference":""}\` 404
}
:8096 {
	reverse_proxy https://$DOMAIN {
		header_up Host $DOMAIN
		transport http {
			tls_insecure_skip_verify
		}
	}
}
:8097 {
	reverse_proxy 127.0.0.1:8098
}
EOF
docker run -d --name test-front --network host -v "$WORK/front:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
# What the server says of who would be shut out is its own word, but where a file
# has another, for counts that are hard to come by.
printf '#!/bin/sh\n[ "$1" != private-check ] || [ ! -e /var/lib/moose/media/.out ] || exec cat /var/lib/moose/media/.out\nexec /usr/local/bin/moosed-real "$@"\n' > "$WORK/moosed"
printf 'FROM %s\nENV MOOSE_PEER_ORIGINS="friend.example.net=http://'"$between"':8097,old.example.net=http://'"$between"':8095,off.example.net=http://'"$between"':8094"\nUSER 0\nRUN mv /usr/local/bin/moosed /usr/local/bin/moosed-real\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" | docker build --quiet -t moose:test-next -f - "$WORK" >/dev/null
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
who_is_out() { printf '%s\n' "$@" | docker exec -i "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)" sh -c 'cat > /var/lib/moose/media/.out'; }
who_is_really_out() { docker exec moose-moosed-1 rm -f /var/lib/moose/media/.out; }
says_out() { docker exec moose-moosed-1 moosed private-check 2>/dev/null | grep -qxF "$1"; } # says_out <line>
until_out() { # until_out <line>
    i=0
    until says_out "$1"; do i=$((i + 1)); [ "$i" -lt 150 ] || { echo "FAIL the server never says: $1"; docker ps -a --format '{{.Names}} {{.Status}}'; docker exec moose-moosed-1 moosed private-check; exit 1; }; sleep 1; done
}
private() { moose_here private "$@" > "$WORK/outv" 2>&1 < /dev/null; }
no_private() { # no_private <what> <why> <argument>...
    what="$1" why="$2"
    shift 2
    if private "$@"; then hide "$WORK/outv"; echo "FAIL $what"; exit 1; fi
    check "$what is refused" "grep -q \"$why\" '$WORK/outv' && grep -q 'Nothing was changed' '$WORK/outv'"
}
does_private() { private "$@" || { hide "$WORK/outv"; echo "FAIL private $1"; exit 1; }; }
hide() { sed 's/[0-9a-f]\{32\}/(a door)/g' "$1"; }
# What the newest backup has of a setting.
backed_up() { printf '%s\n' "$other_key" | "$WORK/stack/.age/age" -d -i - "$(newest)/env.age" | sed -n "s/^$1=//p"; }
names_gone() { grep -q "^  gone.example.net isn't given the link" "$1" && ! grep -q 'To go on without\|friend.example.net' "$1"; }
names_what_stops() { grep -q '^Webhooks, bots and open invites' "$1"; }
# A test above gave the server another secret than its page was made with.
rm "$WORK/stack/page/index.html"
does_here start
page_time="$(stat -c '%Y %s %a' "$WORK/stack/page/index.html")"
check "the empty page has a time as any file has, which isn't when it was made" "[ '${page_time#* }' = '0 644' ] && [ '${page_time%% *}' -ge 1672531200 ] && [ '${page_time%% *}' -lt 1735689600 ]"
sed -n '/^make_page() {/,/^}/p' deploy/install.sh > "$WORK/make-page"
page_of() { rm -rf "$WORK/other" && mkdir "$WORK/other" && (DIR="$WORK/other" LOG=/dev/null; setting() { echo "$1$secret"; }; . "$WORK/make-page"; make_page) && stat -c %Y "$WORK/other/page/index.html"; }
check "another server's has another" "[ -n \"\$(secret=1 page_of)\" ] && [ \"\$(secret=1; page_of)\" = \"\$(secret=1; page_of)\" ] && [ \"\$(secret=1; page_of)\" != \"\$(secret=2; page_of)\" ]"
printf '%s {\n\ttls internal\n\troot * /srv\n\tfile_server\n}\n' "$DOMAIN" > "$WORK/empty"
docker run -d --name moose-test-port -v "$WORK/empty:/etc/caddy/Caddyfile:ro" -v "$WORK/stack/page:/srv:ro" "$CADDY" >/dev/null
control="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' moose-test-port)"
grep -oE '"/(v1|\.well-known|healthz)[^"]*"' crates/server/src/lib.rs | tr -d '"' | sed 's/{\*[a-z]*}/a\/b/g; s/{[a-z]*}/1/g' | sort -u > "$WORK/routes"
[ "$(grep -c . "$WORK/routes")" -ge 70 ] || { echo "FAIL the server's routes weren't found in lib.rs"; exit 1; }
printf '%s\n' / /index.html /invite /claim /join /link /move /manifest.webmanifest /sw.js /favicon.svg /assets/ /assets/x.js /livekit/ /livekit/rtc /livekit/twirp/x /nosuch /enter \
    "/$(printf '%032d' 0)" "/$(printf '%032d' 0)/" "/$(printf '%032d' 0)/enter" "/$(printf '%.31s' "$door")/" "/${door}0/" "/x/$door/" \
    '/index.html?x=1' /index.html/ //index.html /./index.html /INDEX.HTML /index.html.gz /. /.. /%2e%2e/x /%00 /a%0ab /a%20b:%20c /%5cx / "/$(printf '%0300d' 0)" "/x/$(printf '%0300d' 0)/y" >> "$WORK/routes"
as_seen_at() { # as_seen_at <address>: all a stranger gets there
    for how in '' '-I' '-X POST -d x=1' '-X PUT -d x=1' '-X DELETE' '-X OPTIONS -H Origin:https://a.example -H Access-Control-Request-Method:POST' '-H Accept:text/html' \
        '-H Range:bytes=0-1' '-H Range:bytes=0-1 -I' '-H If-None-Match:*' '-H If-None-Match:"x"' "-H If-None-Match:$etag" "-H If-Match:$etag" '-H If-Match:"x"' "-z $WORK/stack/page/index.html" '-z 20200101' '-H Accept-Encoding:gzip' '-X FOO' \
        '-H Cookie:__Host-way=' "-H Cookie:__Host-way=${door}0;a=b" "-H Cookie:way=$door" '--http1.1' '--http1.1 -H Connection:Upgrade -H Upgrade:websocket -H Sec-WebSocket-Version:13 -H Sec-WebSocket-Key:dGhlIHNhbXBsZSBub25jZQ=='; do
        echo "== $how"
        # shellcheck disable=SC2086 # the options of each way
        while read -r path; do
            printf 'url = "https://%s%s"\n' "$DOMAIN" "$path"
        done < "$WORK/routes" | curl -sSk -i -w '\n%{http_code} %{url}\n' --path-as-is $how --max-time 20 --resolve "$DOMAIN:443:$1" -K - 2>&1 | tr -d '\r' | grep -avi '^date:' | sort
    done
    while read -r path; do printf 'url = "http://%s%s"\n' "$DOMAIN" "$path"; done < "$WORK/routes" | curl -sS -i --path-as-is --resolve "$DOMAIN:80:$1" -K - 2>&1 | tr -d '\r' | grep -avi '^date:'
    curl -sS -i "http://$1/" 2>&1 | grep -avi '^date:'
    curl -sSk -i "https://$1/" 2>&1 | grep -avi '^date:'
}
i=0
until curl -fsSk --resolve "$DOMAIN:443:$control" "https://$DOMAIN/" >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "FAIL the Caddy to compare with didn't start"; exit 1; }; sleep 0.2; done
etag="$(curl -sSk -I --resolve "$DOMAIN:443:$control" "https://$DOMAIN/" | tr -d '\r' | sed -n 's/^etag: //p')"
as_seen_at "$control" > "$WORK/control"
[ "$(grep -ac '^HTTP/' "$WORK/control")" -gt 1000 ] && ! grep -aq 'Failed to connect' "$WORK/control" || { echo "FAIL the Caddy to compare with didn't answer"; exit 1; }
looks_empty() { as_seen_at 127.0.0.1 | sed "s/127\.0\.0\.1/$control/g" > "$WORK/seen"; cmp -s "$WORK/seen" "$WORK/control"; }
# Over HTTP/3, by a Caddy that asks in it: at 8092 the one to compare with, at
# 8093 the server.
for asked in "8092 $control" "8093 127.0.0.1"; do
    printf ':%s {\n\treverse_proxy https://%s {\n\t\theader_up Host %s\n\t\ttransport http {\n\t\t\tversions 3\n\t\t\ttls_insecure_skip_verify\n\t\t\ttls_server_name %s\n\t\t}\n\t}\n}\n' "${asked% *}" "${asked#* }" "$DOMAIN" "$DOMAIN"
done > "$WORK/h3"
sed -i '1i {\n\tadmin off\n\tauto_https off\n}' "$WORK/h3"
docker run -d --name test-h3 --network host -v "$WORK/h3:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
i=0
until curl -fsS http://127.0.0.1:8092/ >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "FAIL the Caddy that asks over HTTP/3 didn't start"; exit 1; }; sleep 0.2; done
by_h3() { # by_h3 <port>
    for how in '' '-I' '-X POST -d x=1' '-X FOO' '-H Range:bytes=0-1' '-H If-None-Match:*' "-H If-None-Match:$etag" '-z 20200101' "-z $WORK/stack/page/index.html"; do
        echo "== $how"
        # shellcheck disable=SC2086 # the options of each way
        while read -r path; do printf 'url = "http://127.0.0.1:%s%s"\n' "$1" "$path"; done < "$WORK/routes" \
            | curl -sS -i -w '\n%{http_code} %{url}\n' --path-as-is $how --max-time 20 -K - 2>&1 | tr -d '\r' | sed "s/127.0.0.1:$1/(here)/g" | grep -avi '^date:' | sort
    done
}
by_h3 8092 > "$WORK/control3"
[ "$(grep -aci '^via: 3' "$WORK/control3")" -gt 500 ] || { echo "FAIL the Caddy to compare with wasn't asked over HTTP/3"; head -30 "$WORK/control3"; exit 1; }
looks_empty_by_h3() { by_h3 8093 > "$WORK/seen3"; cmp -s "$WORK/seen3" "$WORK/control3"; }
by_door() { # by_door <door>: whether one leads in, as a path and as a cookie
    curl -fsk "https://$DOMAIN/$1/healthz" >/dev/null && curl -fsk -b "a=b; __Host-way=$1" "https://$DOMAIN/healthz" >/dev/null
}
stranger_gets_nothing() { [ "$(for p in / /healthz /v1/signup /livekit/; do curl -sk -w '%{http_code} ' "https://$DOMAIN$p"; done)" = '200 404 404 404 ' ]; }
page() { curl -sk -o /dev/null -D - "https://$DOMAIN$1" | tr -d '\r'; } # page <path>

check "a server has a door, and isn't private unless its owner says so" "echo '$door' | grep -qx '[0-9a-f]\{32\}' && ! grep -q '^MOOSE_PRIVATE=true' '$WORK/stack/.env' && ! looks_empty && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "its door leads in all the same, so that apps can learn it" "by_door '$door'"
who_is_out "not yet"
no_private "private mode while the server can't say who is shut out" "couldn't say who would be shut out" on --yes
who_is_really_out
does_here set MOOSE_NETWORK_SERVERS=friend.example.net,old.example.net,off.example.net
# It joins by the invite, as its owner would.
docker network create test-friends >/dev/null
docker run -d --name test-friend-db --network test-friends -e POSTGRES_USER=moose -e POSTGRES_PASSWORD=friend "$(sed -n 's/^ *image: *\(postgres:.*\)$/\1/p' deploy/compose.yaml)" >/dev/null
invite="$(docker exec moose-moosed-1 moosed network-invite)"
docker run -d --name test-friend --network test-friends --restart on-failure -p 127.0.0.1:8098:8080 -e MOOSE_DOMAIN=friend.example.net -e MOOSE_DATABASE_URL=postgres://moose:friend@test-friend-db:5432/moose \
    -e MOOSE_NETWORK="$invite" -e MOOSE_PEER_ORIGINS="$DOMAIN=http://$between:8096" "$IMAGE" >/dev/null
friend_has() { docker exec test-friend-db psql -U moose -Atqc "SELECT door FROM doors WHERE domain = '$DOMAIN'" | grep -qxF "$1"; } # friend_has <door>
# Whether it gets in by what it has stored: started anew, it reads the network's
# list from this server.
friend_gets_in() {
    docker stop -t 5 test-friend >/dev/null
    docker exec test-friend-db psql -U moose -qc "DELETE FROM network_lists"
    docker start test-friend >/dev/null
    for i in $(seq 90); do [ "$(docker exec test-friend-db psql -U moose -Atqc "SELECT count(*) FROM network_lists")" != 1 ] || return 0; sleep 1; done
    return 1
}
until_out "server: friend.example.net ok"
until_out "server: old.example.net old"
# One that is only there for a conversation that a stranger brought from it.
stranger=d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a # RFC 8032's first example key
query "INSERT INTO spaces (id, creator, kind, moved_from, moved_space) VALUES (1000000, '\\x$stranger', 2, 'gone.example.net', 1)" >/dev/null
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "server: gone.example.net untold"
# Makes an account that is signed in on one device, in the database, and a file
# that has curl send its session.
signs_in() { # signs_in <name> <its key, in hexadecimal>
    head -c 32 /dev/urandom > "$WORK/session"
    query "INSERT INTO identities (identity_key, document, version, recovery_key, address) VALUES ('\\x$2', '', 1, '\\x$2', '$1@$DOMAIN');
        INSERT INTO home_accounts (name, identity_key, user_handle) VALUES ('$1', '\\x$2', '$1');
        INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ('\\x$(sha256sum "$WORK/session" | cut -d ' ' -f 1)', '$1', now() + interval '1 day')" >/dev/null
    printf 'header = "Authorization: Bearer %s"\n' "$(base64 -w0 "$WORK/session" | tr '+/' '-_' | tr -d =)" > "$WORK/$1"
}
# A community's first signed changes, made for this test with keys nobody kept:
# founded by owner@$DOMAIN, then eve banned, then that ban lifted.
eve=161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a037
community() { # community <0, 1 or 2>
    row="$(sed -n "$(($1 + 1))p" <<EOF
305e9a134244b3fc449130376db9b4bdfc454a35fa6a62074229b7d7804715fb 0a98031a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322080cae2d00652ed020a045465737412e4020a9f020a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada43212440a2083b2ecdd8eb2933d77cc9051ab034543f5fc6e9664e5707ff25792343fe7e18a122030f7b204e4aaa5b10f181c609f2a742813607220002dde2b919427de7ccd52031a156f776e657240636861742e6d6f6f73652e746573742292010a4e0a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada43212206c566102b98f7ae25c944fb6f727d4f0690b19d1430d5ac090d0f5ff05df70a1180122064c6170746f701240e059089e7ce6883f9c5efc40c5c3a0f741d54700851c6dbd71d946891ee4f7a3b6ecdb468034ef1d0d8c70f8cedd53c79feb4171c00ab67f7f0bb5c6b715f60730013a07536f6d656f6e651240768b660dd4825ef885096cfafdfbfeae631f8cd5c19ada28d06c58d43c5de0c8a6a3c1e0a06ee844c027e524f1fa3714b2e97e6c15279e6ff176d57aa2a7000c124096572ee973a3e389af875beb0d367696985c6e881bef4e5afc1f1ce60806de2c97b8eab80b7c7cff9c89b025daf67282fd38f98a2620850ab2fd9ac0a3ef1f02
e4e1d5b125f5c17128fe11f06af3d1af8e8c90b719ca42ebc2086f4615359916 0a7108011220305e9a134244b3fc449130376db9b4bdfc454a35fa6a62074229b7d7804715fb1a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322081cae2d006ea01220a20161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a0371240b4b67ec328c088136b1ac4208c588db2d812659981806a9f32d2d2343f51621e98c72f39952a838ca1163edf7bba2f94b8ea23869421aa122730d7406c823304
9e256228c8cd26b52756c48fe45a6cd9cde724ae5280f69b3ddf2ba0d8f22c31 0a7108021220e4e1d5b125f5c17128fe11f06af3d1af8e8c90b719ca42ebc2086f46153599161a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322082cae2d006f201220a20161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a0371240a039df4a1ca1d0236b9b8104b18163babeb0f0193da9719d36f28d32db5c33343304c5254f40fa993633e523c99f106853a3819abc88b333dead16d6d0f3d007
EOF
    )"
    query "INSERT INTO governance_log (sequence, hash, entry) VALUES ($1, '\\x${row%% *}', '\\x${row#* }')" >/dev/null
}
signs_in dana "$(printf dana | sha256sum | cut -d ' ' -f 1)"
device() { curl -sk -K "$WORK/dana" "$@"; }
# What an app does at its start with the link it has: it learns the newest door,
# asks whether that leads in, and says so by the cookie it got.
device_opens() { # device_opens <door>
    learned="$(device "https://$DOMAIN/$1/v1/account/door" | sed -n 's/.*"door":"\([0-9a-f]*\)".*/\1/p')"
    [ -n "$learned" ] && rm -f "$WORK/cookies" && curl -fsk -c "$WORK/cookies" "https://$DOMAIN/$learned/enter" \
        && printf '{"door":"%s"}' "$learned" | device -f -b "$WORK/cookies" -H 'Content-Type: application/json' -d @- "https://$DOMAIN/v1/account/door" >/dev/null
}
check "the server counts a signed-in device that hasn't used the link" "says_out 'devices: 1'"
no_private "private mode with servers that can't get in" "To go on without them: sudo .* private on --cut-off off.example.net --cut-off old.example.net" on --yes
no_private "private mode with one of them left" "To go on without it: sudo .* private on --cut-off old.example.net --cut-off off.example.net" on --yes --cut-off old.example.net
no_private "cutting off a server that isn't there" "doesn't deal with old.example" on --yes --cut-off old.example
who_is_out "devices: 0" "server: friend.example.net unopened"
no_private "private mode with a server whose conversation nobody here has opened" "To go on without it: sudo .* private on --cut-off friend.example.net" on --yes
check "it says what to do about it" "grep -q 'Nobody here has opened the conversation shared with friend.example.net since the update' '$WORK/outv' && grep -q 'Have them open Moose once' '$WORK/outv'"
no_private "private mode without it, and without an answer" "answer typed at a terminal, or --yes" on --cut-off friend.example.net
who_is_out "devices: 1" "elsewhere: 0" "webhooks: 2" "invites: 1" "server: friend.example.net ok"
no_private "private mode without an answer" "answer typed at a terminal, or --yes" on
check "it says first who would be shut out" "grep -q 'Signed-in device that .*: 1\$' '$WORK/outv' && grep -q 'Webhooks that .*: 2\$' '$WORK/outv' && ! grep -q 'Members' '$WORK/outv'"
who_is_out "devices: 1" "elsewhere: 2" "webhooks: 0" "something new: 5" "server: friend.example.net ok" "server: gone.example.net untold" "other"
no_private "private mode with a word from the server that this script doesn't know" "answer typed at a terminal, or --yes" on
check "it says whose app hasn't used the link, wherever they are at home" "grep -q 'Members whose app hasn.t come through the link yet (some may be on the devices above): 2\$' '$WORK/outv' && ! grep -q 'other servers\|new: 5' '$WORK/outv'"
check "a server that isn't given the link is named, and holds nothing up" "names_gone '$WORK/outv'"
if moose_here set MOOSE_PRIVATE=true > "$WORK/outv" 2>&1; then echo "FAIL private mode was set without a word"; exit 1; fi
check "private mode isn't a setting like others" "grep -q 'moose private' '$WORK/outv'"
at_terminal "private on"
types "Turn it on? Type yes:" no
if ends; then echo "FAIL private mode went on without a yes"; exit 1; fi
check "private mode takes a yes" "! looks_empty"
who_is_really_out
cut="--cut-off old.example.net --cut-off off.example.net"

# From here on, nothing may show the door but what is asked for it. The
# script's own processes are those with its folder in their environment.
( while [ -d "$WORK" ] && [ ! -e "$WORK/enough-doors" ]; do
    for seen_in in $(grep -laFf "$WORK/doors" /proc/[0-9]*/cmdline 2>/dev/null); do
        ! grep -qa 'MOOSE_DIR=' "${seen_in%cmdline}environ" 2>/dev/null || echo "$seen_in"
    done
done > "$WORK/names" ) &
watching=$!
# Two of one day long ago, of which the nightly backup would keep the newer.
cp -a "$WORK/by-092" "$WORK/stack/backups/20260103T000000Z"
cp -a "$WORK/by-092" "$WORK/stack/backups/20260103T010000Z"
kept="$(ls "$WORK/stack/backups")"
sleep 1
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
check "private mode gives its link" "grep -qx '    https://$DOMAIN/$door/' '$WORK/outv'"
check "the newest backup knows of private mode at once, and none goes for it" "[ \"\$(backed_up MOOSE_PRIVATE)\" = true ] && [ \"\$(ls '$WORK/stack/backups' | sed '\$d')\" = '$kept' ]"
rm -rf "$WORK"/stack/backups/20260103T0?0000Z
check "a stranger gets what a plain Caddy with an empty page gives, at every path" looks_empty
check "over HTTP/3 too" looks_empty_by_h3
check "what strangers ask for is in no log" "! (cd '$WORK/stack' && docker compose logs --no-color caddy 2>&1) | grep -q 'index.html\|/nosuch\|0000000000'"
check "the door leads in" "by_door '$door'"
check "a signed-in device gets nothing without the link, and in by it" "[ -z \"\$(device https://$DOMAIN/v1/account/door)\" ] && says_out 'devices: 1' && device_opens '$door' && says_out 'devices: 0'"
check "another server gets in as before" "says_out 'server: friend.example.net ok' && friend_has '$door' && friend_gets_in"
check "a page behind the door leaves the cookie and goes on without it" "page /$door/join?server=a.example > '$WORK/page' && grep -qx 'HTTP/2 303 ' '$WORK/page' && grep -qx 'location: /join?server=a.example' '$WORK/page' && grep -qx 'referrer-policy: no-referrer' '$WORK/page' && grep -qx 'cache-control: no-store' '$WORK/page' && grep -qx 'set-cookie: __Host-way=$door; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=34560000' '$WORK/page' && page /$door | grep -qx 'location: /'"
check "an app can ask whether its door still leads in" "page /$door/enter > '$WORK/page' && grep -qx 'HTTP/2 204 ' '$WORK/page' && grep -qx 'access-control-allow-origin: \*' '$WORK/page' && grep -q '^set-cookie: __Host-way=$door;' '$WORK/page'"
gateway() { curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' --max-time 3 "$@" | grep -q 101; }
check "connections and calls go through it" "gateway 'https://$DOMAIN/$door/v1/gateway' && gateway -b '__Host-way=$door' 'https://$DOMAIN/v1/gateway' && curl -fsSk 'https://$DOMAIN/$door/livekit/' >/dev/null"
check "doctor says that the server is private, and not its door" "moose_here doctor > '$WORK/outv' && grep -q 'Private mode is on: strangers get an empty page' '$WORK/outv' && ! grep -qF '$door' '$WORK/outv'"
# Paused, they would leave whoever's request reached them without an answer.
(cd "$WORK/stack" && docker compose pause moosed livekit >/dev/null 2>&1)
check "nothing a stranger asks reaches the server or LiveKit" "! curl -sk -o /dev/null --max-time 2 -b '__Host-way=$door' https://$DOMAIN/healthz && looks_empty"
(cd "$WORK/stack" && docker compose unpause moosed livekit >/dev/null 2>&1)
(cd "$WORK/stack" && docker compose stop -t 1 moosed livekit >/dev/null 2>&1)
check "a stranger gets the same while the server is down" looks_empty
check "someone with the door gets the waiting page, which doesn't name it" "curl -sk -b '__Host-way=$door' -H 'Accept: text/html' 'https://$DOMAIN/' > '$WORK/page' && grep -q 'Back in a moment</h1>' '$WORK/page' && curl -sk -H 'Accept: text/html' 'https://$DOMAIN/$door/x' >> '$WORK/page' && [ \"\$(grep -c 'Back in a moment</h1>' '$WORK/page')\" = 2 ] && ! grep -qF '$door' '$WORK/page'"
moose_here start > "$WORK/outv" 2>&1 & starting=$!
while kill -0 "$starting" 2>/dev/null; do curl -sk -w ' %{http_code}\n' "https://$DOMAIN/healthz"; sleep 0.2; done > "$WORK/while"
wait "$starting" || { hide "$WORK/outv"; exit 1; }
check "a stranger gets the same while it starts" "[ -z \"\$(grep -vx ' 404' '$WORK/while')\" ] && looks_empty"
# Rules that let strangers in, as a proxy in front would.
(cd "$WORK/stack" && sed 's/import gate_{$MOOSE_PRIVATE}/import gate_false/' Caddyfile | docker compose exec -T caddy caddy reload --config - --adapter caddyfile >/dev/null 2>&1)
if moose_here doctor > "$WORK/outv" 2>&1; then echo "FAIL doctor finds nothing wrong where strangers get in"; exit 1; fi
check "doctor notices a stranger who gets in" "grep -q '✗ Private mode is on, but a stranger can see this server' '$WORK/outv' && ! looks_empty"
(export MOOSE_PRIVATE=false MOOSE_DOOR=0; does_here start) || exit 1
check "start puts the rules back, whatever the shell it runs in has set" "looks_empty && by_door '$door'"

# An update asks nothing and leaves private mode and the door as they were.
sleep 1
setsid -w sh -c "MOOSE_DIR='$WORK/stack' MOOSE_IMAGE='$IMAGE' sh '$WORK/stack/install.sh' update" > "$WORK/outv" 2>&1 < /dev/null || { hide "$WORK/outv"; exit 1; }
check "an update leaves a private server private" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' '$IMAGE')\" ] && looks_empty && by_door '$door'"
(export MOOSE_IMAGE=moose:test-next; does_here update) || exit 1
hidden="$(newest)"

# Another link, beside the one there is.
# Eve has an account here, and is banned from the community.
signs_in eve "$eve"
community 0 && community 1
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "banned: 1"
eve() { curl -sk -K "$WORK/eve" "$@"; }
does_private new-link
check "it names a server that isn't given the link" "names_gone '$WORK/outv'"
check "it says that who is banned won't get the new link" "grep -q 'Banned account that won.t get the new link, .*: 1\$' '$WORK/outv'"
door2="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$door2" >> "$WORK/doors"
check "another link works beside the old one, and each keeps to itself" "[ '$door' != '$door2' ] && by_door '$door' && by_door '$door2' && looks_empty && ! page /$door/enter | grep -qF '$door2'"
both="$(newest)"
check "it says what will stop with the old one, and is in the newest backup" "names_what_stops '$WORK/outv' && ! grep -q 'nobody is locked out' '$WORK/outv' && [ \"\$(backed_up MOOSE_DOOR)\" = '$door2' ] && [ \"\$(backed_up MOOSE_DOOR_BEFORE)\" = '$door' ]"

# Which door a request came through, the server hears from Caddy alone. In its
# place, and LiveKit's, is one that answers with what it was told.
until_out "server: friend.example.net ok"
printf ':8080, :7880 {\n\trespond "[{http.request.header.Moose-Way}]"\n}\n' > "$WORK/echo"
told() { [ "$(curl -sk --max-time 10 -H 'Moose-Way: forged' -H 'moose-way: forged' "$@")" = "[$want]" ]; } # told <curl's arguments>, with $want
echoes() {
    (cd "$WORK/stack" && docker compose stop -t 1 moosed livekit >/dev/null 2>&1)
    docker run -d --name test-echo --network moose_default --network-alias moosed --network-alias livekit -v "$WORK/echo:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
    want="$1"
    for i in $(seq 60); do ! told "https://$DOMAIN/$1/x" || return 0; sleep 0.5; done
    echo "FAIL the server's stand-in wasn't reached"; exit 1
}
echoes "$door2"
for given in "$door" "$door2"; do
    want="$given"
    check "the server is told which door a request came through" "told 'https://$DOMAIN/$given/x' && told -X POST -d x=1 'https://$DOMAIN/$given/v1/x' && told -b '__Host-way=$door2' 'https://$DOMAIN/$given/x' && told -H 'Connection: Upgrade' -H 'Upgrade: websocket' --http1.1 'https://$DOMAIN/$given/v1/gateway' && told -H 'Moose-Way: $door2' 'https://$DOMAIN/$given/x'"
    want=""
    check "what a request says of that itself never reaches it" "told -b '__Host-way=$given' 'https://$DOMAIN/x' && told -b '__Host-way=$given' -H 'Moose-Way: $door2' 'https://$DOMAIN/v1/x' && told -b '__Host-way=$given' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' 'https://$DOMAIN/v1/gateway'"
    check "nor does LiveKit hear of it" "told 'https://$DOMAIN/$given/livekit/x' && told -b '__Host-way=$given' 'https://$DOMAIN/livekit/x'"
done
docker rm -f test-echo >/dev/null
sleep 1
curl -sk -o /dev/null -H 'Moose-Way: forged' "https://$DOMAIN/$door2/v1/x"
curl -sk -o /dev/null -H 'Moose-Way: forged' -b "__Host-way=$door2" "https://$DOMAIN/v1/x"
check "a log of requests that failed has nothing of it" "(cd '$WORK/stack' && docker compose logs --no-color caddy) > '$WORK/caddy.log' 2>&1 && [ \"\$(tail -n 5 '$WORK/caddy.log' | grep -c '\"level\":\"debug\"\|\"level\":\"error\"')\" -ge 2 ] && ! grep -qi -e moose-way -e forged '$WORK/caddy.log' && ! grep -qFf '$WORK/doors' '$WORK/caddy.log'"
does_here start
no_private "a third link" "there can't be three" new-link
no_private "ending the old link before each server has the new one" "To go on without them: sudo .* private forget-old --cut-off off.example.net --cut-off old.example.net" forget-old --yes
check "it names those that don't, and why" "grep -q 'old.example.net runs a version' '$WORK/outv' && grep -q \"off.example.net hasn't answered\" '$WORK/outv' && ! grep -q friend '$WORK/outv'"
# A copy of a conversation that the community's owner is in, which a stranger
# brought here and nobody opened.
query "INSERT INTO spaces (id, creator, kind, moved_from, moved_space) VALUES (1000001, '\\x$stranger', 0, 'far.example.net', 1);
    INSERT INTO governance_log (space, sequence, hash, entry) SELECT 1000001, 0, hash, entry FROM governance_log WHERE space = 0 AND sequence = 0" >/dev/null
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "server: far.example.net unopened"
no_private "ending the old link while nobody here has opened what a server shares" "To go on without them: sudo .* --cut-off far.example.net --cut-off off.example.net --cut-off old.example.net" forget-old --yes
check "it says who can help" "grep -q 'Nobody here has opened the conversation shared with far.example.net since the update' '$WORK/outv' && grep -q 'far.example.net, leave it out with --cut-off far.example.net\$' '$WORK/outv'"
query "DELETE FROM governance_log WHERE space = 1000001; DELETE FROM spaces WHERE id = 1000001" >/dev/null
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
(export MOOSE_IMAGE=moose:test-next; does_here update) || exit 1
check "both still work after an update" "by_door '$door' && by_door '$door2'"
until_out "server: friend.example.net ok"
at_terminal "private forget-old $cut"
types "End the other link? Type yes:" no
if ends; then echo "FAIL a link was ended without a yes"; exit 1; fi
sed '/End the other link/,$d' "$WORK/screen" > "$WORK/outv"
check "what stops with the old link is said before the question" "names_what_stops '$WORK/outv' && grep -q 'Signed-in device yet to use that link.*: 1' '$WORK/outv' && by_door '$door'"
check "a signed-in device learns of the new link by the one it has" "device_opens '$door' && says_out 'devices: 0'"
check "someone banned doesn't, and gets in by the old one until it ends" "[ \"\$(eve https://$DOMAIN/$door/v1/account/door)\" = '{\"door\":null,\"private\":true}' ]"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut
check "it names a server that isn't given the link, which holds nothing up" "names_gone '$WORK/outv'"
check "forget-old says so of who is banned too, and of a member who hasn't come through the new link" "grep -q 'Banned account that won.t get that link: 1\$' '$WORK/outv' && grep -q 'Member whose app hasn.t come through that link yet: 1\$' '$WORK/outv'"
check "the old link ends when its owner says so" "! by_door '$door' && by_door '$door2' && looks_empty"
check "the device and the other server get in by the new one" "device_opens '$door2' && friend_has '$door2' && friend_gets_in"
check "who is banned gets nothing then" "[ -z \"\$(eve https://$DOMAIN/$door/v1/account/door)\" ]"
community 2
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "banned: 0"
check "once the ban is lifted, they are told the new link again" "[ \"\$(eve https://$DOMAIN/$door2/v1/account/door)\" = '{\"door\":\"$door2\",\"private\":true}' ]"
query "DELETE FROM account_sessions WHERE name = 'eve'"
check "the newest backup has only the new one" "[ \"\$(backed_up MOOSE_DOOR)\" = '$door2' ] && [ -z \"\$(backed_up MOOSE_DOOR_BEFORE)\" ]"
no_private "ending a link at once without an answer" "answer typed at a terminal, or --yes" new-link --now
# With the other server off, it stays until that is back or its owner goes on
# without it.
docker stop -t 5 test-friend >/dev/null
# shellcheck disable=SC2086 # its options
if private new-link --now --yes $cut; then echo "FAIL a link was ended that a server needs"; exit 1; fi
newer="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$newer" >> "$WORK/doors"
check "a link isn't ended at once while a server is off, which is named" "grep -q \"friend.example.net hasn't answered\" '$WORK/outv' && grep -q 'private forget-old .*--cut-off friend.example.net. Both links work' '$WORK/outv' && by_door '$door2' && by_door '$newer'"
docker start test-friend >/dev/null
until_out "server: friend.example.net ok"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut
check "back again, it learns the new link and gets in once the old one ended" "! by_door '$door2' && friend_has '$newer' && friend_gets_in"
docker stop -t 5 test-friend >/dev/null
# shellcheck disable=SC2086 # its options
does_private new-link --now --yes $cut --cut-off friend.example.net
door3="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$door3" >> "$WORK/doors"
check "a link can be replaced at once" "! by_door '$newer' && by_door '$door3'"
docker start test-friend >/dev/null
until_out "server: friend.example.net ok"
check "a server that was off meanwhile and left out is told of the new link too" "friend_has '$door3' && friend_gets_in"
check "that says what stops too, and is in the newest backup" "names_what_stops '$WORK/outv' && [ \"\$(backed_up MOOSE_DOOR)\" = '$door3' ] && [ -z \"\$(backed_up MOOSE_DOOR_BEFORE)\" ]"

# Ctrl-C and Ctrl-\ pressed all through a change: at a terminal they reach
# whatever runs there.
at_terminal "private new-link"
until [ -e "$WORK/stack/.changing" ]; do kill -0 "$terminal" 2>/dev/null || { hide "$WORK/screen"; echo "FAIL the change never began"; exit 1; }; sleep 0.05; done
pressed=0
while [ -e "$WORK/stack/.changing" ]; do printf '\003\034' >&7; pressed=$((pressed + 1)); sleep 0.1; done
ends || grep -aq 'Stopped. The change is in place' "$WORK/screen" || { hide "$WORK/screen"; echo "FAIL Ctrl-C ended a change half way"; exit 1; }
of_env() { sed -n "s/^MOOSE_$1=//p" "$WORK/stack/.env"; } # of_env <PRIVATE, DOOR or DOOR_BEFORE>
note_doors() { { of_env DOOR; of_env DOOR_BEFORE; } | grep . >> "$WORK/doors"; }
note_doors
check "Ctrl-C and Ctrl-\\, pressed again and again, don't end a change half way" "[ '$pressed' -gt 20 ] && ! grep -aq 'so your server is back\|DOWN' '$WORK/screen' && [ \"\$(of_env DOOR_BEFORE)\" = '$door3' ] && by_door '$door3' && by_door \"\$(of_env DOOR)\" && looks_empty"
cut="$cut --cut-off friend.example.net"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut

# Another run that goes first between the halves of new-link --now, as the
# nightly backup may.
after_the_first_half() { # after_the_first_half <what the other run does>
    # shellcheck disable=SC2086 # its options
    private new-link --now --yes $cut &
    halves=$!
    until [ -e "$WORK/stack/.changing" ]; do sleep 0.05; done
    while [ -e "$WORK/stack/.changing" ]; do sleep 0.05; done
    flock "$WORK/stack/.lock" sh -c "$1"
}
door3="$(of_env DOOR)"
after_the_first_half "i=0; until grep -q '^The link that stays' '$WORK/outv' || [ \$i = 120 ]; do i=\$((i + 1)); sleep 1; done; sleep 5"
wait "$halves" || { hide "$WORK/outv"; echo "FAIL new-link --now didn't wait for another run"; exit 1; }
note_doors
check "new-link --now waits for a run that goes first, and ends the old link then" "! by_door '$door3' && [ -z \"\$(of_env DOOR_BEFORE)\" ] && by_door \"\$(of_env DOOR)\""
after_the_first_half "sed -i /^MOOSE_DOOR_BEFORE=/d '$WORK/stack/.env'; sleep 5"
if wait "$halves"; then echo "FAIL new-link --now went on from other links than it made"; exit 1; fi
note_doors
check "it stops where the links were changed meanwhile, and doesn't say that nothing was" "grep -q 'were changed meanwhile' '$WORK/outv' && ! grep -q 'Nothing was changed' '$WORK/outv'"
does_private off
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
door3="$(of_env DOOR)"

# A change cut off half way, as by a power cut: all that runs for it is killed
# once the settings are replaced. Then each command, from the state it left.
cut_off() { # cut_off <command of moose>...
    CUT_ME=1 moose_here "$@" > "$WORK/outv" 2>&1 < /dev/null &
    cutting=$!
    until [ -e "$WORK/stack/.changing" ] && [ ! -e "$WORK/stack/next/.env" ]; do kill -0 "$cutting" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change wasn't cut off in time"; exit 1; }; sleep 0.02; done
    for again in 1 2 3; do
        for f in $(grep -laz '^CUT_ME=1' /proc/[0-9]*/environ 2>/dev/null); do f="${f#/proc/}"; [ "${f%/environ}" = $$ ] || kill -9 "${f%/environ}" 2>/dev/null || true; done
    done
    wait "$cutting" 2>/dev/null || true
    [ -e "$WORK/stack/.changing" ] || { echo "FAIL the change ended before it was cut off"; exit 1; }
    rm -rf "$WORK/half" && mkdir "$WORK/half"
    for f in .env compose.yaml Caddyfile livekit.yaml .newest-ran .changing good; do cp -a "$WORK/stack/$f" "$WORK/half/$f"; done
    note_doors
}
cut_again() { rm -rf "$WORK/stack/good" "$WORK/stack/.shown" && cp -a "$WORK/half/." "$WORK/stack/"; }
# Whether what the settings say is what runs: which links let people in, and
# whether strangers get anything.
as_it_says() {
    [ ! -e "$WORK/stack/.changing" ] && by_door "$(of_env DOOR)" || return 1
    [ -z "$(of_env DOOR_BEFORE)" ] || by_door "$(of_env DOOR_BEFORE)" || return 1
    if [ "$(of_env PRIVATE)" = true ]; then stranger_gets_nothing; else curl -fsSk "https://$DOMAIN/healthz" >/dev/null; fi
}
# after_cut <what> <command> <private then: true or false> <other links then: 0 or 1> <what it says>
after_cut() {
    cut_again
    status=0
    case "$2" in
        backup*) moose_here backup --nightly > "$WORK/outv" 2>&1 < /dev/null || status=$? ;;
        # shellcheck disable=SC2086 # its options
        *) private $2 || status=$? ;;
    esac
    note_doors
    check "after $1 was cut off, ${2%% *} goes by what runs" "grep -q 'Back on .*, as a change was cut off half way' '$WORK/outv' && as_it_says && [ \"\$(of_env PRIVATE | sed 's/^\$/false/')\" = '$3' ] && [ \"\$(of_env DOOR_BEFORE | grep -c .)\" = '$4' ] && grep -q \"$5\" '$WORK/outv'"
}
strangers="STRANGERS CAN SEE THIS SERVER"

cut_off private new-link
made="$(of_env DOOR)"
after_cut new-link "" true 1 "is private: without its link"
check "the link that change made works too, and the one from before is the one there is" "[ '$made' != '$door3' ] && [ \"\$(of_env DOOR)\" = '$door3' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$made' ] && by_door '$made' && grep -q 'The new link was undone. The link from before is still the one that counts.*private new-link' '$WORK/outv'"
check "a device that has it learns the one from before by it" "[ \"\$(device 'https://$DOMAIN/$made/v1/account/door')\" = '{\"door\":\"$door3\",\"private\":true}' ] && device_opens '$made' && [ \"\$learned\" = '$door3' ]"
after_cut new-link link true 1 "^https://$DOMAIN/$door3/\$"
after_cut new-link "on --yes $cut" true 1 "is private already"
after_cut new-link off false 1 "Anyone can see"
undone="The new link was undone. The link from before is still the one that counts"
says_undone() { moose_here "$@" > "$WORK/outv" 2>&1 || true; grep -q "$undone" "$WORK/outv"; } # says_undone <command>
after_cut new-link "backup --nightly" true 1 "Backup taken"
check "the commands after a nightly backup say that the new link was undone" "says_undone accounts && says_undone private && moose_here doctor | grep -q 'The new link was undone, so the link from before is still the one that counts'"
check "the backup knows of it too" "[ \"\$(backed_up MOOSE_DOOR_UNDONE)\" = true ]"
after_cut new-link new-link true 1 "The new link works now"
check "another new-link makes that one count, and shuts nobody out" "[ \"\$(of_env DOOR)\" = '$made' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$door3' ] && by_door '$door3' && by_door '$made' && ! says_undone accounts"
after_cut new-link "forget-old --yes $cut" true 0 "This ends the new link, which was undone"
check "forget-old ends the link the change made, and says which one stays" "! by_door '$made' && [ \"\$(of_env DOOR)\" = '$door3' ] && grep -q 'Only the link from before the undone change works now. If it got out: sudo .* private new-link' '$WORK/outv' && ! says_undone accounts"
after_cut new-link "new-link --now --yes $cut" true 0 "Only one link works now"
check "new-link --now ends the one from before in one go" "! by_door '$door3' && by_door '$made' && [ \"\$(of_env DOOR)\" = '$made' ] && ! says_undone accounts"
door3="$made"

does_private off
# shellcheck disable=SC2086 # its options
cut_off private on --yes $cut
after_cut "private on" "" false 0 "$strangers"
after_cut "private on" link false 0 "^https://$DOMAIN/$door3/\$"
after_cut "private on" new-link false 1 "The new link works now"
after_cut "private on" "forget-old --yes $cut" false 0 "Only one link works"
after_cut "private on" "backup --nightly" false 0 "$strangers"
moose_here accounts > "$WORK/outv" 2>&1
check "the command after a nightly backup says so again" "grep -q '$strangers.*To hide it: sudo .* private on' '$WORK/outv'"
after_cut "private on" off false 0 "isn't private"
moose_here accounts > "$WORK/outv" 2>&1
check "it isn't said to an owner who left it so" "! grep -q '$strangers' '$WORK/outv'"
after_cut "private on" "on --yes $cut" true 0 "    https://$DOMAIN/$door3/\$"
moose_here accounts > "$WORK/outv" 2>&1
check "nor once the server is hidden" "! grep -q '$strangers' '$WORK/outv'"

does_private new-link
made="$(of_env DOOR)"
# shellcheck disable=SC2086 # its options
cut_off private forget-old --yes $cut
after_cut forget-old "" true 1 "is private: without its link"
after_cut forget-old link true 1 "^https://$DOMAIN/$made/\$"
after_cut forget-old "on --yes $cut" true 1 "is private already"
after_cut forget-old off false 1 "Anyone can see"
after_cut forget-old new-link true 1 "there can't be three"
after_cut forget-old "backup --nightly" true 1 "Backup taken"
# With a link from before there already, a third isn't kept.
sed -i "s/^MOOSE_DOOR=.*/MOOSE_DOOR=$(printf '%032d' 7)/; \$a MOOSE_DOOR_BEFORE=$made" "$WORK/half/.env"
after_cut "a change of both links" "" true 1 "may be shut out.*private link"
check "a link beyond two isn't kept, which is said" "! by_door $(printf '%032d' 7) && by_door '$door3' && by_door '$made'"
# Where there is nothing to go back to, it says what to do first.
cut_again && rm -r "$WORK/stack/good"
no_private "acting on a change that can't be undone" "First: sudo .* start" link
does_here start
check "start ends that" "[ ! -e '$WORK/stack/.changing' ]"
after_cut forget-old "forget-old --yes $cut" true 0 "Only one link works now"
door3="$(of_env DOOR)"

# On a full disk, with another program that takes what room there is: a small
# one of its own under the server's folder.
mv "$WORK/stack" "$WORK/roomy" && mkdir -m 700 "$WORK/stack" && mount -t tmpfs -o size=4m,mode=700 tmpfs "$WORK/stack"
(cd "$WORK/roomy" && tar cf - --exclude=./backups --exclude=./.age .) | tar xf - -C "$WORK/stack"
does_here start
fill() {
    : > "$WORK/full"
    (while [ -e "$WORK/full" ]; do cat /dev/zero >> "$WORK/stack/filler" 2>/dev/null || true; sleep 0.01; done) &
    until [ "$(df -Pk "$WORK/stack" | awk 'NR == 2 { print $4 }')" = 0 ]; do sleep 0.05; done
}
empty() { rm -f "$WORK/full"; wait $! || true; rm -f "$WORK/stack/filler"; }
# All of them: next to one that stays, a new one gets another number.
no_moosed() { docker ps -aq --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=moosed | xargs -r docker rm -f >/dev/null 2>&1 || true; }
at_the_switch() { until [ -e "$WORK/stack/.changing" ] && [ ! -e "$WORK/stack/next/.env" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.02; done; }
same() { cmp -s "$WORK/before.env" "$WORK/stack/good/.env"; }
whole() { grep -q '^MOOSE_DOMAIN=' "$WORK/stack/.env" && [ "$(of_env DOOR)" = "$made" ] && [ "$(grep -c '^[A-Z]' "$WORK/stack/.env")" -ge "$names" ]; }
names="$(grep -c '^[A-Z]' "$WORK/stack/.env")"
# A change that doesn't run is undone.
cp "$WORK/stack/good/.env" "$WORK/before.env"
private new-link &
changing=$!
at_the_switch
made="$(of_env DOOR)"
fill
while kill -0 "$changing" 2>/dev/null; do no_moosed; sleep 0.3; done
if wait "$changing"; then echo "FAIL a change that can't be undone yet ended well"; exit 1; fi
no_moosed
note_doors
check "a change that can't be undone on a full disk leaves what it had, and says what to do" "same && whole && [ -e '$WORK/stack/.changing' ] && grep -q 'has to go back to what ran before.*Make room, then: sudo .* start' '$WORK/outv'"
if moose_here start > "$WORK/outv" 2>&1; then echo "FAIL start undid a change without room for it"; exit 1; fi
check "start says so as well, and changes nothing" "same && whole && [ -e '$WORK/stack/.changing' ] && grep -q 'The server is stopped until then. Make room, then: sudo .* start' '$WORK/outv'"
empty
does_here start
check "once there is room, start undoes it" "[ ! -e '$WORK/stack/.changing' ] && [ \"\$(of_env DOOR)\" = '$door3' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$made' ] && by_door '$door3' && by_door '$made' && says_undone accounts"
# One that runs stays. The disk fills up just as good/ is made anew, which this
# mkdir waits for.
cp "$WORK/stack/good/.env" "$WORK/before.env"
mkdir "$WORK/waits"
cat > "$WORK/waits/mkdir" <<EOF
#!/bin/sh
case "\$*" in *good.part) : > "$WORK/asked"; until [ -e "$WORK/filled" ]; do sleep 0.05; done ;; esac
exec $(command -v mkdir) "\$@"
EOF
chmod +x "$WORK/waits/mkdir"
(PATH="$WORK/waits:$PATH"; private new-link) &
changing=$!
until [ -e "$WORK/asked" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.05; done
fill
: > "$WORK/filled"
wait "$changing" || true
note_doors
check "what a change that runs on a full disk leaves is whole, and it says what it couldn't keep" "same && whole && [ ! -e '$WORK/stack/.changing' ] && [ -e '$WORK/stack/good/late' ] && grep -q 'The new link works now' '$WORK/outv' && grep -q 'couldn.t be kept as what to go back to' '$WORK/outv' && by_door '$door3' && by_door '$made'"
# shellcheck disable=SC2086 # its options
no_private "another change meanwhile" "Couldn't write in .* whose disk has 0 MB free" forget-old --yes $cut
check "it leaves all as it was" "same && whole && by_door '$door3' && by_door '$made'"
empty
does_here start
check "once there is room, what runs is what to go back to" "[ ! -e '$WORK/stack/good/late' ] && cmp -s '$WORK/stack/.env' '$WORK/stack/good/.env' && [ -s '$WORK/stack/good/ran' ]"
# Where the disk fills up just after that, a change that worked still ends well.
rm "$WORK/asked" "$WORK/filled" "$WORK/waits/mkdir"
cat > "$WORK/waits/rm" <<EOF
#!/bin/sh
$(command -v rm) "\$@" || exit
case "\$*" in *.changing*.env.failed) : > "$WORK/asked"; until [ -e "$WORK/filled" ]; do sleep 0.05; done ;; esac
EOF
chmod +x "$WORK/waits/rm"
(PATH="$WORK/waits:$PATH"; moose_here set MOOSE_BOTS=true > "$WORK/outv" 2>&1 < /dev/null) &
changing=$!
until [ -e "$WORK/asked" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.05; done
fill
: > "$WORK/filled"
status=0
wait "$changing" || status=$?
check "a change that worked ends well though the command can't be renewed" "[ '$status' = 0 ] && grep -q 'The server runs with the new value of MOOSE_BOTS' '$WORK/outv' && grep -q 'The command moose couldn.t be renewed' '$WORK/outv' && [ ! -e '$WORK/stack/moose.new' ] && [ -s '$WORK/stack/moose' ]"
empty
does_here set MOOSE_BOTS=yes
# A good/ that was left with an empty file is made anew.
: > "$WORK/stack/good/.env"
date > "$WORK/stack/.changing"
does_here start
check "settings aren't replaced by empty ones" "whole && [ ! -e '$WORK/stack/.changing' ]"
# shellcheck disable=SC2086 # its options
private forget-old --yes $cut || true
check "and the next change keeps what runs again" "cmp -s '$WORK/stack/.env' '$WORK/stack/good/.env' && ! by_door '$door3' && by_door '$made'"
door3="$made"
(cd "$WORK/stack" && tar cf - .) | tar xf - -C "$WORK/roomy"
umount "$WORK/stack" && rmdir "$WORK/stack" && mv "$WORK/roomy" "$WORK/stack"
does_here start
does_private off
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
until_out "server: friend.example.net ok"

# Nor does a full disk leave an empty file that would turn nightly backups off.
if [ ! -d /run/systemd/system ]; then
    mount -t tmpfs -o size=4k tmpfs /etc/cron.d
    cat /dev/zero > /etc/cron.d/filler 2>/dev/null || true
    does_here "$DOMAIN"
    check "without room for it, nightly backups aren't set up, which is said" "[ ! -e /etc/cron.d/moose-backup ] && grep -q 'Nightly backups couldn.t be set up here' '$WORK/outv'"
    rm /etc/cron.d/filler
    does_here "$DOMAIN"
    check "with room they are" "grep -q 'backup --nightly' /etc/cron.d/moose-backup && [ \"\$(stat -c %a /etc/cron.d/moose-backup)\" = 644 ]"
    umount /etc/cron.d
fi

# Settings edited by hand. One that is lost is put back; one that would be no
# secret is refused.
sed -i 's/^MOOSE_DOOR=.*/MOOSE_DOOR=/' "$WORK/stack/.env"
if (cd "$WORK/stack" && docker compose config >/dev/null 2>&1); then echo "FAIL the server may run with an empty door"; exit 1; fi
moose_here update > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }
check "a door that .env lost is the one from before" "grep -qx 'MOOSE_DOOR=$door3' '$WORK/stack/.env' && by_door '$door3' && looks_empty"
for wrong in 'MOOSE_DOOR=.*' 'MOOSE_DOOR_BEFORE=.*' 'MOOSE_PRIVATE=yes'; do
    cp "$WORK/stack/.env" "$WORK/env"
    sed -i "/^${wrong%%=*}=/d" "$WORK/stack/.env" && echo "$wrong" >> "$WORK/stack/.env"
    for command in start update "$DOMAIN"; do
        if moose_here "$command" > "$WORK/outv" 2>&1; then echo "FAIL ${wrong%%=*} may be anything"; exit 1; fi
        check "$command refuses a ${wrong%%=*} that can't be one" "grep -q '${wrong%%=*} in .env' '$WORK/outv'"
    done
    cat "$WORK/env" > "$WORK/stack/.env"
done

# Back to 0.9.2, which has no private mode: only if told to.
# Under a time at which no other was made.
ago=180
while early="$WORK/stack/backups/$(date -u -d "$ago seconds ago" +%Y%m%dT%H%M%SZ)"; [ -e "$early" ]; do ago=$((ago + 1)); done
cp -a "$WORK/by-092" "$early"
for f in Caddyfile compose.yaml; do repo show "$last_readable:deploy/$f" > "$early/$f"; done
printf '%s\n' "$IMAGE" > "$early/image" && echo 0.9.2 > "$early/version"
(cd "$early" && sed -i '/ \(Caddyfile\|compose.yaml\|image\|version\)$/d' SHA256SUMS && sha256sum Caddyfile compose.yaml image version >> SHA256SUMS)
for how in "" "--with-data --yes"; do
    # shellcheck disable=SC2086 # its options
    if moose_here rollback "$(basename "$early")" $how > "$WORK/outv" 2>&1 < /dev/null; then echo "FAIL a rollback showed a private server"; exit 1; fi
    check "a rollback ${how:+with its data }to a version without private mode is refused" "grep -q '0.9.2 has no private mode: strangers would see this server, and webhooks and bots .*--visible' '$WORK/outv' && looks_empty && by_door '$door3'"
done
moose_here rollback "$(basename "$early")" --visible > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }
check "one that is wanted all the same works, and says what it means" "grep -q 'Until then strangers can see it' '$WORK/outv' && grep -q 'Webhooks and bots on addresses with the secret stop' '$WORK/outv' && curl -fsSk https://$DOMAIN/healthz >/dev/null && moose_here doctor | grep -q 'Strangers can see this server'"
no_private "private mode on that version" "has no private mode" on --yes
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
check "after it the server is private again, with the same link" "looks_empty && by_door '$door3'"
note findme-private
moose_here rollback "$(basename "$early")" --with-data --yes --visible > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }
check "with its data too" "[ \"\$(of_note)\" = findme-092 ] && grep -q 'Webhooks and bots on addresses with the secret stop' '$WORK/outv' && curl -fsSk https://$DOMAIN/healthz >/dev/null && grep -qx 'MOOSE_DOOR=$door3' '$WORK/stack/.env'"
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
check "the empty page is the same through updates, rollbacks and restores" "[ \"\$(stat -c '%Y %s %a' '$WORK/stack/page/index.html')\" = '$page_time' ]"
check "and the server is private again after that" "[ \"\$(of_note)\" = findme-092 ] && looks_empty && by_door '$door3'"

# The first command after a change was cut off goes back a version, which has
# no private mode; then the way forward is cut off too.
cut_off private new-link
made="$(of_env DOOR)"
if moose_here rollback "$(basename "$early")" > "$WORK/outv" 2>&1 < /dev/null; then echo "FAIL a rollback showed a private server"; exit 1; fi
check "after a change was cut off, a rollback goes by what runs" "grep -q 'Back on .*, as a change was cut off half way' '$WORK/outv' && grep -q 'strangers would see this server' '$WORK/outv' && looks_empty && as_it_says && [ \"\$(of_env DOOR)\" = '$door3' ]"
cut_again
moose_here rollback "$(basename "$early")" --visible > "$WORK/outv" 2>&1 < /dev/null || { hide "$WORK/outv"; exit 1; }
check "and one that is wanted all the same works" "grep -q 'Back on .*, as a change was cut off half way' '$WORK/outv' && [ ! -e '$WORK/stack/.changing' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null && ! grep -q MOOSE_DOOR '$WORK/stack/Caddyfile' && [ \"\$(of_env DOOR)\" = '$door3' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$made' ]"
(export MOOSE_IMAGE=moose:test-next; cut_off update --newest) || exit 1
moose_here start > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }
check "where the version has no private mode, it says that an update hides the server" "grep -q '$strangers.*To hide it: sudo .* update --newest' '$WORK/outv' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
does_private off
moose_here accounts > "$WORK/outv" 2>&1 || true
check "and private off ends that notice there too" "! grep -q '$strangers' '$WORK/outv'"
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
check "the update hides it, and still says which link counts" "looks_empty && by_door '$door3' && by_door '$made' && says_undone accounts"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut
until_out "server: friend.example.net ok"

# A change of private mode stays also where no backup can be made.
cp "$WORK/stack/backup-recipient" "$WORK/recipient2"
: > "$WORK/stack/backup-recipient"
kept="$(ls "$WORK/stack/backups")"
does_private off
check "a backup that fails takes nothing back, and is told of" "! looks_empty && by_door '$door3' && grep -q 'is damaged, so backups can.t be encrypted' '$WORK/outv' && grep -q 'The newest backup .*sudo .* backup\$' '$WORK/outv' && [ \"\$(ls '$WORK/stack/backups')\" = '$kept' ]"
cp "$WORK/recipient2" "$WORK/stack/backup-recipient"
until_out "server: friend.example.net ok"
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
does_private off
check "the newest backup knows that private mode is off" "[ \"\$(backed_up MOOSE_PRIVATE)\" = false ]"
check "private mode off shows the server again, and the link goes on working" "! looks_empty && by_door '$door3' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
echoes "$door3"
want=""
check "with private mode off too, no request says itself which door it came through" "told https://$DOMAIN/x && told -H 'Moose-Way: $door3' https://$DOMAIN/v1/x && told -b '__Host-way=$door3' https://$DOMAIN/x && told https://$DOMAIN/livekit/x"
docker rm -f test-echo >/dev/null
does_here start
touch "$WORK/enough-doors" && wait "$watching"
check "the door showed in no process the script ran, nor in one that stays" "[ ! -s '$WORK/names' ] && ! ps -eo args | grep -qFf '$WORK/doors'"
check "nor in a log, or a file but for the settings" "[ -z \"\$(grep -rlaFf '$WORK/doors' '$WORK/stack' | grep -v '/\.env\$')\" ] && ! docker compose -p moose logs --no-color 2>&1 | grep -qFf '$WORK/doors'"
docker rm -f moose-test-port >/dev/null

# The server set up again from a backup, as on a new machine.
cp -a "$backup" "$WORK/copy"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update > "$WORK/outb4" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "a server whose database is gone doesn't start empty" "grep -q 'would start empty' '$WORK/outb4' && ! docker volume inspect moose_postgres >/dev/null 2>&1"
# Nor without the copy of what ran well.
rm -rf "$WORK/stack/good"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$DOMAIN" > "$WORK/outb4b" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "nor does one that only its backups tell of" "grep -q 'would start empty' '$WORK/outb4b' && ! docker volume inspect moose_postgres >/dev/null 2>&1"
# A backup from before 0.8.0 names its server by another setting.
cp -a "$backup" "$WORK/copy-old"
rm -f "$WORK/copy-old/SHA256SUMS"
sed -i 's/^MOOSE_/OLDNAME_/' "$WORK/copy-old/.env"
MOOSE_DIR="$WORK/new" sh deploy/install.sh restore "$WORK/copy-old" > "$WORK/outb4c" 2>&1 && { echo "FAIL a backup from before 0.8.0 was accepted"; exit 1; }
check "a backup from 0.7.0 or earlier is refused in plain words" "grep -q 'is from 0.7.0 or earlier' '$WORK/outb4c' && [ ! -e '$WORK/new/.env' ] && ! docker volume inspect moose_postgres >/dev/null 2>&1"
# An encrypted one of a private server, alone on a machine that has nothing
# else: it is private there too, and a link ended since is said to work again.
cp -a "$hidden" "$WORK/usb"
cp -a "$both" "$WORK/usb-both"
rm -rf "$WORK/stack"
printf '%s\n' "$other_key" > "$WORK/keyfile2"
new_here() { MOOSE_DIR="$WORK/new" setsid -w sh "$@" > "$WORK/outv" 2>&1 < /dev/null; }
gone() { (cd "$WORK/new" && docker compose down -v >/dev/null 2>&1) || true; rm -rf "$WORK/new"; }
(export MOOSE_IMAGE=moose:test-next; new_here deploy/install.sh restore "$WORK/usb" --key-file "$WORK/keyfile2") || { hide "$WORK/outv"; exit 1; }
check "a private server is private on a new machine, and its link is said" "[ ! -e '$WORK/usb/.env' ] && stranger_gets_nothing && by_door '$door' && grep -qx '    https://$DOMAIN/$door/' '$WORK/outv'"
check "the empty page's time is the one it had there" "[ \"\$(stat -c %Y '$WORK/new/page/index.html')\" = '${page_time%% *}' ]"
check "its data is there, and its backups go on being encrypted" "[ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = findme-092 ] && cmp -s '$WORK/recipient2' '$WORK/new/backup-recipient'"
until_out "server: friend.example.net ok"
check "the device and the other server get in by the link that came back" "device_opens '$door' && says_out 'devices: 0' && friend_has '$door' && friend_gets_in"
check "it says how to end a link that was ended after the backup" "grep -q 'you ended .*works again' '$WORK/outv' && grep -q 'sudo .* private new-link --now\$' '$WORK/outv' && ! grep -q 'private forget-old' '$WORK/outv'"
gone
# One made while two links worked. --visible changes nothing.
(export MOOSE_IMAGE=moose:test-next; new_here deploy/install.sh restore "$WORK/usb-both" --visible --key-file "$WORK/keyfile2") || { hide "$WORK/outv"; exit 1; }
who_is_really_out
check "where two links came back, it says how to end the older" "stranger_gets_nothing && by_door '$door' && by_door '$door2' && grep -q 'you ended .*works again' '$WORK/outv' && grep -q 'sudo .* private forget-old\$' '$WORK/outv' && ! grep -q 'new-link --now' '$WORK/outv'"
until_out "server: friend.example.net ok"
# shellcheck disable=SC2086 # its options
new_here "$WORK/new/install.sh" private forget-old --yes $cut || { hide "$WORK/outv"; exit 1; }
check "and that ends it" "! by_door '$door' && by_door '$door2' && friend_has '$door2'"
gone
docker rm -fv test-front test-friend test-friend-db >/dev/null
docker network rm test-friends >/dev/null
# A backup whose settings of private mode can't be right starts nothing.
cp -a "$WORK/copy" "$WORK/copy-wrong"
echo 'MOOSE_DOOR_BEFORE=.*' >> "$WORK/copy-wrong/.env"
(cd "$WORK/copy-wrong" && sed -i '/ .env$/d' SHA256SUMS && sha256sum .env >> SHA256SUMS)
if (export MOOSE_IMAGE="$IMAGE"; new_here deploy/install.sh restore "$WORK/copy-wrong"); then echo "FAIL a restore took any MOOSE_DOOR_BEFORE"; exit 1; fi
check "a restore refuses a MOOSE_DOOR_BEFORE that can't be one" "grep -q 'MOOSE_DOOR_BEFORE in .env' '$WORK/outv' && [ -z \"\$(docker ps -q --filter name=moose)\" ]"
gone
# A restored server that doesn't start leaves the backup's data in place.
if MOOSE_IMAGE=moose:test-broken MOOSE_DIR="$WORK/new" setsid -w sh deploy/install.sh restore "$WORK/copy" > "$WORK/outb5a" 2>&1 < /dev/null; then
    echo "FAIL a restored server that doesn't start reported success"; exit 1
fi
check "a restored server that doesn't start says how to go on" "grep -q 'To go on from here' '$WORK/outb5a' && [ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ]"
MOOSE_IMAGE="$IMAGE" MOOSE_DIR="$WORK/new" sh "$WORK/new/install.sh" "$DOMAIN" > "$WORK/outb5" 2>&1 || { cat "$WORK/outb5"; exit 1; }
check "a restore asks nothing about private mode, but says that strangers will see the server" "grep -q 'strangers will see it' '$WORK/outb5a' && grep -q 'sudo .* private on' '$WORK/outb5a'"
check "a new machine gets the server back" "(cd '$WORK/new' && docker compose exec -T moosed cat /var/lib/moose/media/kept) | grep -qx sealed && curl -fsSk https://$DOMAIN/healthz >/dev/null"
rm -rf "$WORK/stack" && mv "$WORK/new" "$WORK/stack"

# Signed releases, with keys of this test's own in place of the real one.
# `release` makes one from an image, in a folder; `signed` runs a command on
# such a folder, by the server's own script or the one $script names.
ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/key"
ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/new-key"
release() { # release <folder> <version> <signed with> <key its script trusts>...
    folder="$1" version="$2" signer="$3"
    shift 3
    mkdir "$folder"
    cp deploy/compose.yaml deploy/Caddyfile deploy/livekit.yaml deploy/after-restore.sql "$folder"
    for key in "$@"; do echo "releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$key.pub")"; done > "$WORK/keys"
    sed -e "s/^OWN_VERSION=.*/OWN_VERSION=$version/" -e "/^releases@moose /{r $WORK/keys" -e 'd}' deploy/install.sh > "$folder/install.sh"
    echo "# $version" >> "$folder/install.sh"
    cat > "$WORK/moosed" <<EOF
#!/bin/sh
[ "\$1" = version ] || exec /usr/local/bin/moosed-real "\$@"
echo "moosed $version"
EOF
    # The first is as those before 0.10.0, whose image had no age.
    rm_age=true
    [ "$version" != 99.0.0 ] || rm_age='rm /usr/local/bin/age /usr/local/bin/age-keygen'
    cp "$WORK/age-file/moose-age.tar.gz" "$folder"
    printf 'FROM %s\nUSER 0\nRUN '"$rm_age"' && mv /usr/local/bin/moosed /usr/local/bin/moosed-real && rm -rf /usr/share/moose/web\nCOPY app /usr/share/moose/web\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" | docker build --quiet -t "moose-release:$version" -f - "$WORK" >/dev/null
    docker save "moose-release:$version" | gzip -1 > "$folder/moose-image-linux-amd64.tar.gz"
    docker rmi "moose-release:$version" >/dev/null
    (cd "$folder" && sizes="$(stat -c 'size %s %n' -- *)" && printf 'Moose v%s\ncommit 0\ndate 2026-01-02\n%s\n' "$version" "$sizes" > RELEASE && sums="$(sha256sum -- *)" && printf '%s\n' "$sums" > SHA256SUMS)
    ssh-keygen -Y sign -q -f "$signer" -n moose-release "$folder/SHA256SUMS" 2>/dev/null
}
signed() { # signed <folder> <command>...
    from="$1"
    shift
    env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$from" MOOSE_DIR="$WORK/stack" sh "${script:-$WORK/stack/install.sh}" "$@"
}
does() { # does <folder> <command>...
    signed "$@" > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
}
# A small web app in those releases' images, of each type of file one has.
mkdir -p "$WORK/app/assets"
echo '<!doctype html><title>app</title>' > "$WORK/app/index.html"
for f in sw.js favicon.svg icon.png manifest.webmanifest assets/a-1.js assets/a-1.css assets/a-1.wasm assets/a-1.woff2; do echo "$f" > "$WORK/app/$f"; done
gzip -9 -n -k "$WORK"/app/assets/*.js "$WORK"/app/assets/*.css "$WORK"/app/assets/*.wasm
# Brotli copies without a program for it: a head that gives the size less one, the bytes as they are, an end.
brotli() { { printf "$1"; cat "$WORK/app/$2"; printf '\003'; } > "$WORK/app/$2.br"; }
brotli '\320\000\020' assets/a-1.js && brotli '\340\000\020' assets/a-1.css && brotli '\360\000\020' assets/a-1.wasm
sh scripts/web-files.sh "$WORK/app" "$WORK"
docker build --quiet --target age-file --output "type=local,dest=$WORK/age-file" -f deploy/Dockerfile . >/dev/null
release "$WORK/r1" 99.0.0 "$WORK/key" "$WORK/key"
release "$WORK/r2" 99.1.0 "$WORK/key" "$WORK/key"
release "$WORK/r3" 99.2.0 "$WORK/key" "$WORK/key" "$WORK/new-key"
release "$WORK/r4" 99.3.0 "$WORK/new-key" "$WORK/new-key"
release "$WORK/old" 98.0.0 "$WORK/key" "$WORK/key"
cp -r "$WORK/r2" "$WORK/bad-script" && sed -i "2i touch '$WORK/ran'" "$WORK/bad-script/install.sh"
cp -r "$WORK/r2" "$WORK/bad-image" && cp "$WORK/r1/moose-image-linux-amd64.tar.gz" "$WORK/bad-image"
cp -r "$WORK/r2" "$WORK/grown" && echo '# more' >> "$WORK/grown/install.sh"
all_as_it_was() { (cd "$WORK/stack" && sha256sum .env compose.yaml Caddyfile livekit.yaml install.sh .newest-ran && docker compose ps -aq); docker images -q moose-release; }
refused() { # refused <what> <why> <folder> [<argument of update>]
    all_as_it_was > "$WORK/was"
    if signed "$3" update ${4:+"$4"} > "$WORK/outs" 2>&1; then echo "FAIL $1 accepted"; exit 1; fi
    check "$1 is refused with nothing changed" "grep -q \"$2\" '$WORK/outs' && grep -q 'Nothing was changed, and your server runs on' '$WORK/outs' && [ ! -e '$WORK/ran' ] && all_as_it_was | cmp -s - '$WORK/was'"
}
runs_version() { docker exec "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)" moosed version | grep -qx "moosed $1"; }
# Checking a release by hand, against a checkout that trusts this test's key.
mkdir -p "$WORK/checkout/scripts" "$WORK/checkout/deploy" "$WORK/files"
cp scripts/verify-release.sh "$WORK/checkout/scripts"
echo "releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$WORK/key.pub")" > "$WORK/checkout/deploy/release-signers"
verifies() { # verifies <version> <file besides those of every release>...
    rm -rf "$WORK/files" && mkdir "$WORK/files"
    printf 'Moose v%s\ncommit 0\n' "$1" > "$WORK/files/RELEASE"
    shift
    (cd "$WORK/files" && touch moosed-linux-amd64 moose-web.tar.gz moose-image-linux-amd64.tar.gz install.sh compose.yaml Caddyfile livekit.yaml after-restore.sql "$@" && sums="$(sha256sum -- *)" && printf '%s\n' "$sums" > SHA256SUMS)
    ssh-keygen -Y sign -q -f "$WORK/key" -n moose-release "$WORK/files/SHA256SUMS" 2>/dev/null
    sh "$WORK/checkout/scripts/verify-release.sh" "$WORK/files" > "$WORK/outs" 2>&1
}
check "a release from before 0.10.0 can be checked, which had fewer files" "verifies 0.9.2 && grep -q '^Signed release of v0.9.2' '$WORK/outs'"
check "a later one that lacks any of its files is refused" "verifies 0.10.0 moose-web.files moose-web.headers moose-age.tar.gz && ! verifies 0.10.0 moose-web.headers moose-age.tar.gz && grep -q \"doesn't list moose-web.files\" '$WORK/outs' && ! verifies 1.0.0 moose-web.files moose-web.headers && grep -q \"doesn't list moose-age\" '$WORK/outs'"
refused "a release for a server with an image of its owner's" "moose update --releases" "$WORK/r1"
(script="$WORK/r1/install.sh"; does "$WORK/r1" update --releases) || exit 1
check "a server goes over to signed releases when told to" "runs_version 99.0.0 && grep -qx MOOSE_IMAGE=moose-release:99.0.0 '$WORK/stack/.env' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
refused "a changed install script" "install.sh from .* isn't the file that was signed" "$WORK/bad-script"
refused "a changed image" "moose-image-linux-amd64.tar.gz from .* isn't the file that was signed" "$WORK/bad-image"
docker run -d --rm --name moose-test-port -p 127.0.0.1:8099:80 -v "$WORK:/srv:ro" "$CADDY" caddy file-server --root /srv --listen :80 >/dev/null
curl -fsS --retry 20 --retry-delay 1 --retry-connrefused --retry-all-errors http://127.0.0.1:8099/grown/RELEASE >/dev/null
refused "a changed script that is longer, from a web page" "install.sh from .* isn't the file that was signed" http://127.0.0.1:8099/grown
docker rm -f moose-test-port >/dev/null
refused "a release signed with another key" "isn't signed with a key this server trusts" "$WORK/r4"
refused "an older release" "98.0.0, which is older than 99.0.0" "$WORK/old"
mkdir "$WORK/bin" && printf '#!/bin/sh\necho "unknown option -- Y" >&2\nexit 1\n' > "$WORK/bin/ssh-keygen" && chmod +x "$WORK/bin/ssh-keygen"
(PATH="$WORK/bin:$PATH"; refused "a release where ssh-keygen can't check it" "it takes OpenSSH 8.1 or later" "$WORK/r2") || exit 1
does "$WORK/r2" update
check "an update takes the next signed release, with its script" "runs_version 99.1.0 && cmp -s '$WORK/r2/install.sh' '$WORK/stack/install.sh' && [ \"\$(docker images --format '{{.Tag}}' moose-release)\" = 99.1.0 ]"
does "$WORK/r2" rollback
check "a rollback goes back a release" "runs_version 99.0.0"

# Held at a version whose image has no age: backups go on being encrypted, and
# one of them sets the server up on a machine that has nothing of it but the
# images. There the script that was downloaded hands over to a newer one, with
# the key. Nobody is there to ask.
cp "$WORK/recipient" "$WORK/stack/backup-recipient"
note "while held"
unattended() { # unattended <folder> <command>...
    from="$1"
    shift
    env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$from" MOOSE_DIR="$WORK/stack" setsid -w sh "${script:-$WORK/stack/install.sh}" "$@" > "$WORK/outs" 2>&1 < "${stdin:-/dev/null}" || { cat "$WORK/outs"; exit 1; }
}
rm -rf "$WORK/stack/.age"
unattended "$WORK/r2" backup --nightly
sealed="$(newest)"
check "a held server's backup is encrypted, with age from the release of its script" "runs_version 99.0.0 && [ -s '$sealed/postgres.dump.age' ] && [ ! -e '$sealed/postgres.dump' ] && [ -s '$sealed/.held' ]"
unattended "$WORK/r2" rollback "$(basename "$sealed")" --with-data --yes --key-file "$WORK/keyfile"
check "a rollback with the data of then takes the key" "runs_version 99.0.0 && [ \"\$(of_note)\" = 'while held' ]"
cp -a "$sealed" "$WORK/held"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
rm -rf "$WORK/stack" "$WORK/enough"
( while [ -d "$WORK" ] && [ ! -e "$WORK/enough" ]; do ps -eo args 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; cat /proc/[0-9]*/environ 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; done > "$WORK/names" ) &
watching=$!
# The power goes as that script has just got the key. The same again goes on.
env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$WORK/r3" MOOSE_DIR="$WORK/stack" setsid sh "$WORK/r2/install.sh" restore "$WORK/held" --yes --skip-dns-check --key-file "$WORK/keyfile" > "$WORK/outs" 2>&1 < /dev/null &
cut=$! i=0
until [ -p "$WORK/stack/next/.key" ]; do i=$((i + 1)); [ "$i" -lt 600 ] || { cat "$WORK/outs"; echo "FAIL no key was handed on"; exit 1; }; sleep 0.1; done
kill -KILL "-$cut"
wait "$cut" 2>/dev/null || :
[ -p "$WORK/stack/next/.key" ]
(script="$WORK/r2/install.sh" stdin="$WORK/keyfile"; unattended "$WORK/r3" restore "$WORK/held" --yes --skip-dns-check --key-file -) || { echo "FAIL a restore that was cut off doesn't go on"; exit 1; }
touch "$WORK/enough" && wait "$watching"
check "an encrypted backup of a held server sets it up on a new machine" "runs_version 99.0.0 && [ \"\$(of_note)\" = 'while held' ] && cmp -s '$WORK/r3/install.sh' '$WORK/stack/install.sh' && [ -s '$WORK/stack/.held' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "the key showed in no process, output or file there" "[ ! -s '$WORK/names' ] && ! grep -rqaF '$key' '$WORK/stack' '$WORK/outs'"
check "it says that strangers can see it" "grep -q 'Strangers can see this server' '$WORK/outs' && grep -q 'sudo .* private on' '$WORK/outs'"
check "backups go on being encrypted with it" "cmp -s '$WORK/recipient' '$WORK/stack/backup-recipient'"
(export MOOSE_IMAGE="$IMAGE"; refused "an unchecked image after a rollback" "moose update --newest" "$WORK/r2") || exit 1
(export MOOSE_IMAGE=moose:test-broken; does "$WORK/r2" start; does "$WORK/r2" set MOOSE_BOTS=yes) || exit 1
check "an image in the environment changes nothing for the other commands" "runs_version 99.0.0 && ! grep -q test-broken '$WORK/stack/.env'"
refused "going on to an older release than ran before the rollback" "99.0.0, which is older than 99.1.0" "$WORK/r1" --newest
does "$WORK/r2" update --newest
check "update --newest takes the signed release again" "runs_version 99.1.0"
as_listed() { # as_listed [<option of curl>]: whether each file is sent as a release's lists say
    while read -r sum path; do
        [ "$(curl -sSk "$@" "https://$DOMAIN/$path" | sha256sum | cut -d ' ' -f 1)" = "$sum" ] || { echo "$path is sent with other bytes"; return 1; }
    done < "$WORK/moose-web.files"
    # The page is what answers at any other path too.
    sed -n 's|^/ |/invite |p' "$WORK/moose-web.headers" | cat "$WORK/moose-web.headers" - | while read -r path name value; do
        got="$(curl -sSk "$@" -o /dev/null -D - "https://$DOMAIN$path" | tr -d '\r' | sed -n "s/^$name //p")"
        [ "$got" = "$value" ] || { echo "$path is sent with $name $got, not $value"; exit 1; }
    done
}
check "a server sends the web app as its release lists it" "[ \"\$(grep -c . '$WORK/moose-web.files')\" = 15 ] && as_listed && as_listed --compressed"
check "a browser is sent the Brotli copy" "curl -sSk -H 'Accept-Encoding: gzip, deflate, br, zstd' https://$DOMAIN/assets/a-1.js | cmp -s - '$WORK/app/assets/a-1.js.br'"
docker images --format '{{.Repository}}:{{.Tag}}' moose-backup | xargs docker rmi >/dev/null
does "$WORK/r1" rollback "$(basename "$(dirname "$(grep -lx 99.0.0 "$WORK"/stack/backups/*Z/version | tail -n 1)")")"
check "a rollback whose image is gone takes it from its release" "runs_version 99.0.0 && grep -q 'Downloaded the server 99.0.0' '$WORK/outs'"

# The release key replaced: by a release the old one signed, or by hand.
(script="$WORK/r4/install.sh"; does "$WORK/r4" update) || exit 1
check "a held server stays on its version, and gets the script it was run with" "runs_version 99.0.0 && cmp -s '$WORK/r4/install.sh' '$WORK/stack/install.sh'"
(script="$WORK/r2/install.sh"; does "$WORK/r3" update --newest) || exit 1
check "a release the old key signed brings the new key" "runs_version 99.2.0 && cmp -s '$WORK/r3/install.sh' '$WORK/stack/install.sh'"
does "$WORK/r4" update
check "a release the new key signed is taken then" "runs_version 99.3.0"

# Uninstalling keeps the data unless told otherwise at a terminal. In a
# session of its own it has none, also when this test was started at one.
if MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/stack/install.sh" uninstall --delete-data > "$WORK/out9" 2>&1 < /dev/null; then
    echo "FAIL data deleted without an answer"; exit 1
fi
moose_here accounts > "$WORK/outa" 2>&1 || { cat "$WORK/outa"; exit 1; }
check "the accounts are listed" "grep -q 'last used' '$WORK/outa'"
if moose_here accounts suspend nobody > "$WORK/outa" 2>&1; then echo "FAIL an account that isn't there was suspended"; exit 1; fi
check "an account that isn't there is said" "grep -q 'No account here is named nobody' '$WORK/outa'"
if MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/stack/install.sh" accounts delete nobody > "$WORK/outa" 2>&1 < /dev/null; then
    echo "FAIL an account deleted without an answer"; exit 1
fi
check "deleting an account needs an answer at a terminal" "grep -q 'needs an answer typed at a terminal' '$WORK/outa'"
check "deleting the data needs an answer at a terminal" "grep -q 'needs an answer typed at a terminal' '$WORK/out9'"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" uninstall > "$WORK/out9b" 2>&1 || { cat "$WORK/out9b"; exit 1; }
check "uninstall stops the server and keeps its data" "[ -z \"\$(docker ps -aq --filter label=com.docker.compose.project=moose)\" ] && docker volume inspect moose_postgres moose_media >/dev/null && [ -s '$WORK/stack/.env' ]"
if MOOSE_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/out9c" 2>&1; then
    echo "FAIL an install over another server's data accepted"; exit 1
fi
check "an install over another server's data is refused" "grep -q \"still holds a server's data\" '$WORK/out9c'"

# A first install from a signed release.
clear_server() {
    docker compose -p moose down -v >/dev/null 2>&1 || true
    docker volume ls -q | grep '^moose_' | xargs -r docker volume rm >/dev/null
    rm -rf "$WORK/stack"
}
clear_server
if (script="$WORK/r1/install.sh"; signed "$WORK/bad-script" "$DOMAIN") > "$WORK/outs" 2>&1; then echo "FAIL a changed script installed"; exit 1; fi
check "a changed release isn't installed" "grep -q \"isn't the file that was signed\" '$WORK/outs' && [ ! -e '$WORK/stack' ] && [ ! -e '$WORK/ran' ]"
(script="$WORK/r1/install.sh"; does "$WORK/r2" "$DOMAIN") || exit 1
check "a server is installed from a signed release" "runs_version 99.1.0 && grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/outs' && grep -qx 99.1.0 '$WORK/stack/.newest-ran'"
# Its version couldn't be told when it was noted: the server is asked again.
rm "$WORK/stack/.newest-ran" && printf 'an unknown version' > "$WORK/stack/good/version"
does "$WORK/r2" update
check "an update asks the server for a version that wasn't noted" "grep -q 'Newest version: 99.1.0' '$WORK/outs'"

# A server on 0.8.1, built by its owner, whose own script takes the step to
# releases: that script as it is in 0.8.1's commit, but for where it finds
# the new one, which is a folder here in place of the repository's main.
last_unsigned=9b2c879719307df5a884279ffde403758783f234fef319ebb5d3e743e657dfa3
repo cat-file -e "$last_unsigned" 2>/dev/null || repo fetch -q --depth=1 https://github.com/commvnist/Moose "$last_unsigned"
mkdir "$WORK/main" "$WORK/own"
for f in compose.yaml Caddyfile livekit.yaml after-restore.sql install.sh; do repo show "$last_unsigned:deploy/$f" > "$WORK/own/$f"; done
sed -i "s|https://raw.githubusercontent.com/commvnist/Moose/main/deploy|$WORK/main|" "$WORK/own/install.sh"
grep -q "$WORK/main" "$WORK/own/install.sh"
cp "$WORK/r1/"*.* "$WORK/r1/Caddyfile" "$WORK/main" && echo '# main, past the release' >> "$WORK/main/install.sh"
for before in update rollback; do
    clear_server
    MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$WORK/own" MOOSE_DIR="$WORK/stack" sh "$WORK/own/install.sh" "$DOMAIN" > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
    if [ "$before" = rollback ]; then
        MOOSE_IMAGE=moose:test-next MOOSE_SOURCE="$WORK/own" MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
        MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" rollback > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
        [ -f "$WORK/stack/.held" ]
    fi
    check "the server has 0.8.1's script" "cmp -s '$WORK/own/install.sh' '$WORK/stack/install.sh'"
    note "from 0.8.1"
    does "$WORK/r1" update --newest --releases
    check "0.8.1's own script goes over to signed releases after its $before" "runs_version 99.0.0 && cmp -s '$WORK/r1/install.sh' '$WORK/stack/install.sh' && [ ! -e '$WORK/stack/.held' ] && [ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = 'from 0.8.1' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
done
# Its backups end their version without a newline, unlike what is noted since.
backup="$(ls -d "$WORK/stack/backups"/*Z | head -n 1)"
[ -n "$(tail -c 1 "$backup/version")" ]
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
if signed "$WORK/old" restore "$backup" --yes --releases > "$WORK/outs" 2>&1; then echo "FAIL a restore took an older release"; exit 1; fi
check "a restore of 0.8.1's backup refuses a release older than ran since" "grep -q '98.0.0, which is older than 99.0.0' '$WORK/outs'"

echo "install test passed"
