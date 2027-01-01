#!/bin/sh
# A part of install-test.sh, on its own or among the others: the first
# install, updates that work and that don't, and going back.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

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

# The power goes while the database is set up for the first time.
postgres="$(sed -n 's/^ *image: *\(postgres:.*\)$/\1/p' deploy/compose.yaml)"
docker="$(command -v docker)"
mkdir "$WORK/cutting"
cat > "$WORK/cutting/docker" <<EOF
#!/bin/sh
case "\$*" in
    *'up -d' | *'up -d --wait postgres')
        "$docker" compose up --no-start postgres >/dev/null 2>&1
        "$docker" run --rm --network none -v moose_postgres:/var/lib/postgresql --entrypoint sh "$postgres" -c 'mkdir -p "\$PGDATA" && chown -R postgres /var/lib/postgresql && su postgres -c "\$(command -v initdb) -U moose -D \$PGDATA"' >/dev/null 2>&1 && : > "$WORK/half"
        exec sleep 1000 ;;
esac
exec "$docker" "\$@"
EOF
chmod +x "$WORK/cutting/docker"
PATH="$WORK/cutting:$PATH" MOOSE_DIR="$WORK/cut" setsid sh deploy/install.sh "$DOMAIN" > "$WORK/outc" 2>&1 < /dev/null &
cutting=$! i=0
until [ -e "$WORK/half" ]; do i=$((i + 1)); [ "$i" -lt 1200 ] && kill -0 "$cutting" 2>/dev/null || { cat "$WORK/outc"; echo "FAIL no database was begun"; exit 1; }; sleep 0.1; done
kill -KILL "-$cutting"
wait "$cutting" 2>/dev/null || :
MOOSE_DIR="$WORK/cut" sh deploy/install.sh "$DOMAIN" > "$WORK/outc" 2>&1 < /dev/null || { cat "$WORK/outc"; exit 1; }
check "an install that a power cut stopped while its database was made is finished by the same command" "curl -fsSk https://$DOMAIN/healthz >/dev/null && [ ! -e '$WORK/cut/.first' ]"
# That mark left on a server that is used doesn't have its database thrown away.
keeps_it() { # keeps_it: with .first there
    docker exec moose-postgres-1 psql -U moose -d moose -Atqc "INSERT INTO server_settings VALUES ('note', 'kept') ON CONFLICT (name) DO UPDATE SET value = excluded.value"
    date > "$WORK/cut/.first"
    MOOSE_DIR="$WORK/cut" sh "$WORK/cut/install.sh" start > "$WORK/outc" 2>&1 < /dev/null || { cat "$WORK/outc"; return 1; }
    [ "$(docker exec moose-postgres-1 psql -U moose -d moose -Atqc "SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'")" = kept ] && [ ! -e "$WORK/cut/.first" ]
}
check "a server that is used keeps its database, whatever says that it was just being made" keeps_it
rm -rf "$WORK/cut/good" "$WORK/cut/backups"
docker rm -f moose-moosed-1 > /dev/null
check "also where only the database itself can tell" keeps_it
(cd "$WORK/cut" && docker compose down -v >/dev/null 2>&1)
rm -rf "$WORK/cut"

# A responder left running by an interrupted install doesn't block the next.
docker run -d --rm --name moose-dns-check -p 80:80 -p 443:443 "$CADDY" caddy respond --listen :80 stale >/dev/null

# A resolving domain: installed, served over HTTPS, and a claim link shown.
MOOSE_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out2" 2>&1 || { cat "$WORK/out2"; exit 1; }
check "every part is asked whether it is well, often until it is up, and seldom from then on" "[ \"\$(docker ps -q --filter name=moose- | xargs docker inspect -f '{{if .Config.Healthcheck}}{{.Config.Healthcheck.Interval}} {{.Config.Healthcheck.StartInterval}}{{else}}never{{end}}' | sort -u)\" = '30s 1s' ]"
check "the database takes the connections of many server processes" "[ \"\$(query 'SHOW max_connections')\" -ge 300 ]"
check "claim link printed" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out2'"
check "the script is kept for updates" "[ -f '$WORK/stack/install.sh' ]"
check "secrets file is private" "[ \"\$(stat -c %a '$WORK/stack/.env')\" = 600 ]"
check "healthz over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "the server raised its limit on open files" "(cd '$WORK/stack' && docker compose exec -T moosed cat /proc/1/limits) | awk '/^Max open files/ {exit \$4 != \$5}'"
check "websocket upgrade through caddy" "curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' https://$DOMAIN/v1/gateway | grep -q 101"
check "no part of the server holds rights it doesn't name" "[ -z \"\$(docker ps -q --filter label=com.docker.compose.project=moose | xargs docker inspect -f '{{.HostConfig.CapDrop}} {{.HostConfig.SecurityOpt}} {{gt .HostConfig.Memory 0}}' | grep -vxF '[ALL] [no-new-privileges:true] true')\" ]"
check "valkey saves nothing, and keeps no list of slow commands" "[ \"\$(for of in save appendonly slowlog-log-slower-than; do docker exec moose-valkey-1 valkey-cli config get \$of; done | tr '\n' ' ')\" = 'save  appendonly no slowlog-log-slower-than -1 ' ]"
check "the database logs no values of a row it refuses" "[ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc 'SHOW log_error_verbosity')\" = terse ]"
check "only the server reaches the database" "! docker exec moose-caddy-1 nc -zw2 postgres 5432 2>/dev/null && ! docker exec moose-livekit-1 nc -zw2 postgres 5432 2>/dev/null && [ \"\$(docker network inspect -f '{{.Internal}} {{len .Containers}}' moose_database)\" = 'true 2' ]"
check "calls' ports and firewall are explained" "grep -q 'UDP port 7882 open' '$WORK/out2'"
check "livekit answers through caddy" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"

# Port 443, shared between pages and calls: on for a new server. A call shows
# by its first bytes, and Caddy believes whom a connection is from only of
# these containers' own network.
stun() { printf '\000\024\000\001\000\000\041\022\244\102moose-test-1'; }
says_443() { { "$@"; sleep 2; } | timeout 5 nc 127.0.0.1 443 2>/dev/null | head -c 12; }
line='PROXY TCP4 9.9.9.9 9.9.9.8 1 2\r\nGET / HTTP/1.1\r\nHost: x\r\n\r\n'
to_caddy() { docker exec "$1" sh -c "{ printf '$line'; sleep 2; } | nc -w 3 $2 443 2>/dev/null" | head -c 12; } # to_caddy <container> <address>
check "a new server shares port 443 between pages and calls" "grep -qx 'MOOSE_CALLS_ON_443=true' '$WORK/stack/.env' && [ \"\$(docker inspect -f '{{.State.Health.Status}}' moose-front-1)\" = healthy ]"
check "what isn't a call there reaches caddy" "[ \"\$(says_443 printf 'GET / HTTP/1.1\r\nHost: x\r\n\r\n')\" = 'HTTP/1.0 400' ]"
check "what begins as a call does isn't answered by caddy" "[ -z \"\$(says_443 stun | tr -d '\\0')\" ]"
check "caddy believes whom a connection is from inside its own network alone" "[ \"\$(to_caddy moose-valkey-1 caddy)\" = 'HTTP/1.0 400' ] && [ -z \"\$(to_caddy moose-caddy-1 127.0.0.1)\" ]"
check "a word that is neither yes nor no is refused" "! MOOSE_DIR='$WORK/stack' sh '$WORK/stack/install.sh' set MOOSE_CALLS_ON_443=maybe > '$WORK/out443' 2>&1 && grep -q 'neither yes nor no' '$WORK/out443'"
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
check "caddy logs what it couldn't hand on, and why" "grep '\"method\":\"POST\"' '$WORK/caddy.log' | grep -q 'no upstreams available\|dial tcp' && grep '\"method\":\"GET\"' '$WORK/caddy.log' | grep -q 'lookup livekit\|dial tcp'"
check "caddy logs its certificate" "grep -q 'certificate obtained successfully' '$WORK/caddy.log'"
check "caddy's log names no address, secret or token" "! grep -Eq 'secret-|remote_|client_ip|User-Agent|\"uri\"' '$WORK/caddy.log'"

# Off and on again, once what the first Caddy wrote down is read: each makes a
# new one.
for word in no yes; do MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" set MOOSE_CALLS_ON_443=$word > "$WORK/out443$word" 2>&1 || { cat "$WORK/out443$word"; exit 1; }
    [ "$word" = yes ] || check "with it off caddy has port 443 itself" "grep -qx 'MOOSE_CALLS_ON_443=' '$WORK/stack/.env' && [ -z \"\$(docker ps -aq --filter name=moose-front)\" ] && docker port moose-caddy-1 443/tcp | grep -q '0.0.0.0:443' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
done
check "and on again it is shared" "[ \"\$(docker port moose-caddy-1 443/tcp)\" = 127.0.0.1:14443 ] && docker port moose-front-1 8443/tcp | grep -q '0.0.0.0:443' && curl -fsSk https://$DOMAIN/healthz >/dev/null"

docker exec moose-front-1 sh -c 'echo "WARN port 443 is as full as it may be: x" > /proc/1/fd/1'
{ MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" doctor || :; } > "$WORK/out443full" 2>&1
check "doctor says when port 443 ran full" "grep -q 'Port 443 was as full as it may be' '$WORK/out443full'"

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
check "the server is told the library limits" "(cd '$WORK/stack' && docker compose exec -T moosed env) | grep -qx 'MOOSE_MAX_LIBRARY_FILE_MB=2000' && (cd '$WORK/stack' && docker compose exec -T moosed env) | grep -qx 'MOOSE_MAX_RELEASE_FILES=100'"
check "update keeps a call address set in .env" "grep -qx 'MOOSE_PUBLIC_IP=198.51.100.7' '$WORK/stack/.env'"

# A call address given again (as the install's warning about DNS proxies
# says to) replaces the one kept.
MOOSE_DIR="$WORK/stack" MOOSE_PUBLIC_IP=203.0.113.9 sh "$WORK/stack/install.sh" --update > "$WORK/out6" 2>&1 || { cat "$WORK/out6"; exit 1; }
check "a given call address replaces the kept one" "grep -qx 'MOOSE_PUBLIC_IP=203.0.113.9' '$WORK/stack/.env'"
check "livekit runs after the update" "curl -fsSk https://$DOMAIN/livekit/ >/dev/null"

# An update backs up only when it brings something other than what runs.
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6c" 2>&1 || { cat "$WORK/out6c"; exit 1; }
check "an update that brings nothing says so, and takes no backup" "grep -q 'Nothing changed' '$WORK/out6c' && ! grep -q 'Backup taken' '$WORK/out6c'"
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
broken_image
ran="$(docker image inspect -f '{{.Id}}' "$IMAGE")"
if MOOSE_IMAGE=moose:test-broken MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6f" 2>&1; then
    echo "FAIL an update that doesn't start reported success"; exit 1
fi
check "an update that doesn't start says why" "grep -q 'back on .* and runs' '$WORK/out6f' && grep -q 'broken on purpose' '$WORK/out6f'"
check "what ran before runs again" "[ \"\$(runs)\" = '$ran' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"

# A change cut off half way (a power cut) is taken back by the next run.
cp deploy/Caddyfile "$WORK/stack/Caddyfile"
date > "$WORK/stack/.changing"
MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$WORK/src" MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out6g" 2>&1 || { cat "$WORK/out6g"; exit 1; }
check "a change cut off half way is taken back" "grep -q 'cut off half way' '$WORK/out6g' && grep -qx '# changed' '$WORK/stack/Caddyfile' && [ ! -e '$WORK/stack/.changing' ]"

# An update to another image (the test image, relabelled), and back.
next_image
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

ends_well install 88
