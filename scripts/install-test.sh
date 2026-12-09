#!/bin/sh
# Installs ComVOIP on this machine as a self-hoster would, from this
# checkout, and removes it again. Needs root (Docker, /etc/hosts) and
# free ports 80 and 443.
set -eu
cd "$(dirname "$0")/.."
DOMAIN=chat.comvoip.test
WORK="$(mktemp -d)"
cleanup() {
    for stack in none away stack; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    docker rm -f comvoip-dns-check comvoip-test-port >/dev/null 2>&1 || true
    sed -i "/ $DOMAIN\$/d; / away.comvoip.test\$/d" /etc/hosts
    rm -rf "$WORK"
}
trap cleanup EXIT
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; exit 1; fi; }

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
check "a taken port is explained" "grep -q 'already uses port 80 or 443' '$WORK/outp' && grep -q 'Docker said: ' '$WORK/outp'"
check "nothing started for it either" "[ -z \"\$(docker ps -q --filter name=comvoip)\" ] && [ ! -e '$WORK/none/.env' ]"

# A responder left running by an interrupted install doesn't block the next.
docker run -d --rm --name comvoip-dns-check -p 80:80 -p 443:443 caddy:2 caddy respond --listen :80 stale >/dev/null

# A resolving domain: installed, served over HTTPS, and a claim link shown.
COMVOIP_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out2" 2>&1 || { cat "$WORK/out2"; exit 1; }
check "claim link printed" "grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/out2'"
check "the script is kept for updates" "[ -f '$WORK/stack/install.sh' ]"
check "secrets file is private" "[ \"\$(stat -c %a '$WORK/stack/.env')\" = 600 ]"
check "healthz over https" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "websocket upgrade through caddy" "curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' https://$DOMAIN/v1/gateway | grep -q 101"
first="$(grep -Eo 'claim#[a-z2-9]+' "$WORK/out2")"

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

# Updating keeps the server running, and adds a missing setting to a
# .env edited without a final newline without joining its last line.
pw="$(sed -n 's/^POSTGRES_PASSWORD=//p' "$WORK/stack/.env")"
grep -v -e '^COMVOIP_TLS=' -e '^POSTGRES_PASSWORD=' "$WORK/stack/.env" > "$WORK/env"
printf 'POSTGRES_PASSWORD=%s' "$pw" >> "$WORK/env"
cat "$WORK/env" > "$WORK/stack/.env"
COMVOIP_DIR="$WORK/stack" sh "$WORK/stack/install.sh" --update > "$WORK/out5" 2>&1 || { cat "$WORK/out5"; exit 1; }
check "update reports the server" "grep -q 'Updated' '$WORK/out5'"
check "healthz after update" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "update keeps the last line of .env" "grep -qx 'POSTGRES_PASSWORD=$pw' '$WORK/stack/.env' && grep -qx 'COMVOIP_TLS=internal' '$WORK/stack/.env'"
echo "install test passed"
