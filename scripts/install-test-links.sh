#!/bin/sh
# A part of install-test.sh, on its own or among the others: the links of a
# private server: another one, who is told it, and the end of the old one.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

is_private

# A community's first signed changes, made for this test with keys nobody kept:
# founded by owner@$DOMAIN, then eve banned, then that ban lifted.
eve=161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a037
community() { # community <0, 1 or 2>
    row="$(sed -n "$(($1 + 1))p" <<EOF
305e9a134244b3fc449130376db9b4bdfc454a35fa6a62074229b7d7804715fb 0a98031a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322080cae2d00652ed020a045465737412e4020a9f020a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada43212440a2083b2ecdd8eb2933d77cc9051ab034543f5fc6e9664e5707ff25792343fe7e18a122030f7b204e4aaa5b10f181c609f2a742813607220002dde2b919427de7ccd52031a156f776e657240636861742e6d6f6f73652e746573742292010a4e0a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada43212206c566102b98f7ae25c944fb6f727d4f0690b19d1430d5ac090d0f5ff05df70a1180122064c6170746f701240e059089e7ce6883f9c5efc40c5c3a0f741d54700851c6dbd71d946891ee4f7a3b6ecdb468034ef1d0d8c70f8cedd53c79feb4171c00ab67f7f0bb5c6b715f60730013a07536f6d656f6e651240768b660dd4825ef885096cfafdfbfeae631f8cd5c19ada28d06c58d43c5de0c8a6a3c1e0a06ee844c027e524f1fa3714b2e97e6c15279e6ff176d57aa2a7000c124096572ee973a3e389af875beb0d367696985c6e881bef4e5afc1f1ce60806de2c97b8eab80b7c7cff9c89b025daf67282fd38f98a2620850ab2fd9ac0a3ef1f02
e4e1d5b125f5c17128fe11f06af3d1af8e8c90b719ca42ebc2086f4615359916 0a7108011220305e9a134244b3fc449130376db9b4bdfc454a35fa6a62074229b7d7804715fb1a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322081cae2d006ea01220a20161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a0371240b4b67ec328c088136b1ac4208c588db2d812659981806a9f32d2d2343f51621e98c72f39952a838ca1163edf7bba2f94b8ea23869421aa122730d7406c823304
9e256228c8cd26b52756c48fe45a6cd9cde724ae5280f69b3ddf2ba0d8f22c31 0a7108021220e4e1d5b125f5c17128fe11f06af3d1af8e8c90b719ca42ebc2086f46153599161a205bfec5384384d99524105ef7c4c08d5d27f1989b044165e6116bcbcac0ada4322082cae2d006f201220a20161388a6cc7883d3c77fc91816b9a2ad1c90d287ebb9d10e9d724ebaaa28a0371240a039df4a1ca1d0236b9b8104b18163babeb0f0193da9719d36f28d32db5c33343304c5254f40fa993633e523c99f106853a3819abc88b333dead16d6d0f3d007
EOF
    )"
    query "INSERT INTO governance_log (sequence, hash, entry) VALUES ($1, '\\x${row%% *}', '\\x${row#* }')" >/dev/null
}

# Another link, beside the one there is.
# Eve has an account here, and is banned from the community.
signs_in eve "$eve"
community 0 && community 1
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "banned: 1"
eve() { curl -sk -K "$WORK/eve" "$@"; }
does_private new-link
check "it names a server that isn't given the link" "names_gone '$WORK/outv'"
check "it says that who is banned won't get the new link" "grep -q 'Banned account that won.t get the new link, .*: 1\$' '$WORK/outv'"
door2="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$door2" >> "$WORK/doors"
check "another link works beside the old one, and each keeps to itself" "[ '$door' != '$door2' ] && by_door '$door' && by_door '$door2' && looks_empty && ! page /$door/enter | grep -qF '$door2'"
check "it says what will stop with the old one, and is in the newest backup" "names_what_stops '$WORK/outv' && ! grep -q 'nobody is locked out' '$WORK/outv' && [ \"\$(backed_up MOOSE_DOOR)\" = '$door2' ] && [ \"\$(backed_up MOOSE_DOOR_BEFORE)\" = '$door' ]"

# Which door a request came through, the server hears from Caddy alone. In its
# place, and LiveKit's, is one that answers with what it was told.
until_out "server: friend.example.net ok"
echoes "$door2"
for given in "$door" "$door2"; do
    want="$given"
    check "the server is told which door a request came through" "told 'https://$DOMAIN/$given/x' && told -X POST -d x=1 'https://$DOMAIN/$given/v1/x' && told -b '__Host-way=$door2' 'https://$DOMAIN/$given/x' && told -H 'Connection: Upgrade' -H 'Upgrade: websocket' --http1.1 'https://$DOMAIN/$given/v1/gateway' && told -H 'Moose-Way: $door2' 'https://$DOMAIN/$given/x'"
    want=""
    check "what a request says of that itself never reaches it" "told -b '__Host-way=$given' 'https://$DOMAIN/x' && told -b '__Host-way=$given' -H 'Moose-Way: $door2' 'https://$DOMAIN/v1/x' && told -b '__Host-way=$given' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' 'https://$DOMAIN/v1/gateway'"
    check "nor does LiveKit hear of it" "told 'https://$DOMAIN/$given/livekit/x' && told -b '__Host-way=$given' 'https://$DOMAIN/livekit/x'"
done
docker rm -f test-echo >/dev/null
sleep 1
curl -sk -o /dev/null -H 'Moose-Way: forged' "https://$DOMAIN/$door2/v1/x"
curl -sk -o /dev/null -H 'Moose-Way: forged' -b "__Host-way=$door2" "https://$DOMAIN/v1/x"
check "a log of requests that failed has nothing of it" "(cd '$WORK/stack' && docker compose logs --no-color caddy) > '$WORK/caddy.log' 2>&1 && [ \"\$(tail -n 5 '$WORK/caddy.log' | grep -c '\"level\":\"debug\"\|\"level\":\"error\"')\" -ge 2 ] && ! grep -qi -e moose-way -e forged '$WORK/caddy.log' && ! grep -qFf '$WORK/doors' '$WORK/caddy.log'"
does_here start
no_private "a third link" "there can't be three" new-link
no_private "ending the old link before each server has the new one" "To go on without them: sudo .* private forget-old --cut-off off.example.net --cut-off old.example.net" forget-old --yes
check "it names those that don't, and why" "grep -q 'old.example.net runs a version' '$WORK/outv' && grep -q \"off.example.net hasn't answered\" '$WORK/outv' && ! grep -q friend '$WORK/outv'"
# A copy of a conversation that the community's owner is in, which a stranger
# brought here and nobody opened.
query "INSERT INTO spaces (id, creator, kind, moved_from, moved_space) VALUES (1000001, '\\x$stranger', 0, 'far.example.net', 1);
    INSERT INTO governance_log (space, sequence, hash, entry) SELECT 1000001, 0, hash, entry FROM governance_log WHERE space = 0 AND sequence = 0" >/dev/null
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "server: far.example.net unopened"
no_private "ending the old link while nobody here has opened what a server shares" "To go on without them: sudo .* --cut-off far.example.net --cut-off off.example.net --cut-off old.example.net" forget-old --yes
check "it says who can help" "grep -q 'Nobody here has opened the conversation shared with far.example.net since the update' '$WORK/outv' && grep -q 'far.example.net, leave it out with --cut-off far.example.net\$' '$WORK/outv'"
query "DELETE FROM governance_log WHERE space = 1000001; DELETE FROM spaces WHERE id = 1000001" >/dev/null
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
(export MOOSE_IMAGE=moose:test-next; does_here update) || exit 1
check "both still work after an update" "by_door '$door' && by_door '$door2'"
until_out "server: friend.example.net ok"
at_terminal "private forget-old $cut"
types "End the other link? Type yes:" no
if ends; then echo "FAIL a link was ended without a yes"; exit 1; fi
sed '/End the other link/,$d' "$WORK/screen" > "$WORK/outv"
check "what stops with the old link is said before the question" "names_what_stops '$WORK/outv' && grep -q 'Signed-in device yet to use that link.*: 1' '$WORK/outv' && by_door '$door'"
check "a signed-in device learns of the new link by the one it has" "device_opens '$door' && says_out 'devices: 0'"
check "someone banned doesn't, and gets in by the old one until it ends" "[ \"\$(eve https://$DOMAIN/$door/v1/account/door)\" = '{\"door\":null,\"private\":true}' ]"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut
check "it names a server that isn't given the link, which holds nothing up" "names_gone '$WORK/outv'"
check "forget-old says so of who is banned too, and of a member who hasn't come through the new link" "grep -q 'Banned account that won.t get that link: 1\$' '$WORK/outv' && grep -q 'Member whose app hasn.t come through that link yet: 1\$' '$WORK/outv'"
check "the old link ends when its owner says so" "! by_door '$door' && by_door '$door2' && looks_empty"
check "the device and the other server get in by the new one" "device_opens '$door2' && friend_has '$door2' && friend_gets_in"
check "who is banned gets nothing then" "[ -z \"\$(eve https://$DOMAIN/$door/v1/account/door)\" ]"
community 2
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "banned: 0"
check "once the ban is lifted, they are told the new link again" "[ \"\$(eve https://$DOMAIN/$door2/v1/account/door)\" = '{\"door\":\"$door2\",\"private\":true}' ]"
query "DELETE FROM account_sessions WHERE name = 'eve'"
check "the newest backup has only the new one" "[ \"\$(backed_up MOOSE_DOOR)\" = '$door2' ] && [ -z \"\$(backed_up MOOSE_DOOR_BEFORE)\" ]"
no_private "ending a link at once without an answer" "answer typed at a terminal, or --yes" new-link --now
# With the other server off, it stays until that is back or its owner goes on
# without it.
docker stop -t 5 test-friend >/dev/null
# shellcheck disable=SC2086 # its options
if private new-link --now --yes $cut; then echo "FAIL a link was ended that a server needs"; exit 1; fi
newer="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$newer" >> "$WORK/doors"
check "a link isn't ended at once while a server is off, which is named" "grep -q \"friend.example.net hasn't answered\" '$WORK/outv' && grep -q 'private forget-old .*--cut-off friend.example.net. Both links work' '$WORK/outv' && by_door '$door2' && by_door '$newer'"
docker start test-friend >/dev/null
until_out "server: friend.example.net ok"
# shellcheck disable=SC2086 # its options
does_private forget-old --yes $cut
check "back again, it learns the new link and gets in once the old one ended" "! by_door '$door2' && friend_has '$newer' && friend_gets_in"
docker stop -t 5 test-friend >/dev/null
# shellcheck disable=SC2086 # its options
does_private new-link --now --yes $cut --cut-off friend.example.net
door3="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
printf '%s\n' "$door3" >> "$WORK/doors"
# The app on the signed-in device never came back, and held nothing up.
check "a link can be replaced at once" "grep -q 'Signed-in device yet to use that link.*: 1' '$WORK/outv' && ! by_door '$newer' && by_door '$door3'"
docker start test-friend >/dev/null
until_out "server: friend.example.net ok"
check "a server that was off meanwhile and left out is told of the new link too" "friend_has '$door3' && friend_gets_in"
check "that says what stops too, and is in the newest backup" "names_what_stops '$WORK/outv' && [ \"\$(backed_up MOOSE_DOOR)\" = '$door3' ] && [ -z \"\$(backed_up MOOSE_DOOR_BEFORE)\" ]"

door_never_showed

ends_well links 35
