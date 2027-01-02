#!/bin/sh
# Installs real servers on this machine and looks after them as their owner
# would: deploy/install.sh, moose-host, compose.yaml and the server together, on
# the Docker and the systemd that are here. What breaks at each step of a
# command, crates/host tests in a made-up machine.
#
#   sudo sh scripts/install-test.sh [install | update | power | backup | move | address | full-disk]...
#
# Only for a machine that never had a server: it deletes the one it makes. Needs
# root, systemd, Docker, and Rust for moose-host. Its releases are signed by a
# key of its own, and MOOSE_TEST_IMAGE names a server image to use in them.
set -eu
cd "$(dirname "$0")/.."
all="install update power backup move address full-disk"
[ $# -gt 0 ] || set -- $all
for part in "$@"; do
    case " $all " in *" $part "*) ;; *) echo "There is no part $part, only: $all" >&2; exit 2 ;; esac
done
[ "$(id -u)" = 0 ] || { echo "This needs root." >&2; exit 2; }
[ -d /run/systemd/system ] || { echo "This needs a machine that systemd runs, as a server does." >&2; exit 2; }

# Nothing is made or removed before this.
containers="$(docker ps -aq --filter label=com.docker.compose.project=moose)"
volumes="$(docker volume ls -q)"
if [ -n "$containers" ] || [ -e /opt/moose ] || printf '%s\n' "$volumes" | grep -q '^moose_' || [ -e /usr/local/bin/moose ]; then
    echo "This machine has a Moose server, or what is left of one, and this test would delete it. Nothing was changed." >&2
    echo "If it is from this test, cut off: sudo /opt/moose/bin/moose-host uninstall --delete-data" >&2
    exit 1
fi

DOMAIN=chat.moose.test OTHER=new.moose.test
HOST=/opt/moose/bin/moose-host
WORK="$(mktemp -d /var/tmp/moose-install-test.XXXXXX)"
wipe() {
    systemctl disable --now moose-tick.timer > /dev/null 2>&1 || :
    systemctl stop moose-tick.service 'moose-work@*' > /dev/null 2>&1 || :
    docker ps -aq --filter label=com.docker.compose.project=moose | xargs -r docker rm -fv > /dev/null 2>&1 || :
    docker rm -fv moose-probe > /dev/null 2>&1 || :
    docker network ls -q --filter label=com.docker.compose.project=moose | xargs -r docker network rm > /dev/null 2>&1 || :
    docker volume ls -q | grep '^moose_' | xargs -r docker volume rm > /dev/null 2>&1 || :
    docker images --format '{{.Repository}}:{{.Tag}}' | grep -e '^moose-release:' -e '^moose-set:' | xargs -r docker rmi > /dev/null 2>&1 || :
    rm -f /etc/systemd/system/moose-tick.* /etc/systemd/system/moose-work@.service /usr/local/bin/moose
    systemctl daemon-reload || :
    umount /opt/moose 2> /dev/null || :
    rm -rf /opt/moose
}
finish() {
    status=$?
    trap - EXIT
    if [ "$status" != 0 ]; then
        echo "--- the last of what moose-host noted"
        tail -n 30 /opt/moose/host/log 2> /dev/null || journalctl -q -n 30 -u 'moose-*' --no-pager 2> /dev/null || :
        docker ps -a --filter label=com.docker.compose.project=moose --format '{{.Names}} {{.Status}}' || :
    fi
    wipe
    sed "/ [a-z]*\.moose\.test\$/d" /etc/hosts > "$WORK/hosts" && cat "$WORK/hosts" > /etc/hosts
    rm -rf "$WORK"
    exit "$status"
}
trap finish EXIT
trap 'exit 130' INT TERM HUP

steps=0 began="$(date +%s)"
ok() { # ok <what was shown>
    steps=$((steps + 1)) now="$(date +%s)"
    echo "ok   $part: $1  [$((now - began)) s]"
    began="$now"
}
fail() { echo "FAIL $part: $*"; exit 1; }
# Runs a command, and has what it said in $said and how it ended in $ended.
try() {
    ended=0
    said="$("$@" 2>&1 < "${input:-/dev/null}")" || ended=$?
    printf '%s\n' "$said" >> "$WORK/all-said"
}
does() { try "$@"; [ "$ended" = 0 ] || fail "$* ended with $ended: $said"; }
refuses() { # refuses <words it says> <command...>
    words="$1"; shift
    try "$@"
    [ "$ended" = 1 ] || fail "$* ended with $ended and not 1: $said"
    case "$said" in *"$words"*) ;; *) fail "$* didn't say \"$words\": $said" ;; esac
}
# The same at a terminal, where somebody types these lines.
typed() { # typed <lines> <command in one word>
    printf "$1" > "$WORK/types"
    input="$WORK/types"
    try timeout 900 script -qefc "$2" /dev/null
    input=""
}

# ---- Releases, by a key of this test ----

PROGRAMS="$PWD/target/install-test"
build_programs() {
    mkdir -p "$PROGRAMS"
    ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/sign"
    signer="releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$WORK/sign.pub")"
    tree="$WORK/tree"
    mkdir -p "$tree/deploy" "$tree/scripts" "$tree/target"
    cp -r Cargo.toml Cargo.lock crates "$tree"
    cp scripts/host-build.sh "$tree/scripts"
    printf '# Needed: 1\n%s\n' "$signer" > "$tree/deploy/release-signers"
    ln -s "$PROGRAMS" "$tree/target/host"
    own="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
    for version in $VERSIONS; do
        sed "s/^version = \"$own\"\$/version = \"$version\"/" Cargo.toml > "$tree/Cargo.toml"
        awk -v own="version = \"$own\"" -v new="version = \"$version\"" '
            /^name = "moose-/ { ours = 1 } /^$/ { ours = 0 }
            ours && $0 == own { print new; next } { print }' Cargo.lock > "$tree/Cargo.lock"
        (cd "$tree" && sh scripts/host-build.sh "$WORK/program-$version") > "$WORK/build" 2>&1 || { cat "$WORK/build"; exit 1; }
    done
    rm -rf "$tree"
}

image() { # the server image the releases are made of
    IMAGE="${MOOSE_TEST_IMAGE:-}"
    [ -z "$IMAGE" ] || return 0
    cargo build --release --locked --quiet -p moose-server
    docker build --quiet --target prebuilt -f deploy/Dockerfile -t moose:test . > /dev/null
    IMAGE=moose:test
}

# A small web app with each type of file one has, and the lists that a release
# has of it.
web_app() {
    app="$WORK/image/app"
    mkdir -p "$app/assets"
    echo '<!doctype html><title>Moose</title>' > "$app/index.html"
    for f in sw.js favicon.svg icon.png manifest.webmanifest assets/a-1.js assets/a-1.css assets/a-1.wasm assets/a-1.woff2; do echo "$f" > "$app/$f"; done
    gzip -9 -n -k "$app"/assets/*.js "$app"/assets/*.css "$app"/assets/*.wasm
    # Brotli copies without a program for it: a head that gives the size less one, the bytes as they are, an end.
    brotli() { { printf "$1"; cat "$app/$2"; printf '\003'; } > "$app/$2.br"; }
    brotli '\320\000\020' assets/a-1.js && brotli '\340\000\020' assets/a-1.css && brotli '\360\000\020' assets/a-1.wasm
    sh scripts/web-files.sh "$app" "$WORK"
    [ "$(grep -c . "$WORK/moose-web.files")" = 15 ] || fail "the web app's list isn't whole"
}

# A folder with a release's files. Its server says that it is this version, and
# with `broken` it ends as soon as it starts. Where it goes is what the test says,
# as only an owner's app could sign it.
release() { # release <version> [broken]
    folder="$WORK/$1" out="$WORK/image"
    mkdir -p "$folder" "$out"
    cp deploy/compose.yaml deploy/Caddyfile deploy/livekit.yaml "$folder"
    cp "$WORK/program-$1" "$folder/moose-host-linux-amd64"
    cp "$WORK/age/moose-age.tar.gz" "$folder"
    awk -v v="$1" -v key="$signer" '
        /^OWN_VERSION=/ { print "OWN_VERSION=" v; next }
        /^releases@moose / { print key; next } { print }' deploy/install.sh > "$folder/install.sh"
    cat > "$out/moosed" <<MOOSED
#!/bin/sh
${2:+[ "\$1" != serve ] || exit 1}
[ "\$1" != where-to ] || [ -z "\$MOOSE_TEST_MOVES" ] || { echo "moved \$MOOSE_TEST_MOVES"; exit 0; }
[ "\$1" = version ] || exec /usr/local/bin/moosed-real "\$@"
echo "moosed $1"
MOOSED
    printf 'FROM %s\nUSER 0\nRUN mv /usr/local/bin/moosed /usr/local/bin/moosed-real && rm -rf /usr/share/moose/web\nCOPY app /usr/share/moose/web\nCOPY --chmod=0755 moosed /usr/local/bin/moosed\nUSER 10001:10001\n' "$IMAGE" \
        | docker build --quiet -t "moose-release:$1" -f - "$out" > /dev/null
    docker save "moose-release:$1" | gzip -1 > "$folder/moose-image-linux-amd64.tar.gz"
    docker rmi "moose-release:$1" > /dev/null
    cp "$WORK/RELEASES" "$folder"
    (
        cd "$folder"
        sizes="$(stat -c 'size %s %n' -- *)"
        printf 'Moose v%s\ncommit 0\ndate 2027-01-02\nback-to 90.0.0\nlog %s\n%s\n' "$1" "$(list_end RELEASES)" "$sizes" > RELEASE
        sums="$(sha256sum -- *)"
        printf '%s\n' "$sums" > SHA256SUMS
        ssh-keygen -Y sign -q -f "$WORK/sign" -n moose-release SHA256SUMS 2> /dev/null
    )
    own_line "$folder" >> "$WORK/RELEASES"
}

# ---- A server and what is in it ----

install_it() { # install_it [<word>...]
    MOOSE_SOURCE="$WORK/90.0.0" sh "$WORK/90.0.0/install.sh" "$DOMAIN" MOOSE_TLS=internal --key-file "$WORK/key" "$@"
}
# A server of its own for each part, as an update leaves a newer moose-host.
have_server() {
    wipe
    does install_it
}
sql() { docker exec -i "$(docker ps -q --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=postgres)" psql -qtAX -U moose -d moose -v ON_ERROR_STOP=1 -c "SET client_min_messages = warning" -c "$1"; }
says() { sql 'CREATE TABLE IF NOT EXISTS what_ann_wrote (text text); DELETE FROM what_ann_wrote;' && sql "INSERT INTO what_ann_wrote VALUES ('$1')"; } # says <message>
runs() { # runs <version> <message>
    for i in $(seq 120); do
        answer="$(curl -sk --max-time 5 -o /dev/null -w '%{http_code}' "https://$DOMAIN/healthz" || :)"
        [ "$answer" != 200 ] || break
        sleep 1
    done
    [ "$answer" = 200 ] || fail "https://$DOMAIN answers $answer"
    image="$(docker ps --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=moosed --format '{{.Image}}')"
    [ "$image" = "moose-release:$1" ] || fail "the server that runs is $image, and not $1"
    [ -z "$2" ] || [ "$(sql 'SELECT text FROM what_ann_wrote')" = "$2" ] || fail "the database says $(sql 'SELECT text FROM what_ann_wrote'), and not $2"
}
# Each file of the web app is sent as the release's lists say.
as_listed() { # as_listed [<option of curl>]
    while read -r sum path; do
        [ "$(curl -sSk "$@" "https://$DOMAIN/$path" | sha256sum | cut -d ' ' -f 1)" = "$sum" ] || fail "$path is sent with other bytes"
    done < "$WORK/moose-web.files"
    # The page is what answers at any other path too.
    sed -n 's|^/ |/invite |p' "$WORK/moose-web.headers" | cat "$WORK/moose-web.headers" - > "$WORK/headers"
    while read -r path name value; do
        got="$(curl -sSk "$@" -o /dev/null -D - "https://$DOMAIN$path" | tr -d '\r' | sed -n "s/^$name //p")"
        [ "$got" = "$value" ] || fail "$path is sent with $name $got, not $value"
    done < "$WORK/headers"
}
# No secret is where somebody else could read it, or was said.
keeps_secrets() {
    for name in POSTGRES_PASSWORD LIVEKIT_API_SECRET MOOSE_MARKS_KEY; do
        secret="$(sed -n "s/^$name=//p" /opt/moose/.env)"
        [ "${#secret}" = 64 ] || fail ".env has no $name"
        ! grep -qF "$secret" "$WORK/all-said" || fail "$name was said"
        ! journalctl -q --no-pager 2> /dev/null | grep -qF "$secret" || fail "$name is in the journal"
        ! find /opt/moose -type f -perm /077 -exec grep -lF "$secret" {} + | grep . || fail "others may read $name"
    done
    ! grep -qF "$(grep '^AGE-SECRET' "$WORK/key")" -r /opt/moose "$WORK/all-said" || fail "the backup key is kept or was said"
}

shows_app() { curl -sk --max-time 5 "$@" | grep -q '<title>Moose'; } # shows_app [<option of curl>] <address>

# ---- The parts ----

test_install() {
    try env MOOSE_SOURCE="$WORK/90.0.0" sh "$WORK/90.0.0/install.sh" other.moose.test --key-file "$WORK/key"
    [ "$ended" = 1 ] || fail "a name that leads nowhere was taken: $said"
    [ -z "$(docker ps -aq --filter label=com.docker.compose.project=moose)" ] || fail "containers are left"
    [ ! -e /etc/systemd/system/moose-tick.timer ] || fail "units are left"
    ok "a name that leads nowhere installs nothing"

    docker volume create moose_postgres > /dev/null
    refuses "data of another server" install_it
    docker volume inspect moose_postgres > /dev/null || fail "its volume is gone"
    docker volume rm moose_postgres > /dev/null
    ok "data of another server stops it, and stays"

    does install_it
    case "$said" in *"https://$DOMAIN/"*) ;; *) fail "no link to set it up: $said" ;; esac
    runs 90.0.0 ""
    systemctl is-active --quiet moose-tick.timer || fail "nothing looks after it"
    [ "$(stat -c %a /opt/moose/.env)" = 600 ] || fail "others may read .env"
    ok "a server runs, and its owner has the link"

    keeps_secrets
    does moose version
    does systemctl start moose-tick.service
    ok "no secret of it can be read, and the run each minute ends well"
}

test_install_again() {
    does install_it
    case "$said" in *"is installed here already"*) ;; *) fail "it didn't say that it is there: $said" ;; esac
    refuses "one to a machine" env MOOSE_SOURCE="$WORK/90.0.0" sh "$WORK/90.0.0/install.sh" other.moose.test
    ok "a second time it shows the link, and no second server comes"

    typed "$DOMAIN\n" "moose uninstall"
    [ "$ended" = 0 ] || fail "uninstall: $said"
    [ -z "$(docker ps -q --filter label=com.docker.compose.project=moose)" ] || fail "it still runs"
    docker volume inspect moose_postgres > /dev/null || fail "its data is gone"
    does "$HOST" start
    runs 90.0.0 ""
    ok "uninstalled, and started again with its data"

    as_listed
    as_listed --compressed
    curl -sSk -H 'Accept-Encoding: gzip, deflate, br, zstd' "https://$DOMAIN/assets/a-1.js" | cmp -s - "$WORK/image/app/assets/a-1.js.br" || fail "a browser isn't sent the Brotli copy"
    ok "the web app is sent as its release lists it"

    typed "yes\n" "moose private on"
    [ "$ended" = 0 ] || fail "private on: $said"
    ! shows_app "https://$DOMAIN/" || fail "strangers see a private server"
    does moose private link
    link="$(printf '%s\n' "$said" | grep -o "https://$DOMAIN/[A-Za-z0-9_-]*/" | head -n 1)"
    [ -n "$link" ] || fail "no link to the private server: $said"
    shows_app -L -c "$WORK/cookies" -b "$WORK/cookies" "$link" || shows_app -b "$WORK/cookies" "https://$DOMAIN/" || fail "its link leads nowhere"
    does moose private off
    shows_app "https://$DOMAIN/" || fail "it is still hidden"
    does moose set MOOSE_BOTS=true
    grep -qx 'MOOSE_BOTS=true' /opt/moose/.env || fail "the setting isn't kept"
    runs 90.0.0 ""
    ok "hidden from strangers and shown again, and a setting changed"
}

test_update() {
    have_server
    says "before the update"
    does moose set "MOOSE_SOURCE=$WORK/90.1.0"
    does moose update --newest
    runs 90.1.0 "before the update"
    [ "$(moose version)" = "moose-host 90.1.0" ] || fail "moose is $(moose version)"
    [ -n "$(ls /opt/moose/backups | grep T)" ] || fail "no backup came first"
    ok "updated, after a backup"

    does moose rollback
    runs 90.0.0 "before the update"
    ok "rolled back, with what was written"

    does moose set "MOOSE_SOURCE=$WORK/90.2.0"
    refuses "" moose update --newest
    runs 90.0.0 "before the update"
    ok "a version that doesn't start leaves the one before"
}

# Everything ends at once, in the middle of an update. Then the machine comes
# back: Docker starts what it had, and the timer does the rest.
test_power() {
    have_server
    for at in stopped swapped placed started; do
        current="$(docker ps --filter label=com.docker.compose.service=moosed --format '{{.Image}}' | sed 's/.*://')"
        says "before the cut at $at"
        does moose set "MOOSE_SOURCE=$WORK/90.1.0"
        [ "$current" = 90.0.0 ] || { does moose rollback; current=90.0.0; runs 90.0.0 ""; says "before the cut at $at"; }
        systemctl stop moose-tick.timer
        moose update --newest > "$WORK/cut" 2>&1 &
        # The change is written down before each step.
        while kill -0 $! 2> /dev/null && ! grep -qa "\"step\":\"$at\"" /opt/moose/host/state.a /opt/moose/host/state.b; do :; done
        kill -0 $! 2> /dev/null || fail "the update never came to $at: $(cat "$WORK/cut")"
        pkill -KILL moose-host || :
        docker ps -q --filter label=com.docker.compose.project=moose | xargs -r docker kill > /dev/null 2>&1 || :
        wait $! 2> /dev/null || :
        systemctl start moose-tick.timer
        does systemctl start moose-tick.service
        after="$(docker ps --filter label=com.docker.compose.service=moosed --format '{{.Image}}' | sed 's/.*://')"
        case "$after" in 90.0.0 | 90.1.0) ;; *) fail "after the cut at $at runs $after" ;; esac
        runs "$after" "before the cut at $at"
        ! grep -qa '"change":{' "$(ls -t /opt/moose/host/state.? | head -n 1)" || fail "the change at $at is still open"
        ok "power lost in an update, at $at: $after runs, whole"
    done
}

test_backup() {
    have_server
    version="$(docker ps --filter label=com.docker.compose.service=moosed --format '{{.Image}}' | sed 's/.*://')"
    says "in the backup"
    does moose backup
    says "since the backup"
    typed "yes\n" "moose restore --key-file $WORK/key"
    [ "$ended" = 0 ] || fail "restore: $said"
    runs "$version" "in the backup"
    ok "put a backup back"

    says "what gets damaged"
    data="$(docker volume inspect -f '{{.Mountpoint}}' moose_postgres)"
    docker stop "$(docker ps -q --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=postgres)" > /dev/null
    find "$data" -name pg_control -exec dd if=/dev/urandom of={} bs=1k count=8 conv=notrunc status=none \;
    typed "yes\nyes\n" "moose restore --key-file $WORK/key"
    [ "$ended" = 0 ] || fail "restore over a damaged database: $said"
    runs "$version" ""
    [ "$(sql 'SELECT count(*) FROM what_ann_wrote')" = 1 ] || fail "nothing was put back"
    docker volume inspect moose_postgres > /dev/null || fail "the damaged database was deleted"
    case "$said" in *"docker volume rm moose_postgres"*) ;; *) fail "it didn't say where the damaged database is: $said" ;; esac
    does moose start
    does moose backup
    ok "a damaged database was put aside, and the newest backup runs"
}

test_move() {
    have_server
    says "on the old machine"
    refuses "export --close -" moose export "$WORK/moved"
    does moose export --close "$WORK/moved"
    refuses "another machine" moose start
    ok "exported, and the old one stays closed"
    # Somebody else's, whose name only looks like one of the server's.
    docker volume create moose_notes > /dev/null
    typed "$DOMAIN\n" "moose uninstall --delete-data"
    [ "$ended" = 0 ] || fail "uninstall --delete-data: $said"
    [ ! -e /opt/moose ] && [ ! -e /usr/local/bin/moose ] && [ ! -e /etc/systemd/system/moose-tick.timer ] || fail "something of it is left: $(ls -a /opt/moose 2> /dev/null)"
    [ "$(docker volume ls -q | grep '^moose_')" = moose_notes ] || fail "its volumes are left, or somebody else's is gone: $(docker volume ls -q)"
    ok "all of it deleted, and nothing of anybody else"

    half="$(($(stat -c %s "$WORK/moved") / 2))"
    head -c "$half" "$WORK/moved" > "$WORK/half"
    input="$WORK/half" try env MOOSE_SOURCE="$WORK/90.1.0" sh "$WORK/90.1.0/install.sh" import - --key-file "$WORK/key"
    [ "$ended" = 1 ] || fail "half an export was taken: $said"
    [ -z "$(docker volume ls -q | grep -e '^moose_postgres' -e '^moose_media')" ] || fail "volumes of half an export are left"
    docker volume rm moose_notes > /dev/null || fail "somebody else's volume is gone"
    ok "half an export installs nothing"

    input="$WORK/moved"
    does env MOOSE_SOURCE="$WORK/90.1.0" sh "$WORK/90.1.0/install.sh" import - --key-file "$WORK/key"
    input=""
    runs 90.1.0 "on the old machine"
    keeps_secrets
    ok "imported on a machine that had nothing"
}

# What the closed server answers at a path: the code, and what it says in base64.
answers() { curl -sk --max-time 5 -o "$WORK/answer" -w '%{http_code} ' "https://$DOMAIN$1"; base64 -w 0 < "$WORK/answer"; }
stays_closed() { # stays_closed <when>
    for i in $(seq 60); do
        [ "$(answers /v1/moved)" != "200 $moves" ] || break
        sleep 1
    done
    [ "$(answers /v1/moved)" = "200 $moves" ] || fail "$1, it says $(answers /v1/moved), and not where it went"
    [ "$(answers /v1/signup)" = "503 $moves" ] || fail "$1, it answers as a server would: $(answers /v1/signup)"
    [ "$(curl -sk -o /dev/null -w '%{http_code}' "https://$DOMAIN/")" = 200 ] || fail "$1, it has no page"
    left="$(docker ps --filter label=com.docker.compose.project=moose --format '{{.Label "com.docker.compose.service"}}' | grep -e '^moosed' -e '^postgres' -e '^livekit' || :)"
    [ -z "$left" ] || fail "$1, this still runs: $left"
}
test_address() {
    moves="$(printf 'the new address, signed' | base64 -w 0)"
    have_server
    says "at the old address"
    printf 'services:\n  moosed:\n    environment:\n      MOOSE_TEST_MOVES: "%s"\n' "$moves" > /opt/moose/moves.yaml
    echo "COMPOSE_FILE=compose.yaml:moves.yaml" >> /opt/moose/.env
    does moose start
    runs 90.0.0 "at the old address"
    does moose export --close "$WORK/goes"
    case "$said" in *"--new-address <domain>"*) ;; *) fail "export doesn't say how it goes on: $said" ;; esac
    stays_closed "closed"
    refuses "another machine" moose start
    does systemctl start moose-tick.service
    stays_closed "a minute later"
    docker ps -q --filter label=com.docker.compose.project=moose | xargs docker kill > /dev/null
    does systemctl start moose-tick.service
    stays_closed "after everything was killed"
    ok "the old address says where it went, and nothing else"

    typed "$DOMAIN\n" "moose uninstall --delete-data"
    [ "$ended" = 0 ] || fail "uninstall --delete-data: $said"
    [ ! -e /opt/moose ] || fail "something of it is left: $(ls -a /opt/moose)"
    input="$WORK/goes"
    does env MOOSE_SOURCE="$WORK/90.1.0" sh "$WORK/90.1.0/install.sh" import - --key-file "$WORK/key" --new-address "$OTHER"
    input="" was="$DOMAIN" DOMAIN="$OTHER"
    runs 90.1.0 "at the old address"
    [ "$(sql "SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'domain'")" = "$OTHER" ] || fail "its database has another name"
    grep -qx "MOOSE_DOMAIN=$OTHER" /opt/moose/.env || fail "its settings have another name"
    does moose backup
    does moose update
    keeps_secrets
    DOMAIN="$was"
    ok "imported at another address"
}

test_full_disk() {
    wipe
    truncate -s 8G "$WORK/disk"
    mkfs.ext4 -q "$WORK/disk"
    mkdir -p /opt/moose
    mount -o loop "$WORK/disk" /opt/moose
    does install_it
    says "on a disk that fills"
    does moose backup
    fallocate -l "$(($(stat -f -c '%a * %S' /opt/moose) - 2000000))" /opt/moose/filler
    dd if=/dev/zero of=/opt/moose/filler2 bs=4k status=none 2> /dev/null || :
    try moose backup
    [ "$ended" = 1 ] || fail "a backup on a full disk ended with $ended: $said"
    try moose set MOOSE_BOTS=true
    [ "$ended" = 1 ] || fail "a setting on a full disk ended with $ended: $said"
    runs 90.0.0 "on a disk that fills"
    does systemctl start moose-tick.service
    ok "nothing is lost on a full disk"
    rm /opt/moose/filler /opt/moose/filler2
    does moose backup
    runs 90.0.0 "on a disk that fills"
    ok "with room again it backs up again"
}

# ---- All of it ----

part=set-up
. scripts/release-lib.sh
VERSIONS="90.0.0 90.1.0 90.2.0"
build_programs
image
docker build --quiet --target age-file --output "type=local,dest=$WORK/age" -f deploy/Dockerfile . > /dev/null
tar -xzf "$WORK/age/moose-age.tar.gz" -C "$WORK/age"
"$WORK/age/age-keygen" -o "$WORK/key-whole" 2> /dev/null
grep '^AGE-SECRET' "$WORK/key-whole" > "$WORK/key"
web_app
printf '%s\n' "$LIST_BEGIN" > "$WORK/RELEASES"
release 90.0.0
release 90.1.0
release 90.2.0 broken
address="$(ip -4 route get 192.0.2.1 2> /dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p')"
for name in "$DOMAIN" "$OTHER"; do echo "${address:-127.0.0.1} $name" >> /etc/hosts; done
ok "three releases are made"

for part in "$@"; do
    case "$part" in
        install) test_install; test_install_again ;;
        update) test_update ;;
        power) test_power ;;
        backup) test_backup ;;
        move) test_move ;;
        address) test_address ;;
        full-disk) test_full_disk ;;
    esac
done
echo "install test: $steps steps passed"
