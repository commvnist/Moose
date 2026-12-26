#!/bin/sh
# A part of install-test.sh, on its own or among the others: changes of
# private mode that are interrupted, wait for others or are cut off.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private
cut="$cut --cut-off friend.example.net"

# Ctrl-C and Ctrl-\ pressed all through a change: at a terminal they reach
# whatever runs there.
at_terminal "private new-link"
until [ -e "$WORK/stack/.changing" ]; do kill -0 "$terminal" 2>/dev/null || { hide "$WORK/screen"; echo "FAIL the change never began"; exit 1; }; sleep 0.05; done
pressed=0
while [ -e "$WORK/stack/.changing" ]; do printf '\003\034' >&7; pressed=$((pressed + 1)); sleep 0.1; done
ends || grep -aq 'Stopped. The change is in place' "$WORK/screen" || { hide "$WORK/screen"; echo "FAIL Ctrl-C ended a change half way"; exit 1; }
note_doors
check "Ctrl-C and Ctrl-\\, pressed again and again, don't end a change half way" "[ '$pressed' -gt 20 ] && ! grep -aq 'so your server is back\|DOWN' '$WORK/screen' && [ \"\$(of_env DOOR_BEFORE)\" = '$door3' ] && by_door '$door3' && by_door \"\$(of_env DOOR)\" && looks_empty"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut

# Another run that goes first between the halves of new-link --now, as the
# nightly backup may.
after_the_first_half() { # after_the_first_half <what the other run does>
    app_is_open
    # shellcheck disable=SC2086 # its options
    private new-link --now --yes $cut &
    halves=$!
    until [ -e "$WORK/stack/.changing" ]; do sleep 0.05; done
    while [ -e "$WORK/stack/.changing" ]; do sleep 0.05; done
    flock "$WORK/stack/.lock" sh -c "$1"
    app_is_closed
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

cut_off private new-link
made="$(of_env DOOR)"
after_cut new-link "" true 1 "is private: without its link"
check "the link that change made works too, and the one from before is the one there is" "[ '$made' != '$door3' ] && [ \"\$(of_env DOOR)\" = '$door3' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$made' ] && by_door '$made' && grep -q 'The new link was undone. The link from before is still the one that counts.*private new-link' '$WORK/outv'"
check "a device that has it learns the one from before by it" "[ \"\$(device 'https://$DOMAIN/$made/v1/account/door')\" = '{\"door\":\"$door3\",\"private\":true}' ] && device_opens '$made' && [ \"\$learned\" = '$door3' ]"
after_cut new-link link true 1 "^https://$DOMAIN/$door3/\$"
after_cut new-link "on --yes $cut" true 1 "is private already"
after_cut new-link off false 1 "Anyone can see"
after_cut new-link "backup --nightly" true 1 "Backup taken"
check "the commands after a nightly backup say that the new link was undone" "says_undone accounts && says_undone private && moose_here doctor | grep -q 'The new link was undone, so the link from before is still the one that counts'"
check "the backup knows of it too" "[ \"\$(backed_up MOOSE_DOOR_UNDONE)\" = true ]"
after_cut new-link new-link true 1 "The new link works now"
check "another new-link makes that one count, and shuts nobody out" "[ \"\$(of_env DOOR)\" = '$made' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$door3' ] && by_door '$door3' && by_door '$made' && ! says_undone accounts"
after_cut new-link "forget-old --yes $cut" true 0 "This ends the new link, which was undone"
check "forget-old ends the link the change made, and says which one stays" "! by_door '$made' && [ \"\$(of_env DOOR)\" = '$door3' ] && grep -q 'Only the link from before the undone change works now. If it got out: sudo .* private new-link' '$WORK/outv' && ! says_undone accounts"
app_is_open
after_cut new-link "new-link --now --yes $cut" true 0 "Only one link works now"
app_is_closed
check "new-link --now ends the one from before in one go" "! by_door '$door3' && by_door '$made' && [ \"\$(of_env DOOR)\" = '$made' ] && ! says_undone accounts"
door_never_showed

ends_well cut-off 20
