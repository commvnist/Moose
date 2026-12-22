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
    for stack in none away stack new old; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    # Also when a test left .env without a setting compose.yaml requires.
    docker compose -p moose down -v >/dev/null 2>&1 || true
    docker rm -f moose-dns-check moose-port-check moose-test-port >/dev/null 2>&1 || true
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
# A restored server that doesn't start leaves the backup's data in place.
if MOOSE_IMAGE=moose:test-broken MOOSE_DIR="$WORK/new" sh deploy/install.sh restore "$WORK/copy" > "$WORK/outb5a" 2>&1; then
    echo "FAIL a restored server that doesn't start reported success"; exit 1
fi
check "a restored server that doesn't start says how to go on" "grep -q 'To go on from here' '$WORK/outb5a' && [ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ]"
MOOSE_IMAGE="$IMAGE" MOOSE_DIR="$WORK/new" sh "$WORK/new/install.sh" "$DOMAIN" > "$WORK/outb5" 2>&1 || { cat "$WORK/outb5"; exit 1; }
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
    sed -e "/^releases@moose /{r $WORK/keys" -e 'd}' deploy/install.sh > "$folder/install.sh"
    echo "# $version" >> "$folder/install.sh"
    cat > "$WORK/moosed" <<EOF
#!/bin/sh
[ "\$1" = version ] || exec /usr/local/bin/moosed-real "\$@"
echo "moosed $version"
EOF
    printf 'FROM %s\nUSER 0\nRUN mv /usr/local/bin/moosed /usr/local/bin/moosed-real\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" | docker build --quiet -t "moose-release:$version" -f - "$WORK" >/dev/null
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
(export MOOSE_IMAGE="$IMAGE"; refused "an unchecked image after a rollback" "moose update --newest" "$WORK/r2") || exit 1
(export MOOSE_IMAGE=moose:test-broken; does "$WORK/r2" start; does "$WORK/r2" set MOOSE_BOTS=yes) || exit 1
check "an image in the environment changes nothing for the other commands" "runs_version 99.0.0 && ! grep -q test-broken '$WORK/stack/.env'"
refused "going on to an older release than ran before the rollback" "99.0.0, which is older than 99.1.0" "$WORK/r1" --newest
does "$WORK/r2" update --newest
check "update --newest takes the signed release again" "runs_version 99.1.0"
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
repo() { git -c safe.directory="$PWD" "$@"; }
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
