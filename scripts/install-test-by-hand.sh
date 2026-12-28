#!/bin/sh
# A part of install-test.sh, on its own or among the others: settings of
# private mode edited by hand, going back a version, and changes that no
# backup is made of.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private
cut="$cut --cut-off friend.example.net"
app_is_open
# shellcheck disable=SC2086 # its options
does_private new-link --now --yes $cut
app_is_closed
note_doors
door3="$(of_env DOOR)"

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

# Back a version and on again.
does_here rollback
check "a private server stays private through a rollback, with the same link" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' '$IMAGE')\" ] && looks_empty && by_door '$door3'"
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
check "and through the update after it, with the same empty page" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' moose:test-next)\" ] && looks_empty && by_door '$door3' && [ \"\$(stat -c '%Y %s %a' '$WORK/stack/page/index.html')\" = '$page_time' ]"

# The first command after a change was cut off would go back to a version that
# has no private mode, as those that some backups are of.
early="$(newest)"
sed -i '/MOOSE_DOOR/d' "$early/Caddyfile"
cut_off private new-link
made="$(of_env DOOR)"
if moose_here rollback "$(basename "$early")" > "$WORK/outv" 2>&1 < /dev/null; then echo "FAIL a rollback showed a private server"; exit 1; fi
check "after a change was cut off, a rollback goes by what runs, and none shows a private server" "grep -q 'Back on .*, as a change was cut off half way' '$WORK/outv' && grep -q 'has no private mode, so strangers would see this server' '$WORK/outv' && looks_empty && as_it_says && [ \"\$(of_env DOOR)\" = '$door3' ] && by_door '$made'"
rm -rf "$early"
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

ends_well by-hand 19
