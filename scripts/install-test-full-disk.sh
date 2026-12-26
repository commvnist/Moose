#!/bin/sh
# A part of install-test.sh, on its own or among the others: changes on a
# full disk.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private
cut="$cut --cut-off friend.example.net"

# On a full disk, with another program that takes what room there is: a small
# one of its own under the server's folder.
mv "$WORK/stack" "$WORK/roomy" && mkdir -m 700 "$WORK/stack" && mount -t tmpfs -o size=4m,mode=700 tmpfs "$WORK/stack"
(cd "$WORK/roomy" && tar cf - --exclude=./backups --exclude=./.age .) | tar xf - -C "$WORK/stack"
does_here start
fill() {
    : > "$WORK/full"
    (while [ -e "$WORK/full" ]; do cat /dev/zero >> "$WORK/stack/filler" 2>/dev/null || true; sleep 0.01; done) &
    until [ "$(df -Pk "$WORK/stack" | awk 'NR == 2 { print $4 }')" = 0 ]; do sleep 0.05; done
}
empty() { rm -f "$WORK/full"; wait $! || true; rm -f "$WORK/stack/filler"; }
# All of them: next to one that stays, a new one gets another number.
no_moosed() { docker ps -aq --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=moosed | xargs -r docker rm -f >/dev/null 2>&1 || true; }
at_the_switch() { until [ -e "$WORK/stack/.changing" ] && [ ! -e "$WORK/stack/next/.env" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.02; done; }
same() { cmp -s "$WORK/before.env" "$WORK/stack/good/.env"; }
whole() { grep -q '^MOOSE_DOMAIN=' "$WORK/stack/.env" && [ "$(of_env DOOR)" = "$made" ] && [ "$(grep -c '^[A-Z]' "$WORK/stack/.env")" -ge "$names" ]; }
names="$(grep -c '^[A-Z]' "$WORK/stack/.env")"
# A change that doesn't run is undone.
cp "$WORK/stack/good/.env" "$WORK/before.env"
private new-link &
changing=$!
at_the_switch
made="$(of_env DOOR)"
fill
while kill -0 "$changing" 2>/dev/null; do no_moosed; sleep 0.3; done
if wait "$changing"; then echo "FAIL a change that can't be undone yet ended well"; exit 1; fi
no_moosed
note_doors
check "a change that can't be undone on a full disk leaves what it had, and says what to do" "same && whole && [ -e '$WORK/stack/.changing' ] && grep -q 'has to go back to what ran before.*Make room, then: sudo .* start' '$WORK/outv'"
if moose_here start > "$WORK/outv" 2>&1; then echo "FAIL start undid a change without room for it"; exit 1; fi
check "start says so as well, and changes nothing" "same && whole && [ -e '$WORK/stack/.changing' ] && grep -q 'The server is stopped until then. Make room, then: sudo .* start' '$WORK/outv'"
empty
does_here start
check "once there is room, start undoes it" "[ ! -e '$WORK/stack/.changing' ] && [ \"\$(of_env DOOR)\" = '$door3' ] && [ \"\$(of_env DOOR_BEFORE)\" = '$made' ] && by_door '$door3' && by_door '$made' && says_undone accounts"
# One that runs stays. The disk fills up just as good/ is made anew, which this
# mkdir waits for.
cp "$WORK/stack/good/.env" "$WORK/before.env"
mkdir "$WORK/waits"
cat > "$WORK/waits/mkdir" <<EOF
#!/bin/sh
case "\$*" in *good.part) : > "$WORK/asked"; until [ -e "$WORK/filled" ]; do sleep 0.05; done ;; esac
exec $(command -v mkdir) "\$@"
EOF
chmod +x "$WORK/waits/mkdir"
(PATH="$WORK/waits:$PATH"; private new-link) &
changing=$!
until [ -e "$WORK/asked" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.05; done
fill
: > "$WORK/filled"
wait "$changing" || true
note_doors
check "what a change that runs on a full disk leaves is whole, and it says what it couldn't keep" "same && whole && [ ! -e '$WORK/stack/.changing' ] && [ -e '$WORK/stack/good/late' ] && grep -q 'The new link works now' '$WORK/outv' && grep -q 'couldn.t be kept as what to go back to' '$WORK/outv' && by_door '$door3' && by_door '$made'"
# shellcheck disable=SC2086 # its options
no_private "another change meanwhile" "Couldn't write in .* whose disk has 0 MB free" forget-old --yes $cut
check "it leaves all as it was" "same && whole && by_door '$door3' && by_door '$made'"
empty
does_here start
check "once there is room, what runs is what to go back to" "[ ! -e '$WORK/stack/good/late' ] && cmp -s '$WORK/stack/.env' '$WORK/stack/good/.env' && [ -s '$WORK/stack/good/ran' ]"
# Where the disk fills up just after that, a change that worked still ends well.
rm "$WORK/asked" "$WORK/filled" "$WORK/waits/mkdir"
cat > "$WORK/waits/rm" <<EOF
#!/bin/sh
$(command -v rm) "\$@" || exit
case "\$*" in *.changing*.env.failed) : > "$WORK/asked"; until [ -e "$WORK/filled" ]; do sleep 0.05; done ;; esac
EOF
chmod +x "$WORK/waits/rm"
(PATH="$WORK/waits:$PATH"; moose_here set MOOSE_BOTS=true > "$WORK/outv" 2>&1 < /dev/null) &
changing=$!
until [ -e "$WORK/asked" ]; do kill -0 "$changing" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change ended before the disk was full"; exit 1; }; sleep 0.05; done
fill
: > "$WORK/filled"
status=0
wait "$changing" || status=$?
check "a change that worked ends well though the command can't be renewed" "[ '$status' = 0 ] && grep -q 'The server runs with the new value of MOOSE_BOTS' '$WORK/outv' && grep -q 'The command moose couldn.t be renewed' '$WORK/outv' && [ ! -e '$WORK/stack/moose.new' ] && [ -s '$WORK/stack/moose' ]"
empty
does_here set MOOSE_BOTS=yes
# A good/ that was left with an empty file is made anew.
: > "$WORK/stack/good/.env"
date > "$WORK/stack/.changing"
does_here start
check "settings aren't replaced by empty ones" "whole && [ ! -e '$WORK/stack/.changing' ]"
# shellcheck disable=SC2086 # its options
private forget-old --yes $cut || true
check "and the next change keeps what runs again" "cmp -s '$WORK/stack/.env' '$WORK/stack/good/.env' && ! by_door '$door3' && by_door '$made'"
door3="$made"
(cd "$WORK/stack" && tar cf - .) | tar xf - -C "$WORK/roomy"
umount "$WORK/stack" && rmdir "$WORK/stack" && mv "$WORK/roomy" "$WORK/stack"
does_here start
does_private off
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
until_out "server: friend.example.net ok"

# Nor does a full disk leave an empty file that would turn nightly backups off.
if [ ! -d /run/systemd/system ]; then
    mount -t tmpfs -o size=4k tmpfs /etc/cron.d
    cat /dev/zero > /etc/cron.d/filler 2>/dev/null || true
    does_here "$DOMAIN"
    check "without room for it, nightly backups aren't set up, which is said" "[ ! -e /etc/cron.d/moose-backup ] && grep -q 'Nightly backups couldn.t be set up here' '$WORK/outv'"
    rm /etc/cron.d/filler
    does_here "$DOMAIN"
    check "with room they are" "grep -q 'backup --nightly' /etc/cron.d/moose-backup && [ \"\$(stat -c %a /etc/cron.d/moose-backup)\" = 644 ]"
    umount /etc/cron.d
fi

door_never_showed

ends_well full-disk 14 12
