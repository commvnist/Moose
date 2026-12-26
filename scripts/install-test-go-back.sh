#!/bin/sh
# A part of install-test.sh, on its own or among the others: settings of
# private mode edited by hand, and versions that have none.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private
cut="$cut --cut-off friend.example.net"
# Another link than the backup of 0.9.2 has, which must not come back with it.
app_is_open
# shellcheck disable=SC2086 # its options
does_private new-link --now --yes $cut
app_is_closed
note_doors
door3="$(of_env DOOR)"
[ "$door3" != "$door" ] && grep -qx "MOOSE_DOOR=$door" "$WORK/by-092/.env" || { echo "FAIL the backup of 0.9.2 has the link there is now"; exit 1; }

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
door_never_showed

ends_well go-back 29
