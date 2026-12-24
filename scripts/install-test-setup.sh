# What the install tests share: `.` it from the repository's root. It stops on a
# machine that has a Moose server, makes the folder $WORK, takes everything away
# again at the end, and sets IMAGE, the server image under test.

# Nothing is set up or cleaned up before this. A Docker that doesn't answer
# ends the script here too, rather than passing for one that holds nothing.
containers="$(docker ps -aq --filter label=com.docker.compose.project=moose)"
volumes="$(docker volume ls -q)"
volumes="$(printf '%s\n' "$volumes" | grep '^moose_' || :)"
found=""
[ -z "$containers" ] || found="$found
  Docker containers of the project moose"
[ -z "$volumes" ] || found="$found
  the Docker volumes $(printf '%s' "$volumes" | tr '\n' ' ')"
[ ! -e /opt/moose ] || found="$found
  the folder /opt/moose"
for f in /usr/local/bin/moose /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service; do
    ! grep -qs 'install\.sh' "$f" || found="$found
  $f"
done
if [ -n "$found" ]; then
    cat >&2 <<EOF
This machine has a Moose server, or what is left of one:$found

This test would delete that server, with its messages and files. Nothing was
changed. Run it on a machine that never had a server.

Only if you know that all of it is from an earlier run of this test that was
cut off, clear it with these. On a server, they delete everything for good:
  docker compose -p moose down -v
  docker volume rm -f moose_postgres moose_media moose_caddy_data moose_caddy_config
  rm -f /usr/local/bin/moose /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.*
EOF
    exit 1
fi

DOMAIN=chat.moose.test
WORK="$(mktemp -d)"
cleanup() {
    rm -f "$WORK/full"
    umount "$WORK/after" 2>/dev/null || true
    [ ! -f "$WORK/disk" ] || docker compose -p moose down -v >/dev/null 2>&1 || true
    umount "$WORK/stack" 2>/dev/null || true
    ! grep -q ' /etc/cron.d tmpfs ' /proc/mounts || umount /etc/cron.d
    for stack in none away stack new old; do
        (cd "$WORK/$stack" 2>/dev/null && docker compose down -v >/dev/null 2>&1) || true
    done
    # Also when a test left .env without a setting compose.yaml requires.
    docker compose -p moose down -v >/dev/null 2>&1 || true
    docker rm -f moose-dns-check moose-port-check moose-test-port >/dev/null 2>&1 || true
    docker rm -fv test-echo test-front test-h3 test-friend test-friend-db >/dev/null 2>&1 || true
    docker network rm test-friends >/dev/null 2>&1 || true
    # By name: by its id, the image under test would go with it.
    docker images --format '{{.Repository}}:{{.Tag}}' | grep -e '^moose-backup:' -e '^moose-release:' | xargs -r docker rmi >/dev/null 2>&1 || true
    docker rmi moose:test-next moose:test-broken moose:test-old moose-good:latest >/dev/null 2>&1 || true
    sed -i "/ $DOMAIN\$/d; / away.moose.test\$/d" /etc/hosts
    forget_moose
    rm -rf "$WORK"
}
# The moose command and nightly backups a server of this test set up.
forget_moose() {
    ! grep -qs "$WORK/" /usr/local/bin/moose || rm -f /usr/local/bin/moose
    for f in /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service; do
        grep -qs "$WORK/" "$f" || continue
        [ ! -d /run/systemd/system ] || systemctl disable --now moose-backup.timer >/dev/null 2>&1 || true
        rm -f /etc/cron.d/moose-backup /etc/systemd/system/moose-backup.service /etc/systemd/system/moose-backup.timer
    done
}
trap cleanup EXIT
check() { if (eval "$2"); then echo "ok   $1"; else echo "FAIL $1"; exit 1; fi; }

# MOOSE_TEST_IMAGE names an image to test (the release build, say);
# without it, the host's release binary is put in one.
IMAGE="${MOOSE_TEST_IMAGE:-}"
if [ -z "$IMAGE" ]; then
    cargo build --release --quiet -p moose-server
    docker build --quiet --target prebuilt -f deploy/Dockerfile -t moose:test . >/dev/null
    IMAGE=moose:test
fi

CADDY="$(sed -n 's/^ *image: *\(caddy:.*\)$/\1/p' deploy/compose.yaml)"

export MOOSE_IMAGE="$IMAGE" MOOSE_SOURCE="$PWD/deploy" MOOSE_TLS=internal MOOSE_PULL=never
