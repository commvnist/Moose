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
for f in /usr/local/bin/moose /etc/cron.d/moose-* /etc/systemd/system/moose-*.service; do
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
  rm -f /usr/local/bin/moose /etc/cron.d/moose-* /etc/systemd/system/moose-*
EOF
    exit 1
fi

DOMAIN=chat.moose.test
WORK="$(mktemp -d)"
# A user who stands for one on another machine (install-test-copies.sh).
OTHER="moose-other-$$"
cleanup() {
    [ ! -f "$WORK/sshd.pid" ] || kill "$(cat "$WORK/sshd.pid")" 2>/dev/null || true
    ! id "$OTHER" >/dev/null 2>&1 || userdel -r "$OTHER" >/dev/null 2>&1 || true
    rm -f "$WORK/full"
    umount "$WORK/after" 2>/dev/null || true
    [ ! -f "$WORK/disk" ] || docker compose -p moose down -v >/dev/null 2>&1 || true
    umount -l "$WORK/stack" 2>/dev/null || true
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
    for f in /etc/cron.d/moose-* /etc/systemd/system/moose-*.service; do
        grep -qs "$WORK/" "$f" || continue
        [ ! -d /run/systemd/system ] || systemctl disable --now moose-backup.timer moose-asked.timer moose-recover.service >/dev/null 2>&1 || true
        rm -f "$f" /etc/systemd/system/moose-backup.timer /etc/systemd/system/moose-asked.timer
    done
}
trap cleanup EXIT
# Each step says how long it took, with what was done for it since the one before.
# In a file, as some steps run in a subshell.
now() { date +%s%N; }
now > "$WORK/step-began"
check() { # check <step> <command that shows it>
    if (eval "$2"); then
        ended="$(now)" tenths=$(((ended - $(cat "$WORK/step-began")) / 100000000))
        echo "ok   $1  [$((tenths / 10)).$((tenths % 10)) s]"
        echo "$ended" > "$WORK/step-began"
        echo "$1" >> "$WORK/steps"
    else echo "FAIL $1"; exit 1; fi
}

# The last line of a part. One that lost steps, as in a loop with nothing to go
# through, doesn't pass for a whole one.
ends_well() { # ends_well <part> <how many steps it has at least> [<how many where systemd runs>]
    steps="$(grep -c . "$WORK/steps")" least="$2"
    [ ! -d /run/systemd/system ] || least="${3:-$2}"
    [ "$steps" -ge "$least" ] || { echo "FAIL only $steps of the $least steps of $1 ran"; exit 1; }
    echo "install test, $1: $steps steps passed"
}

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

# Signed releases, with a key of this test's own, $WORK/key, in place of the
# real one. `release` makes one from the image under test, in a folder. Their
# images hold a small web app, of each type of file one has. $released is its
# date, and with $broken its server stops as it starts.
ready_to_release() {
    ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/key"
    mkdir -p "$WORK/app/assets"
    echo '<!doctype html><title>app</title>' > "$WORK/app/index.html"
    for f in sw.js favicon.svg icon.png manifest.webmanifest assets/a-1.js assets/a-1.css assets/a-1.wasm assets/a-1.woff2; do echo "$f" > "$WORK/app/$f"; done
    gzip -9 -n -k "$WORK"/app/assets/*.js "$WORK"/app/assets/*.css "$WORK"/app/assets/*.wasm
    # Brotli copies without a program for it: a head that gives the size less one, the bytes as they are, an end.
    brotli() { { printf "$1"; cat "$WORK/app/$2"; printf '\003'; } > "$WORK/app/$2.br"; }
    brotli '\320\000\020' assets/a-1.js && brotli '\340\000\020' assets/a-1.css && brotli '\360\000\020' assets/a-1.wasm
    sh scripts/web-files.sh "$WORK/app" "$WORK"
    docker build --quiet --target age-file --output "type=local,dest=$WORK/age-file" -f deploy/Dockerfile . >/dev/null
}
release() { # release <folder> <version> <signed with> <key its script trusts>...
    folder="$1" version="$2" signer="$3"
    shift 3
    mkdir "$folder"
    cp deploy/compose.yaml deploy/Caddyfile deploy/livekit.yaml deploy/after-restore.sql "$folder"
    for key in "$@"; do echo "releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$key.pub")"; done > "$WORK/keys"
    sed -e "s/^OWN_VERSION=.*/OWN_VERSION=$version/" -e "/^releases@moose /{r $WORK/keys" -e 'd}' deploy/install.sh > "$folder/install.sh"
    echo "# $version" >> "$folder/install.sh"
    cat > "$WORK/moosed" <<EOF
#!/bin/sh
${broken:+[ "\$1" != serve ] || exit 1}
[ "\$1" = version ] || exec /usr/local/bin/moosed-real "\$@"
echo "moosed $version"
EOF
    # The first is as those before 0.10.0, whose image had no age.
    rm_age=true
    [ "$version" != 99.0.0 ] || rm_age='rm /usr/local/bin/age /usr/local/bin/age-keygen'
    cp "$WORK/age-file/moose-age.tar.gz" "$folder"
    printf 'FROM %s\nUSER 0\nRUN '"$rm_age"' && mv /usr/local/bin/moosed /usr/local/bin/moosed-real && rm -rf /usr/share/moose/web\nCOPY app /usr/share/moose/web\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" | docker build --quiet -t "moose-release:$version" -f - "$WORK" >/dev/null
    docker save "moose-release:$version" | gzip -1 > "$folder/moose-image-linux-amd64.tar.gz"
    docker rmi "moose-release:$version" >/dev/null
    (cd "$folder" && sizes="$(stat -c 'size %s %n' -- *)" && printf 'Moose v%s\ncommit 0\ndate %s\n%s\n' "$version" "${released:-2026-01-02}" "$sizes" > RELEASE && sums="$(sha256sum -- *)" && printf '%s\n' "$sums" > SHA256SUMS)
    ssh-keygen -Y sign -q -f "$signer" -n moose-release "$folder/SHA256SUMS" 2>/dev/null
}

# ---- What several parts use ----

newest() { ls -d "$WORK/stack/backups"/*Z | tail -n 1; }
runs() { docker inspect -f '{{.Image}}' "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)"; }
query() { docker exec "$(cd "$WORK/stack" && docker compose ps -q postgres)" psql -U moose -d moose -Atqc "$1"; }
note() { query "INSERT INTO server_settings VALUES ('note', '$1') ON CONFLICT (name) DO UPDATE SET value = excluded.value"; }
of_note() { query "SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'note'"; }
does_here() { moose_here "$@" > "$WORK/outv" 2>&1 || { hide "$WORK/outv"; exit 1; }; }
moose_here() { MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" "$@"; }
hide() { sed 's/[0-9a-f]\{32\}/(a door)/g' "$1"; }
# Two images that aren't the one under test: one that is only another, and one
# that passes every check and then doesn't start.
next_image() { printf 'FROM %s\nLABEL moose.test=next\n' "$IMAGE" | docker build --quiet -t moose:test-next - >/dev/null; }
broken_image() {
    cat > "$WORK/moosed" <<'EOF'
#!/bin/sh
case "${1:-}" in
    version) echo "moosed 9.9.9" ;;
    check-config) ;;
    *) echo "moosed: error: broken on purpose" >&2; exit 1 ;;
esac
EOF
    printf 'FROM %s\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\n' "$IMAGE" | docker build --quiet -t moose:test-broken -f - "$WORK" >/dev/null
}

# The server that the parts after the first begin with: installed, with two
# processes and the limits an owner may set.
has_server() {
    echo "127.0.0.1 $DOMAIN" >> /etc/hosts
    MOOSE_DIR="$WORK/stack" sh deploy/install.sh "$DOMAIN" > "$WORK/out2" 2>&1 || { cat "$WORK/out2"; exit 1; }
    sed -i '/^MOOSE_MEDIA_MAX_GB=/d' "$WORK/stack/.env"
    printf '%s\n' MOOSE_PROCESSES=2 MOOSE_MEDIA_MAX_GB=3 MOOSE_MAX_FILE_MB=50 MOOSE_BOTS=yes "$@" >> "$WORK/stack/.env"
}

# What is typed at a terminal of its own: `asks` waits until the script asks
# there, and `types` answers then. Ctrl-C works there, which
# a shell has its background ignore.
at_terminal() { # at_terminal <command of moose>
    rm -f "$WORK/typed" && mkfifo "$WORK/typed" && : > "$WORK/screen" && seen=1
    MOOSE_DIR="$WORK/stack" env --default-signal=INT,QUIT script -qefc "exec sh '$WORK/stack/install.sh' $1" "$WORK/screen" < "$WORK/typed" > /dev/null 2>&1 &
    terminal=$!
    exec 7> "$WORK/typed"
}
# What it showed, without a key.
show_screen() { sed 's/AGE-SECRET-KEY-[0-9A-Za-z-]*/(a key)/g' "$WORK/screen"; }
asks() { # asks <what>
    i=0
    until tail -c "+$seen" "$WORK/screen" | grep -aqF "$1"; do
        i=$((i + 1))
        [ "$i" -lt 2400 ] && kill -0 "$terminal" 2>/dev/null || { show_screen; echo "FAIL the terminal wasn't asked: $1"; exit 1; }
        sleep 0.05
    done
}
types() { # types <what it asks> <answer>
    asks "$1"
    seen=$(($(stat -c %s "$WORK/screen") + 1))
    printf '%s\n' "$2" >&7
}
shown_key() { grep -ao 'AGE-SECRET-KEY-PQ-1[0-9A-Z]*' "$WORK/screen" | head -n 1; }
ends() { exec 7>&-; wait "$terminal"; }
bad_key=AGE-SECRET-KEY-PQ-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ
# Has the backups encrypted, with $key.
gets_key() {
    at_terminal backup-key
    types "Press Enter" ""
    key="$(shown_key)"
    types "Paste the key back" "$key"
    ends || { show_screen; echo "FAIL a key given back wasn't set"; exit 1; }
    cp "$WORK/stack/backup-recipient" "$WORK/recipient"
    printf '%s\n' "$key" > "$WORK/keyfile"
}

repo() { git -c safe.directory="$PWD" "$@"; }
# A backup by the script of 0.9.2, which is to be read and encrypted too.
last_readable=d9411af3a47c0674763e0d7f11bef61ef9765841e4b9462681f0bc3637790dd8
backs_up_as_092() {
    repo cat-file -e "$last_readable" 2>/dev/null || repo fetch -q --depth=1 https://github.com/commvnist/Moose "$last_readable"
    repo show "$last_readable:deploy/install.sh" > "$WORK/readable.sh"
    note findme-092
    MOOSE_DIR="$WORK/stack" sh "$WORK/readable.sh" backup > "$WORK/oute" 2>&1 || { cat "$WORK/oute"; exit 1; }
    by_092="$(newest)"
    cp -a "$by_092" "$WORK/by-092"
}

# A server set up in a folder of its own, by nobody at a terminal.
new_here() { MOOSE_DIR="$WORK/new" setsid -w sh "$@" > "$WORK/outv" 2>&1 < /dev/null; }
gone() { (cd "$WORK/new" && docker compose down -v >/dev/null 2>&1) || true; rm -rf "$WORK/new"; }

# Signed releases, with keys of this test's own in place of the real one:
# `signed` runs a command on the folder of one, by the server's own script or
# the one $script names.
signed() { # signed <folder> <command>...
    from="$1"
    shift
    env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$from" MOOSE_DIR="$WORK/stack" sh "${script:-$WORK/stack/install.sh}" "$@"
}
does() { # does <folder> <command>...
    signed "$@" > "$WORK/outs" 2>&1 || { cat "$WORK/outs"; exit 1; }
}
runs_version() { docker exec "$(cd "$WORK/stack" && docker compose ps -q moosed | head -n 1)" moosed version | grep -qx "moosed $1"; }
clear_server() {
    docker compose -p moose down -v >/dev/null 2>&1 || true
    docker volume ls -q | grep '^moose_' | xargs -r docker volume rm >/dev/null
    rm -rf "$WORK/stack"
}
