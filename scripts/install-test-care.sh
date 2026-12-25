#!/bin/sh
# Installs Moose on this machine, as install-test.sh does and under the same
# conditions, and tries what a server does with nobody there: whether it is
# whole after a power cut, and what its nights are like.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

# The server runs signed releases, and MOOSE_RELEASE stands for the page they are on.
unset MOOSE_SOURCE MOOSE_IMAGE MOOSE_PULL
ready_to_release
release "$WORK/r1" 99.1.0 "$WORK/key" "$WORK/key"
export MOOSE_RELEASE="$WORK/r1"
# The page releases are on, for a server that names none: page/v<version>.
mkdir "$WORK/page" "$WORK/page-bin"
cat > "$WORK/page-bin/curl" <<EOF
#!/bin/sh
case "\$*" in *https://github.com/commvnist/Moose/releases/*) ;; *) exec "$(command -v curl)" "\$@" ;; esac
while [ "\$#" -gt 0 ]; do case "\$1" in -o) to="\$2"; shift ;; https://*) url="\$1" ;; esac; shift; done
at="\${url%/*}"
case "\$at" in */latest/download) at="\$(cat "$WORK/page/latest")" ;; *) at="\${at##*/}" ;; esac
[ ! -f "$WORK/page/\$at/\${url##*/}" ] || exec cp "$WORK/page/\$at/\${url##*/}" "\$to"
echo 'curl: (22) The requested URL returned error: 404' >&2
exit 22
EOF
chmod +x "$WORK/page-bin/curl"
offer() { ln -sfn "$1" "$WORK/page/v$2" && echo "v$2" > "$WORK/page/latest"; } # offer <release> <version>

moose_here() { MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$@"; }
does_here() { moose_here "$@" > "$WORK/out" 2>&1 < /dev/null || { cat "$WORK/out"; echo "FAIL moose $1"; exit 1; }; }
doctor_says() { moose_here doctor > "$WORK/out" 2>&1 < /dev/null || true; grep -q "$1" "$WORK/out" || { cat "$WORK/out"; return 1; }; } # doctor_says <pattern>
of_env() { sed -n "s/^MOOSE_$1=//p" "${2:-$WORK/stack}/.env"; } # of_env <setting without MOOSE_> [<folder>]
newest() { ls -d "$WORK/stack/backups"/*Z | tail -n 1; }
docker="$(command -v docker)"
mkdir "$WORK/stand-in"

# The server's folder is on a disk of its own, on which nothing is written for
# 10 minutes but what a program insists on. So a copy of that disk is what a
# power cut leaves. `flushes` does what a database beside it does all the time:
# it has the disk note all new names, but not what other files hold.
truncate -s 3G "$WORK/disk"
mkfs.ext4 -q -F "$WORK/disk"
in_use() { mkdir -p "$WORK/stack" && mount -o loop,commit=600,noauto_da_alloc "$1" "$WORK/stack"; } # in_use <disk>
flushes() { date > "$WORK/stack/flushed" && sync "$WORK/stack/flushed"; }
# Looks at what a power cut would leave now, in $WORK/after.
lose_power() {
    umount "$WORK/after" 2>/dev/null || true
    cp --sparse=always "$WORK/disk" "$WORK/disk-after"
    mkdir -p "$WORK/after"
    mount -o loop "$WORK/disk-after" "$WORK/after"
}
in_use "$WORK/disk"
rmdir "$WORK/stack/lost+found"

echo "127.0.0.1 $DOMAIN" >> /etc/hosts
# Before anyone sets up a name for it.
mkdir "$WORK/arm"
printf '#!/bin/sh\necho aarch64\n' > "$WORK/arm/uname"
chmod +x "$WORK/arm/uname"
no_arm() { ! PATH="$WORK/arm:$PATH" MOOSE_DIR="$WORK/none" sh "$WORK/r1/install.sh" not-there.moose.test > "$WORK/out" 2>&1 && grep -q 'this machine has another kind: aarch64' "$WORK/out" && [ ! -e "$WORK/none" ] || { cat "$WORK/out"; return 1; }; }
check "a machine with an ARM processor is refused before its name in DNS is looked at" no_arm

offer "$WORK/r1" 99.1.0
(unset MOOSE_RELEASE; PATH="$WORK/page-bin:$PATH" MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r1/install.sh" "$DOMAIN" > "$WORK/out" 2>&1 < /dev/null) || { cat "$WORK/out"; exit 1; }
flushes
lose_power
same_as_here() { for f in "$@"; do [ -s "$WORK/stack/$f" ] && cmp -s "$WORK/stack/$f" "$WORK/after/$f" || { echo "$f isn't on the disk"; return 1; }; done; }
check "after an install, a power cut leaves all the server runs from" "same_as_here .env compose.yaml Caddyfile livekit.yaml install.sh after-restore.sql good/.env good/image good/compose.yaml"

check "a new server installs new versions at night, says so, and how to turn it off" "grep -qx on '$WORK/stack/.auto-update' && grep -q 'New versions are installed at night, 3 days after' '$WORK/out' && grep -q 'auto-update off' '$WORK/out'"
does_here auto-update off

does_here backup
lose_power
backup="$(basename "$(newest)")"
check "a backup that is done is on the disk" "(cd '$WORK/after/backups/$backup' && sha256sum -c --quiet SHA256SUMS) && [ -d '$WORK/after/backups/$backup/files' ]"

does_here set MOOSE_BOTS=yes
lose_power
check "so is a setting that was changed, and nothing says it is still being changed" "same_as_here .env good/.env && [ \"\$(of_env BOTS '$WORK/after')\" = yes ] && [ ! -e '$WORK/after/.changing' ]"

# The power goes in the middle of a change: its files are in place, and nothing
# runs from them yet.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *' up '*) [ ! -e "$WORK/stack/.changing" ] || { echo \$\$ > "$WORK/asked"; exec sleep 1000; } ;; esac
exec "$docker" "\$@"
EOF
chmod +x "$WORK/stand-in/docker"
# What there was goes from the machine, and the disk is what the cut left.
power_cut_in() { # power_cut_in <command of moose>...
    rm -f "$WORK/asked"
    PATH="$WORK/stand-in:$PATH" MOOSE_DIR="$WORK/stack" setsid sh "$WORK/stack/install.sh" "$@" > "$WORK/out" 2>&1 < /dev/null &
    cutting=$!
    until [ -s "$WORK/asked" ]; do kill -0 "$cutting" 2>/dev/null || { cat "$WORK/out"; echo "FAIL the change ended before the power cut"; exit 1; }; sleep 0.05; done
    flushes
    lose_power
    kill -KILL "-$cutting" "$(cat "$WORK/asked")"
    wait "$cutting" 2>/dev/null || :
}
cp "$WORK/stack/.env" "$WORK/env"
power_cut_in set MOOSE_BOTS=no
check "a power cut in a change leaves both whole, and says that it wasn't done" "[ -s '$WORK/after/.changing' ] && same_as_here .env && [ \"\$(of_env BOTS '$WORK/after')\" = no ] && cmp -s '$WORK/env' '$WORK/after/good/.env'"

# The machine starts again with what is on that disk, while something else has
# the server's lock, and runs what the installer set up for that.
does_power_come_back() {
    docker ps -q --filter label=com.docker.compose.project=moose | xargs docker kill >/dev/null
    umount "$WORK/after"
    umount "$WORK/stack"
    mv "$WORK/disk-after" "$WORK/disk"
    in_use "$WORK/disk"
    flock "$WORK/stack/.lock" sleep 3 &
    sleep 1
    if [ -d /run/systemd/system ]; then systemctl start moose-recover.service
    else sh -c "$(sed -n 's/^@reboot root //p' /etc/cron.d/moose-recover)"; fi
}
runs_with() { [ "$(of_env BOTS)" = "$1" ] && docker exec moose-moosed-1 env | grep -qx "MOOSE_BOTS=$1" && curl -fsSk "https://$DOMAIN/healthz" >/dev/null; } # runs_with <value of MOOSE_BOTS>
check "once the machine is back, the server goes back by itself to what ran" "does_power_come_back && runs_with yes && [ ! -e '$WORK/stack/.changing' ]"
started="$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)"
moose_here start --at-boot
check "with nothing to undo, it leaves the server alone" "[ \"\$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)\" = '$started' ]"
recovers() { [ -e /etc/cron.d/moose-recover ] || [ -e /etc/systemd/system/moose-recover.service ]; }
rm -f /etc/cron.d/moose-recover /etc/systemd/system/moose-recover.service
[ ! -d /run/systemd/system ] || systemctl daemon-reload
check "doctor misses that" "doctor_says \"the server won't go back by itself\""
does_here update
check "an update sets it up, and doctor has nothing to say of it" "recovers && grep -q 'Set up going back by itself after a power cut' '$WORK/out' && ! doctor_says \"won't go back by itself\" >/dev/null"

# What the server is told for its owner, as its container has it.
told() { docker exec moose-moosed-1 cat /var/lib/moose/host/state | sed -n "s/^$1: //p"; } # told <name>
check "the server hears from the machine when the last backup was and what runs" "[ \"\$(docker exec moose-moosed-1 head -n 1 /var/lib/moose/host/state)\" = 'format: 1' ] && [ \"\$(told runs)\" = 99.1.0 ] && [ \"\$(told newer)\" = no ] && [ \"\$(told backup | tr -d ':-')\" = '$(basename "$(newest)")' ] && [ \$((\$(date +%s) - \$(date -d \"\$(told written)\" +%s))) -lt 60 ]"
check "it can't change that" "! docker exec -u 0 moose-moosed-1 sh -c 'echo x > /var/lib/moose/host/state' 2>/dev/null"
# What it can ask the machine for, as whoever took over its program would try.
in_asked() { docker exec moose-moosed-1 sh -c "cd /var/lib/moose/asked && $1" >/dev/null 2>&1; }
check "it has two files to ask in, and can make, rename or delete none" "[ \"\$(cd '$WORK/stack' && stat -c '%n %a %u' asked asked/* | tr '\n' ' ')\" = 'asked 755 0 asked/backup 600 10001 asked/update 600 10001 ' ] && ! in_asked 'echo x > other' && ! in_asked 'ln -s /etc/passwd new' && ! in_asked 'mv backup b' && ! in_asked 'rm -f backup' && ! in_asked 'ln -sf /etc/passwd backup' && in_asked 'echo x > backup' && [ \"\$(told buttons)\" = on ]"
minute() { # what the machine does each minute
    if [ -d /run/systemd/system ]; then systemctl start moose-asked.service; else sh -c "$(sed -n 's/^\* \* \* \* \* root //p' /etc/cron.d/moose-asked)"; fi
}
before="$(newest)"
sleep 1
minute
check "asked for a backup, the machine makes one" "[ '$before' != \"\$(newest)\" ] && [ ! -s '$WORK/stack/asked/backup' ] && [ -e '$WORK/stack/backups/'*Z/.auto-update ]"
before="$(newest)"
in_asked 'i=0; while [ $i -lt 200 ]; do echo "\$(reboot) ; rm -rf / $i" >> backup; echo x >> update; i=$((i+1)); done; head -c 10000000 /dev/zero >> update'
minute; minute
check "asked over and over, it makes no other for 6 hours and keeps none of what was written" "[ '$before' = \"\$(newest)\" ] && [ \"\$(stat -c %s '$WORK/stack/asked/backup' '$WORK/stack/asked/update' | tr '\n' ' ')\" = '1 1 ' ]"
: > "$WORK/stack/asked/backup"; : > "$WORK/stack/asked/update"
power_cut_in set MOOSE_BOTS=no
does_power_come_back
check "it hears that a change was undone, and doctor says so" "[ -n \"\$(told undone)\" ] && doctor_says 'A change was cut off and then undone, on '"
does_here set MOOSE_BOTS=no
check "no more once a change worked" "[ -z \"\$(told undone)\" ]"
release "$WORK/r2" 99.2.0 "$WORK/key" "$WORK/key"
cp -r "$WORK/r2" "$WORK/forged" && sed -i 's/99.2.0/99.9.9/' "$WORK/forged/RELEASE"
MOOSE_RELEASE="$WORK/forged" does_here backup --nightly
check "a version that isn't as signed isn't told of, and the backup is made" "[ \"\$(told newest)\" = 99.1.0 ] && [ -z \"\$(told backup-failed)\" ]"
MOOSE_RELEASE="$WORK/r2" does_here backup --nightly
check "each night it learns which version is the newest, and changes nothing" "[ \"\$(told newest) \$(told newest-date) \$(told newer) \$(told runs)\" = '99.2.0 2026-01-02 yes 99.1.0' ] && [ ! -e '$WORK/stack/next' ]"
check "doctor names it" "doctor_says 'It runs version .*, and 99.2.0 is out, since 2 Jan 2026'"
fill() {
    fallocate -l "$(df --output=avail -B1 "$WORK/stack" | tail -n 1)" "$WORK/stack/filler" 2>/dev/null || true
    cat /dev/zero >> "$WORK/stack/filler" 2>/dev/null || true
}
fails_here() { if moose_here "$@" > "$WORK/out" 2>&1 < /dev/null; then cat "$WORK/out"; echo "FAIL moose $1 should have failed"; exit 1; fi; }
last="$(told backup)"
echo damaged > "$WORK/stack/backup-recipient"
fails_here backup --nightly
check "it hears that a backup failed, and why, in a word" "[ \"\$(told backup)\" = '$last' ] && told backup-failed | grep -q '^20.*Z key-damaged\$' && [ \"\$(told newest)\" = 99.2.0 ]"
rm "$WORK/stack/backup-recipient"
fill
fails_here backup --nightly
check "also with the disk full to the last byte" "[ \"\$(df --output=avail '$WORK/stack' | tail -n 1 | tr -d ' ')\" = 0 ] && told backup-failed | grep -q 'Z disk-full\$' && [ \"\$(told disk-free-mb)\" = 0 ] && [ \"\$(told disk-used-percent)\" = 100 ]"
check "doctor says so too" "doctor_says 'The last try to back up, on .*, failed, as the disk is full'"
rm "$WORK/stack/filler"
sleep 1
(PATH="$WORK/stand-in:$PATH"; does_here backup) || exit 1
check "no more once a backup was made, by whatever command" "[ -z \"\$(told backup-failed)\" ] && [ \"\$(told backup)\" != '$last' ]"
check "it says no name, address or path" "! grep -q -e '$DOMAIN' -e / -e '[0-9]\\.[0-9]*\\.[0-9]*\\.[0-9]' '$WORK/stack/state/state' && [ \"\$(stat -c '%s %a' '$WORK/stack/state/state')\" = '4096 644' ]"

# A full disk, and a backup asked for: nothing is made, and the owner hears why.
rm -f "$WORK/stack/.asked-backup"
fill
in_asked 'echo x > backup' || true
echo x 1<> "$WORK/stack/asked/backup" 2>/dev/null || true
before="$(newest)"
minute || true
check "with the disk full, asking for a backup makes none and harms nothing" "[ '$before' = \"\$(newest)\" ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
rm "$WORK/stack/filler"
: > "$WORK/stack/asked/backup"; rm -f "$WORK/stack/.asked-backup"
does_here backup

# A full disk is when somebody needs the commands most.
MOOSE_RELEASE="$WORK/r2" does_here update
: > "$WORK/stack/last.log"
fill
does_here start
check "with the disk full, start starts it and says so" "grep -q 'The server runs' '$WORK/out'"
says_no_room() { for c in "update" "rollback" "private on --yes" "set MOOSE_BOTS=yes"; do fails_here $c; grep -q "Couldn't write in .*, whose disk has 0 MB free\. Nothing was changed" "$WORK/out" || { cat "$WORK/out"; return 1; }; done; }
check "what can't be done then stops and says that the disk is full" "says_no_room"
# Where Docker's data is on that disk too, it can't look into a container.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case " \$* " in *' exec '* | *' --force-recreate '*) echo 'OCI runtime exec failed: write /tmp/runc-process1: no space left on device' >&2; exit 126 ;; esac
exec "$docker" "\$@"
EOF
full_all_over() (
    PATH="$WORK/stand-in:$PATH"
    fails_here start && grep -q 'The server runs, but its disk is full' "$WORK/out" || { cat "$WORK/out"; return 1; }
    fails_here private on --yes && grep -q 'The disk is full, which is likely why' "$WORK/out" || { cat "$WORK/out"; return 1; }
    doctor_says 'With the disk full, nothing else can be told'
)
check "so do start, private and doctor where Docker's data is on that disk too" "full_all_over"
rm "$WORK/stack/filler"

# The machine's disk was put back to what it was 5 days ago, or it was off.
away() {
    sed -i "s/^written: .*/written: $(date -u -d '-5 days' +%FT%TZ)/" "$WORK/stack/state/state"
    does_here backup
}
# It has run for longer than that.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *State.StartedAt*) date -u -d '-9 days' +%FT%TZ; exit ;; esac
exec "$docker" "\$@"
EOF
(PATH="$WORK/stand-in:$PATH"; away) || exit 1
check "a server that ran all the time isn't asked whether it went back in time" "[ -z \"\$(told gap)\" ]"
away
check "one whose machine was off, or put back to an earlier state, is" "told gap | grep -q \"^\$(date -u -d '-5 days' +%F)T.*Z \$(date -u +%F)T.*Z\$\" && doctor_says 'Nothing ran on this machine from .* to '"
does_here backup
check "until its owner says which" "[ -n \"\$(told gap)\" ]"
does_here restored no
check "that it was only off" "[ -z \"\$(told gap)\" ] && ! doctor_says 'Nothing ran on this machine' > /dev/null"
away
does_here restored yes
check "or that its disk went back" "[ -z \"\$(told gap)\" ] && grep -q 'set the channels. encryption up again' '$WORK/out'"

if [ -d /run/systemd/system ]; then nightly="/etc/systemd/system/moose-backup.timer /etc/systemd/system/moose-backup.service"; else nightly=/etc/cron.d/moose-backup; fi
check "doctor has nothing to say of nightly backups that are on" "! doctor_says \"isn't backed up each night\" > /dev/null"
: > "${nightly%% *}"
check "doctor says so when they are off, and how to turn them on" "doctor_says \"It isn't backed up each night\" && grep -qF 'sudo rm -f $nightly && sudo ' '$WORK/out'"
away
check "without them, a while without a backup isn't taken for a disk that went back" "[ -z \"\$(told gap)\" ]"
does_here auto-update on
check "and turning on night updates says that they need them" "grep -q 'That comes after the nightly backup, and there is none' '$WORK/out'"
does_here auto-update off
rm -f $nightly
MOOSE_RELEASE="$WORK/r2" does_here update
check "which does" "! doctor_says \"isn't backed up each night\" > /dev/null"
if [ -d /run/systemd/system ]; then
    systemctl disable --now moose-backup.timer 2>/dev/null
    check "doctor sees a timer that is turned off" "doctor_says 'sudo systemctl enable --now moose-backup.timer'"
fi

# When, how long and who else hears: settings of the machine, not of the server.
started="$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)"
does_here set MOOSE_BACKUP_TIME=05:08 MOOSE_BACKUP_WEEKS=9
check "the nightly backup gets another time, without a restart" "[ \"\$(told backup-at) \$(told backup-weeks)\" = '05:08 9' ] && grep -q -e '^8 5 \* \* \* root ' -e '^OnCalendar=\*-\*-\* 05:08' ${nightly%% *} && [ \"\$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)\" = '$started' ]"
for wrong in MOOSE_BACKUP_TIME=24:00 MOOSE_BACKUP_TIME= MOOSE_BACKUP_WEEKS=0 MOOSE_BACKUP_WEEKS=1000 MOOSE_UPDATE_DAYS=0 MOOSE_UPDATE_DAYS=31 MOOSE_NOTICE_URL=http://a.example/x MOOSE_NOTICE_URL=https://127.0.0.1/x; do fails_here set "$wrong"; done
check "what can't be right is refused, and nothing changes" "runs_with no && [ \"\$(told backup-at)\" = 05:08 ] && ! doctor_says \"isn't a setting\" > /dev/null"
does_here set MOOSE_NOTICE_URL=https://localhost/secret-topic
fails_here notice
check "an address that leads to this machine isn't reached" "grep -q 'The test didn.t get there' '$WORK/out' && ! grep -q secret-topic '$WORK/out'"
does_here set
check "nor shown" "grep -q 'MOOSE_NOTICE_URL=(set)' '$WORK/out' && ! grep -q secret-topic '$WORK/out'"
does_here set MOOSE_NOTICE_URL=
fails_here notice
check "without one it says how to set it" "grep -q 'No address is set' '$WORK/out'"

# New versions at night. Which one, and after how long, is what
# install-test-nights.sh tries; here they are installed.
passes() { [ ! -s "$WORK/stack/.seen" ] || { awk -v s="$1" '{ $5 -= s; $7 -= s; print }' "$WORK/stack/.seen" > "$WORK/seen" && cat "$WORK/seen" > "$WORK/stack/.seen"; }; } # passes <seconds>
night() { passes 86400; (unset MOOSE_RELEASE; PATH="$WORK/page-bin:$PATH" MOOSE_NIGHT_WAIT=0 does_here backup --nightly) || exit 1; }
runs() { [ "$(docker exec moose-moosed-1 moosed version)" = "moosed $1" ] && [ "$(told runs)" = "$1" ] && curl -fsSk "https://$DOMAIN/healthz" >/dev/null; } # runs <version>
release "$WORK/r3" 99.3.0 "$WORK/key" "$WORK/key"
offer "$WORK/r3" 99.3.0
night
passes 864000
night
check "a new version isn't installed at night unless the owner wants it" "runs 99.2.0 && [ \"\$(told newer) \$(told updates) \$(told offer)\" = 'yes off 99.3.0' ]"
rm "$WORK/stack/.seen"
does_here auto-update on
night; night; night
check "turned on, one first seen two days ago waits" "runs 99.2.0 && [ \"\$(told newest) \$(told updates) \$(told offer)\" = '99.3.0 on 99.3.0' ] && [ -n \"\$(told offer-due)\" ]"
docker exec moose-valkey-1 valkey-cli hset rooms a b >/dev/null
night
check "so does any while people are in a call" "runs 99.2.0 && grep -q 'People were in a call' '$WORK/out' && [ \"\$(told call-nights)\" = 1 ]"
docker exec moose-valkey-1 valkey-cli del rooms >/dev/null
# Nobody is in one when it is about to start, and then somebody is.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *' hlen '*) if [ -e "$WORK/called" ]; then echo 1; else : > "$WORK/called"; echo 0; fi; exit ;; esac
exec "$docker" "\$@"
EOF
(PATH="$WORK/stand-in:$PATH"; night) || exit 1
check "or when a call starts while it is made ready, and it isn't noted as failed" "[ -e '$WORK/called' ] && runs 99.2.0 && [ -z \"\$(told update-failed)\" ] && grep -q 'waits until tomorrow night' '$WORK/out' && [ \"\$(told call-nights)\" = 2 ]"
# No room for it, say.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
[ "\$1" != load ] || { echo no space left >&2; exit 1; }
exec "$docker" "\$@"
EOF
docker rmi -f moose-release:99.3.0 >/dev/null 2>&1 || true
(PATH="$WORK/stand-in:$PATH"; night) || exit 1
check "one that can't even be fetched is said, and isn't noted as one that failed" "runs 99.2.0 && [ -z \"\$(told update-failed)\" ] && told update-stuck | grep -q Z && doctor_says 'get as far as starting the new version'"
docker exec moose-valkey-1 valkey-cli hset rooms a b >/dev/null
night
check "a third night in a call puts it off too" "runs 99.2.0 && [ \"\$(told call-nights)\" = 3 ]"
# Whoever took over the server's program runs a file it can ask in, so that it can't be written to.
in_use() {
    in_asked "cat /bin/sleep > $1 && chmod 700 $1" && docker exec -d moose-moosed-1 "/var/lib/moose/asked/$1" 900 && sleep 1
    if (: > "$WORK/stack/asked/$1") 2>/dev/null; then echo "FAIL $1 can be written to while it runs"; exit 1; fi
}
in_use update
night
check "then it is installed, call or not, and the server hears of it" "runs 99.3.0 && told updated | grep -q 'Z 99.2.0 99.3.0\$' && [ -z \"\$(told call-nights)\$(told update-stuck)\$(told offer)\" ]"
docker exec moose-valkey-1 valkey-cli del rooms >/dev/null
# With updates off, the owner asks for one.
does_here auto-update off
release "$WORK/r4" 99.4.0 "$WORK/key" "$WORK/key"
offer "$WORK/r4" 99.4.0
in_asked 'echo 99.9.9 > update'
night
check "asked for on the day it came out, it isn't installed yet" "runs 99.3.0 && [ -s '$WORK/stack/asked/update' ]"
night
check "the night after it is, though updates are off" "runs 99.4.0 && [ ! -s '$WORK/stack/asked/update' ] && [ \"\$(told updates)\" = off ]"
does_here auto-update on
(broken=1; release "$WORK/r5" 99.5.0 "$WORK/key" "$WORK/key")
offer "$WORK/r5" 99.5.0
night; passes 864000; night
check "one that doesn't start is taken back, and the server hears of that" "runs 99.4.0 && told update-failed | grep -q 'Z 99.5.0\$' && doctor_says '99.5.0 was tried on .* and did not run here'"
night
check "it isn't tried again" "runs 99.4.0 && ! grep -q 'didn.t work' '$WORK/out' && told update-failed | grep -q 'Z 99.5.0\$'"
in_asked 'echo x > update'
night
check "also if it is asked for" "runs 99.4.0 && [ ! -s '$WORK/stack/asked/update' ] && told asked-nothing | grep -q Z"
sed -i '/^update-failed/d' "$WORK/stack/state/state"
export MOOSE_RELEASE="$WORK/r5"; fails_here update; export MOOSE_RELEASE="$WORK/r1"
check "one that failed isn't what comes next" "told update-failed | grep -q 'Z 99.5.0\$' && [ -z \"\$(told offer)\" ]"
night
check "nor is one that went back when its owner tried it" "runs 99.4.0 && ! grep -q 'didn.t work' '$WORK/out' && told update-failed | grep -q 'Z 99.5.0\$'"
release "$WORK/r6" 99.6.0 "$WORK/key" "$WORK/key"
MOOSE_RELEASE="$WORK/r6" does_here update
check "a release the owner names is installed, and from then on none by itself" "runs 99.6.0 && [ \"\$(told updates)\" = off ] && [ -z \"\$(told update-failed)\" ] && grep -q 'named a release yourself' '$WORK/out'"
does_here auto-update on
sed -i '1a update-stuck: 2026-01-02T03:04:05Z' "$WORK/stack/state/state"
MOOSE_RELEASE="$WORK/r6" does_here rollback
check "a rollback takes back that an update got stuck" "[ -z \"\$(told update-stuck)\" ]"
release "$WORK/r7" 99.7.0 "$WORK/key" "$WORK/key"
offer "$WORK/r7" 99.7.0
night; passes 864000; night
check "after a rollback it stays where it is at night too" "runs 99.4.0 && [ \"\$(told newer)\" = yes ]"

# A backup that came by another account's hands isn't the server's own.
in_files() { docker exec moose-moosed-1 sh -c "echo '$2' > /var/lib/moose/media/$1"; } # in_files <name> <what is in it>
in_files m0 zero
does_here backup
mkdir "$WORK/away" && cp -r "$(newest)" "$WORK/away/b"
chown -R 0:0 "$WORK/away"
chmod -R go-rwx "$WORK/away"
does_here restore "$WORK/away/b" --yes
check "a backup copied by another account is put back, and the server can write files" "docker exec moose-moosed-1 cat /var/lib/moose/media/m0 | grep -qx zero && in_files m0 again"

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
in_use update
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

does_here uninstall
check "uninstall takes away what runs at night, each minute and at a start" "! ls /etc/cron.d/moose-* /etc/systemd/system/moose-* 2>/dev/null | grep ."

echo "install test of what a server does by itself passed"
