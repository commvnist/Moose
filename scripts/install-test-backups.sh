#!/bin/sh
# A part of install-test.sh, on its own or among the others: backups,
# encrypted ones too, and a server set up again from one.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

has_server
does_here update
next_image
broken_image
unset MOOSE_IMAGE

# A backup put back: what it held is there, what came after is gone, and
# what there was is kept first. One that was damaged is refused.
echo sealed > "$WORK/file" && docker cp -q "$WORK/file" "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1):/var/lib/moose/media/kept"
note before
sleep 1 # a backup's name is its second
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" backup > "$WORK/outb" 2>&1 || { cat "$WORK/outb"; exit 1; }
backup="$(newest)"
check "a backup holds the database, files and secrets" "[ -s '$backup/postgres.dump' ] && [ -s '$backup/files/kept' ] && [ \"\$(stat -c %a '$backup/.env')\" = 600 ]"
check "a backup runs each night" "[ -e /etc/cron.d/moose-backup ] || [ -e /etc/systemd/system/moose-backup.timer ]"
note after
(cd "$WORK/stack" && docker compose exec -T moosed rm -f /var/lib/moose/media/kept)
ids="$(query "SELECT last_value FROM messages_id_seq")"
cp -a "$backup" "$WORK/damaged" && echo x >> "$WORK/damaged/postgres.dump"
if MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$WORK/damaged" --yes > "$WORK/outb2" 2>&1; then
    echo "FAIL a damaged backup was put back"; exit 1
fi
check "a damaged backup is refused" "grep -q 'is damaged' '$WORK/outb2' && [ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = after ]"
echo AGE-SECRET-KEY-PQ-1QQQQ > "$WORK/some-key"
if moose_here restore "$(basename "$backup")" --yes --key-file "$WORK/some-key" > "$WORK/outb2" 2>&1; then echo "FAIL a key was given and a backup put back that has none"; exit 1; fi
check "a backup that isn't encrypted is refused where a key is given" "grep -q \"isn't encrypted.*Nothing was changed\" '$WORK/outb2' && [ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = after ]"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3" 2>&1 || { cat "$WORK/outb3"; exit 1; }
check "a restore brings the database and files back" "[ \"\$(query \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ] && (cd '$WORK/stack' && docker compose exec -T moosed cat /var/lib/moose/media/kept) | grep -qx sealed"
check "a restore moves the encryption groups' steps on" "[ \"\$(query \"SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'\")\" = true ]"
check "it is noted from when the server was stopped, not from when the backup was loaded" "[ \"\$(query \"SELECT convert_from(value, 'UTF8')::json->>'at' FROM server_settings WHERE name = 'restored'\")\" -ge \"\$(date -u -d \"\$(basename \"\$(newest)\" | sed 's/\(....\)\(..\)\(..\)T\(..\)\(..\)\(..\)Z/\1-\2-\3 \4:\5:\6/')\" +%s)\" ]"
check "a restore moves message numbers on" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt $((ids + 16000000)) ]"
# Put in place by hand, as when it moves to another machine: only asked about.
query "ALTER TABLE server_settings RENAME TO old; CREATE TABLE server_settings (LIKE old INCLUDING ALL); INSERT INTO server_settings SELECT * FROM old; DROP TABLE old" > /dev/null
moved() { query "SELECT convert_from(value, 'UTF8')::json->>'steps_moved' FROM server_settings WHERE name = 'restored'"; }
(cd "$WORK/stack" && docker compose restart moosed >/dev/null 2>&1) && moose_here start > /dev/null
check "a database put in place by hand is asked about" "[ \"\$(moved)\" = false ] && moose_here doctor | grep -q 'moose restored yes'"
moose_here restored no > /dev/null
check "one that was only moved is left alone" "[ -z \"\$(moved)\" ] && ! moose_here doctor | grep -q 'moose restored yes'"
moose_here restored yes > "$WORK/outr" 2>&1 || { cat "$WORK/outr"; exit 1; }
check "one that went back has its groups' steps moved on" "[ \"\$(moved)\" = true ]"
first="$(query 'SELECT last_value FROM messages_id_seq')"
kept="$(newest)"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" restore "$(basename "$backup")" --yes > "$WORK/outb3b" 2>&1 || { cat "$WORK/outb3b"; exit 1; }
check "the same backup put back twice doesn't number messages alike" "[ \"\$(query 'SELECT last_value FROM messages_id_seq')\" -gt '$first' ]"
check "a restore keeps what there was" "grep -q 'To take this restore back: sudo .*moose restore $(basename "$kept")' '$WORK/outb3' && [ '$kept' != '$backup' ]"
check "healthz after a restore" "curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Members who send files and delete them again: the backups may keep a
# quarter of the 3 GB files may take, so two of these three, besides the
# newest backup's own.
media="$(docker volume inspect -f '{{.Mountpoint}}' moose_media)"
for n in 1 2 3 4; do
    fallocate -l 300M "$media/deleted$n"
    moose_here backup > "$WORK/outk" 2>&1 || { cat "$WORK/outk"; exit 1; }
    rm "$media/deleted$n"
    [ "$n" != 1 ] || oldest="$(newest)"
    sleep 1
done
check "old backups give up deleted files past their share, oldest first" "[ ! -e '$oldest/files' ] && [ -s '$oldest/postgres.dump' ] && [ \"\$(ls -d '$WORK'/stack/backups/*Z/files/deleted* | wc -l)\" = 3 ] && [ -f '$(newest)/files/deleted4' ]"
check "doctor says how much they hold" "moose_here doctor | grep -q 'Backups hold 600 MB of files that members deleted'"
moose_here restore "$(basename "$oldest")" --yes > "$WORK/outk2" 2>&1 || { cat "$WORK/outk2"; exit 1; }
check "a restore says when a backup's files weren't kept" "grep -q \"weren't kept in this backup.* 1 aren't on this server\" '$WORK/outk2' && curl -fsSk https://$DOMAIN/healthz >/dev/null"

# Encrypted backups.
cp -a "$backup" "$WORK/plain"
rm -rf "$WORK"/stack/backups/*Z

backs_up_as_092
sleep 1
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
hurt="$(newest)"
printf x >> "$hurt/postgres.dump"
sleep 1

# An update at a terminal offers a key, but waits for nobody: others get their
# turn meanwhile, and without an answer it ends well.
at_terminal update
asks "Do it now?"
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
rm -rf "$(newest)"
types "Do it now?" ""
ends || { show_screen; echo "FAIL an update failed as no key was wanted"; exit 1; }
mkdir "$WORK/stand-in"
printf '%s\n' '#!/bin/sh' 'shift 4' "exec $(command -v timeout) --foreground 2 \"\$@\"" > "$WORK/stand-in/timeout"
chmod +x "$WORK/stand-in/timeout"
# Also after a change of version, which Ctrl-C can't cut off half way.
(export MOOSE_IMAGE=moose:test-next; at_terminal update; asks "Do it now?"; printf '\003' >&7; asks "Stopped. The server runs"; ! ends) || exit 1
check "Ctrl-C leaves the question about a key after a new version" "[ \"\$(runs)\" = \"\$(docker image inspect -f '{{.Id}}' moose:test-next)\" ]"
(export PATH="$WORK/stand-in:$PATH" MOOSE_IMAGE="$IMAGE"; at_terminal update; asks "Do it now?"; asks "To do it later: "; wait "$terminal") || { show_screen; echo "FAIL an update failed as nobody answered"; exit 1; }
rm "$WORK/stand-in/timeout"
check "an update goes on where nobody answers about a key" "grep -aq 'To do it later: ' '$WORK/screen' && [ ! -e '$WORK/stack/backup-recipient' ] && [ ! -e '$WORK/stack/next' ]"

# No key without its owner showing that they have it.
if setsid -w sh -c "MOOSE_DIR='$WORK/stack' sh '$WORK/stack/install.sh' backup-key" > "$WORK/oute" 2>&1 < /dev/null; then echo "FAIL a key was set without a terminal"; exit 1; fi
check "a key takes a terminal" "grep -q 'needs a terminal' '$WORK/oute' && [ ! -e '$WORK/stack/backup-recipient' ]"
at_terminal backup-key
types "Press Enter" ""
for n in 1 2 3; do types "Paste the key back" "$bad_key"; done
if ends; then echo "FAIL a key was set that its owner doesn't have"; exit 1; fi
check "a key its owner can't give back isn't used" "grep -aq 'No key was set' '$WORK/screen' && [ ! -e '$WORK/stack/backup-recipient' ] && [ -e '$by_092/postgres.dump' ] && moose_here doctor | grep -q \"Backups aren't encrypted\""
at_terminal backup-key
types "Press Enter" ""
types "Paste the key back" "$bad_key"
key="$(shown_key)"
types "Paste the key back" "$key"
ends || { show_screen; echo "FAIL a key given back wasn't set"; exit 1; }
check "the key is shown once and not when it's pasted" "[ \"\$(grep -ac '$key' '$WORK/screen')\" = 1 ]"
key_id="$(sed -n '1s/.* //p' "$WORK/stack/backup-recipient")"
check "a key given back is used, and the older backups are encrypted" "[ ! -e '$by_092/postgres.dump' ] && [ ! -e '$by_092/.env' ] && (cd '$by_092' && sha256sum -c --quiet SHA256SUMS) && ! ls -A '$by_092' | grep -q part && moose_here doctor | grep -q 'encrypted with the key made on .*, id $key_id'"
check "a damaged one is left alone and told of" "[ -e '$hurt/postgres.dump' ] && [ ! -e '$hurt/env.age' ] && grep -aq '$(basename "$hurt") is damaged' '$WORK/screen' && moose_here doctor | grep -q '1 older backup here is still readable'"
rm -rf "$hurt"

# Nothing readable is written while a backup is made, and none is in it.
note findme-new
( while [ -d "$WORK" ] && [ ! -e "$WORK/enough" ]; do ls -A "$WORK"/stack/backups/*.part 2>/dev/null || :; ps -eo args 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; done > "$WORK/names" ) &
watching=$!
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
touch "$WORK/enough" && wait "$watching"
sealed="$(newest)"
check "no readable database, settings or key show while a backup is made" "grep -qx postgres.dump.age '$WORK/names' && ! grep -qx -e postgres.dump -e .env '$WORK/names' && ! grep -q AGE-SECRET '$WORK/names'"
db_password="$(sed -n 's/^POSTGRES_PASSWORD=//p' "$WORK/stack/.env")"
in_the_clear() { grep -rlaF -e PGDMP -e findme -e "$DOMAIN" -e "$db_password" "$1"; }
check "a copy of an encrypted backup tells nothing" "[ -n \"\$(in_the_clear '$WORK/by-092')\" ] && [ -s '$sealed/files.list' ] && ! in_the_clear '$sealed'"
opens() { printf '%s\n' "$key" | docker run --rm -i --network none -v "$WORK/stack/.age/age:/age:ro" -v "$sealed:/backup:ro" "$CADDY" /age -d -i - "/backup/$1"; }
check "age alone opens it with the key" "opens postgres.dump.age | head -c 5 | grep -qx PGDMP && opens env.age | cmp -s - '$WORK/stack/.env'"

# Encrypting cut off before the sums changed, and after.
cp -a "$WORK/by-092" "$WORK/stack/backups/20260101T000000Z"
echo cut > "$WORK/stack/backups/20260101T000000Z/postgres.dump.age"
cp -a "$by_092" "$WORK/stack/backups/20260102T000000Z"
cp -a "$WORK/by-092/postgres.dump" "$WORK/by-092/.env" "$WORK/stack/backups/20260102T000000Z"
moose_here restore 20260101T000000Z --yes > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; echo "FAIL a backup that wasn't wholly encrypted yet isn't put back"; exit 1; }
check "a backup that wasn't wholly encrypted yet is still put back" "[ \"\$(of_note)\" = findme-092 ]"
rm -rf "$WORK"/stack/backups/2026010?T000000Z
for n in 1 2; do # today's, or they would be deleted as old
    ago=$((n * 60)) # at a time that no backup made above has
    while cut="$WORK/stack/backups/$(date -u -d "$ago seconds ago" +%Y%m%dT%H%M%SZ)" && [ -e "$cut" ]; do ago=$((ago + 1)); done
    cp -a "$WORK/by-092" "$cut"
    if [ "$n" = 1 ]; then echo cut > "$cut/postgres.dump.age"; else cp -a "$by_092/." "$cut"; fi
    echo "$cut" > "$WORK/cut$n"
done
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
whole() { [ ! -e "$1/postgres.dump" ] && [ ! -e "$1/.env" ] && (cd "$1" && sha256sum -c --quiet SHA256SUMS) && printf '%s\n' "$key" | "$WORK/stack/.age/age" -d -i - "$1/postgres.dump.age" | cmp -s - "$WORK/by-092/postgres.dump"; }
check "the next backup goes on with encrypting that was cut off" "whole \"\$(cat '$WORK/cut1')\" && whole \"\$(cat '$WORK/cut2')\""

# What can go wrong as one is written: never one that is short or readable.
no_backup() { # no_backup <what> <why>
    before="$(ls "$WORK/stack/backups")"
    if (PATH="$WORK/stand-in:$PATH"; moose_here backup) > "$WORK/oute" 2>&1; then echo "FAIL a backup was made with $1"; exit 1; fi
    check "with $1 no backup is made" "grep -q \"$2\" '$WORK/oute' && [ \"\$(ls '$WORK/stack/backups')\" = '$before' ]"
}
mv "$WORK/stack/.age/age" "$WORK/age"
printf '%s\n' '#!/bin/sh' "case \"\$*\" in *-d*|--version) exec '$WORK/age' \"\$@\" ;; esac" "'$WORK/age' \"\$@\" > '$WORK/short'" "[ \"\$(stat -c %s '$WORK/short')\" -lt 20000 ] && exec cat '$WORK/short'" "head -c -20 '$WORK/short'" > "$WORK/stack/.age/age"
chmod +x "$WORK/stack/.age/age"
no_backup "an encrypted database cut short on the disk" "can't be read back"
mv "$WORK/age" "$WORK/stack/.age/age"
docker="$(command -v docker)"
printf '%s\n' '#!/bin/sh' "case \"\$*\" in *' pg_dump '*) '$docker' \"\$@\"; echo 'pg_dump: error: no room' >&2; exit 1 ;; esac" "exec '$docker' \"\$@\"" > "$WORK/stand-in/docker"
chmod +x "$WORK/stand-in/docker"
no_backup "a pg_dump that fails at its end" "Couldn't back up the database. pg_dump: error: no room"
if PATH="$WORK/stand-in:$PATH" moose_here restore "$WORK/by-092" --yes > "$WORK/oute" 2>&1; then echo "FAIL a restore began that can't keep what there was"; exit 1; fi
check "a restore that can't back up a damaged database runs on as it was, and says where the way is" "grep -q 'self-hosting.md#if-the-database-itself-is-damaged' '$WORK/oute' && grep -q 'Your server runs again as it was' '$WORK/oute' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
rm "$WORK/stand-in/docker"
cp "$WORK/stack/backup-recipient" "$WORK/recipient"
sed -i '2s/qq*/p/' "$WORK/stack/backup-recipient"
no_backup "a damaged public half" "is damaged, so backups can't be encrypted"
: > "$WORK/stack/backup-recipient"
no_backup "an empty public half" "is damaged, so backups can't be encrypted"
started="$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)"
if moose_here restore "$WORK/by-092" --yes > "$WORK/oute" 2>&1; then echo "FAIL a restore began that can't keep what there was"; exit 1; fi
check "nor is one put back, and the server isn't stopped for it" "grep -q 'is damaged, so backups can.t be encrypted.*Nothing was changed' '$WORK/oute' && [ \"\$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)\" = '$started' ]"
cp "$WORK/recipient" "$WORK/stack/backup-recipient"
rm -r "$WORK/stack/.age"
sleep 1
moose_here backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "age is taken from the server image again when it's gone" "[ -x '$WORK/stack/.age/age' ] && [ -s '$(newest)/env.age' ]"

cp "$WORK/stack/.age/age" "$WORK/age"
echo >> "$WORK/stack/.age/age"
moose_here update > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "an update brings its image's age" "cmp -s '$WORK/age' '$WORK/stack/.age/age' && [ ! -e '$WORK/stack/.age.part' ]"

# Putting one back: only with its key, and only if all of it is there.
note findme-later
stays() { # stays <what> <why> <folder> [<key>]
    printf '%s\n' "${4:-$key}" > "$WORK/keyfile"
    if moose_here restore "$3" --yes --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1; then echo "FAIL $1 was put back"; exit 1; fi
    check "$1 isn't put back" "grep -q \"$2\" '$WORK/oute' && grep -q 'Nothing was changed' '$WORK/oute' && [ \"\$(of_note)\" = findme-later ]"
}
stays "an encrypted backup with another key" "doesn't open this backup. It needs the one made on .*, id $key_id" "$sealed" "$bad_key"
cp -a "$sealed" "$WORK/flipped"
size="$(stat -c %s "$sealed/postgres.dump.age")"
printf '\377\377' | dd of="$WORK/flipped/postgres.dump.age" bs=1 seek=$((size - 40)) conv=notrunc 2>/dev/null
stays "an encrypted backup with changed bytes" "is damaged" "$WORK/flipped"
rm "$WORK/flipped/SHA256SUMS"
stays "one whose sums are gone too" "couldn't be loaded" "$WORK/flipped"
# Cut where one of age's parts ends, so each that is left is whole.
start="$(grep -abo '^--- .*' "$sealed/postgres.dump.age" | head -n 1 | awk -F: '{ print $1 + length($0) - length($1) + 16 }')"
cp "$sealed/postgres.dump.age" "$WORK/flipped/postgres.dump.age"
truncate -s $((start + (size - start - 1) / 65552 * 65552)) "$WORK/flipped/postgres.dump.age"
stays "an encrypted backup cut short" "couldn't be loaded" "$WORK/flipped"
# age says no only at its end, after PostgreSQL had all it needs.
mv "$WORK/stack/.age/age" "$WORK/age"
printf '%s\n' '#!/bin/sh' "'$WORK/age' \"\$@\" || exit" 'case "$*" in *postgres.dump.age) exit 1 ;; esac' > "$WORK/stack/.age/age"
chmod +x "$WORK/stack/.age/age"
stays "an encrypted backup age doesn't find whole" "couldn't be loaded" "$sealed"
mv "$WORK/age" "$WORK/stack/.age/age"
if setsid -w sh -c "MOOSE_DIR='$WORK/stack' sh '$WORK/stack/install.sh' restore '$sealed' --yes" > "$WORK/oute" 2>&1 < /dev/null; then echo "FAIL an encrypted backup was put back without a key"; exit 1; fi
check "without a terminal it says how to give the key" "grep -q -- '--key-file' '$WORK/oute' && [ \"\$(of_note)\" = findme-later ]"
at_terminal "restore $(basename "$sealed")"
types "Paste its key (made on" "$bad_key"
types "Paste its key (made on" "$key"
types "Type yes" yes
ends || { show_screen; echo "FAIL a backup wasn't put back with its key"; exit 1; }
check "an encrypted backup is put back with its key, which isn't shown" "[ \"\$(of_note)\" = findme-new ] && ! grep -aq '$key' '$WORK/screen' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "what there was before is kept encrypted" "[ -s '$(newest)/postgres.dump.age' ] && [ ! -e '$(newest)/postgres.dump' ]"
# The power goes while the database from before a restore is being deleted:
# PostgreSQL then has its name and nothing in it.
half_deleted() { query "CREATE DATABASE moose_before" postgres && query "UPDATE pg_database SET datconnlimit = -2 WHERE datname = 'moose_before'" postgres && date > "$WORK/stack/.loading"; }
half_deleted
date > "$WORK/stack/.changing"; date > "$WORK/stack/.restoring"
does_here start
only_one() { [ "$(query "SELECT string_agg(datname, ' ') FROM pg_database WHERE datname LIKE 'moose%'")" = moose ] && [ ! -e "$WORK/stack/.restoring" ]; }
check "a power cut at a restore's very end leaves what was restored" "[ \"\$(of_note)\" = findme-new ] && only_one && curl -fsSk https://$DOMAIN/healthz >/dev/null"
half_deleted
does_here start
check "or only a leftover, which the next command deletes" "[ \"\$(of_note)\" = findme-new ] && only_one"
if moose_here restore "$WORK/by-092" > "$WORK/oute" 2>&1 < /dev/null; then echo "FAIL a readable backup was put back without a word"; exit 1; fi
check "with a key set, a backup that isn't encrypted is asked about first" "grep -q \"This backup isn't encrypted, though this server's have been since\" '$WORK/oute' && grep -q 'needs an answer typed at a terminal' '$WORK/oute'"
moose_here restore "$WORK/by-092" --yes > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "a backup of 0.9.2 is put back without a key" "[ \"\$(of_note)\" = findme-092 ]"

# The script of 0.9.2 leaves the encrypted ones alone.
kept="$(ls "$WORK/stack/backups")"
sleep 1
MOOSE_DIR="$WORK/stack" sh "$WORK/readable.sh" backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "0.9.2's script deletes no encrypted backup" "for b in \$(echo '$kept'); do [ -s \"$WORK/stack/backups/\$b/postgres.dump.age\" ] || exit 1; done"
rm -rf "$(newest)"

printf '%s\n' "$key" > "$WORK/keyfile"
moose_here backup-key check --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
check "a key can be tried" "grep -q 'opens the newest encrypted backup' '$WORK/oute'"
at_terminal "backup-key new"
types "Press Enter" ""
other_key="$(shown_key)"
types "Paste the key back" "$other_key"
ends || { show_screen; echo "FAIL no other key was set"; exit 1; }
if moose_here backup-key check --key-file "$WORK/keyfile" > "$WORK/oute" 2>&1; then echo "FAIL the old key opens a new backup"; exit 1; fi
check "another key is used at once, and the older backups keep theirs" "[ '$key' != '$other_key' ] && grep -aq 'open only with the key of then' '$WORK/screen' && [ \"\$(cat '$(newest)/key')\" = \"\$(sed -n '1s/^# //p' '$WORK/stack/backup-recipient')\" ] && [ \"\$(sed 's/.* //' '$sealed/key')\" = '$key_id' ]"
check "no key is in the server's folder" "! grep -rqaF -e '$key' -e '$other_key' '$WORK/stack' '$WORK/names'"
backup="$WORK/plain"

check "the key over where accounts signed in from is in no backup" "[ -s \"\$(docker volume inspect -f '{{.Mountpoint}}' moose_media)/.places-key.part\" ] && [ -z \"\$(find '$WORK/stack/backups' -name '.places-key*')\" ]"
# The server set up again from a backup, as on a new machine.
cp -a "$backup" "$WORK/copy"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" update > "$WORK/outb4" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "a server whose database is gone doesn't start empty" "grep -q 'would start empty' '$WORK/outb4' && ! docker volume inspect moose_postgres >/dev/null 2>&1"
# Nor without the copy of what ran well.
rm -rf "$WORK/stack/good"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$DOMAIN" > "$WORK/outb4b" 2>&1 && { echo "FAIL a server without its database started"; exit 1; }
check "nor does one that only its backups tell of" "grep -q 'would start empty' '$WORK/outb4b' && ! docker volume inspect moose_postgres >/dev/null 2>&1"
# A backup from before 0.8.0 names its server by another setting.
cp -a "$backup" "$WORK/copy-old"
rm -f "$WORK/copy-old/SHA256SUMS"
sed -i 's/^MOOSE_/OLDNAME_/' "$WORK/copy-old/.env"
MOOSE_DIR="$WORK/new" sh deploy/install.sh restore "$WORK/copy-old" > "$WORK/outb4c" 2>&1 && { echo "FAIL a backup from before 0.8.0 was accepted"; exit 1; }
check "a backup from 0.7.0 or earlier is refused in plain words" "grep -q 'is from 0.7.0 or earlier' '$WORK/outb4c' && [ ! -e '$WORK/new/.env' ] && ! docker volume inspect moose_postgres >/dev/null 2>&1"
rm -rf "$WORK/stack"
# A backup whose settings of private mode can't be right starts nothing.
cp -a "$WORK/copy" "$WORK/copy-wrong"
echo 'MOOSE_DOOR_BEFORE=.*' >> "$WORK/copy-wrong/.env"
(cd "$WORK/copy-wrong" && sed -i '/ .env$/d' SHA256SUMS && sha256sum .env >> SHA256SUMS)
if (export MOOSE_IMAGE="$IMAGE"; new_here deploy/install.sh restore "$WORK/copy-wrong" --yes); then echo "FAIL a restore took any MOOSE_DOOR_BEFORE"; exit 1; fi
check "a restore refuses a MOOSE_DOOR_BEFORE that can't be one" "grep -q 'MOOSE_DOOR_BEFORE in .env' '$WORK/outv' && [ -z \"\$(docker ps -q --filter name=moose)\" ]"
gone
# Settings for Docker itself stay behind, however they are written.
cp -a "$WORK/copy" "$WORK/copy-docker"
printf '%s\n' 'MOOSE_X="1" COMPOSE_FILE=compose.yaml:other.yaml' ' export COMPOSE_PROFILES=x' >> "$WORK/copy-docker/.env"
(cd "$WORK/copy-docker" && sed -i '/ .env$/d' SHA256SUMS && sha256sum .env >> SHA256SUMS)
if new_here deploy/install.sh restore "$WORK/copy-docker"; then echo "FAIL a readable backup from elsewhere was put back without a word"; exit 1; fi
check "a readable backup from elsewhere is asked about first" "grep -q 'nothing shows who wrote it' '$WORK/outv' && [ ! -e '$WORK/new/.env' ]"
# With the clock behind, numbers given after an earlier restore could come again.
# One dated later than now stands for that, and so does what was left here.
mkdir "$WORK/later"
cp -a "$WORK/copy-docker" "$WORK/later/20990101T000000Z"
if new_here deploy/install.sh restore "$WORK/later/20990101T000000Z" --yes; then echo "FAIL a backup from a time to come was put back without a word"; exit 1; fi
check "a backup dated later than now isn't put back where no database is, and what to do is said" "grep -q 'this backup is from 1 Jan 2099.*still to come.*timedatectl set-ntp true.*date -u -s .*--wrong-date.*curl -fLO https://.*/install.sh' '$WORK/outv' && [ ! -e '$WORK/new/.env' ] && ! docker volume inspect moose_postgres >/dev/null 2>&1"
mkdir -p "$WORK/new/backups"
cp -a "$WORK/later/20990101T000000Z" "$WORK/new/backups/"
cp -a "$WORK/copy" "$WORK/new/backups/$(basename "$backup")"
if new_here deploy/install.sh restore "$WORK/copy-docker" --yes; then echo "FAIL a backup was put back though a later one is here"; exit 1; fi
check "nor is any where another one here is" "grep -q 'the backup 20990101T000000Z here is from 1 Jan 2099' '$WORK/outv' && [ ! -e '$WORK/new/.env' ]"
rm -rf "$WORK/new/backups"
cp "$WORK/copy/.env" "$WORK/new/.env"
touch -d '2099-01-01 00:00:00 UTC' "$WORK/new/.env"
if new_here deploy/install.sh restore "$WORK/copy-docker" --yes; then echo "FAIL a backup was put back though the settings are later"; exit 1; fi
check "nor where the settings here are" "grep -q 'the settings here, .*, are from 1 Jan 2099' '$WORK/outv' && ! docker volume inspect moose_postgres >/dev/null 2>&1"
rm -f "$WORK/new/.env"
(export MOOSE_IMAGE="$IMAGE"; new_here deploy/install.sh restore "$WORK/later/20990101T000000Z" --yes --wrong-date) || { hide "$WORK/outv"; exit 1; }
check "where its owner says that the date is wrong it is, and the numbers don't go by it" "[ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8')::json->>'backup' IS NULL FROM server_settings WHERE name = 'restored'\")\" = t ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "settings for Docker itself aren't taken from a backup" "! grep -q COMPOSE_ '$WORK/new/.env' && grep -q 'settings for Docker itself' '$WORK/outv'"
gone
cp -a "$WORK/copy" "$WORK/copy-named"
sed -i 's/^MOOSE_DOMAIN=.*/MOOSE_DOMAIN=not_a_name/' "$WORK/copy-named/.env"
(cd "$WORK/copy-named" && sed -i '/ .env$/d' SHA256SUMS && sha256sum .env >> SHA256SUMS)
if new_here deploy/install.sh restore "$WORK/copy-named" --yes; then echo "FAIL a backup with no name for a server was put back"; exit 1; fi
check "a backup that names no domain is refused" "grep -q 'MOOSE_DOMAIN isn.t a domain name' '$WORK/outv'"
# A restored server that doesn't start leaves the backup's data in place.
if MOOSE_IMAGE=moose:test-broken MOOSE_DIR="$WORK/new" setsid -w sh deploy/install.sh restore "$WORK/copy" --yes > "$WORK/outb5a" 2>&1 < /dev/null; then
    echo "FAIL a restored server that doesn't start reported success"; exit 1
fi
check "a restored server that doesn't start says how to go on" "grep -q 'To go on from here' '$WORK/outb5a' && [ \"\$(docker exec moose-postgres-1 psql -U moose -Atqc \"SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'\")\" = before ]"
MOOSE_IMAGE="$IMAGE" MOOSE_DIR="$WORK/new" sh "$WORK/new/install.sh" "$DOMAIN" > "$WORK/outb5" 2>&1 || { cat "$WORK/outb5"; exit 1; }
check "a restore asks nothing about private mode, but says that strangers will see the server" "grep -q 'strangers will see it' '$WORK/outb5a' && grep -q 'sudo .* private on' '$WORK/outb5a'"
check "a new machine gets the server back" "(cd '$WORK/new' && docker compose exec -T moosed cat /var/lib/moose/media/kept) | grep -qx sealed && curl -fsSk https://$DOMAIN/healthz >/dev/null"

ends_well backups 68
