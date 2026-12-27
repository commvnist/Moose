#!/bin/sh
# A part of install-test.sh, on its own or among the others: what a server does
# with nobody there. The copies of its backups on another machine.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-care.sh

MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r1/install.sh" "$DOMAIN" > "$WORK/out" 2>&1 < /dev/null || { cat "$WORK/out"; exit 1; }
does_here auto-update off

# A backup that came by another account's hands isn't the server's own.
in_files m0 zero
does_here backup
mkdir "$WORK/away" && cp -r "$(newest)" "$WORK/away/b"
chown -R 0:0 "$WORK/away"
chmod -R go-rwx "$WORK/away"
does_here restore "$WORK/away/b" --yes
check "a backup copied by another account is put back, and the server can write files" "docker exec moose-moosed-1 cat /var/lib/moose/media/m0 | grep -qx zero && in_files m0 zero"

# Copies on another machine, for which a user of this one stands.
[ -x /usr/sbin/sshd ] || { apt-get update -q && apt-get install -y -q openssh-server; } > "$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
ssh-keygen -A >/dev/null
useradd -m -s /bin/sh "$OTHER"
mkdir -p /run/sshd
printf 'Port 2222\nPidFile %s\nPasswordAuthentication no\nUsePAM yes\nHostKey /etc/ssh/ssh_host_ed25519_key\n' "$WORK/sshd.pid" > "$WORK/sshd_config"
/usr/sbin/sshd -f "$WORK/sshd_config"
there="/home/$OTHER/kept"
in_files m1 one
does_here backup
fails_here backup-copy "$OTHER@127.0.0.1:kept" --port 2222
check "a copy that others could read isn't set up unless asked for" "grep -q 'moose backup-key' '$WORK/out' && [ ! -e '$WORK/stack/copies' ]"
for bad in 'kept' "$OTHER@127.0.0.1:" "$OTHER@127.0.0.1:../x" "-oProxyCommand=x@h:k" "$OTHER@127.0.0.1:a;b" "$OTHER@127.0.0.1:a b" "$OTHER@127.0.0.1:." "$OTHER@127.0.0.1:.ssh" "$OTHER@127.0.0.1:x/.config"; do fails_here backup-copy "$bad" --readable; done
for bad in 0 65536 '22 -oProxyCommand=x' ''; do fails_here backup-copy "$OTHER@127.0.0.1:kept" --port "$bad" --readable; grep -q -e '--port takes a number' "$WORK/out" || { cat "$WORK/out"; exit 1; }; done
# What stood in the file with the keys, without an end to its last line.
su - "$OTHER" -c 'mkdir -m 700 .ssh && printf "ssh-ed25519 AAAA mine" > .ssh/authorized_keys'
paste_line() { su - "$OTHER" -c "$(grep '^mkdir -p ~/.ssh' "$WORK/said")"; }
set_up() { does_here backup-copy "$OTHER@127.0.0.1:$1" --port 2222 --readable && cp "$WORK/out" "$WORK/said"; } # set_up <folder>
set_up "/home/$OTHER"
check "the line refuses the home folder" "paste_line | grep -q 'Not into the home folder' && ! grep -q restrict '/home/$OTHER/.ssh/authorized_keys'"
set_up kept
fails_here backup-copy now
check "until the other machine lets it in, it says so" "grep -q 'let this server in' '$WORK/out' && told copy-failed | grep -q 'Z refused\$' && [ -z \"\$(told copied)\" ]"
paste_line > "$WORK/pasted"
paste_line >> "$WORK/pasted"
check "the line for it shows the fingerprint that is to be compared, and adds itself once" "grep -qF \"\$(tail -n 1 '$WORK/pasted' | cut -d ' ' -f 2)\" '$WORK/said' && [ \"\$(grep -c '^restrict,' /home/$OTHER/.ssh/authorized_keys)\" = 1 ] && grep -qx 'ssh-ed25519 AAAA mine' '/home/$OTHER/.ssh/authorized_keys'"
does_here backup-copy now
whole_there() { (cd "$there/$1" && sha256sum -c --quiet SHA256SUMS && while read -r size f; do [ "$(stat -c %s "../files/$f")" = "$size" ] || exit 1; done < files.list); } # whole_there <backup>
check "then all backups are there, with members' files once" "for b in \$(ls '$WORK/stack/backups'); do whole_there \"\$b\" || exit 1; done && [ \"\$(cat '$there/files/m1')\" = one ] && [ -z \"\$(find '$there' -name '*.part' -o -perm /077 ! -path '$there' ! -path '$there/files')\" ] && [ -n \"\$(told copied)\" ] && [ -z \"\$(told copy-failed)\" ]"
in_files m2 two
keeps_running update
does_here backup --nightly
docker restart moose-moosed-1 >/dev/null
for i in $(seq 60); do ! curl -fsSk "https://$DOMAIN/healthz" >/dev/null 2>&1 || break; sleep 1; done
: > "$WORK/stack/asked/update"
check "each night the new one is added" "whole_there '$(basename "$(newest)")' && [ \"\$(cat '$there/files/m2')\" = two ] && doctor_says 'They were last copied to another machine on'"

# Whoever takes over this server has the key.
with_key() { ssh -F none -i "$WORK/stack/copies/key" -p 2222 -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR "$@"; }
mkdir -p "$WORK/evil/files" && echo changed > "$WORK/evil/files/m1" && ln -s "/home/$OTHER/.ssh" "$WORK/evil/way"
old="$(ls "$there" | grep 'Z$' | head -n 1)" was="$(stat -c %Y "$there/$(ls "$there" | grep 'Z$' | head -n 1)")"
mkdir "$WORK/evil/$old" && touch -d 2020-01-01 "$WORK/evil/$old"
before="$(cd "$there" && find . -type f -exec sha256sum {} + | sort)"
no_harm() {
    with_key "$OTHER@127.0.0.1" cat kept/files/m1 < /dev/null > "$WORK/got" 2>&1 || true
    ! grep -q one "$WORK/got" || return 1
    with_key -W 127.0.0.1:2222 "$OTHER@127.0.0.1" < /dev/null > "$WORK/got" 2>&1 || true
    ! grep -q SSH- "$WORK/got" || return 1
    for how in "-rt" "-rI" "-r --delete" "-rl --inplace" "-r --append" "-rl --remove-source-files --backup"; do
        timeout 20 rsync $how --timeout=5 -e "ssh -F none -i $WORK/stack/copies/key -p 2222 -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR" "$WORK/evil/" "$OTHER@127.0.0.1:kept/" >/dev/null 2>&1 || true
        mkdir -p "$WORK/evil/files" && echo changed > "$WORK/evil/files/m1"
    done
    timeout 20 rsync -r --timeout=5 -e "ssh -F none -i $WORK/stack/copies/key -p 2222 -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR" "$OTHER@127.0.0.1:kept/files/" "$WORK/pulled" >/dev/null 2>&1 || true
    [ ! -e "$WORK/pulled/m1" ] && [ ! -L "$there/way" ] && [ "$(cd "$there" && find . -type f -exec sha256sum {} + | sort)" = "$before" ] && [ "$(grep -c '^restrict,' "/home/$OTHER/.ssh/authorized_keys")" = 1 ] && [ "$(stat -c %Y "$there/$old")" = "$was" ]
}
check "the key can't read, change or delete what is there, run anything or go further" no_harm

mkdir "$WORK/back" && cp -r "$there/$(basename "$(newest)")" "$there/files" "$WORK/back"
in_files m3 three
# It lost its own files here to save room, and the copy was cut short.
back="$WORK/back/$(basename "$(newest)")"
mv "$WORK/back/files/m2" "$WORK/m2"
fails_here restore "$back" --yes
check "a copy that lacks a file isn't put back" "grep -q 'some of members. files are missing' '$WORK/out'"
mv "$WORK/m2" "$WORK/back/files/m2"
date > "$back/files-not-kept"
does_here restore "$back" --yes
check "a backup is put back from there, with members' files" "grep -q 'The backup is whole' '$WORK/out' && docker exec moose-moosed-1 cat /var/lib/moose/media/m2 | grep -qx two"

# What no server puts into a backup isn't followed.
mkdir "$WORK/beside" && echo kept > "$WORK/beside/m2" && chown -R 0:0 "$WORK/beside" && chmod 700 "$WORK/beside"
beside_is() { stat -c '%a %u %h' "$WORK/beside" "$WORK/beside/m2"; cat "$WORK/beside/m2"; }
beside="$(beside_is)"
refuses() { # refuses <why>
    fails_here restore "$odd" --yes
    grep -q "$1" "$WORK/out" && grep -q 'Nothing was changed' "$WORK/out" && [ "$(beside_is)" = "$beside" ] || { cat "$WORK/out"; return 1; }
}
odd_copy() { rm -rf "$WORK/odd" && cp -a "$WORK/back" "$WORK/odd" && odd="$WORK/odd/$(basename "$back")" && rm -f "$odd/files-not-kept"; }
odd_copy; rm -rf "$odd/files"; ln -s "$WORK/beside" "$odd/files"
check "a backup whose files aren't in it is refused" "refuses 'neither a file nor a folder'"
odd_copy; mkdir -p "$odd/files"; ln -s "$WORK/beside" "$odd/files/x"; echo '5 x/m2' >> "$odd/files.list"
check "so is one with a folder that isn't in it" "refuses 'neither a file nor a folder'"
odd_copy; ln -s "$WORK/beside" "$WORK/odd/files/x"; echo '5 x/m2' >> "$odd/files.list"
(cd "$odd" && sed -i '/ files\.list$/d' SHA256SUMS && sha256sum files.list >> SHA256SUMS)
check "and one whose files lie elsewhere than beside it" "refuses 'some of members. files are missing'"
odd_copy; chown "$OTHER" "$odd"
check "one that another account can change meanwhile is refused" "refuses 'belongs to another account'"
odd_copy; chown "$OTHER" "$WORK/odd"
check "so is one in a folder where another account can put another in its place" "refuses 'belongs to another account'"
odd_copy; chmod 777 "$WORK/odd"
check "or in one that all can write in" "refuses 'can be changed by one'"
rm -rf "$WORK/odd" "$WORK/beside"

# The lines of the guide that clear out old ones.
clear_old() {
    sed -n '/^($/,/^)$/p' docs/self-hosting.md > "$WORK/clear"
    [ -s "$WORK/clear" ] || return 1
    before="$(cd "$there" && find 2*Z files -type f | sort)"
    mkdir "$there/20200101T000000Z" && echo '4 gone' > "$there/20200101T000000Z/files.list" && echo abc > "$there/files/gone"
    # A name that reads as two, of which one isn't among the copies.
    mkdir -p "$there/precious" "$there/files/x
precious" && echo a > "$there/precious/m" && echo a > "$there/files/x
precious/m"
    (cd "$there" && sh "$WORK/clear") || return 1
    # Where no new ones came for long, or this machine can't tell the date.
    mkdir -p "$WORK/stopped/20200101T000000Z" "$WORK/stopped/files" && echo a > "$WORK/stopped/files/m" && echo '2 m' > "$WORK/stopped/20200101T000000Z/files.list"
    ! (cd "$WORK/stopped" && sh "$WORK/clear") || return 1
    printf '#!/bin/sh\n[ "$*" = +%%s ] && exec /bin/date +%%s\nexit 1\n' > "$WORK/stand-in/date" && chmod +x "$WORK/stand-in/date"
    mkdir "$WORK/stopped/20990101T000000Z"
    ! (cd "$WORK/stopped" && PATH="$WORK/stand-in:$PATH" sh "$WORK/clear") || return 1
    rm "$WORK/stand-in/date"
    [ -e "$WORK/stopped/files/m" ] && [ -e "$WORK/stopped/20200101T000000Z/files.list" ] || return 1
    [ -e "$there/precious/m" ] && rm -r "$there/precious" "$there/files/x
precious" && [ "$(cd "$there" && find 2*Z files -type f | sort)" = "$before" ]
}
check "the guide's lines delete old copies there and what only they name, and no more" clear_old

# Another set-up, or another fingerprint: what is there goes on until its owner
# has compared the two at a terminal and pressed Enter.
confirm() { # confirm <folder>
    rm -f "$WORK/typed" && mkfifo "$WORK/typed" && : > "$WORK/screen"
    MOOSE_DIR="$WORK/stack" script -qefc "exec sh '$WORK/stack/install.sh' backup-copy '$OTHER@127.0.0.1:$1' --port 2222 --readable" "$WORK/screen" < "$WORK/typed" > /dev/null 2>&1 &
    terminal=$!
    exec 7> "$WORK/typed"
    until grep -aq 'press Enter within' "$WORK/screen"; do kill -0 "$terminal" 2>/dev/null || { cat "$WORK/screen"; echo "FAIL it didn't ask"; exit 1; }; sleep 0.2; done
    tr -d '\r' < "$WORK/screen" > "$WORK/said"
    paste_line > /dev/null
    # An update isn't kept waiting by it.
    does_here backup
    echo >&7
    wait "$terminal" || { cat "$WORK/screen"; echo "FAIL backup-copy at a terminal"; exit 1; }
    exec 7>&-
}
ssh-keygen -q -t ed25519 -N '' -f "$WORK/another"
echo "[127.0.0.1]:2222 $(cut -d ' ' -f 1,2 "$WORK/another.pub")" > "$WORK/stack/copies/known"
set_up kept
check "another fingerprint than before is said" "grep -q 'show the fingerprint it had before' '$WORK/out' && grep -q 'all stays as it was: copies go on to .*:kept\.' '$WORK/out'"
fails_here backup-copy now
check "and nothing goes there until its owner has said that it's right" "told copy-failed | grep -q 'Z refused\$' && grep -q 'To set it up again: sudo moose backup-copy .*:kept --port 2222' '$WORK/out'"
confirm kept
check "then it does, with the key from before" "[ -z \"\$(told copy-failed)\" ] && [ \"\$(grep -c '^restrict,' /home/$OTHER/.ssh/authorized_keys)\" = 1 ] && [ ! -e '$WORK/stack/copies.new' ]"
set_up kept2
does_here backup-copy now
check "a set-up that isn't finished changes nothing" "grep -q 'The backups are at .*:kept,' '$WORK/out' && [ ! -e '/home/$OTHER/kept2' ]"
confirm kept2
check "another folder gets a key of its own, and the copies" "[ -d '/home/$OTHER/kept2/$(basename "$(newest)")' ] && [ \"\$(grep -c '^restrict,' /home/$OTHER/.ssh/authorized_keys)\" = 2 ]"
# The guide's way where the database is damaged.
cp -a "$WORK/stack" "$WORK/moose-before"
anew="$WORK/moose-before/backups/$(cd "$WORK/moose-before/backups" && ls -d 2*Z | tail -n 1)"
was_to="$(cat "$WORK/moose-before/copies/to")"
no_server() { (cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1) || true; rm -rf "$WORK/stack"; }
# Somebody else had that folder, and wrote into it what is no port.
printf 'who %s@127.0.0.1\nport 2222 -oProxyCommand=touch$IFS%s/ran\nfolder kept2\n' "$OTHER" "$WORK" > "$WORK/moose-before/copies/to"
no_server
MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r1/install.sh" restore "$anew" --yes --skip-dns-check > "$WORK/said" 2>&1 < /dev/null || { cat "$WORK/said"; exit 1; }
does_here auto-update off
does_here backup --nightly
check "what lay beside a backup and names no other machine isn't taken over, nor is any of it run" "grep -q 'Which one can.t be told' '$WORK/said' && [ ! -e '$WORK/stack/copies' ] && [ ! -e '$WORK/ran' ]"
mkdir "$WORK/stack/copies" && cp "$WORK/moose-before/copies/"* "$WORK/stack/copies/"
fails_here backup-copy now
check "nor where it is the server's own that was changed" "grep -q 'doesn.t name a machine, a folder there and a port' '$WORK/out' && [ ! -e '$WORK/ran' ]"
printf '%s\n' "$was_to" > "$WORK/moose-before/copies/to"
# Nor one more key by which any machine would pass for it.
cp "$WORK/moose-before/copies/known" "$WORK/known"
echo "* $(cut -d ' ' -f 1,2 "$WORK/key.pub")" >> "$WORK/moose-before/copies/known"
no_server
MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r1/install.sh" restore "$anew" --yes --skip-dns-check > "$WORK/said" 2>&1 < /dev/null || { cat "$WORK/said"; exit 1; }
check "nor where more than that one machine's key is there" "grep -q 'Which one can.t be told' '$WORK/said' && [ ! -e '$WORK/stack/copies' ]"
cp "$WORK/known" "$WORK/moose-before/copies/known"
no_server
MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r1/install.sh" restore "$anew" --yes --skip-dns-check > "$WORK/said" 2>&1 < /dev/null || { cat "$WORK/said"; exit 1; }
check "with nobody to ask, a server set up anew says where it copied to, by which fingerprint, and doesn't" "grep -qF \"\$(ssh-keygen -lf '$WORK/moose-before/copies/known' | cut -d ' ' -f 2)\" '$WORK/said' && grep -q '$OTHER@127.0.0.1:kept2 (port 2222)' '$WORK/said' && grep -q 'backup-copy $OTHER@127.0.0.1:kept2 --port 2222' '$WORK/said' && [ ! -e '$WORK/stack/copies' ]"
no_server
mkdir "$WORK/stack" && cp "$WORK/r1/install.sh" "$WORK/stack/install.sh"
at_terminal "restore '$anew' --yes --skip-dns-check"
types "are they to go there again?" yes
types "Do it now?" ""
i=0
while kill -0 "$terminal" 2>/dev/null && [ "$i" -lt 100 ]; do i=$((i + 1)); echo >&7 2>/dev/null || :; sleep 0.2; done
ends || { show_screen; echo "FAIL a restore at a terminal"; exit 1; }
rm -rf "$WORK/moose-before"
check "once its owner says yes, it goes on copying there" "grep -aq 'Backups are copied each night to .*:kept2, as before' '$WORK/screen'"
does_here auto-update off
does_here backup
does_here backup-copy now
check "and does" "[ -d '/home/$OTHER/kept2/$(basename "$(newest)")' ]"
: > "$WORK/stack/backup-recipient"
fails_here backup-copy now
check "with a key set, one that is still readable isn't sent" "grep -q 'is still readable, so it isn.t copied' '$WORK/out' && told copy-failed | grep -q 'Z other\$'"
rm "$WORK/stack/backup-recipient"

kill "$(cat "$WORK/sshd.pid")"
sleep 1
fails_here backup --nightly
check "a copy that doesn't get there leaves the backup, and is said" "told copy-failed | grep -q 'Z unreachable\$' && [ -z \"\$(told backup-failed)\" ] && doctor_says 'The last try to copy the backups to another machine, on .*, failed'"
flock "$WORK/stack/.copy-lock" sleep 8 &
sleep 1
all_wait() { fails_here uninstall; for c in "off" "now" "$OTHER@127.0.0.1:kept3 --port 2222 --readable"; do fails_here backup-copy $c; grep -q 'under way, or being set up' "$WORK/out" && [ -d "$WORK/stack/copies" ] || return 1; done; }
check "while a copy is under way nothing about copies is changed" all_wait
wait $!
# The nightly run waits for a copy without keeping others from the server.
flock "$WORK/stack/.copy-lock" sleep 25 & other=$!
sleep 1
(moose_here backup --nightly > "$WORK/nightly" 2>&1 < /dev/null) & nightly_run=$!
sleep 15
check "nor does the nightly one keep other commands waiting for it" "kill -0 $nightly_run && moose_here backup > '$WORK/out' 2>&1 < /dev/null"
wait "$other" "$nightly_run" || true # nothing answers there any more
mkdir "$WORK/stack/backups/.out"
does_here backup-copy off
check "turned off, nothing of it stays here" "[ ! -e '$WORK/stack/backups/.out' ] && [ ! -e '$WORK/stack/copies' ] && [ -z \"\$(told copy-failed)\$(told copied)\" ] && [ -d '$there/files' ]"

does_here backup-copy off
check "also when it is off already" "grep -q 'copied to another machine' '$WORK/out'"

ends_well copies 34
