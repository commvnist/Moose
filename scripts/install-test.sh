#!/bin/sh
# Installs ComVOIP on this machine as a self-hoster would, from this
# checkout, and removes it again. Needs root (Docker, /etc/hosts) and
# free ports 80, 443, 7881 and UDP 7882.
set -eu
cd "$(dirname "$0")/.."
DOMAIN=chat.comvoip.test
WORK="$(mktemp -d)"
cleanup() {
    for stack in none away stack; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    # Also when a test left .env without a setting compose.yaml requires.
    docker compose -p comvoip down -v >/dev/null 2>&1 || true
    docker rm -f comvoip-dns-check comvoip-port-check comvoip-test-port >/dev/null 2>&1 || true
    docker images -q comvoip-backup | xargs -r docker rmi -f >/dev/null 2>&1 || true
    docker rmi comvoip:test-next >/dev/null 2>&1 || true
    sed -i "/ $DOMAIN\$/d; / away.comvoip.test\$/d" /etc/hosts
    rm -rf "$WORK"
}
trap cleanup EXIT
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; exit 1; fi; }

# COMVOIP_TEST_IMAGE names an image to test (the release build, say);
# without it, the host's release binary is put in one.
IMAGE="${COMVOIP_TEST_IMAGE:-}"
if [ -z "$IMAGE" ]; then
    cargo build --release --quiet -p comvoip-server
    docker build --quiet --target prebuilt -f deploy/Dockerfile -t comvoip:test . >/dev/null
    IMAGE=comvoip:test
fi

export COMVOIP_IMAGE="$IMAGE" COMVOIP_SOURCE="$PWD/deploy" COMVOIP_TLS=internal COMVOIP_PULL=never

# A domain that doesn't resolve: told so, and nothing starts.
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh nowhere.comvoip.invalid > "$WORK/out1" 2>&1; then
    echo "FAIL unresolved domain accepted"; exit 1
fi
check "unresolved domain is explained" "grep -q \"doesn't resolve yet\" '$WORK/out1'"
check "nothing started for it" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/none/.env' ]"

# A domain that resolves elsewhere: told so, and nothing is left running.
echo "192.0.2.1 away.comvoip.test" >> /etc/hosts
if COMVOIP_DIR="$WORK/away" sh deploy/install.sh away.comvoip.test > "$WORK/out0" 2>&1; then
    echo "FAIL a domain pointing elsewhere accepted"; exit 1
fi
sed -i '/ away.comvoip.test$/d' /etc/hosts
check "a domain pointing elsewhere is explained" "grep -q \"doesn't reach this machine\" '$WORK/out0'"
check "nothing left running for it" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/away/.env' ]"

echo "127.0.0.1 $DOMAIN" >> /etc/hosts

# Port 443 already taken: told so, and nothing is left running.
docker run -d --rm --name comvoip-test-port -p 443:80 caddy:2 caddy respond --listen :80 busy >/dev/null
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/outp" 2>&1; then
    echo "FAIL a taken port accepted"; exit 1
fi
docker rm -f comvoip-test-port >/dev/null
check "a taken port is explained" "grep -q 'already uses port 80, 443, 7881 or UDP port 7882' '$WORK/outp' && grep -q 'Docker said: ' '$WORK/outp'"
check "nothing started for it either" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/none/.env' ]"

# The call port (UDP 7882) taken: told so too.
docker run -d --rm --name comvoip-test-port -p 7882:80/udp caddy:2 caddy respond --listen :80 busy >/dev/null
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/outu" 2>&1; then
    echo "FAIL a taken call port accepted"; exit 1
fi
docker rm -f comvoip-test-port >/dev/null
check "a taken call port is explained" "grep -q 'UDP port 7882' '$WORK/outu' && [ ! -e '$WORK/none/.env' ]"

# A public install whose domain resolves to a loopback address here (as a
# hosts file naming the machine makes it) would send calls nowhere.
if COMVOIP_DIR="$WORK/none" COMVOIP_TLS=public sh deploy/install.sh "$DOMAIN" > "$WORK/outl" 2>&1; then
    echo "FAIL a loopback call address accepted"; exit 1
fi
check "a loopback call address is explained" "grep -q \"callers outside can't reach\" '$WORK/outl' && grep -q COMVOIP_PUBLIC_IP '$WORK/outl'"
check "nothing left for it" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/none/.env' ]"

# A responder left running by an interrupted install doesn't block the next.
docker run -d --rm --name comvoip-dns-check -p 80:80 -p 443:443 caddy:2 caddy respond --listen :80 stale >/dev/null

# A resolving domain: installed, served over HTTPS, and a claim link shown.
COMVOIP_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out2" 2>&1 || { cat "$WORK/out2"; exit 1; }
check "claim link printed" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out2'"
check "the script is kept for updates" "[ -f '$WORK/stack/install.sh' ]"
check "secrets file is private" "[ \"\$(stat -c %a '$WORK/stack/.env')\" = 600 ]"
check "healthz over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "the server raised its limit on open files" "(cd '$WORK/stack' && docker compose exec -T comvoipd cat /proc/1/limits) | awk '/^Max open files/ {exit \$4 != \$5}'"
check "websocket upgrade through caddy" "curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' https://$DOMAIN/v1/gateway | grep -q 101"
check "calls' ports and firewall are explained" "grep -q 'UDP port 7882 open' '$WORK/out2'"
check "livekit answers through caddy" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"
check "livekit keys and address are set" "grep -Eq '^LIVEKIT_API_SECRET=[0-9a-f]{64}\$' '$WORK/stack/.env' && grep -qx 'COMVOIP_PUBLIC_IP=127.0.0.1' '$WORK/stack/.env'"
check "the server is told where calls are" "(cd '$WORK/stack' && docker compose exec -T comvoipd env) | grep -qx 'COMVOIP_LIVEKIT_URL=wss://$DOMAIN/livekit'"
check "a media cap is set from the disk" "grep -Eq '^COMVOIP_MEDIA_MAX_GB=[1-9][0-9]*\$' '$WORK/stack/.env'"
# comvoipd starts only once it has written a probe file there, so the
# healthz check above also shows the volume is writable.
check "the media volume belongs to the server's user" "[ \"\$(cd '$WORK/stack' && docker compose exec -T comvoipd stat -c %u /var/lib/comvoip/media)\" = 10001 ]"
first="$(grep -Eo 'claim#[a-z2-9]+' "$WORK/out2")"

# With the server and LiveKit away, Caddy logs each request it couldn't
# hand on: the reason, but neither who asked nor the address they asked
# for, which ends in a webhook's secret or carries a call's token.
(cd "$WORK/stack" && docker compose stop -t 1 comvoipd livekit >/dev/null 2>&1)
curl -sk -o /dev/null -A secret-agent -d hello "https://$DOMAIN/v1/hooks/42/secret-hook" || true
curl -sk -o /dev/null -A secret-agent "https://$DOMAIN/livekit/rtc/v1?access_token=secret-token" || true
curl -sk -o /dev/null --http1.1 -A secret-agent -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "https://$DOMAIN/livekit/rtc?access_token=secret-token" || true
(cd "$WORK/stack" && docker compose logs --no-log-prefix caddy > "$WORK/caddy.log" 2>&1 && docker compose start livekit comvoipd >/dev/null 2>&1)
check "caddy logs what it couldn't hand on, and why" "grep '\"method\":\"POST\"' '$WORK/caddy.log' | grep -q 'no upstreams available' && grep '\"method\":\"GET\"' '$WORK/caddy.log' | grep -q 'lookup livekit\|dial tcp'"
check "caddy logs its certificate" "grep -q 'certificate obtained successfully' '$WORK/caddy.log'"
check "caddy's log names no address, secret or token" "! grep -Eq 'secret-|remote_|client_ip|User-Agent|\"uri\"' '$WORK/caddy.log'"

# Running it again shows a fresh link while the server isn't set up, and
# downloads nothing it already has (the test image exists only here).
COMVOIP_DIR="$WORK/stack" COMVOIP_PULL= sh deploy/install.sh "$DOMAIN" > "$WORK/out3" 2>&1
second="$(grep -Eo 'claim#[a-z2-9]+' "$WORK/out3")"
check "a second run shows a new link" "[ -n '$second' ] && [ '$first' != '$second' ]"

# A server stopped part way: running the command again finishes the
# install and shows a link, never "already set up".
(cd "$WORK/stack" && docker compose stop comvoipd >/dev/null 2>&1)
COMVOIP_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out3b" 2>&1 || { cat "$WORK/out3b"; exit 1; }
check "a rerun after a stop shows a link" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out3b'"

# Another domain into the same folder is refused.
if COMVOIP_DIR="$WORK/stack" sh deploy/install.sh other.comvoip.test > "$WORK/out4" 2>&1; then
    echo "FAIL second domain accepted"; exit 1
fi
check "a second domain is refused" "grep -q 'already installed' '$WORK/out4'"

# An update that can't download says so, and the server keeps running.
if COMVOIP_DIR="$WORK/stack" COMVOIP_PULL=always sh "$WORK/stack/install.sh" --update > "$WORK/out5a" 2>&1; then
    echo "FAIL an update without its download reported success"; exit 1
fi
check "a failed download is explained" "grep -q \"Couldn't download the update\" '$WORK/out5a'"
check "healthz after a failed update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A second server process is configuration only: both join the fan-out,
# and Caddy serves through them.
echo COMVOIP_PROCESSES=2 >> "$WORK/stack/.env"
(cd "$WORK/stack" && docker compose up -d --wait --wait-timeout 180 >/dev/null 2>&1) \
    || { (cd "$WORK/stack" && docker compose logs comvoipd | tail -40); exit 1; }
check "two server processes run" "[ \"\$(cd '$WORK/stack' && docker compose ps -q comvoipd | wc -l)\" = 2 ]"
processes() {
    (cd "$WORK/stack" && docker compose exec -T valkey sh -c \
        'valkey-cli zcard "$(valkey-cli --scan --pattern "comvoip:*:processes" | head -n 1)"')
}
# Each process registers at its first beat, within 5 seconds.
check "both share events through valkey" "for i in \$(seq 20); do [ \"\$(processes)\" = 2 ] && exit 0; sleep 1; done; processes; exit 1"
check "healthz through either" "for i in 1 2 3 4 5 6; do curl -fsSk https://$DOMAIN/healthz >/dev/null || exit 1; done"
check "websocket through either" "for i in 1 2 3 4; do curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' --max-time 3 https://$DOMAIN/v1/gateway | grep -q 101 || exit 1; done"
# An update to a server whose call ports are taken (as one installed
# before calls may find them) says so before changing anything.
(cd "$WORK/stack" && docker compose stop livekit >/dev/null 2>&1)
docker run -d --rm --name comvoip-test-port -p 7882:80/udp caddy:2 caddy respond --listen :80 busy >/dev/null
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outq" 2>&1; then
    echo "FAIL an update onto taken call ports reported success"; exit 1
fi
docker rm -f comvoip-test-port >/dev/null
check "taken call ports stop an update" "grep -q 'UDP port 7882' '$WORK/outq'"
check "healthz after the refused update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Updating keeps the server running, and adds a missing setting to a
# .env edited without a final newline without joining its last line.
pw="$(sed -n 's/^POSTGRES_PASSWORD=//p' "$WORK/stack/.env")"
grep -v -e '^COMVOIP_TLS=' -e '^POSTGRES_PASSWORD=' -e '^LIVEKIT_API_SECRET=' -e '^COMVOIP_MEDIA_MAX_GB=' "$WORK/stack/.env" > "$WORK/env"
# A media cap the operator set by hand is kept; a server installed before
# attachments gets one.
echo 'COMVOIP_MAX_FILE_MB=50' >> "$WORK/env"
printf 'POSTGRES_PASSWORD=%s' "$pw" >> "$WORK/env"
cat "$WORK/env" > "$WORK/stack/.env"
# An address the operator set by hand.
sed -i 's/^COMVOIP_PUBLIC_IP=.*/COMVOIP_PUBLIC_IP=198.51.100.7/' "$WORK/stack/.env"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out5" 2>&1 || { cat "$WORK/out5"; exit 1; }
check "update reports the server" "grep -q 'Updated' '$WORK/out5'"
check "healthz after update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "update keeps the last line of .env" "grep -qx 'POSTGRES_PASSWORD=$pw' '$WORK/stack/.env' && grep -qx 'COMVOIP_TLS=internal' '$WORK/stack/.env'"
check "update adds livekit keys a server installed before calls lacks" "grep -q '^LIVEKIT_API_SECRET=' '$WORK/stack/.env'"
check "update keeps two server processes" "[ \"\$(cd '$WORK/stack' && docker compose ps -q comvoipd | wc -l)\" = 2 ]"
check "update adds a media cap a server installed before files lacks" "grep -Eq '^COMVOIP_MEDIA_MAX_GB=[1-9][0-9]*\$' '$WORK/stack/.env'"
sed -i 's/^COMVOIP_MEDIA_MAX_GB=.*/COMVOIP_MEDIA_MAX_GB=3/' "$WORK/stack/.env"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out5c" 2>&1 || { cat "$WORK/out5c"; exit 1; }
check "update keeps a media cap set in .env" "grep -qx 'COMVOIP_MEDIA_MAX_GB=3' '$WORK/stack/.env'"
check "the server is told the file limits" "(cd '$WORK/stack' && docker compose exec -T comvoipd env) | grep -qx 'COMVOIP_MAX_FILE_MB=50'"
check "update keeps a call address set in .env" "grep -qx 'COMVOIP_PUBLIC_IP=198.51.100.7' '$WORK/stack/.env'"

# A call address given again (as the install's warning about DNS proxies
# says to) replaces the one kept.
COMVOIP_DIR="$WORK/stack" COMVOIP_PUBLIC_IP=203.0.113.9 sh "$WORK/stack/install.sh" --update > "$WORK/out6" 2>&1 || { cat "$WORK/out6"; exit 1; }
check "a given call address replaces the kept one" "grep -qx 'COMVOIP_PUBLIC_IP=203.0.113.9' '$WORK/stack/.env'"
check "livekit runs after the update" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"

# Each update first backs up the database, members' files and the image
# it replaces; --rollback runs that image again. The updates above ran the
# same image again, so their backups keep none.
check "an update to the image running keeps no image to go back to" "b=\$(ls -d '$WORK/stack/backups'/*Z | tail -n 1) && [ -s \"\$b/postgres.dump\" ] && [ ! -e \"\$b/image\" ]"
check "the newest backup with an image outlives updates that keep none" "[ -s \"\$(ls -d '$WORK/stack/backups'/*Z | head -n 1)/image\" ]"
# The same image with a changed Caddyfile keeps the image: the files it
# ran with may be what --rollback needs to go back to.
cp -r deploy "$WORK/src"
echo '# changed' >> "$WORK/src/Caddyfile"
sleep 1 # a backup's name is its second
COMVOIP_SOURCE="$WORK/src" COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6a" 2>&1 || { cat "$WORK/out6a"; exit 1; }
check "caddy runs with the Caddyfile the update brought" "(cd '$WORK/stack' && docker compose exec -T caddy cat /etc/caddy/Caddyfile) | grep -qx '# changed'"
check "an update to the image running with changed files keeps the image" "b=\$(ls -d '$WORK/stack/backups'/*Z | tail -n 1) && [ -s \"\$b/image\" ]"
# An update to another image (the test image, relabelled).
printf 'FROM %s\nLABEL comvoip.test=next\n' "$IMAGE" | docker build --quiet -t comvoip:test-next - >/dev/null
sed -i 's/^COMVOIP_IMAGE=.*/COMVOIP_IMAGE=comvoip:test-next/' "$WORK/stack/.env"
sleep 1 # a backup's name is its second
COMVOIP_IMAGE=comvoip:test-next COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6b" 2>&1 || { cat "$WORK/out6b"; exit 1; }
check "an update backs up the database and the image first" "b=\$(ls -d '$WORK/stack/backups'/*Z | tail -n 1) && [ -s \"\$b/postgres.dump\" ] && [ -f \"\$b/media.tar\" ] && [ -s \"\$b/image\" ]"
check "the stack's files stay readable to its containers" "[ \"\$(stat -c %a '$WORK/stack/Caddyfile' '$WORK/stack/livekit.yaml' '$WORK/stack/compose.yaml' | sort -u)\" = 644 ]"
check "backups are readable only by root" "[ \"\$(stat -c %a '$WORK/stack/backups')\" = 700 ]"
check "the three newest backups are kept" "[ \"\$(ls '$WORK/stack/backups' | wc -l)\" = 3 ]"
before="$(cat "$(ls -d "$WORK/stack/backups"/*Z | tail -n 1)/image")"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback > "$WORK/out7" 2>&1 || { cat "$WORK/out7"; exit 1; }
check "rollback pins the image the update replaced" "grep -qx 'COMVOIP_IMAGE=$before' '$WORK/stack/.env'"
check "rollback says how to restore the database" "grep -q 'pg_restore' '$WORK/out7'"
check "healthz after rollback" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A backup whose image doesn't start (as an earlier image may not on the
# updated database): the restore commands are printed all the same.
broken="$WORK/stack/backups/29991231T000000Z"
cp -a "$(ls -d "$WORK/stack/backups"/*Z | tail -n 1)" "$broken"
echo comvoip-missing.invalid/comvoip:none > "$broken/image"
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback nosuch > "$WORK/out7b" 2>&1; then
    echo "FAIL a rollback to a backup that isn't there reported success"; exit 1
fi
check "a rollback to a backup that isn't there is refused" "grep -q 'no backup nosuch' '$WORK/out7b'"
# (Compose takes COMVOIP_IMAGE from the environment over .env.)
if env -u COMVOIP_IMAGE COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback 29991231T000000Z > "$WORK/out8" 2>&1; then
    echo "FAIL a rollback to an image that can't start reported success"; exit 1
fi
check "a failed rollback still says how to restore the database" "grep -q \"didn't start\" '$WORK/out8' && grep -q 'pg_restore' '$WORK/out8'"
echo "install test passed"
