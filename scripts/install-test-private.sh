#!/bin/sh
# A part of install-test.sh, on its own or among the others: private mode,
# its links, and who gets in by them.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-private.sh

has_server
between_stands
peers_image
(export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
unset MOOSE_IMAGE
note_door
backs_up_as_092
gets_key
other_key="$key"
# Made anew, as the server starts.
rm "$WORK/stack/page/index.html"
does_here start
page_time="$(stat -c '%Y %s %a' "$WORK/stack/page/index.html")"
check "the empty page has a time as any file has, which isn't when it was made" "[ '${page_time#* }' = '0 644' ] && [ '${page_time%% *}' -ge 1672531200 ] && [ '${page_time%% *}' -lt 1735689600 ]"
sed -n '/^make_page() {/,/^}/p' deploy/install.sh > "$WORK/make-page"
page_of() { rm -rf "$WORK/other" && mkdir "$WORK/other" && (DIR="$WORK/other" LOG=/dev/null; setting() { echo "$1$secret"; }; . "$WORK/make-page"; make_page) && stat -c %Y "$WORK/other/page/index.html"; }
check "another server's has another" "[ -n \"\$(secret=1 page_of)\" ] && [ \"\$(secret=1; page_of)\" = \"\$(secret=1; page_of)\" ] && [ \"\$(secret=1; page_of)\" != \"\$(secret=2; page_of)\" ]"
compares
# Over HTTP/3, by a Caddy that asks in it: at 8092 the one to compare with, at
# 8093 the server.
for asked in "8092 $control" "8093 127.0.0.1"; do
    printf ':%s {\n\treverse_proxy https://%s {\n\t\theader_up Host %s\n\t\ttransport http {\n\t\t\tversions 3\n\t\t\ttls_insecure_skip_verify\n\t\t\ttls_server_name %s\n\t\t}\n\t}\n}\n' "${asked% *}" "${asked#* }" "$DOMAIN" "$DOMAIN"
done > "$WORK/h3"
sed -i '1i {\n\tadmin off\n\tauto_https off\n}' "$WORK/h3"
docker run -d --name test-h3 --network host -v "$WORK/h3:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
i=0
until curl -fsS http://127.0.0.1:8092/ >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "FAIL the Caddy that asks over HTTP/3 didn't start"; exit 1; }; sleep 0.2; done
by_h3() { # by_h3 <port>
    for how in '' '-I' '-X POST -d x=1' '-X FOO' '-H Range:bytes=0-1' '-H If-None-Match:*' "-H If-None-Match:$etag" '-z 20200101' "-z $WORK/stack/page/index.html"; do
        echo "== $how"
        # shellcheck disable=SC2086 # the options of each way
        while read -r path; do printf 'url = "http://127.0.0.1:%s%s"\n' "$1" "$path"; done < "$WORK/routes" \
            | curl -sS -i -w '\n%{http_code} %{url}\n' --path-as-is $how --max-time 20 -K - 2>&1 | tr -d '\r' | sed "s/127.0.0.1:$1/(here)/g" | grep -avi '^date:' | sort
    done
}
by_h3 8092 > "$WORK/control3"
[ "$(grep -aci '^via: 3' "$WORK/control3")" -gt 500 ] || { echo "FAIL the Caddy to compare with wasn't asked over HTTP/3"; head -30 "$WORK/control3"; exit 1; }
looks_empty_by_h3() { by_h3 8093 > "$WORK/seen3"; cmp -s "$WORK/seen3" "$WORK/control3"; }

check "a server has a door, and isn't private unless its owner says so" "echo '$door' | grep -qx '[0-9a-f]\{32\}' && ! grep -q '^MOOSE_PRIVATE=true' '$WORK/stack/.env' && ! looks_empty && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "its door leads in all the same, so that apps can learn it" "by_door '$door'"
who_is_out "not yet"
no_private "private mode while the server can't say who is shut out" "couldn't say who would be shut out" on --yes
who_is_really_out
does_here set MOOSE_NETWORK_SERVERS=friend.example.net,old.example.net,off.example.net
friend_joins
until_out "server: friend.example.net ok"
until_out "server: old.example.net old"
has_met_a_stranger
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && does_here start
until_out "server: gone.example.net untold"
signs_in dana "$(printf dana | sha256sum | cut -d ' ' -f 1)"
check "the server counts a signed-in device that hasn't used the link" "says_out 'devices: 1'"
no_private "private mode with servers that can't get in" "To go on without them: sudo .* private on --cut-off off.example.net --cut-off old.example.net" on --yes
no_private "private mode with one of them left" "To go on without it: sudo .* private on --cut-off old.example.net --cut-off off.example.net" on --yes --cut-off old.example.net
no_private "cutting off a server that isn't there" "doesn't deal with old.example" on --yes --cut-off old.example
who_is_out "devices: 0" "server: friend.example.net unopened"
no_private "private mode with a server whose conversation nobody here has opened" "To go on without it: sudo .* private on --cut-off friend.example.net" on --yes
check "it says what to do about it" "grep -q 'Nobody here has opened the conversation shared with friend.example.net since the update' '$WORK/outv' && grep -q 'Have them open Moose once' '$WORK/outv'"
no_private "private mode without it, and without an answer" "answer typed at a terminal, or --yes" on --cut-off friend.example.net
who_is_out "devices: 1" "elsewhere: 0" "webhooks: 2" "invites: 1" "server: friend.example.net ok"
no_private "private mode without an answer" "answer typed at a terminal, or --yes" on
check "it says first who would be shut out" "grep -q 'Signed-in device that .*: 1\$' '$WORK/outv' && grep -q 'Webhooks that .*: 2\$' '$WORK/outv' && ! grep -q 'Members' '$WORK/outv'"
who_is_out "devices: 1" "elsewhere: 2" "webhooks: 0" "something new: 5" "server: friend.example.net ok" "server: gone.example.net untold" "other"
no_private "private mode with a word from the server that this script doesn't know" "answer typed at a terminal, or --yes" on
check "it says whose app hasn't used the link, wherever they are at home" "grep -q 'Members whose app hasn.t come through the link yet (some may be on the devices above): 2\$' '$WORK/outv' && ! grep -q 'other servers\|new: 5' '$WORK/outv'"
check "a server that isn't given the link is named, and holds nothing up" "names_gone '$WORK/outv'"
if moose_here set MOOSE_PRIVATE=true > "$WORK/outv" 2>&1; then echo "FAIL private mode was set without a word"; exit 1; fi
check "private mode isn't a setting like others" "grep -q 'moose private' '$WORK/outv'"
at_terminal "private on"
types "Turn it on? Type yes:" no
if ends; then echo "FAIL private mode went on without a yes"; exit 1; fi
check "private mode takes a yes" "! looks_empty"
who_is_really_out

watches_door
# Two of one day long ago, of which the nightly backup would keep the newer.
cp -a "$WORK/by-092" "$WORK/stack/backups/20260103T000000Z"
cp -a "$WORK/by-092" "$WORK/stack/backups/20260103T010000Z"
kept="$(ls "$WORK/stack/backups")"
sleep 1
# shellcheck disable=SC2086 # its options
does_private on --yes $cut
check "a server that nobody has set up yet has a new link for that, by its own address" "grep -Eq 'https://$DOMAIN/$(of_env DOOR)/claim#[a-z2-9]{32}\$' '$WORK/outv'"
check "private mode gives its link" "grep -qx '    https://$DOMAIN/$door/' '$WORK/outv'"
check "the newest backup knows of private mode at once, and none goes for it" "[ \"\$(backed_up MOOSE_PRIVATE)\" = true ] && [ \"\$(ls '$WORK/stack/backups' | sed '\$d')\" = '$kept' ]"
rm -rf "$WORK"/stack/backups/20260103T0?0000Z
check "a stranger gets what a plain Caddy with an empty page gives, at every path" looks_empty
check "over HTTP/3 too" looks_empty_by_h3
check "what strangers ask for is in no log" "! (cd '$WORK/stack' && docker compose logs --no-color caddy 2>&1) | grep -q 'index.html\|/nosuch\|0000000000'"
check "the door leads in" "by_door '$door'"
check "a signed-in device gets nothing without the link, and in by it" "[ -z \"\$(device https://$DOMAIN/v1/account/door)\" ] && says_out 'devices: 1' && device_opens '$door' && says_out 'devices: 0'"
check "another server gets in as before" "says_out 'server: friend.example.net ok' && friend_has '$door' && friend_gets_in"
check "a page behind the door leaves the cookie and goes on without it" "page /$door/join?server=a.example > '$WORK/page' && grep -qx 'HTTP/2 303 ' '$WORK/page' && grep -qx 'location: /join?server=a.example' '$WORK/page' && grep -qx 'referrer-policy: no-referrer' '$WORK/page' && grep -qx 'cache-control: no-store' '$WORK/page' && grep -qx 'set-cookie: __Host-way=$door; Path=/; Secure; SameSite=Lax; Max-Age=34560000' '$WORK/page' && page /$door | grep -qx 'location: /'"
check "an app can ask whether its door still leads in" "page /$door/enter > '$WORK/page' && grep -qx 'HTTP/2 204 ' '$WORK/page' && grep -qx 'access-control-allow-origin: \*' '$WORK/page' && grep -q '^set-cookie: __Host-way=$door;' '$WORK/page'"
gateway() { curl -sk -o /dev/null -w '%{http_code}' --http1.1 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' --max-time 3 "$@" | grep -q 101; }
check "connections and calls go through it" "gateway 'https://$DOMAIN/$door/v1/gateway' && gateway -b '__Host-way=$door' 'https://$DOMAIN/v1/gateway' && curl -fsSk 'https://$DOMAIN/$door/livekit/' >/dev/null"
check "doctor says that the server is private, and not its door" "moose_here doctor > '$WORK/outv' && grep -q 'Private mode is on: strangers get an empty page' '$WORK/outv' && ! grep -qF '$door' '$WORK/outv'"
# Paused, they would leave whoever's request reached them without an answer.
(cd "$WORK/stack" && docker compose pause moosed livekit >/dev/null 2>&1)
check "nothing a stranger asks reaches the server or LiveKit" "! curl -sk -o /dev/null --max-time 2 -b '__Host-way=$door' https://$DOMAIN/healthz && looks_empty"
(cd "$WORK/stack" && docker compose unpause moosed livekit >/dev/null 2>&1)
(cd "$WORK/stack" && docker compose stop -t 1 moosed livekit >/dev/null 2>&1)
check "a stranger gets the same while the server is down" looks_empty
check "someone with the door gets the waiting page, which doesn't name it" "curl -sk -b '__Host-way=$door' -H 'Accept: text/html' 'https://$DOMAIN/' > '$WORK/page' && grep -q 'Back in a moment</h1>' '$WORK/page' && curl -sk -H 'Accept: text/html' 'https://$DOMAIN/$door/x' >> '$WORK/page' && [ \"\$(grep -c 'Back in a moment</h1>' '$WORK/page')\" = 2 ] && ! grep -qF '$door' '$WORK/page'"
moose_here start > "$WORK/outv" 2>&1 & starting=$!
while kill -0 "$starting" 2>/dev/null; do curl -sk -w ' %{http_code}\n' "https://$DOMAIN/healthz"; sleep 0.2; done > "$WORK/while"
wait "$starting" || { hide "$WORK/outv"; exit 1; }
check "a stranger gets the same while it starts" "[ -z \"\$(grep -vx ' 404' '$WORK/while')\" ] && looks_empty"
# Rules that let strangers in, as a proxy in front would.
(cd "$WORK/stack" && sed 's/import gate_{$MOOSE_PRIVATE}/import gate_false/' Caddyfile | docker compose exec -T caddy caddy reload --config - --adapter caddyfile >/dev/null 2>&1)
if moose_here doctor > "$WORK/outv" 2>&1; then echo "FAIL doctor finds nothing wrong where strangers get in"; exit 1; fi
check "doctor notices a stranger who gets in" "grep -q '✗ Private mode is on, but a stranger can see this server' '$WORK/outv' && ! looks_empty"
(export MOOSE_PRIVATE=false MOOSE_DOOR=0; does_here start) || exit 1
check "start puts the rules back, whatever the shell it runs in has set" "looks_empty && by_door '$door'"

# An update asks nothing and leaves private mode and the door as they were.
sleep 1
setsid -w sh -c "MOOSE_DIR='$WORK/stack' MOOSE_IMAGE='$IMAGE' sh '$WORK/stack/install.sh' update" > "$WORK/outv" 2>&1 < /dev/null || { hide "$WORK/outv"; exit 1; }
check "an update leaves a private server private" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' '$IMAGE')\" ] && looks_empty && by_door '$door'"
(export MOOSE_IMAGE=moose:test-next; does_here update) || exit 1
hidden="$(newest)"
# Another link beside it, for a backup that has both.
does_private new-link
door2="$(of_env DOOR)"
printf '%s\n' "$door2" >> "$WORK/doors"
both="$(newest)"
until_friend_has "$door2" || { echo "FAIL the other server wasn't told the new link"; exit 1; }
door_never_showed

# An encrypted backup of a private server, alone on a machine that has nothing
# else: it is private there too, and a link ended since is said to work again.
cp "$WORK/stack/backup-recipient" "$WORK/recipient2"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
cp -a "$hidden" "$WORK/usb"
cp -a "$both" "$WORK/usb-both"
rm -rf "$WORK/stack"
printf '%s\n' "$other_key" > "$WORK/keyfile2"
echo on > "$WORK/usb/.auto-update"
(export MOOSE_IMAGE=moose:test-next; new_here deploy/install.sh restore "$WORK/usb" --key-file "$WORK/keyfile2") || { hide "$WORK/outv"; exit 1; }
check "a private server is private on a new machine, and its link is said" "[ ! -e '$WORK/usb/.env' ] && stranger_gets_nothing && by_door '$door' && grep -qx '    https://$DOMAIN/$door/' '$WORK/outv'"
check "the empty page's time is the one it had there" "[ \"\$(stat -c %Y '$WORK/new/page/index.html')\" = '${page_time%% *}' ]"
check "it goes on installing new versions at night" "[ \"\$(cat '$WORK/new/.auto-update')\" = on ]"
check "its data is there, and its backups go on being encrypted" "[ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = findme-092 ] && cmp -s '$WORK/recipient2' '$WORK/new/backup-recipient'"
until_out "server: friend.example.net ok"
# What this server noted of the other is from the backup: only its next hello
# brings that one the link.
check "the device and the other server get in by the link that came back" "device_opens '$door' && says_out 'devices: 0' && until_friend_has '$door' && friend_gets_in"
check "it says how to end a link that was ended after the backup" "grep -q 'you ended .*works again' '$WORK/outv' && grep -q 'sudo .* private new-link --now\$' '$WORK/outv' && ! grep -q 'private forget-old' '$WORK/outv'"
gone
# One made while two links worked. --visible changes nothing.
(export MOOSE_IMAGE=moose:test-next; new_here deploy/install.sh restore "$WORK/usb-both" --visible --key-file "$WORK/keyfile2") || { hide "$WORK/outv"; exit 1; }
who_is_really_out
check "where two links came back, it says how to end the older" "stranger_gets_nothing && by_door '$door' && by_door '$door2' && grep -q 'you ended .*works again' '$WORK/outv' && grep -q 'sudo .* private forget-old\$' '$WORK/outv' && ! grep -q 'new-link --now' '$WORK/outv'"
until_out "server: friend.example.net ok"
# shellcheck disable=SC2086 # its options
new_here "$WORK/new/install.sh" private forget-old --yes $cut || { hide "$WORK/outv"; exit 1; }
check "and that ends it" "! by_door '$door' && by_door '$door2' && until_friend_has '$door2'"
gone
docker rm -fv test-front test-friend test-friend-db >/dev/null
docker network rm test-friends >/dev/null

ends_well private 49
