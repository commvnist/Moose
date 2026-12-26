#!/bin/sh
# A part of install-test.sh, on its own or among the others: a first
# install from a signed release, and servers that ran before there were any.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

echo "127.0.0.1 $DOMAIN" >> /etc/hosts
next_image
unset MOOSE_IMAGE
ready_to_release
release "$WORK/r1" 99.0.0 "$WORK/key" "$WORK/key"
release "$WORK/r2" 99.1.0 "$WORK/key" "$WORK/key"
release "$WORK/old" 98.0.0 "$WORK/key" "$WORK/key"
cp -r "$WORK/r2" "$WORK/bad-script" && sed -i "2i touch '$WORK/ran'" "$WORK/bad-script/install.sh"

# A first install from a signed release.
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

# From 0.15.2 and back to it: port 443 stays Caddy's until the owner shares it,
# and is Caddy's again with a version that knows of no sharing.
last_unshared=ff97e073cfb94d1aaedefad5d0261b70d5b14becb09f23c6940a19f80e9edfc7
repo cat-file -e "$last_unshared" 2>/dev/null || repo fetch -q --depth=1 https://github.com/commvnist/Moose "$last_unshared"
mkdir "$WORK/unshared"
for f in compose.yaml Caddyfile livekit.yaml after-restore.sql install.sh; do repo show "$last_unshared:deploy/$f" > "$WORK/unshared/$f"; done
clear_server
unshared() { docker port moose-caddy-1 443/tcp | grep -q '0.0.0.0:443' && [ -z "$(docker ps -aq --filter name=moose-front)" ] && curl -fsSk "https://$DOMAIN/healthz" >/dev/null; }
MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$WORK/unshared" MOOSE_DIR="$WORK/stack" sh "$WORK/unshared/install.sh" "$DOMAIN" > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
MOOSE_DIR="$WORK/stack" sh deploy/install.sh update > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
check "an update from 0.15.2 leaves port 443 as it was" "unshared && grep -q '^  front:' '$WORK/stack/compose.yaml'"
moose_here set MOOSE_CALLS_ON_443=yes > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
check "its owner can share it" "docker port moose-front-1 8443/tcp | grep -q '0.0.0.0:443' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
early="$(ls -d "$WORK/stack/backups"/*Z | head -n 1)"
moose_here rollback "$(basename "$early")" > "$WORK/outs" 2>&1 < /dev/null || { cat "$WORK/outs"; exit 1; }
check "going back to 0.15.2 gives port 443 back to caddy" "unshared && cmp -s '$WORK/unshared/compose.yaml' '$WORK/stack/compose.yaml'"

ends_well first-release 11
