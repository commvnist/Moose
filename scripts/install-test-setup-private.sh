# What the parts about private mode share: `.` it after install-test-setup.sh.
# Other servers that this one deals with, a signed-in device, and what a
# stranger gets.
# Private mode. What a stranger gets is compared with what a plain Caddy gives
# whose site is one empty page, with the time of the one here: each path the server has a route for, and
# those of the web app and LiveKit, asked in every way.
note_door() {
    door="$(sed -n 's/^MOOSE_DOOR=//p' "$WORK/stack/.env")"
    printf '%s\n' "$door" > "$WORK/doors"
}
# Another real server, friend, which this one lists in a network, as it does a
# stand-in for an old one, old, and one that is never there, off. Between them is
# test-front, as no other has an address on the internet here.
between="$(docker network inspect bridge -f '{{(index .IPAM.Config 0).Gateway}}')"
between_stands() {
cat > "$WORK/front" <<EOF
{
	admin off
	auto_https off
}
:8095 {
	header Content-Type application/json
	respond \`{"code":"NOT_FOUND","message":"","reference":""}\` 404
}
:8096 {
	reverse_proxy https://$DOMAIN {
		header_up Host $DOMAIN
		transport http {
			tls_insecure_skip_verify
		}
	}
}
:8097 {
	reverse_proxy 127.0.0.1:8098
}
EOF
docker run -d --name test-front --network host -v "$WORK/front:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
}
peers_image() {
    # What the server says of who would be shut out is its own word, but where a file
    # has another, for counts that are hard to come by.
    printf '#!/bin/sh\n[ "$1" != private-check ] || [ ! -e /var/lib/moose/media/.out ] || exec cat /var/lib/moose/media/.out\nexec /usr/local/bin/moosed-real "$@"\n' > "$WORK/moosed"
    printf 'FROM %s\nENV MOOSE_PEER_ORIGINS="friend.example.net=http://'"$between"':8097,old.example.net=http://'"$between"':8095,off.example.net=http://'"$between"':8094"\nUSER 0\nRUN mv /usr/local/bin/moosed /usr/local/bin/moosed-real\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" | docker build --quiet -t moose:test-next -f - "$WORK" >/dev/null
}
who_is_out() { printf '%s\n' "$@" | docker exec -i "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)" sh -c 'cat > /var/lib/moose/media/.out'; }
who_is_really_out() { docker exec moose-moosed-1 rm -f /var/lib/moose/media/.out; }
says_out() { docker exec moose-moosed-1 moosed private-check 2>/dev/null | grep -qxF "$1"; } # says_out <line>
until_out() { # until_out <line>
    i=0
    until says_out "$1"; do i=$((i + 1)); [ "$i" -lt 750 ] || { echo "FAIL the server never says: $1"; docker ps -a --format '{{.Names}} {{.Status}}'; docker exec moose-moosed-1 moosed private-check; exit 1; }; sleep 0.2; done
}
private() { moose_here private "$@" > "$WORK/outv" 2>&1 < /dev/null; }
no_private() { # no_private <what> <why> <argument>...
    what="$1" why="$2"
    shift 2
    if private "$@"; then hide "$WORK/outv"; echo "FAIL $what"; exit 1; fi
    check "$what is refused" "grep -q \"$why\" '$WORK/outv' && grep -q 'Nothing was changed' '$WORK/outv'"
}
does_private() { private "$@" || { hide "$WORK/outv"; echo "FAIL private $1"; exit 1; }; }
# What the newest backup has of a setting.
backed_up() { printf '%s\n' "$other_key" | "$WORK/stack/.age/age" -d -i - "$(newest)/env.age" | sed -n "s/^$1=//p"; }
names_gone() { grep -q "^  gone.example.net isn't given the link" "$1" && ! grep -q 'To go on without\|friend.example.net' "$1"; }
names_what_stops() { grep -q '^Webhooks, bots and open invites' "$1"; }
as_seen_at() { # as_seen_at <address>: all a stranger gets there
    for how in '' '-I' '-X POST -d x=1' '-X PUT -d x=1' '-X DELETE' '-X OPTIONS -H Origin:https://a.example -H Access-Control-Request-Method:POST' '-H Accept:text/html' \
        '-H Range:bytes=0-1' '-H Range:bytes=0-1 -I' '-H If-None-Match:*' '-H If-None-Match:"x"' "-H If-None-Match:$etag" "-H If-Match:$etag" '-H If-Match:"x"' "-z $WORK/stack/page/index.html" '-z 20200101' '-H Accept-Encoding:gzip' '-X FOO' \
        '-H Cookie:__Host-way=' "-H Cookie:__Host-way=${door}0;a=b" "-H Cookie:way=$door" '--http1.1' '--http1.1 -H Connection:Upgrade -H Upgrade:websocket -H Sec-WebSocket-Version:13 -H Sec-WebSocket-Key:dGhlIHNhbXBsZSBub25jZQ=='; do
        echo "== $how"
        # shellcheck disable=SC2086 # the options of each way
        while read -r path; do
            printf 'url = "https://%s%s"\n' "$DOMAIN" "$path"
        done < "$WORK/routes" | curl -sSk -i -w '\n%{http_code} %{url}\n' --path-as-is $how --max-time 20 --resolve "$DOMAIN:443:$1" -K - 2>&1 | tr -d '\r' | grep -avi '^date:' | sort
    done
    while read -r path; do printf 'url = "http://%s%s"\n' "$DOMAIN" "$path"; done < "$WORK/routes" | curl -sS -i --path-as-is --resolve "$DOMAIN:80:$1" -K - 2>&1 | tr -d '\r' | grep -avi '^date:'
    curl -sS -i "http://$1/" 2>&1 | grep -avi '^date:'
    curl -sSk -i "https://$1/" 2>&1 | grep -avi '^date:'
}
compares() {
    printf '%s {\n\ttls internal\n\troot * /srv\n\tfile_server\n}\n' "$DOMAIN" > "$WORK/empty"
    docker run -d --name moose-test-port -v "$WORK/empty:/etc/caddy/Caddyfile:ro" -v "$WORK/stack/page:/srv:ro" "$CADDY" >/dev/null
    control="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' moose-test-port)"
    grep -oE '"/(v1|\.well-known|healthz)[^"]*"' crates/server/src/lib.rs | tr -d '"' | sed 's/{\*[a-z]*}/a\/b/g; s/{[a-z]*}/1/g' | sort -u > "$WORK/routes"
    [ "$(grep -c . "$WORK/routes")" -ge 70 ] || { echo "FAIL the server's routes weren't found in lib.rs"; exit 1; }
    printf '%s\n' / /index.html /invite /claim /join /link /move /friend /manifest.webmanifest /sw.js /favicon.svg /assets/ /assets/x.js /livekit/ /livekit/rtc /livekit/twirp/x /nosuch /enter \
        "/$(printf '%032d' 0)" "/$(printf '%032d' 0)/" "/$(printf '%032d' 0)/enter" "/$(printf '%.31s' "$door")/" "/${door}0/" "/x/$door/" \
        '/index.html?x=1' /index.html/ //index.html /./index.html /INDEX.HTML /index.html.gz /. /.. /%2e%2e/x /%00 /a%0ab /a%20b:%20c /%5cx / "/$(printf '%0300d' 0)" "/x/$(printf '%0300d' 0)/y" >> "$WORK/routes"
    i=0
    until curl -fsSk --resolve "$DOMAIN:443:$control" "https://$DOMAIN/" >/dev/null 2>&1; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "FAIL the Caddy to compare with didn't start"; exit 1; }; sleep 0.2; done
    etag="$(curl -sSk -I --resolve "$DOMAIN:443:$control" "https://$DOMAIN/" | tr -d '\r' | sed -n 's/^etag: //p')"
    as_seen_at "$control" > "$WORK/control"
    [ "$(grep -ac '^HTTP/' "$WORK/control")" -gt 1000 ] && ! grep -aq 'Failed to connect' "$WORK/control" || { echo "FAIL the Caddy to compare with didn't answer"; exit 1; }
}
looks_empty() { as_seen_at 127.0.0.1 | sed "s/127\.0\.0\.1/$control/g" > "$WORK/seen"; cmp -s "$WORK/seen" "$WORK/control"; }
by_door() { # by_door <door>: whether one leads in, as a path and as a cookie
    curl -fsk "https://$DOMAIN/$1/healthz" >/dev/null && curl -fsk -b "a=b; __Host-way=$1" "https://$DOMAIN/healthz" >/dev/null
}
stranger_gets_nothing() { [ "$(for p in / /healthz /v1/signup /livekit/; do curl -sk -w '%{http_code} ' "https://$DOMAIN$p"; done)" = '200 404 404 404 ' ]; }
page() { curl -sk -o /dev/null -D - "https://$DOMAIN$1" | tr -d '\r'; } # page <path>
# It joins by the invite, as its owner would.
friend_joins() {
    docker network create test-friends >/dev/null
    docker run -d --name test-friend-db --network test-friends -e POSTGRES_USER=moose -e POSTGRES_PASSWORD=friend "$(sed -n 's/^ *image: *\(postgres:.*\)$/\1/p' deploy/compose.yaml)" >/dev/null
    invite="$(docker exec moose-moosed-1 moosed network-invite)"
    docker run -d --name test-friend --network test-friends --restart on-failure -p 127.0.0.1:8098:8080 -e MOOSE_DOMAIN=friend.example.net -e MOOSE_DATABASE_URL=postgres://moose:friend@test-friend-db:5432/moose \
        -e MOOSE_NETWORK="$invite" -e MOOSE_PEER_ORIGINS="$DOMAIN=http://$between:8096" "$IMAGE" >/dev/null
}
friend_has() { docker exec test-friend-db psql -U moose -Atqc "SELECT door FROM doors WHERE domain = '$DOMAIN'" | grep -qxF "$1"; } # friend_has <door>
until_friend_has() { for i in $(seq 450); do ! friend_has "$1" || return 0; sleep 0.2; done; return 1; }
# Whether it gets in by what it has stored: started anew, it reads the network's
# list from this server.
friend_gets_in() {
    docker stop -t 5 test-friend >/dev/null
    docker exec test-friend-db psql -U moose -qc "DELETE FROM network_lists"
    docker start test-friend >/dev/null
    for i in $(seq 450); do [ "$(docker exec test-friend-db psql -U moose -Atqc "SELECT count(*) FROM network_lists")" != 1 ] || return 0; sleep 0.2; done
    return 1
}
# One that is only there for a conversation that a stranger brought from it.
stranger=d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a # RFC 8032's first example key
has_met_a_stranger() { query "INSERT INTO spaces (id, creator, kind, moved_from, moved_space) VALUES (1000000, '\\x$stranger', 2, 'gone.example.net', 1)" >/dev/null; }
# Makes an account that is signed in on one device, in the database, and a file
# that has curl send its session.
signs_in() { # signs_in <name> <its key, in hexadecimal>
    head -c 32 /dev/urandom > "$WORK/session"
    query "INSERT INTO identities (identity_key, document, version, recovery_key, address) VALUES ('\\x$2', '', 1, '\\x$2', '$1@$DOMAIN');
        INSERT INTO home_accounts (name, identity_key, user_handle) VALUES ('$1', '\\x$2', '$1');
        INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ('\\x$(sha256sum "$WORK/session" | cut -d ' ' -f 1)', '$1', now() + interval '1 day')" >/dev/null
    printf 'header = "Authorization: Bearer %s"\n' "$(base64 -w0 "$WORK/session" | tr '+/' '-_' | tr -d =)" > "$WORK/$1"
}
device() { curl -sk -K "$WORK/dana" "$@"; }
# What an app does at its start with the link it has: it learns the newest door,
# asks whether that leads in, and says so by the cookie it got.
device_opens() { # device_opens <door>
    learned="$(device "https://$DOMAIN/$1/v1/account/door" | sed -n 's/.*"door":"\([0-9a-f]*\)".*/\1/p')"
    [ -n "$learned" ] && rm -f "$WORK/cookies" && curl -fsk -c "$WORK/cookies" "https://$DOMAIN/$learned/enter" \
        && printf '{"door":"%s"}' "$learned" | device -f -b "$WORK/cookies" -H 'Content-Type: application/json' -d @- "https://$DOMAIN/v1/account/door" >/dev/null
}
cut="--cut-off old.example.net --cut-off off.example.net"

# From here on, nothing may show the door but what is asked for it. The
# script's own processes are those with its folder in their environment.
watches_door() {
    ( while [ -d "$WORK" ] && [ ! -e "$WORK/enough-doors" ]; do
        for seen_in in $(grep -laFf "$WORK/doors" /proc/[0-9]*/cmdline 2>/dev/null); do
            ! grep -qa 'MOOSE_DIR=' "${seen_in%cmdline}environ" 2>/dev/null || echo "$seen_in"
        done
    done > "$WORK/names" ) &
    watching=$!
}
printf ':8080, :7880 {\n\trespond "[{http.request.header.Moose-Way}]"\n}\n' > "$WORK/echo"
told() { [ "$(curl -sk --max-time 10 -H 'Moose-Way: forged' -H 'moose-way: forged' "$@")" = "[$want]" ]; } # told <curl's arguments>, with $want
echoes() {
    (cd "$WORK/stack" && docker compose stop -t 1 moosed livekit >/dev/null 2>&1)
    docker run -d --name test-echo --network moose_default --network-alias moosed --network-alias livekit -v "$WORK/echo:/etc/caddy/Caddyfile:ro" "$CADDY" >/dev/null
    want="$1"
    for i in $(seq 60); do ! told "https://$DOMAIN/$1/x" || return 0; sleep 0.5; done
    echo "FAIL the server's stand-in wasn't reached"; exit 1
}
of_env() { sed -n "s/^MOOSE_$1=//p" "$WORK/stack/.env"; } # of_env <PRIVATE, DOOR or DOOR_BEFORE>
note_doors() { { of_env DOOR; of_env DOOR_BEFORE; } | grep . >> "$WORK/doors"; }
# A change cut off half way, as by a power cut: all that runs for it is killed
# once the settings are replaced. Then each command, from the state it left.
cut_off() { # cut_off <command of moose>...
    CUT_ME=1 moose_here "$@" > "$WORK/outv" 2>&1 < /dev/null &
    cutting=$!
    until [ -e "$WORK/stack/.changing" ] && [ ! -e "$WORK/stack/next/.env" ]; do kill -0 "$cutting" 2>/dev/null || { hide "$WORK/outv"; echo "FAIL the change wasn't cut off in time"; exit 1; }; sleep 0.02; done
    for again in 1 2 3; do
        for f in $(grep -laz '^CUT_ME=1' /proc/[0-9]*/environ 2>/dev/null); do f="${f#/proc/}"; [ "${f%/environ}" = $$ ] || kill -9 "${f%/environ}" 2>/dev/null || true; done
    done
    wait "$cutting" 2>/dev/null || true
    [ -e "$WORK/stack/.changing" ] || { echo "FAIL the change ended before it was cut off"; exit 1; }
    rm -rf "$WORK/half" && mkdir "$WORK/half"
    for f in .env compose.yaml Caddyfile livekit.yaml .newest-ran .changing good; do cp -a "$WORK/stack/$f" "$WORK/half/$f"; done
    note_doors
}
cut_again() { rm -rf "$WORK/stack/good" "$WORK/stack/.shown" && cp -a "$WORK/half/." "$WORK/stack/"; }
# Whether what the settings say is what runs: which links let people in, and
# whether strangers get anything.
as_it_says() {
    [ ! -e "$WORK/stack/.changing" ] && by_door "$(of_env DOOR)" || return 1
    [ -z "$(of_env DOOR_BEFORE)" ] || by_door "$(of_env DOOR_BEFORE)" || return 1
    if [ "$(of_env PRIVATE)" = true ]; then stranger_gets_nothing; else curl -fsSk "https://$DOMAIN/healthz" >/dev/null; fi
}
# after_cut <what> <command> <private then: true or false> <other links then: 0 or 1> <what it says>
after_cut() {
    cut_again
    status=0
    case "$2" in
        backup*) moose_here backup --nightly > "$WORK/outv" 2>&1 < /dev/null || status=$? ;;
        # shellcheck disable=SC2086 # its options
        *) private $2 || status=$? ;;
    esac
    note_doors
    check "after $1 was cut off, ${2%% *} goes by what runs" "grep -q 'Back on .*, as a change was cut off half way' '$WORK/outv' && as_it_says && [ \"\$(of_env PRIVATE | sed 's/^\$/false/')\" = '$3' ] && [ \"\$(of_env DOOR_BEFORE | grep -c .)\" = '$4' ] && grep -q \"$5\" '$WORK/outv'"
}
strangers="STRANGERS CAN SEE THIS SERVER"
undone="The new link was undone. The link from before is still the one that counts"
says_undone() { moose_here "$@" > "$WORK/outv" 2>&1 || true; grep -q "$undone" "$WORK/outv"; } # says_undone <command>

# A private server as the parts after private mode's own begin with.
is_private() {
    has_server MOOSE_NETWORK_SERVERS=friend.example.net,old.example.net,off.example.net
    unset MOOSE_IMAGE
    has_met_a_stranger
    between_stands
    peers_image
    (export MOOSE_IMAGE=moose:test-next; does_here update --newest) || exit 1
    note_door
    page_time="$(stat -c '%Y %s %a' "$WORK/stack/page/index.html")"
    friend_joins
    backs_up_as_092
    gets_key
    other_key="$key"
    compares
    signs_in dana "$(printf dana | sha256sum | cut -d ' ' -f 1)"
    until_out "server: friend.example.net ok"
    until_out "server: gone.example.net untold"
    watches_door
    # shellcheck disable=SC2086 # its options
    does_private on --yes $cut
    door3="$door"
    device_opens "$door3" || { echo "FAIL a signed-in device didn't get in by the link"; exit 1; }
}
# The app that is open on that device: it learns of a new link by the one it
# has, within the minute that new-link --now gives it.
app_is_open() {
    rm -f "$WORK/app-closed"
    ( while [ -d "$WORK" ] && [ ! -e "$WORK/app-closed" ]; do
        before="$(of_env DOOR_BEFORE)"
        [ -z "$before" ] || device_opens "$before" || true
        sleep 0.5
    done ) &
    app=$!
}
app_is_closed() { touch "$WORK/app-closed" && wait "$app"; }
# What holds at the end of each of them.
door_never_showed() {
    touch "$WORK/enough-doors" && wait "$watching"
    check "the door showed in no process the script ran, nor in one that stays" "[ ! -s '$WORK/names' ] && ! ps -eo args | grep -qFf '$WORK/doors'"
    check "nor in a log, or a file but for the settings" "[ -z \"\$(grep -rlaFf '$WORK/doors' '$WORK/stack' | grep -v '/\.env\$')\" ] && ! docker compose -p moose logs --no-color 2>&1 | grep -qFf '$WORK/doors'"
    docker rm -f moose-test-port >/dev/null
}
