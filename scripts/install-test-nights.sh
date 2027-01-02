#!/bin/sh
# Tries which version a server installs at night, and when: the parts of
# deploy/install.sh that look, wait and choose, against a page of releases of
# this test's own. Needs neither Docker nor root, and installs nothing: that
# is install-test-care.sh's.
set -eu
cd "$(dirname "$0")/.."

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; cat "$WORK/stack/.seen" 2>/dev/null; exit 1; fi; }

# The page: $WORK/page/v<version> for each release, and `latest`. A file
# `answers` in place of a release is the status the page gives for it.
mkdir -p "$WORK/page" "$WORK/bin" "$WORK/stack/good" "$WORK/stack/asked"
export PATH="$WORK/bin:$PATH" PAGE="$WORK/page"
cat > "$WORK/bin/curl" <<'EOT'
#!/bin/sh
# Options as `download` gives them: the address, then -o and the file.
while [ "$#" -gt 0 ]; do case "$1" in -o) to="$2"; shift ;; https://*) url="$1" ;; esac; shift; done
name="${url##*/}" at="${url%/*}"
echo "$url" >> "$PAGE/asked-for"
[ ! -e "$PAGE/down" ] || { echo 'curl: (7) Failed to connect to github.com port 443' >&2; exit 7; }
case "$at" in */latest/download) dir="$PAGE/$(cat "$PAGE/latest" 2>/dev/null || echo none)" ;; */download/v*) dir="$PAGE/${at##*/}" ;; *) dir="$PAGE/none" ;; esac
# Named as the newest, and not there at its own address.
case "$at" in */latest/download) ;; *) [ ! -e "$dir/hidden" ] || dir="$PAGE/none" ;; esac
said=404
[ ! -f "$dir/answers" ] || said="$(cat "$dir/answers")"
[ "$said" = 404 ] && [ ! -f "$dir/answers" ] && [ -f "$dir/$name" ] && { cp "$dir/$name" "$to"; exit 0; }
echo "curl: (22) The requested URL returned error: $said" >&2
exit 22
EOT
printf '#!/bin/sh\nexit 1\n' > "$WORK/bin/docker"
chmod +x "$WORK/bin/curl" "$WORK/bin/docker"
ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/key"
ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/other"

# Somebody types `sudo bash install.sh`, and bash reads quotes otherwise than dash.
for with in dash bash; do
    for script in deploy/*.sh scripts/install-test*.sh; do
        "$with" -n "$script" || { echo "FAIL $with can't read $script"; exit 1; }
    done
    echo "ok   $with can read the installer"
done

# All of the script but its last line, which starts it.
sed '$d' deploy/install.sh > "$WORK/install.sh"
[ "$(tail -n 1 deploy/install.sh)" = 'main "$@"' ] || { echo "FAIL deploy/install.sh no longer ends as this test expects"; exit 1; }
unset MOOSE_RELEASE MOOSE_SOURCE MOOSE_IMAGE
MOOSE_DIR="$WORK/stack"
. "$WORK/install.sh"
SIGNERS="# Needed: 1
releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$WORK/key.pub")
"
CRON="$WORK/cron-backup" ASKED_CRON="$WORK/cron-asked"
if [ -d /run/systemd/system ]; then is_nightly_on() { [ -s "$CRON" ]; }; asks_on() { [ -s "$ASKED_CRON" ]; }; fi
echo "30 3 * * * root MOOSE_DIR=$DIR sh $DIR/install.sh backup --nightly" > "$CRON"
echo "* * * * * root MOOSE_DIR=$DIR sh $DIR/install.sh asked" > "$ASKED_CRON"

put() { # put <version> [<line for RELEASE> [<signed with>]]: puts a release on the page, as the newest
    rm -rf "$PAGE/v$1"
    mkdir "$PAGE/v$1"
    printf 'Moose v%s\ncommit 0\ndate 2026-01-02\n%s' "$1" "${2:+$2
}" > "$PAGE/v$1/RELEASE"
    (cd "$PAGE/v$1" && echo "$1 ${4:-}" > install.sh && sha256sum RELEASE install.sh > SHA256SUMS)
    ssh-keygen -Y sign -q -f "${3:-$WORK/key}" -n moose-release "$PAGE/v$1/SHA256SUMS" 2>/dev/null
    echo "v$1" > "$PAGE/latest"
}
runs() { echo "$1" > "$GOOD/version"; echo "$1" > "$DIR/.newest-ran"; } # runs <version>
anew() { # anew: a server on 1.0.0 that installs at night and saw nothing yet, and an empty page
    rm -rf "$SEEN" "$TOLD" "$DIR/.held" "$PAGE"
    mkdir -p "$PAGE" "$DIR/state"
    runs 1.0.0
    printf 'MOOSE_IMAGE=moose-release:1.0.0\n' > "$DIR/.env"
    echo on > "$NIGHTLY_UPDATES"
    : > "$ASKED/backup"; : > "$ASKED/update"
}
look() { mkdir -p "$NEXT"; look_for_new; rm -rf "$NEXT"; }
# As if the last look was <seconds> ago, by this machine's uptime.
passes() { awk -v s="$1" '{ $5 -= s; $7 -= s; print }' "$SEEN" > "$SEEN.new" && mv "$SEEN.new" "$SEEN"; }
night() { [ ! -s "$SEEN" ] || passes 86400; look; }
# What is installed tonight, and what a press would have installed.
tonight() { [ -z "$LOOKED" ] || choose_version 7200 "$(longest_wait)" | cut -d ' ' -f 1; }
is_tonight() { got="$(tonight)"; [ "$got" = "$1" ] || { echo "tonight: '$got', not '$1'"; return 1; }; }
near() { [ "$1" -ge "$2" ] && [ "$1" -le $(($2 + 5)) ] || { echo "$1, not $2"; return 1; }; }
waited() { sed -n "s/^[0-9a-f]* $1 [a-z-]* \([0-9]*\) .*/\1/p" "$SEEN"; } # waited <version>

anew
for day in 1 2 3; do put "1.0.$day"; night; is_tonight "" || exit 1; done
put 1.0.4; night
check "with a release every day, the one first seen 3 days ago is installed" "is_tonight 1.0.1"
runs 1.0.1; put 1.0.5; night
check "and the next one the night after" "is_tonight 1.0.2 && ! grep -q ' 1.0.1 ' '$SEEN'"

anew
echo 'MOOSE_UPDATE_DAYS=30' >> "$DIR/.env"
for day in $(seq 30); do put "1.0.$day"; night; done
check "one whose owner waits 30 days doesn't get any before" "is_tonight ''"
put 1.0.31; night
check "and gets the first then, although one came each day" "is_tonight 1.0.1"
for wrong in 0 31 x 3.5 ''; do sed -i "s/^MOOSE_UPDATE_DAYS=.*/MOOSE_UPDATE_DAYS=$wrong/" "$DIR/.env"; [ "$(update_days)" = 3 ] || { echo "FAIL $wrong days"; exit 1; }; done

anew
put 1.1.0; look
check "a release from last week that is first seen tonight isn't installed" "is_tonight '' && [ \"\$(waited 1.1.0)\" = 0 ]"
night; night
check "nor before the third night" "is_tonight ''"
mv "$PAGE/v1.1.0" "$PAGE/kept"; night
check "one that is withdrawn is let go" "is_tonight '' && [ -z \"\$(waited 1.1.0)\" ]"
mv "$PAGE/kept" "$PAGE/v1.1.0"; night
check "and starts anew when it comes back" "is_tonight '' && [ \"\$(waited 1.1.0)\" = 0 ]"

anew
put 1.1.0; look; put 1.2.0; night; night
rm -r "$PAGE/v1.2.0"; echo v1.1.0 > "$PAGE/latest"; night
check "with the newest withdrawn, the one before it is installed" "is_tonight 1.1.0"

anew
put 1.1.0; look; night; night
for said in 403 503 429; do echo "$said" > "$PAGE/v1.1.0/answers"; before="$(waited 1.1.0)"; night; [ "$(waited 1.1.0)" = "$before" ] && is_tonight '' || { echo "FAIL $said"; exit 1; }; done
: > "$PAGE/down"; night
check "without an answer nothing is installed, and the time doesn't count" "near \"\$(waited 1.1.0)\" 172800 && is_tonight ''"
check "its owner is told since when that is so" "told no-look | grep -q Z"
since="$(told no-look)"; sleep 1; night
check "since the first time, however often it fails" "[ \"\$(told no-look)\" = '$since' ]"
rm "$PAGE/down" "$PAGE/v1.1.0/answers"; look
check "until all are answered for" "[ -z \"\$(told no-look)\" ] && [ -n \"\$(told asked)\" ]"
night
check "and then it goes on where it was" "is_tonight 1.1.0"
echo none > "$PAGE/latest"; look
check "a page that shows no release at all is said too" "told no-look | grep -q Z && is_tonight ''"

anew
put 1.1.0; look; cp -r "$PAGE/v1.1.0" "$WORK/first"; night; night
put 1.1.0 '' "$WORK/key" swapped; night
check "other files under the same version wait anew" "is_tonight '' && [ \"\$(waited 1.1.0)\" = 0 ]"
rm -r "$PAGE/v1.1.0"; cp -r "$WORK/first" "$PAGE/v1.1.0"; night
check "also the first ones, once they are back" "is_tonight '' && [ \"\$(waited 1.1.0)\" = 0 ] && [ \"\$(grep -c . '$SEEN')\" = 1 ]"
night; night
put 1.1.0 '' "$WORK/other" others; night
check "one that isn't signed as it should be is let go and not noted" "is_tonight '' && [ -z \"\$(waited 1.1.0)\" ]"

anew
put 1.1.0; look
echo x >> "$PAGE/v1.1.0/SHA256SUMS"; night
check "nor is one whose checksums were changed" "[ -z \"\$(waited 1.1.0)\" ]"

anew
put 1.1.0 'urgent yes'; look; is_tonight '' || exit 1; night
check "an urgent one is installed the night after" "is_tonight 1.1.0"
anew
put 1.1.0; look; night; put 1.1.0 'urgent yes'; night
check "one marked urgent later waits its own day from then" "is_tonight '' && night && is_tonight 1.1.0"
anew
put 1.1.0 'urgent no'; look; night
check "other words don't make one urgent" "is_tonight ''"

anew
put 1.1.0; look; put 1.2.0; look; night; night; night
tell update-failed "2026-01-01T00:00:00Z 1.2.0"
check "after one that didn't start, none before it is tried either" "is_tonight ''"
put 1.3.0; look; night; night; night
check "only a newer one" "is_tonight 1.3.0"
echo 1.4.0 > "$DIR/.newest-ran"
check "nor is one older than what ever ran here" "is_tonight ''"

# The clock.
anew
put 1.1.0
# Each from a look of its own, or the time that those before took would count too.
jumps() { # jumps <the clock's change> <uptime's change> <same start?>: the seconds that count then
    rm -f "$SEEN"; look; line="$(cat "$SEEN")"
    printf '%s\n' "$line" | awk -v c="$1" -v u="$2" -v same="$3" '{ $5 -= c; $7 -= u; if (same != "same") $6 = "0-0"; print }' > "$SEEN"
    look
    waited 1.1.0
}
check "while the machine runs, a clock set forward a year gives nothing" "near \"\$(jumps 31536000 60 same)\" 60"
check "nor does one set back take anything" "near \"\$(jumps -31536000 60 same)\" 60"
check "an uptime that goes back counts as none" "near \"\$(jumps 60 -60 same)\" 0"
check "over a start the clock counts" "near \"\$(jumps 3600 0 other)\" 3600"
check "for a day at most" "near \"\$(jumps 1790000000 0 other)\" 86400"
check "and not when it went back" "near \"\$(jumps -31536000 0 other)\" 0"

anew
put 1.1.0; look
sed -n 1p "$SEEN" > "$WORK/good-line"
{ echo 'x 9.9.9 - 999999 1 1-1 1'; sed 's/ 1\.1\.0 / 9.9.9;x /' "$WORK/good-line"; echo; sed 's/ 1\.1\.0 - 0 / 9.9.9 - 08x /' "$WORK/good-line"; } > "$SEEN"
check "lines that aren't as they should be count for nothing" "[ -z \"\$(seen_lines)\" ] && look && [ \"\$(cut -d ' ' -f 2 '$SEEN')\" = 1.1.0 ]"
check "only root reads what is noted" "[ \"\$(stat -c %a '$SEEN')\" = 600 ]"
for n in $(seq 105); do sed "s/^......../$(printf %08x "$n")/; s/ 1\.1\.0 / 2.0.$n /" "$WORK/good-line"; done > "$SEEN"
: > "$PAGE/down"; look; rm "$PAGE/down"
check "the newest 100 are kept" "[ \"\$(grep -c . '$SEEN')\" = 100 ] && ! grep -q ' 2.0.5 ' '$SEEN' && grep -q ' 2.0.105 ' '$SEEN'"

# What the owner is told, and what they can ask for.
anew
echo off > "$NIGHTLY_UPDATES"
put 1.1.0; look; tell
check "with updates off, the owner is told which version a press installs" "[ \"\$(told offer)\" = 1.1.0 ] && [ -z \"\$(told offer-due)\$(told overdue)\" ] && [ \"\$(told buttons)\" = on ]"
echo x > "$ASKED/update"
check "one first seen tonight isn't installed though they ask" "is_tonight '' && (update_at_night) && [ -s '$ASKED/update' ]"
night
check "the night after it is" "is_tonight 1.1.0"
: > "$ASKED/update"
check "and not without being asked" "[ \"\$(choose_version 7200 \"\$(longest_wait)\")\" = '' ]"
echo x > "$ASKED/update"; rm -r "$PAGE/v1.1.0"; echo none > "$PAGE/latest"; put 1.0.0; night; update_at_night
check "one that was withdrawn since isn't, and the owner is told" "[ ! -s '$ASKED/update' ] && told asked-nothing | grep -q Z && [ -z \"\$(told offer)\" ]"
echo x > "$ASKED/update"; mv "$ASKED_CRON" "$WORK/cron-off"; : > "$ASKED_CRON"; tell
check "with that turned off, asking does nothing and the app shows no buttons" "! is_asked update && [ -z \"\$(told buttons)\" ] && update_at_night && [ ! -s '$ASKED/update' ]"
mv "$WORK/cron-off" "$ASKED_CRON"
put 1.1.0; look; night; echo x > "$ASKED/update"; echo '1 Jan 2026' > "$DIR/.held"; update_at_night; tell
check "nor after a rollback" "[ ! -s '$ASKED/update' ] && [ -z \"\$(told offer)\" ] && [ \"\$(told held)\" = yes ]"
anew
put 1.1.0; look; tell
in_days() { near $(((($(date -d "$(told offer-due)" +%s) - $(date +%s)) + 43200) / 86400)) "$1"; }
check "with updates on, the owner is told when it is installed" "[ \"\$(told offer)\" = 1.1.0 ] && [ \"\$(told updates) \$(told update-days)\" = 'on 3' ] && in_days 3"
behind_for() { sed -i "s/^behind: .*/behind: $(date -u -d "@$(($(date +%s) - $1))" +%FT%TZ)/" "$TOLD"; tell; } # behind_for <seconds>
behind_for 863900
check "it isn't late before it could be installed for a week" "[ -n \"\$(told behind)\" ] && [ -z \"\$(told overdue)\" ]"
behind_for 864100
check "but from then on" "[ \"\$(told overdue)\" = yes ]"
touch "$PAGE/v1.1.0/hidden"
for n in $(seq 12); do night; done
check "a page that names a version each night and never has it is told of all the same" "[ \"\$(waited 1.1.0)\" = 0 ] && [ -z \"\$(told no-look)\" ] && is_tonight '' && [ \"\$(told overdue) \$(told newer)\" = 'yes yes' ]"
put 1.2.0; look
check "nor does the next version start that anew" "[ \"\$(told overdue)\" = yes ]"
runs 1.1.0; tell behind ""
check "but one that was installed does" "[ -n \"\$(told behind)\" ] && [ -z \"\$(told overdue)\" ]"
runs 1.2.0; tell
check "and with none newer there is nothing to tell" "[ -z \"\$(told behind)\$(told overdue)\" ]"
runs 1.1.0; tell; behind_for -864100
check "a time from a clock that was wrong counts as now" "[ \"\$(told behind)\" = \"\$(told written)\" ]"
echo off > "$NIGHTLY_UPDATES"; behind_for 864100; echo on > "$NIGHTLY_UPDATES"; tell
check "nor does the time count while updates are off" "[ -z \"\$(told overdue)\" ]"
: > "$PAGE/down"; tell no-look 2999-01-01T00:00:00Z; look; rm "$PAGE/down"
check "nor is it blind only from a time to come" "[ \"\$(told no-look | cut -c 1-4)\" -lt 2999 ]"
look
tell update-failed '2026-01-01T00:00:00Z 1.2.0'; tell
check "one that failed isn't offered any more" "[ -z \"\$(told offer)\" ]"
anew; put 1.1.0; look; tell
for n in 1 2 3; do call_puts_off 3 || { echo "FAIL night $n"; exit 1; }; done
check "calls put a version off for three nights and no more" "[ \"\$(told call-nights)\" = 3 ] && ! call_puts_off 3"
printf 'MOOSE_IMAGE=moose\n' > "$DIR/.env"; look; tell
check "a server its owner builds waits for none" "[ ! -e '$SEEN' ] && [ -z \"\$(told offer)\$(told no-look)\" ]"

# The two files the server's program can write in.
made() { rm -f "$WORK/made"; (begin() { :; }; untouched() { :; }; need_database() { :; }; drop_old_backups() { :; }; take_backup() { BACKUP=x; : > "$WORK/made"; }; asked_for > /dev/null); [ -e "$WORK/made" ]; }
# It may run one of them, so that nobody can write to it.
cp "$(command -v sleep)" "$ASKED/update"; cp "$ASKED/update" "$ASKED/backup"; chmod 700 "$ASKED/update" "$ASKED/backup"
"$ASKED/update" 60 & one=$!
"$ASKED/backup" 60 & two=$!
sleep 0.2
goes_on() { rm -f "$WORK/on"; ("$@" > /dev/null 2>&1; : > "$WORK/on"); [ -e "$WORK/on" ]; }
check "a file that is being run can't be emptied" "! (: > '$ASKED/update') 2>/dev/null && [ -s '$ASKED/update' ]"
check "and stops no night" "goes_on cut_asked && goes_on forget_asked update && goes_on update_at_night && goes_on not_installed && goes_on make_asked"
mv "$ASKED_CRON" "$WORK/cron-off"; : > "$ASKED_CRON"
check "nor with the buttons turned off" "goes_on update_at_night"
mv "$WORK/cron-off" "$ASKED_CRON"
rm -f "$DIR/.asked-backup"
check "nor a backup that was asked for, which is made once" "made && ! made"
kill "$one" "$two"; wait "$one" "$two" 2>/dev/null || :
rm -f "$DIR/.asked-backup"
head -c 3000000 /dev/zero > "$ASKED/backup"; head -c 3000000 /dev/zero > "$ASKED/update"
cut_asked
check "what was written into them is cut to a byte" "[ \"\$(stat -c %s '$ASKED/backup' '$ASKED/update' | tr '\n' ' ')\" = '1 1 ' ]"
check "a backup is made when one was asked for" "made && [ ! -s '$ASKED/backup' ]"
echo x > "$ASKED/backup"
check "not again within 6 hours, but it stays asked for" "! made && [ -s '$ASKED/backup' ]"
echo $(($(date +%s) - 21601)) > "$DIR/.asked-backup"
check "and is made then" "made && [ ! -s '$ASKED/backup' ]"
echo x > "$ASKED/backup"; echo $(($(date +%s) + 9999999)) > "$DIR/.asked-backup"
check "a time from a clock that was wrong keeps none from being made" "made"
echo x > "$ASKED/backup"; rm "$DIR/.asked-backup"
flock "$DIR/.lock" sleep 2 & sleep 0.5
check "while another command is at work it stays asked for" "! made && [ -s '$ASKED/backup' ]"
wait
check "and is made after" "made"
: > "$ASKED/backup"
check "none is made that wasn't asked for" "! made"

# How often a part is asked whether it is well, by a Docker that knows
# start_interval and by one that doesn't.
fits() { # fits <version of Docker's API> <whether Compose takes the setting>: what compose.yaml says then
    cp deploy/compose.yaml "$WORK/compose.yaml"
    (
        api="$1" knows="$2"
        docker() { case "$1" in version) echo "$api" ;; *) cat > /dev/null; [ "$knows" = yes ] ;; esac; }
        fit_docker "$WORK/compose.yaml"
    )
    sed -n '/^x-check:/,/^$/p' "$WORK/compose.yaml" | sed 1d | tr -d '\n'
}
often='  interval: 5s  timeout: 5s  retries: 20  start_period: 5m'
check "a Docker from before start_interval isn't given it, and asks often all the time" "[ \"\$(fits 1.43 yes)\" = '$often' ]"
check "nor is a Compose from before it" "[ \"\$(fits 1.44 no)\" = '$often' ]"
check "a newer one takes the file as it is" "fits 1.52 yes > /dev/null && cmp -s deploy/compose.yaml '$WORK/compose.yaml'"

# What others may have written into a log does nothing to a terminal.
check "only the text of what is logged is shown" "[ \"\$(printf 'a\\033[31mb\\033]0;title\\007\\010c\\tä\\r\\n' | last_line)\" = \"\$(printf 'ab]0;titlec\\tä')\" ]"
# A download that never ends, from a side that doesn't say how long it is.
mkdir "$WORK/endless"
printf '%s\n' '#!/bin/sh' 'while [ "$1" != -o ]; do shift; done' 'exec cat /dev/zero > "$2"' > "$WORK/endless/curl"
chmod +x "$WORK/endless/curl"
endless() {
    said="$( (PATH="$WORK/endless:$PATH"; FROM=https://a.example; download RELEASE "$WORK/endless/got" 1000000) 2>&1)" && return 1
    [ "$(stat -c %s "$WORK/endless/got")" -lt 3000000 ] && echo "$said" | grep -q RELEASE
}
check "a download that is longer than it can be is stopped" "endless"
# One that brings a little each time, and is never done. The clock runs fast.
mkdir "$WORK/slow"
cat > "$WORK/slow/curl" <<EOF
#!/bin/sh
echo "\$*" >> "$WORK/slow/asked"
while [ "\$1" != -o ]; do shift; done
echo x >> "\$2"
exit 28
EOF
cat > "$WORK/slow/date" <<EOF
#!/bin/sh
[ "\$*" = +%s ] || exec $(command -v date) "\$@"
n=\$(cat "$WORK/slow/now" 2>/dev/null || echo 1000000); echo \$((n + 100)) > "$WORK/slow/now"; echo "\$n"
EOF
printf '#!/bin/sh\n' > "$WORK/slow/sleep"
chmod +x "$WORK/slow/curl" "$WORK/slow/date" "$WORK/slow/sleep"
slow() {
    said="$( (PATH="$WORK/slow:$PATH"; FROM=https://a.example; download RELEASE "$WORK/slow/got" 1000000) 2>&1)" && return 1
    [ "$(wc -l < "$WORK/slow/asked")" -lt 10 ] && grep -q -- '--max-time' "$WORK/slow/asked" && echo "$said" | grep -q 'longer than 10 minutes'
}
check "a download that never ends, slowly, is given up" "slow"
# A certificate that wasn't renewed, long before nobody can use the server.
mkdir "$WORK/shows"
cat > "$WORK/shows/curl" <<EOF
#!/bin/sh
# Under its public name, a proxy in front may show another.
case " \$* " in *' --resolve '*) ;; *) [ ! -s "$WORK/shows/proxy" ] || { cat "$WORK/shows/proxy" >&2; exit; } ;; esac
cat "$WORK/shows/certificate" >&2
EOF
chmod +x "$WORK/shows/curl"
ends() { # ends <days since it began> <days left>: what is noted for the owner
    printf '* Server certificate:\n*  start date: %s\n*  expire date: %s\n' "$(date -u -d "-$1 days" '+%b %e %T %Y GMT')" "$(date -u -d "$2 days 1 hour" '+%b %e %T %Y GMT')" > "$WORK/shows/certificate"
    (PATH="$WORK/shows:$PATH"; tell; told certificate-ends; TLS=""; HTTPS=yes; https_now() { :; }; look_at_https a.example 2>&1)
}
renewed() {
    setting() { case "$1" in MOOSE_DOMAIN) echo a.example ;; esac; }
    ends 65 25 | grep -q 'good for 25 more days' && ! ends 65 25 | grep -q T..: || return 1
    ends 70 20 | grep -q "^$(date -u -d '20 days 1 hour' +%F)T" && ends 70 20 | grep -q '! .*ends in 20 days and should have renewed' || return 1
    # One of 45 days is renewed when 15 are left.
    ends 31 14 | grep -q 'good for 14 more days' && ends 40 5 | grep -q '✗ .*ends in 5 days and should have renewed' || return 1
    # Not seen for a while, it wasn't renewed for that. Once it was, it isn't said any more.
    (PATH="$WORK/shows:$PATH"; : > "$WORK/shows/certificate"; tell; look_if_renewed; [ -n "$(told certificate-ends)" ]) || return 1
    ends 65 25 > /dev/null; ends 70 20 > /dev/null
    (PATH="$WORK/shows:$PATH"; look_if_renewed; [ -n "$(told certificate-ends)" ]) || return 1
    printf '*  start date: %s\n*  expire date: %s\n' "$(date -u -d '-1 day' '+%b %e %T %Y GMT')" "$(date -u -d '89 days' '+%b %e %T %Y GMT')" > "$WORK/shows/certificate"
    (PATH="$WORK/shows:$PATH"; look_if_renewed; [ -z "$(told certificate-ends)" ]) || return 1
    ends 70 20 > /dev/null
    setting() { case "$1" in MOOSE_DOMAIN) echo a.example ;; MOOSE_TLS) echo internal ;; esac; }
    (PATH="$WORK/shows:$PATH"; tell; [ -z "$(told certificate-ends)" ]) || return 1
    [ -z "$(PATH="$WORK/shows:$PATH"; certificate a.example)" ]
}
check "a certificate that should have been renewed is noted and said while there is time" "(renewed)"
behind_a_proxy() {
    setting() { case "$1" in MOOSE_DOMAIN) echo a.example ;; esac; }
    ends 70 20 | grep -q 'nobody who reaches this machine directly can use' || return 1
    printf '*  start date: %s\n*  expire date: %s\n' "$(date -u -d '-10 days' '+%b %e %T %Y GMT')" "$(date -u -d '80 days' '+%b %e %T %Y GMT')" > "$WORK/shows/proxy"
    (PATH="$WORK/shows:$PATH"; look_if_renewed; [ -n "$(told certificate-ends)" ]) || return 1
    ends 100 -10 > "$WORK/shows/said"
    rm "$WORK/shows/proxy"
    grep -q '^20.*T..:' "$WORK/shows/said" && ! grep -q '✗' "$WORK/shows/said" && grep -q ' ! .*the certificate of a proxy in front.* has ended .*, nor anyone through a proxy that checks it' "$WORK/shows/said"
}
check "one that wasn't renewed is told of behind a proxy too, which may check it" "(behind_a_proxy)"
# A server whose files have another number outside its container than inside.
remapped() {
    files_folder() { echo "$WORK/remapped/volume"; }
    mkdir -p "$WORK/remapped/volume" "$WORK/remapped/b/files" && chown 0:0 "$WORK/remapped" && chmod 755 "$WORK/remapped"
    echo a > "$WORK/remapped/b/files/m" && chown 110001 "$WORK/remapped/volume" "$WORK/remapped/b/files/m"
    (check_owned "$WORK/remapped/b/files") || return 1
    chown 110002 "$WORK/remapped/b/files/m"
    said="$( (check_owned "$WORK/remapped/b/files") 2>&1)" && return 1
    echo "$said" | grep -q "sudo cp -r $WORK/remapped/b/files /root/"
}
[ "$(id -u)" != 0 ] || check "a server's own backup is its own where Docker gives its files another number" "(remapped)"

# Backups from while the clock was wrong. They are named by the time.
started="$(date -u '+%F %T UTC')"
at() { date -u -d "$started $(echo "$1" | sed 's/dayago/ days ago/')" +%Y%m%dT%H%M%SZ; }
made() { rm -rf "$DIR/backups"; for t in "$@"; do mkdir -p "$DIR/backups/$(at "$t")"; echo x > "$DIR/backups/$(at "$t")/postgres.dump"; done; }
there() { [ "$(backups | wc -l)" = "$1" ] || { backups; return 1; }; }
made '3 years' '1 day ago' '2 days ago'
later="$(at '3 years')"
check "a backup from while the clock was ahead isn't taken for the newest" "[ \"\$(backups | tail -n 1)\" = '$(at '1 day ago')' ] && [ \"\$(newest_first | tail -n 1)\" = '$later' ]"
drop_old_backups
check "it stays while there are few" "there 3"
# 7 days, and of 4 weeks those that these days leave out: 2 or 3.
# shellcheck disable=SC2046 # a time in each word
made 3years $(for n in $(seq 40); do echo "${n}dayago"; done)
drop_old_backups
check "and goes when the others are enough" "[ ! -d '$DIR/backups/$later' ] && [ \"\$(backups | tail -n 1)\" = '$(at '1 day ago')' ] && [ \"\$(backups | wc -l)\" -ge 9 ]"
made '6 years' '6 years 1 hour' '6 years 1 day' now
drop_old_backups
check "with the clock behind, a new one is the newest and no other goes for it" "there 4 && ! is_to_come \"\$(backups | tail -n 1)\""
made '6 years'
wrong() { echo "$1"; }
check "doctor says of one that is to come that the clock is wrong" "(look_at_backups; :) 2>&1 | grep -q 'a time still to come: this machine.s clock is wrong, or was'"
rm -rf "$DIR/backups"

# When, and how long.
for t in 00:00 23:59 03:30; do is_time "$t" || exit 1; done
for t in 24:00 3:30 03:60 '03:30 x' '' '*:*'; do ! is_time "$t" || { echo "FAIL time '$t'"; exit 1; }; done
echo 'MOOSE_BACKUP_TIME=05:08' >> "$DIR/.env"
if [ ! -d /run/systemd/system ]; then
    move_nightly > /dev/null
    check "the nightly backup gets another time" "[ \"\$(cat '$CRON')\" = '8 5 * * * root MOOSE_DIR=$DIR sh $DIR/install.sh backup --nightly' ] && [ \"\$(nightly_at)\" = 05:08 ]"
    : > "$CRON"; move_nightly
    check "one that is turned off stays so" "[ ! -s '$CRON' ]"
fi

sh scripts/install-test-marks.sh

echo "test of a server's nights passed"
