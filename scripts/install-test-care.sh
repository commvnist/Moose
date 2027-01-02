#!/bin/sh
# A part of install-test.sh, on its own or among the others: what a server does
# with nobody there. Whether it is whole after a power cut or on a full
# disk, and which versions it installs at night.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh
. scripts/install-test-setup-care.sh

# The server's folder is on a disk of its own, on which nothing is written for
# 10 minutes but what a program insists on. So a copy of that disk is what a
# power cut leaves. `flushes` does what a database beside it does all the time:
# it has the disk note all new names, but not what other files hold.
# A container has only the loop devices there were as it started, which others
# on this machine may take meanwhile.
i=0
while [ "$i" -lt 64 ]; do [ -e "/dev/loop$i" ] || mknod "/dev/loop$i" b 7 "$i" 2>/dev/null || true; i=$((i + 1)); done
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

# Before anyone sets up a name for it.
mkdir "$WORK/arm"
printf '#!/bin/sh\necho aarch64\n' > "$WORK/arm/uname"
chmod +x "$WORK/arm/uname"
no_arm() { ! PATH="$WORK/arm:$PATH" MOOSE_DIR="$WORK/none" sh "$WORK/r1/install.sh" not-there.moose.test > "$WORK/out" 2>&1 && grep -q 'this machine has another kind: aarch64' "$WORK/out" && [ ! -e "$WORK/none" ] || { cat "$WORK/out"; return 1; }; }
check "a machine with an ARM processor is refused before its name in DNS is looked at" no_arm

offer "$WORK/r1" 99.1.0
sed 's/^OWN_VERSION=.*/OWN_VERSION=99.1.1/' "$WORK/r1/install.sh" > "$WORK/later.sh"
if (unset MOOSE_RELEASE; PATH="$WORK/page-bin:$PATH" MOOSE_DIR="$WORK/none" setsid -w sh "$WORK/later.sh" "$DOMAIN" > "$WORK/out" 2>&1 < /dev/null); then echo "FAIL a release older than the script was installed"; exit 1; fi
check "a new server isn't given a release older than its script" "grep -q 'older than this script, of 99.1.1' '$WORK/out' && [ ! -e '$WORK/none' ]"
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

check "the server hears from the machine when the last backup was and what runs" "[ \"\$(docker exec moose-moosed-1 head -n 1 /var/lib/moose/host/state)\" = 'format: 1' ] && [ \"\$(told runs)\" = 99.1.0 ] && [ \"\$(told newer)\" = no ] && [ \"\$(told backup | tr -d ':-')\" = '$(basename "$(newest)")' ] && [ \$((\$(date +%s) - \$(date -d \"\$(told written)\" +%s))) -lt 60 ]"
check "it can't change that" "! docker exec -u 0 moose-moosed-1 sh -c 'echo x > /var/lib/moose/host/state' 2>/dev/null"
check "it has two files to ask in, and can make, rename or delete none" "[ \"\$(cd '$WORK/stack' && stat -c '%n %a %u' asked asked/* | tr '\n' ' ')\" = 'asked 755 0 asked/backup 600 10001 asked/update 600 10001 ' ] && ! in_asked 'echo x > other' && ! in_asked 'ln -s /etc/passwd new' && ! in_asked 'mv backup b' && ! in_asked 'rm -f backup' && ! in_asked 'ln -sf /etc/passwd backup' && in_asked 'echo x > backup' && [ \"\$(told buttons)\" = on ]"
minute() { # what the machine does each minute
    if [ -d /run/systemd/system ]; then systemctl start moose-asked.service; else sh -c "$(sed -n 's/^\* \* \* \* \* root //p' /etc/cron.d/moose-asked)"; fi
}
before="$(newest)"
sleep 1
minute
check "asked for a backup, the machine makes one" "[ '$before' != \"\$(newest)\" ] && [ ! -s '$WORK/stack/asked/backup' ] && [ -e \"\$(newest)/.auto-update\" ]"
before="$(newest)"
in_asked 'i=0; while [ $i -lt 200 ]; do echo "\$(reboot) ; rm -rf / $i" >> backup; echo x >> update; i=$((i+1)); done; head -c 10000000 /dev/zero >> update'
minute; minute
check "asked over and over, it makes no other for 6 hours and keeps none of what was written" "[ '$before' = \"\$(newest)\" ] && [ \"\$(stat -c %s '$WORK/stack/asked/backup' '$WORK/stack/asked/update' | tr '\n' ' ')\" = '1 1 ' ]"
# The command that makes a change is killed, and the machine runs on.
power_cut_in set MOOSE_BOTS=no
umount "$WORK/after"
minute
check "a change whose command was killed is undone within a minute" "runs_with yes && [ ! -e '$WORK/stack/.changing' ]"
# What its owner wrote into .env is kept where that change took it back, and one
# kept from an earlier change isn't spoken of.
echo old > "$WORK/stack/.env.failed"
power_cut_in set MOOSE_BOTS=no
umount "$WORK/after"
does_here start
check "one that had nothing changed by hand doesn't speak of what an earlier one kept" "grep -q 'a change was cut off half way' '$WORK/out' && ! grep -q env.failed '$WORK/out' && runs_with yes"
echo '# by hand' >> "$WORK/stack/.env"
power_cut_in set MOOSE_BOTS=no
umount "$WORK/after"
does_here start
check "one that had says where that is" "grep -q 'by hand is in .*env.failed' '$WORK/out' && grep -q '# by hand' '$WORK/stack/.env.failed' && runs_with yes"
rm "$WORK/stack/.env.failed"
# Docker goes away in the middle of a change and is back later, as when the
# machine updates it.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *' up '*) [ ! -e "$WORK/stack/.changing" ] || [ -e "$WORK/gone" ] || date > "$WORK/gone" ;; esac
[ ! -s "$WORK/gone" ] || { echo 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?' >&2; exit 1; }
exec "$docker" "\$@"
EOF
rm -f "$WORK/gone"
(until [ -s "$WORK/gone" ]; do sleep 0.1; done; sleep 10; : > "$WORK/gone") &
if PATH="$WORK/stand-in:$PATH" moose_here set MOOSE_BOTS=no > "$WORK/out" 2>&1; then echo "FAIL a change went through without Docker"; exit 1; fi
wait
check "where Docker went away in a change, the server goes back once it is there again" "runs_with yes && [ ! -e '$WORK/stack/.changing' ] && ! grep -q DOWN '$WORK/out'"

# The server is stopped by a command that is killed before it runs again.
# With $WORK/no-dump there, no backup can be made while the server is stopped.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in
    *pg_dump*) [ ! -e "$WORK/no-dump" ] || [ -n "\$("$docker" ps -q --filter name=moose-moosed-1)" ] || exit 1 ;;
    *' up '*) [ ! -e "$WORK/fails" ] || { echo 'no such luck' >&2; exit 1; }; [ -n "\$("$docker" ps -q --filter name=moose-moosed-1)" ] || { echo \$\$ > "$WORK/asked"; exec sleep 1000; } ;;
esac
exec "$docker" "\$@"
EOF
comes_back_from() { # comes_back_from <command of moose>...
    rm -f "$WORK/asked"
    PATH="$WORK/stand-in:$PATH" MOOSE_DIR="$WORK/stack" setsid sh "$WORK/stack/install.sh" "$@" > "$WORK/out" 2>&1 < /dev/null &
    cutting=$!
    until [ -s "$WORK/asked" ]; do kill -0 "$cutting" 2>/dev/null || { cat "$WORK/out"; echo "the server was never stopped"; return 1; }; sleep 0.05; done
    kill -KILL "-$cutting" "$(cat "$WORK/asked")" 2>/dev/null || :
    wait "$cutting" 2>/dev/null || :
    ! curl -fsSk "https://$DOMAIN/healthz" >/dev/null 2>&1 || { echo "the server was up"; return 1; }
    minute
    runs_with yes && [ ! -e "$WORK/stack/.changing" ] && [ ! -e "$WORK/stack/.restoring" ]
}
does_here backup
: > "$WORK/no-dump"
check "a restore that couldn't back up what there was, and is stopped then, leaves a server that comes back" "comes_back_from restore '$(newest)' --yes"
rm "$WORK/no-dump"
check "so does the word that the database went back in time" "comes_back_from restored yes"
does_here restored no

# Neither the new nor the old starts. That is tried again, less and less often.
: > "$WORK/fails"
if PATH="$WORK/stand-in:$PATH" moose_here set MOOSE_BOTS=no > "$WORK/out" 2>&1; then echo "FAIL a change went through though nothing starts"; exit 1; fi
rm "$WORK/fails"
docker stop moose-moosed-1 >/dev/null
tried() { sed -n 3p "$WORK/stack/.changing"; }
check "a server that doesn't start is noted, and doctor says so" "grep -q DOWN '$WORK/out' && [ \"\$(tried)\" = 1 ] && doctor_says \"wasn't seen running since\""
does_here backup
minute
check "it isn't tried again at once, and other commands work meanwhile" "[ \"\$(tried)\" = 1 ]"
touch -d '-2 minutes' "$WORK/stack/.changing"
minute
check "but after a while, and then it runs" "runs_with yes && [ ! -e '$WORK/stack/.changing' ]"
# What the machine does by itself makes way. Nothing starts while $WORK/fails is
# there, and each try is noted in $WORK/tries.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$1" in start) [ ! -e "$WORK/fails" ] || { echo x >> "$WORK/tries"; exit 0; } ;; esac
exec "$docker" "\$@"
EOF
only_stopped() { docker stop moose-moosed-1 >/dev/null; printf '%s\nstart\n0\n' "$(date -u +%FT%TZ)" > "$WORK/stack/.changing"; }
: > "$WORK/fails"; : > "$WORK/tries"
only_stopped
(PATH="$WORK/stand-in:$PATH"; minute > "$WORK/minute" 2>&1) & trying=$!
until [ -s "$WORK/tries" ]; do sleep 0.1; done
began="$(date +%s)"
does_here backup
check "a command goes first while the machine starts the server again by itself" "[ \$((\$(date +%s) - began)) -lt 40 ] && ! grep -q 'Another update' '$WORK/out'"
wait "$trying" || true
rm -f "$WORK/fails"
touch -d '-2 minutes' "$WORK/stack/.changing"
minute
check "and it is started again after that" "runs_with yes && [ ! -e '$WORK/stack/.changing' ]"
# The tries can't be counted, as on a full disk.
: > "$WORK/fails"; : > "$WORK/tries"
only_stopped
mkdir "$WORK/stack/.changing.new"
(PATH="$WORK/stand-in:$PATH"; minute; minute; minute) > "$WORK/minute" 2>&1 || true
rmdir "$WORK/stack/.changing.new"; rm "$WORK/fails"
check "where they can't be counted, it doesn't try each minute either" "[ \"\$(grep -c x '$WORK/tries')\" = 1 ] && [ \"\$(sed -n 3p '$WORK/stack/.changing')\" = 0 ]"
does_here start

# People can use the server, and only a part is still to be started: a command
# doesn't wait for that.
docker stop moose-livekit-1 >/dev/null
printf '%s\nstart\n0\n' "$(date -u +%FT%TZ)" > "$WORK/stack/.changing"
does_here backup
check "a command goes on at once where the server runs, whatever is still to be started" "! grep -q -e 'doesn.t start' -e 'runs again' '$WORK/out' && [ \"\$(docker inspect -f '{{.State.Running}}' moose-livekit-1)\" = false ] && [ -e '$WORK/stack/.changing' ]"
does_here start
# It doesn't run, and doesn't start.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *' up '*) echo 'no such luck' >&2; exit 1 ;; esac
exec "$docker" "\$@"
EOF
only_stopped
before="$(newest)"
sleep 1
(PATH="$WORK/stand-in:$PATH"; does_here backup) || exit 1
check "where it doesn't run or start, that is said, and the command does its work" "[ '$before' != \"\$(newest)\" ] && grep -q 'doesn.t start. Messages' '$WORK/out' && [ \"\$(tried)\" = 1 ]"
does_here start

# Stopped on purpose, which nothing but `start` undoes.
stays_stopped() { [ -e "$WORK/stack/.stopped" ] && [ -z "$(docker ps -q --filter label=com.docker.compose.project=moose)" ]; }
backs_up_once() { # one backup of what was written until then, and no other
    before="$(newest)"
    sleep 1
    does_here backup --nightly
    last="$(newest)"
    [ "$last" != "$before" ] || { echo "none was made"; return 1; }
    sleep 1
    does_here backup --nightly
    [ "$last" = "$(newest)" ]
}
does_here stop
check "stop stops all of it, and says how to start it" "stays_stopped && grep -q 'sudo moose start' '$WORK/out'"
minute
moose_here start --at-boot
check "neither the job each minute nor a start of the machine starts it" stays_stopped
check "it is backed up once more, and not each night" "backs_up_once && stays_stopped"
check "doctor says that it was stopped on purpose, and finds nothing wrong" "moose_here doctor > '$WORK/out' 2>&1 && grep -q 'It was stopped on purpose' '$WORK/out' && ! grep -q '✗' '$WORK/out'"
does_here set MOOSE_BACKUP_TIME=04:10
check "a setting that only the machine reads is saved, and it stays stopped" "stays_stopped && [ \"\$(of_env BACKUP_TIME)\" = 04:10 ] && [ \"\$(of_env BACKUP_TIME '$WORK/stack/good')\" = 04:10 ] && [ -e '$WORK/stack/good/ran' ] && grep -q 'stays stopped' '$WORK/out'"
does_here set MOOSE_BACKUP_TIME=03:30
does_here start
check "start starts it" "runs_with yes && [ ! -e '$WORK/stack/.stopped' ]"
printf '%s\nstart\n3\n' "$(date -u +%FT%TZ)" > "$WORK/stack/.changing"
does_here stop
touch -d '-1 day' "$WORK/stack/.stopped"
minute
check "one that didn't start can be stopped too, and isn't tried again" "stays_stopped && [ ! -e '$WORK/stack/.changing' ]"
does_here set MOOSE_MAX_FILE_MB=60
check "a command that needs it running starts it, and says so" "grep -q 'stopped on purpose. This starts it' '$WORK/out' && runs_with yes && [ ! -e '$WORK/stack/.stopped' ]"
date > "$WORK/stack/.changing"
does_here stop
minute
check "a change that was cut off waits for start" "stays_stopped && [ -e '$WORK/stack/.changing' ]"
fails_here backup
check "and other commands say so" "grep -q 'stopped on purpose. To put back' '$WORK/out' && stays_stopped"
does_here start
check "which undoes it" "runs_with yes && [ ! -e '$WORK/stack/.changing' ] && [ ! -e '$WORK/stack/.stopped' ]"
# The power goes once the server itself is stopped, and nothing else is yet.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$1" in stop) [ -n "\$("$docker" ps -q --filter name=moose-moosed-1)" ] || { kill -KILL "-\$(cat "$WORK/stopping")"; exit 1; } ;; esac
exec "$docker" "\$@"
EOF
chmod +x "$WORK/stand-in/docker"
cut_off_stop() {
    PATH="$WORK/stand-in:$PATH" MOOSE_DIR="$WORK/stack" setsid -w sh -c 'echo $$ > "$1/stopping"; exec sh "$1/stack/install.sh" stop' sh "$WORK" > "$WORK/out" 2>&1 < /dev/null || true
    [ -n "$(docker ps -q --filter name=moose-caddy-1)" ] && [ -z "$(docker ps -q --filter name=moose-moosed-1)" ] || { cat "$WORK/out"; echo "FAIL the stop wasn't cut off there"; exit 1; }
}
cut_off_stop
minute
check "a stop that was cut off half way is finished" "stays_stopped && [ ! -e '$WORK/stack/.stopping' ]"
docker start moose-postgres-1 >/dev/null
minute
check "but not what its owner started by hand of a stopped server" "[ -n \"\$(docker ps -q --filter name=moose-postgres-1)\" ] && [ -e '$WORK/stack/.stopped' ]"
docker ps -aq --filter label=com.docker.compose.project=moose | xargs docker start >/dev/null
minute
check "one that was started by hand is looked after again" "[ ! -e '$WORK/stack/.stopped' ]"
does_here start
# While the job each minute finishes a stop, which takes a while.
cut_off_stop
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$1" in stop) : > "$WORK/finishing"; sleep 4 ;; esac
exec "$docker" "\$@"
EOF
(PATH="$WORK/stand-in:$PATH"; moose_here --asked) > "$WORK/asked-out" 2>&1 < /dev/null &
i=0
until [ -e "$WORK/finishing" ]; do [ "$i" -lt 100 ] || { cat "$WORK/asked-out"; echo "FAIL the job didn't finish the stop"; exit 1; }; i=$((i + 1)); sleep 0.1; done
does_here start
wait $!
check "a start waits for the job that finishes a stop, and isn't refused" "runs_with yes && [ ! -e '$WORK/stack/.stopped' ]"

# Calls don't work, so there is always something to start. It can be hidden.
cp "$WORK/stack/livekit.yaml" "$WORK/livekit.yaml"
echo 'port: [' > "$WORK/stack/livekit.yaml"
docker restart moose-livekit-1 >/dev/null 2>&1 || true
printf '%s\nstart\n1\n' "$(date -u +%FT%TZ)" > "$WORK/stack/.changing"
does_here private on --yes
check "a server whose calls don't work can be hidden, and is tried again" "[ \"\$(of_env PRIVATE)\" = true ] && [ -z \"\$(curl -sSk https://$DOMAIN/)\" ] && [ -e '$WORK/stack/.changing' ]"
cat "$WORK/livekit.yaml" > "$WORK/stack/livekit.yaml"
does_here start
does_here private off
# Cut off as what is to go back to was being renewed.
mv "$WORK/stack/good" "$WORK/stack/good.old"; date > "$WORK/stack/.changing"
minute
check "a change is undone also where what to go back to was just being replaced" "[ ! -e '$WORK/stack/.changing' ] && [ -s '$WORK/stack/good/.env' ] && runs_with yes"
# One that was only stopped needs nothing to go back to.
mv "$WORK/stack/good" "$WORK/good"; docker stop moose-moosed-1 >/dev/null
printf '%s\nstart\n0\n' "$(date -u +%FT%TZ)" > "$WORK/stack/.changing"
minute
check "a server that was only stopped comes back without that too" "[ ! -e '$WORK/stack/.changing' ] && runs_with yes"
[ -d "$WORK/stack/good" ] || mv "$WORK/good" "$WORK/stack/good"
# As the script would have it: on the disk before the power goes.
sync -f "$WORK/stack"
does_here set MOOSE_MAX_FILE_MB=70
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *' up '*) [ ! -e "$WORK/stack/.changing" ] || { echo \$\$ > "$WORK/asked"; exec sleep 1000; } ;; esac
exec "$docker" "\$@"
EOF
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

# A part that runs and no longer answers: Docker starts only one that ended.
# What is first in the link's container only starts the program that does the work.
hangs() { # hangs <service>
    if [ "$1" = valkey ]; then docker exec moose-valkey-1 killall -STOP valkey-server; else docker kill -s STOP "moose-$1-1" > /dev/null; fi
}
stops_answering() { # stops_answering [<service>]
    hangs "${1:-moosed}"
    i=0
    until [ "$(docker inspect -f '{{.State.Health.Status}}' "moose-${1:-moosed}-1")" = unhealthy ]; do i=$((i + 1)); [ "$i" -lt 300 ] || { echo "FAIL a stopped ${1:-moosed} passes for a healthy one"; exit 1; }; sleep 1; done
}
started="$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)"
stops_answering
minute
check "a server that didn't answer for a moment is left alone" "[ \"\$(docker inspect -f '{{.State.StartedAt}}' moose-moosed-1)\" = '$started' ]"
# As if that had gone on for minutes. It restarts it, and lets go of the lock.
sed 's/restart_ill 6 600/restart_ill 3 1/' "$WORK/stack/install.sh" > "$WORK/sooner.sh"
looks_again() { # the minutes after it, until all is well
    i=0
    until [ ! -e "$WORK/stack/.changing" ]; do i=$((i + 1)); [ "$i" -lt 12 ] || { echo "it isn't seen to run"; return 1; }; sleep 5; touch -d '-65 minutes' "$WORK/stack/.changing"; minute; done
}
MOOSE_DIR="$WORK/stack" sh "$WORK/sooner.sh" asked > "$WORK/out" 2>&1
check "one that goes on not answering is restarted, and looked at again" "[ \"\$(tried)\" = 1 ] && flock -n '$WORK/stack/.lock' true && looks_again"
check "one that goes on not answering is started again, and doctor says so" "docker exec moose-moosed-1 moosed status | grep -q 'database: ok' && told restarted | grep -q 'Z moosed\$' && doctor_says 'a part no longer answered and was started again: moosed'"
# The one door to everything, which needs neither the server nor the database to be well.
hangs valkey
stops_answering caddy
stops_answering valkey
check "doctor says that the web server doesn't answer" "doctor_says 'The web server (HTTPS) runs but doesn.t answer (caddy)'"
MOOSE_DIR="$WORK/stack" sh "$WORK/sooner.sh" asked > "$WORK/out" 2>&1
i=0; until curl -sSk -o /dev/null --max-time 5 "https://$DOMAIN/healthz" 2>/dev/null || [ "$i" -ge 30 ]; do i=$((i + 1)); sleep 1; done
check "a web server that hangs is started again, whatever else is wrong" "told restarted | grep -q 'Z.* caddy' && [ \"\$(docker inspect -f '{{.State.Health.Status}}' moose-caddy-1)\" != unhealthy ] && curl -sSk -o /dev/null --max-time 10 https://$DOMAIN/healthz"
does_here start
stops_answering
check "doctor says how to start one that doesn't answer" "doctor_says 'The server runs but doesn.t answer (moosed)' && doctor_says 'To start it again: sudo moose start'"
does_here start
check "and that works" "curl -fsSk https://$DOMAIN/healthz >/dev/null"
hangs valkey
stops_answering postgres
stops_answering valkey
does_here start
check "so does it where the database and what links the processes hang" "curl -fsSk https://$DOMAIN/healthz >/dev/null && docker exec moose-moosed-1 moosed status | grep -q 'database: ok'"
docker ps -q --filter label=com.docker.compose.project=moose | xargs docker restart > /dev/null
check "just after a start, doctor waits for the parts to be up" "moose_here doctor > '$WORK/out' 2>&1 && ! grep -q 'doesn.t answer' '$WORK/out'"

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
for wrong in MOOSE_BACKUP_TIME=24:00 MOOSE_BACKUP_TIME= MOOSE_BACKUP_WEEKS=0 MOOSE_BACKUP_WEEKS=1000 MOOSE_UPDATE_DAYS=0 MOOSE_UPDATE_DAYS=31; do fails_here set "$wrong"; done
notice_to() { at_terminal "set MOOSE_NOTICE_URL"; types "The value for MOOSE_NOTICE_URL" "$1"; ends; } # notice_to <address>
for wrong in http://a.example/x https://127.0.0.1/x; do if notice_to "$wrong"; then show_screen; echo "FAIL $wrong was taken"; exit 1; fi; done
check "what can't be right is refused, and nothing changes" "runs_with no && [ \"\$(told backup-at)\" = 05:08 ] && ! doctor_says \"isn't a setting\" > /dev/null"
fails_here set MOOSE_NOTICE_URL=https://localhost/secret-topic
check "an address that is to stay secret isn't taken where others can see it" "grep -q 'which asks for it' '$WORK/out' && ! grep -q secret-topic '$WORK/stack/.env'"
notice_to https://localhost/secret-topic || { show_screen; echo "FAIL an address wasn't taken"; exit 1; }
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
# A night on which the server says that somebody is in a call.
night_in_call() {
    cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *'moosed in-call') exit 0 ;; esac
exec "$docker" "\$@"
EOF
    (PATH="$WORK/stand-in:$PATH"; night) || exit 1
}
night_in_call
check "so does any while people are in a call" "runs 99.2.0 && grep -q 'People were in a call' '$WORK/out' && [ \"\$(told call-nights)\" = 1 ]"
# Nobody is in one when it is about to start, and then somebody is.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in *'moosed in-call') [ -e "$WORK/called" ] && exit 0; : > "$WORK/called"; exit 1 ;; esac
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
night_in_call
check "a third night in a call puts it off too" "runs 99.2.0 && [ \"\$(told call-nights)\" = 3 ]"
keeps_running update
night_in_call
check "then it is installed, call or not, and the server hears of it" "runs 99.3.0 && told updated | grep -q 'Z 99.2.0 99.3.0\$' && [ -z \"\$(told call-nights)\$(told update-stuck)\$(told offer)\" ]"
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

# The power goes as a new version runs, before that is what to go back to. It is
# a version that ran well all the same, so the next rollback goes to it.
cat > "$WORK/stand-in/docker" <<EOF
#!/bin/sh
case "\$*" in 'tag '*' moose-good:latest') kill -KILL "-\$(cat "$WORK/updating")"; exit 1 ;; esac
exec "$docker" "\$@"
EOF
PATH="$WORK/stand-in:$PATH" MOOSE_RELEASE="$WORK/r7" MOOSE_DIR="$WORK/stack" setsid -w sh -c 'echo $$ > "$1/updating"; exec sh "$1/stack/install.sh" update --newest' sh "$WORK" > "$WORK/out" 2>&1 < /dev/null || true
[ -e "$WORK/stack/good/late" ] && [ "$(sed -n 2p "$WORK/stack/.changing")" = start ] || { cat "$WORK/out"; echo "FAIL the update wasn't cut off there"; exit 1; }
docker stop moose-moosed-1 >/dev/null
does_here start
release "$WORK/r8" 99.8.0 "$WORK/key" "$WORK/key"
MOOSE_RELEASE="$WORK/r8" does_here update
MOOSE_RELEASE="$WORK/r8" does_here rollback
check "a rollback goes to the version before also where the power went as that one first ran" "runs 99.7.0"

# What the server says of its clock.
says_clock() { printf '#!/bin/sh\ncase "$*" in *" moosed status") echo "version: 99.7.0"; echo "database: ok"; echo "clock: %s"; exit ;; esac\nexec "%s" "$@"\n' "$1" "$docker" > "$WORK/stand-in/docker"; }
says_clock 'jumped by 8 days on 19 Dec 2026 at 05:00 UTC, or the server was off for so long'
check "doctor tells of a clock that jumped, and what to do" "(PATH='$WORK/stand-in:$PATH'; doctor_says ' ! .*clock jumped by 8 days') && grep -q 'timedatectl set-ntp true' '$WORK/out'"
says_clock ok
check "and says nothing of one that didn't" "(PATH='$WORK/stand-in:$PATH'; doctor_says 'The database answers') && ! grep -q 'server.s clock' '$WORK/out'"
says_indexes() { printf '#!/bin/sh\ncase "$*" in *" moosed status") echo "version: 99.7.0"; echo "database: ok"; echo "indexes: %s"; exit ;; esac\nexec "%s" "$@"\n' "$1" "$docker" > "$WORK/stand-in/docker"; }
says_indexes '1 not built yet: the disk had too little room, or the database stopped meanwhile'
check "doctor tells of an index that waits to be built" "(PATH='$WORK/stand-in:$PATH'; doctor_says ' ! .*indexes of its database: 1 not built')"
# And what it says itself, where the server under test has that line.
if grep -q '"clock"' crates/server/src/operations/health.rs; then
    docker exec moose-postgres-1 psql -U moose -qc "INSERT INTO server_settings (name, value) SELECT 'expiry_clock', convert_to(json_build_object('at', n, 'rest', json_build_object('by', 691200, 'on', n, 'ran', 0))::text, 'UTF8') FROM (SELECT extract(epoch FROM now())::bigint AS n) AS t ON CONFLICT (name) DO UPDATE SET value = excluded.value"
    check "it tells of what the server itself says of a jump" "doctor_says ' ! The server.s clock jumped by 8 days on .* UTC'"
fi

chmod 644 "$WORK/stack/.lock"
does_here backup
only_roots() { for f in .lock .copy-lock .tell-lock backup.log start.log; do [ ! -e "$WORK/stack/$f" ] || [ "$(stat -c %a "$WORK/stack/$f")" = 600 ] || { echo "$f"; return 1; }; done; }
check "no other account of the machine can hold up the server's commands or read its logs" "only_roots && [ -e '$WORK/stack/.lock' ] && { [ -d /run/systemd/system ] || [ -e '$WORK/stack/backup.log' ]; }"

# The clock was put back: it says the time of the newest backup once more.
taken="$(basename "$(newest)")"
cat > "$WORK/stand-in/date" <<EOF
#!/bin/sh
if [ "\$*" = '-u +%Y%m%dT%H%M%SZ' ] && [ ! -e "$WORK/told-time" ]; then : > "$WORK/told-time"; echo $taken; exit; fi
exec "$(command -v date)" "\$@"
EOF
chmod +x "$WORK/stand-in/date"
rm -f "$WORK/stand-in/docker"
(PATH="$WORK/stand-in:$PATH"; does_here backup)
rm "$WORK/stand-in/date"
of_its_own() { [ -e "$WORK/told-time" ] && [ "$(basename "$(newest)")" != "$taken" ] && ! find "$WORK/stack/backups" -mindepth 2 -name '*.part' | grep .; }
check "a backup at a time that another one has gets a name of its own" of_its_own

# With a key, the readable files of the older backups are gone for good.
does_here backup
gets_key
lose_power
none_readable() { ls "$WORK"/after/backups/*/postgres.dump.age > /dev/null && ! find "$WORK/after/backups" -name postgres.dump -o -name .env | grep .; }
check "a power cut brings back no readable backup that was encrypted" none_readable

does_here uninstall
check "uninstall takes away what runs at night, each minute and at a start" "! ls /etc/cron.d/moose-* /etc/systemd/system/moose-* 2>/dev/null | grep ."

ends_well care 112 113
