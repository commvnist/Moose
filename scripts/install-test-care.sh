#!/bin/sh
# Installs Moose on this machine, as install-test.sh does and under the same
# conditions, and tries what a server does with nobody there: whether it is
# whole after a power cut, and what its nights are like.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

moose_here() { MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$@"; }
does_here() { moose_here "$@" > "$WORK/out" 2>&1 < /dev/null || { cat "$WORK/out"; echo "FAIL moose $1"; exit 1; }; }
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
cut() {
    [ ! -d "$WORK/after" ] || umount "$WORK/after"
    cp --sparse=always "$WORK/disk" "$WORK/disk-after"
    mkdir -p "$WORK/after"
    mount -o loop "$WORK/disk-after" "$WORK/after"
}
in_use "$WORK/disk"
rmdir "$WORK/stack/lost+found"

echo "127.0.0.1 $DOMAIN" >> /etc/hosts
MOOSE_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
flushes
cut
same_as_here() { for f in "$@"; do [ -s "$WORK/stack/$f" ] && cmp -s "$WORK/stack/$f" "$WORK/after/$f" || { echo "$f isn't on the disk"; return 1; }; done; }
check "after an install, a power cut leaves all the server runs from" "same_as_here .env compose.yaml Caddyfile livekit.yaml install.sh after-restore.sql good/.env good/image good/compose.yaml"

does_here backup
cut
backup="$(basename "$(newest)")"
check "a backup that is done is on the disk" "(cd '$WORK/after/backups/$backup' && sha256sum -c --quiet SHA256SUMS) && [ -d '$WORK/after/backups/$backup/files' ]"

does_here set MOOSE_BOTS=yes
cut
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
    cut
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
moose_here doctor > "$WORK/out" 2>&1 || true
check "doctor misses that" "grep -q \"the server won't go back by itself\" '$WORK/out'"
does_here update
check "an update sets it up, and doctor has nothing to say of it" "recovers && grep -q 'Set up going back by itself after a power cut' '$WORK/out' && ! moose_here doctor | grep -q \"won't go back by itself\""

does_here uninstall
check "uninstall takes away what runs at night and at a start" "! ls /etc/cron.d/moose-* /etc/systemd/system/moose-* 2>/dev/null | grep ."

echo "install test of what a server does by itself passed"
