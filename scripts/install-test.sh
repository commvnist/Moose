#!/bin/sh
# Installs ComVOIP on this machine as a self-hoster would, from this
# checkout, and removes it again. Needs root (Docker, /etc/hosts) and
# free ports 80, 443, 7881 and UDP 7882.
#
# With COMVOIP_TEST_OLD_INSTALL (an earlier release's install.sh, with its
# compose.yaml, Caddyfile and livekit.yaml beside it) and
# COMVOIP_TEST_OLD_IMAGE (that release's image), it also installs that
# release and updates it to this checkout with the earlier script.
set -eu
cd "$(dirname "$0")/.."
DOMAIN=chat.comvoip.test
WORK="$(mktemp -d)"
cleanup() {
    for stack in none away stack new old; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    # Also when a test left .env without a setting compose.yaml requires.
    docker compose -p comvoip down -v >/dev/null 2>&1 || true
    docker rm -f comvoip-dns-check comvoip-port-check comvoip-test-port >/dev/null 2>&1 || true
    docker images -q comvoip-backup | xargs -r docker rmi -f >/dev/null 2>&1 || true
    docker rmi comvoip:test-next comvoip:test-broken comvoip:test-old comvoip-good:latest >/dev/null 2>&1 || true
    sed -i "/ $DOMAIN\$/d; / away.comvoip.test\$/d" /etc/hosts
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
check "a taken port is explained" "grep -q 'already uses port 443 (the Docker container comvoip-test-port)' '$WORK/outp'"
check "nothing started for it either" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/none/.env' ]"

# The call port (UDP 7882) taken: told so too.
docker run -d --rm --name comvoip-test-port -p 7882:80/udp caddy:2 caddy respond --listen :80 busy >/dev/null
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/outu" 2>&1; then
    echo "FAIL a taken call port accepted"; exit 1
fi
docker rm -f comvoip-test-port >/dev/null
check "a taken call port is explained" "grep -q 'already uses UDP port 7882 (the' '$WORK/outu' && [ ! -e '$WORK/none/.env' ]"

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
check "a browser gets a waiting page while the server is away, and an app the bare status" "[ \"\$(curl -sk -H 'Accept: text/html,*/*' -w '%{http_code}' https://$DOMAIN/ | grep -c -e 'Back in a moment</h1>' -e '</html>503')\" = 2 ] && [ \"\$(curl -sk -w '%{http_code}' https://$DOMAIN/v1/server)\" = 503 ]"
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
check "a second domain is refused" "grep -q 'already has a server, for $DOMAIN' '$WORK/out4'"
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh other.comvoip.test > "$WORK/out4b" 2>&1; then
    echo "FAIL a second server accepted"; exit 1
fi
check "a second server on the machine is refused" "grep -q 'already has a server, for $DOMAIN' '$WORK/out4b' && [ ! -e '$WORK/none' ]"

# An update that can't download says so, and the server keeps running.
if COMVOIP_DIR="$WORK/stack" COMVOIP_PULL=always sh "$WORK/stack/install.sh" --update > "$WORK/out5a" 2>&1; then
    echo "FAIL an update without its download reported success"; exit 1
fi
check "a failed download is explained" "grep -q \"Couldn't download the server. Docker said: \" '$WORK/out5a'"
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
check "taken call ports stop an update" "grep -q 'already uses UDP port 7882 (the' '$WORK/outq'"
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

# Another program called moose stays as it is, and people are told what to
# type instead. Once it is gone, the command takes its name.
if grep -qs "$WORK/" /usr/local/bin/moose; then
    printf '%s\n' '#!/bin/sh' "echo another program, for $WORK/" > /usr/local/bin/moose
fi
cp /usr/local/bin/moose "$WORK/theirs"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outm" 2>&1 || { cat "$WORK/outm"; exit 1; }
check "another program called moose is left alone" "cmp -s /usr/local/bin/moose '$WORK/theirs'"
check "the server's own command is named instead" "grep -q 'use: sudo $WORK/stack/moose\$' '$WORK/outm' && '$WORK/stack/moose' help | grep -q 'sudo $WORK/stack/moose doctor'"
if grep -q "$WORK/" "$WORK/theirs"; then
    rm /usr/local/bin/moose
    COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/outm" 2>&1 || { cat "$WORK/outm"; exit 1; }
    check "the command is moose where the name is free" "moose help | grep -q 'sudo moose doctor'"
fi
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

# An update backs up only when it brings something other than what runs.
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6c" 2>&1 || { cat "$WORK/out6c"; exit 1; }
check "an update that brings nothing says so, and takes no backup" "grep -q 'Nothing changed' '$WORK/out6c' && ! grep -q 'Backup taken' '$WORK/out6c'"
newest() { ls -d "$WORK/stack/backups"/*Z | tail -n 1; }
cp -r deploy "$WORK/src"
printf '%s\n' ':8099 {' 'respond changed' '}' '# changed' >> "$WORK/src/Caddyfile"
COMVOIP_SOURCE="$WORK/src" COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6a" 2>&1 || { cat "$WORK/out6a"; exit 1; }
changed_caddyfile() { (cd "$WORK/stack" && docker compose exec -T caddy wget -qO- http://127.0.0.1:8099/ 2>/dev/null) | grep -qx changed; }
check "caddy runs with the Caddyfile the update brought" changed_caddyfile
# One that reads well but that Caddy can't run by (an address not here).
caddy_since() { docker inspect -f '{{.Id}} {{.State.StartedAt}}' "$(cd "$WORK/stack" && docker compose ps -q caddy)"; }
since="$(caddy_since)"
cp -r "$WORK/src" "$WORK/src-bound"
printf '%s\n' ':8098 {' 'bind 203.0.113.9' '}' >> "$WORK/src-bound/Caddyfile"
if COMVOIP_SOURCE="$WORK/src-bound" COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6h" 2>&1; then
    echo "FAIL an update with a Caddyfile that can't run reported success"; exit 1
fi
check "caddy goes on as it was when it can't run by a new Caddyfile" "[ \"\$(caddy_since)\" = '$since' ] && changed_caddyfile && ! grep -q 203.0.113.9 '$WORK/stack/Caddyfile'"
check "an update backs up the database and which image ran" "[ -s '$(newest)/postgres.dump' ] && [ -s '$(newest)/image' ] && (cd '$(newest)' && sha256sum -c --quiet SHA256SUMS)"
check "the stack's files stay readable to its containers" "[ \"\$(stat -c %a '$WORK/stack/Caddyfile' '$WORK/stack/livekit.yaml' '$WORK/stack/compose.yaml' | sort -u)\" = 644 ]"
check "backups are readable only by root" "[ \"\$(stat -c %a '$WORK/stack/backups')\" = 700 ]"

# A setting that can't work is refused before anything changes. (Compose
# would take COMVOIP_IMAGE from the environment; the script keeps to .env.)
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" set COMVOIP_BOTS=maybe > "$WORK/out6d" 2>&1; then
    echo "FAIL a setting that can't work was accepted"; exit 1
fi
check "a setting that can't work is explained, and not kept" "grep -q 'COMVOIP_BOTS is invalid' '$WORK/out6d' && ! grep -q '^COMVOIP_BOTS=' '$WORK/stack/.env'"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" set COMVOIP_BOTS=yes > "$WORK/out6e" 2>&1 || { cat "$WORK/out6e"; exit 1; }
check "a setting changed reaches the server" "(cd '$WORK/stack' && docker compose exec -T comvoipd env) | grep -qx 'COMVOIP_BOTS=yes'"

# An update to a version that passes every check and then doesn't start
# goes back by itself to the one that ran.
cat > "$WORK/comvoipd" <<'EOF'
#!/bin/sh
case "${1:-}" in
    version) echo "comvoipd 9.9.9" ;;
    check-config) ;;
    *) echo "comvoipd: error: broken on purpose" >&2; exit 1 ;;
esac
EOF
printf 'FROM %s\nCOPY --chmod=0755 comvoipd /usr/local/bin/comvoipd\n' "$IMAGE" | docker build --quiet -t comvoip:test-broken -f - "$WORK" >/dev/null
ran="$(docker image inspect -f '{{.Id}}' "$IMAGE")"
if COMVOIP_IMAGE=comvoip:test-broken COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6f" 2>&1; then
    echo "FAIL an update that doesn't start reported success"; exit 1
fi
check "an update that doesn't start says why" "grep -q 'back on .* and runs' '$WORK/out6f' && grep -q 'broken on purpose' '$WORK/out6f'"
runs() { docker inspect -f '{{.Image}}' "$(cd "$WORK/stack" && docker compose ps -q comvoipd | head -n 1)"; }
check "what ran before runs again" "[ \"\$(runs)\" = '$ran' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A change cut off half way (a power cut) is taken back by the next run.
cp deploy/Caddyfile "$WORK/stack/Caddyfile"
date > "$WORK/stack/.changing"
COMVOIP_IMAGE="$IMAGE" COMVOIP_SOURCE="$WORK/src" COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6g" 2>&1 || { cat "$WORK/out6g"; exit 1; }
check "a change cut off half way is taken back" "grep -q 'cut off half way' '$WORK/out6g' && grep -qx '# changed' '$WORK/stack/Caddyfile' && [ ! -e '$WORK/stack/.changing' ]"

# An update to another image (the test image, relabelled), and back.
printf 'FROM %s\nLABEL comvoip.test=next\n' "$IMAGE" | docker build --quiet -t comvoip:test-next - >/dev/null
COMVOIP_IMAGE=comvoip:test-next COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6b" 2>&1 || { cat "$WORK/out6b"; exit 1; }
check "an update brings the new image" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' comvoip:test-next)\" ]"
check "caddy runs with that update's Caddyfile, which is the first again" "! changed_caddyfile"
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback nosuch > "$WORK/out7b" 2>&1; then
    echo "FAIL a rollback to a backup that isn't there reported success"; exit 1
fi
check "a rollback to a backup that isn't there is refused" "grep -q 'no backup nosuch' '$WORK/out7b'"
unset COMVOIP_IMAGE
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --rollback > "$WORK/out7" 2>&1 || { cat "$WORK/out7"; exit 1; }
check "a rollback runs the image from before" "[ \"\$(runs)\" = '$ran' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "a rollback gives caddy its Caddyfile back" changed_caddyfile
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out8" 2>&1 || { cat "$WORK/out8"; exit 1; }
check "an update after a rollback stays, and says how to go on" "[ \"\$(runs)\" = '$ran' ] && grep -q 'update --newest' '$WORK/out8'"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update --newest > "$WORK/out8b" 2>&1 || { cat "$WORK/out8b"; exit 1; }
check "update --newest follows new versions again" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' comvoip:test-next)\" ]"

# A backup put back: what it held is there, what came after is gone, and
# what there was is kept first. One that was damaged is refused.
query() { docker exec "$(cd "$WORK/stack" && docker compose ps -q postgres)" psql -U comvoip -d comvoip -Atqc "$1"; }
note() { query "INSERT INTO server_settings VALUES ('note', '$1') ON CONFLICT (name) DO UPDATE SET value = excluded.value"; }
echo sealed > "$WORK/file" && docker cp -q "$WORK/file" "$(cd "$WORK/stack" && docker compose ps -q comvoipd | head -n 1):/var/lib/comvoip/media/kept"
note before
sleep 1 # a backup's name is its second
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" backup > "$WORK/outb" 2>&1 || { cat "$WORK/outb"; exit 1; }
backup="$(newest)"
check "a backup holds the database, files and secrets" "[ -s '$backup/postgres.dump' ] && [ -s '$backup/files/kept' ] && [ \"\$(stat -c %a '$backup/.env')\" = 600 ]"
check "a backup runs each night" "[ -e /etc/cron.d/moose-backup ] || [ -e /etc/systemd/system/moose-backup.timer ]"
note after
(cd "$WORK/stack" && docker compose exec -T -u root comvoipd rm /var/lib/comvoip/media/kept)
ids="$(query "SELECT last_value FROM messages_id_seq")"
cp -a "$backup" "$WORK/damaged" && echo x >> "$WORK/damaged/postgres.dump"
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$WORK/damaged" --yes > "$WORK/outb2" 2>&1; then
    echo "FAIL a damaged backup was put back"; exit 1
fi
check "a damaged backup is refused" "grep -q 'is damaged' '$WORK/outb2' && [ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = after ]"
sleep 1
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3" 2>&1 || { cat "$WORK/outb3"; exit 1; }
check "a restore brings the database and files back" "[ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ] && (cd '$WORK/stack' && docker compose exec -T comvoipd cat /var/lib/comvoip/media/kept) | grep -qx sealed"
check "a restore moves the encryption groups' steps on" "[ \"\$(query \"SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'\")\" = true ]"
check "a restore moves message numbers on" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt $((ids + 16000000)) ]"
# Put in place by hand, as when it moves to another machine: only asked about.
query "ALTER TABLE server_settings RENAME TO old; CREATE TABLE server_settings (LIKE old INCLUDING ALL); INSERT INTO server_settings SELECT * FROM old; DROP TABLE old" > /dev/null
moved() { query "SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'"; }
moose_here() { COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$@"; }
(cd "$WORK/stack" && docker compose restart comvoipd >/dev/null 2>&1) && moose_here start > /dev/null
check "a database put in place by hand is asked about" "[ \"\$(moved)\" = false ] && moose_here doctor | grep -q 'moose restored yes'"
moose_here restored no > /dev/null
check "one that was only moved is left alone" "[ -z \"\$(moved)\" ] && ! moose_here doctor | grep -q 'moose restored yes'"
moose_here restored yes > "$WORK/outr" 2>&1 || { cat "$WORK/outr"; exit 1; }
check "one that went back has its groups' steps moved on" "[ \"\$(moved)\" = true ]"
first="$(query 'SELECT last_value FROM messages_id_seq')"
kept="$(newest)"
sleep 1
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3b" 2>&1 || { cat "$WORK/outb3b"; exit 1; }
check "the same backup put back twice doesn't number messages alike" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt '$first' ]"
check "a restore keeps what there was" "grep -q 'To take this restore back: sudo .*moose restore $(basename "$kept")' '$WORK/outb3' && [ '$kept' != '$backup' ]"
check "healthz after a restore" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# The server set up again from a backup, as on a new machine.
cp -a "$backup" "$WORK/copy"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update > "$WORK/outb4" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "a server whose database is gone doesn't start empty" "grep -q 'would start empty' '$WORK/outb4' && ! docker volume inspect comvoip_postgres >/dev/null 2>&1"
# A folder from before good/ was kept, as 0.6.0 leaves it.
rm -rf "$WORK/stack/good"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$DOMAIN" > "$WORK/outb4b" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "nor does one that only its backups tell of" "grep -q 'would start empty' '$WORK/outb4b' && ! docker volume inspect comvoip_postgres >/dev/null 2>&1"
# A restored server that doesn't start leaves the backup's data in place.
if COMVOIP_IMAGE=comvoip:test-broken COMVOIP_DIR="$WORK/new" sh deploy/install.sh restore "$WORK/copy" > "$WORK/outb5a" 2>&1; then
    echo "FAIL a restored server that doesn't start reported success"; exit 1
fi
check "a restored server that doesn't start says how to go on" "grep -q 'To go on from here' '$WORK/outb5a' && [ \"\$(docker exec comvoip-postgres-1 psql -U comvoip -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ]"
COMVOIP_IMAGE="$IMAGE" COMVOIP_DIR="$WORK/new" sh "$WORK/new/install.sh" "$DOMAIN" > "$WORK/outb5" 2>&1 || { cat "$WORK/outb5"; exit 1; }
check "a new machine gets the server back" "(cd '$WORK/new' && docker compose exec -T comvoipd cat /var/lib/comvoip/media/kept) | grep -qx sealed && curl -fsSk https://$DOMAIN/healthz >/dev/null"
rm -rf "$WORK/stack" && mv "$WORK/new" "$WORK/stack"

# Uninstalling keeps the data unless told otherwise at a terminal.
if COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" uninstall --delete-data > "$WORK/out9" 2>&1 < /dev/null; then
    echo "FAIL data deleted without an answer"; exit 1
fi
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" uninstall > "$WORK/out9b" 2>&1 || { cat "$WORK/out9b"; exit 1; }
check "uninstall stops the server and keeps its data" "[ -z \"\$(docker ps -aq --filter label=com.docker.compose.project=comvoip)\" ] && docker volume inspect comvoip_postgres comvoip_media >/dev/null && [ -s '$WORK/stack/.env' ]"
if COMVOIP_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/out9c" 2>&1; then
    echo "FAIL an install over another server's data accepted"; exit 1
fi
check "an install over another server's data is refused" "grep -q \"still holds a server's data\" '$WORK/out9c'"

# A server of an earlier release, updated by that release's own script,
# which fetches this one's files and image but doesn't run its script.
OLD_INSTALL="${COMVOIP_TEST_OLD_INSTALL:-}" OLD_IMAGE="${COMVOIP_TEST_OLD_IMAGE:-}"
if [ -n "$OLD_INSTALL" ] && [ -n "$OLD_IMAGE" ]; then
    (cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1) || true
    docker compose -p comvoip down -v >/dev/null 2>&1 || true
    forget_moose
    running() { docker inspect -f '{{.Image}}' "$(cd "$WORK/old" && docker compose ps -q comvoipd | head -n 1)"; }
    # That script keeps the image it was first given, as an earlier
    # release's .env does, so the tag is moved on in its place.
    docker tag "$OLD_IMAGE" comvoip:test-old
    COMVOIP_IMAGE=comvoip:test-old COMVOIP_SOURCE="$(cd "$(dirname "$OLD_INSTALL")" && pwd)" COMVOIP_DIR="$WORK/old" \
        sh "$OLD_INSTALL" "$DOMAIN" > "$WORK/outo1" 2>&1 || { cat "$WORK/outo1"; exit 1; }
    check "the earlier release serves over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null && [ \"\$(running)\" = \"\$(docker inspect -f '{{.Id}}' '$OLD_IMAGE')\" ]"
    docker tag "$IMAGE" comvoip:test-old
    COMVOIP_IMAGE=comvoip:test-old COMVOIP_DIR="$WORK/old" sh "$WORK/old/install.sh" --update > "$WORK/outo2" 2>&1 || { cat "$WORK/outo2"; exit 1; }
    check "its update runs this image over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null && [ \"\$(running)\" = \"\$(docker inspect -f '{{.Id}}' '$IMAGE')\" ]"
    check "it keeps this install.sh for the next update" "cmp -s '$WORK/old/install.sh' deploy/install.sh"
    check "it has no moose yet" "[ ! -e /usr/local/bin/moose ] && [ ! -e '$WORK/old/moose' ]"
    COMVOIP_DIR="$WORK/old" sh "$WORK/old/install.sh" --update > "$WORK/outo3" 2>&1 || { cat "$WORK/outo3"; exit 1; }
    check "the update after installs moose and nightly backups" "grep -qs '$WORK/old/' /usr/local/bin/moose && { grep -qs '$WORK/old/' /etc/cron.d/moose-backup || grep -qs '$WORK/old/' /etc/systemd/system/moose-backup.service; }"
    check "and says so" "grep -q 'Set up the moose command, nightly backups and' '$WORK/outo3' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
fi
echo "install test passed"
