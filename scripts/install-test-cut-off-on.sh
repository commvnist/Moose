#!/bin/sh
# A part of install-test.sh, on its own or among the others: turning private
# mode on and ending a link, cut off.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private
cut="$cut --cut-off friend.example.net"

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

door_never_showed

ends_well cut-off-on 23
