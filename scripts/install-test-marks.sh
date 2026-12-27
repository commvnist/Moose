#!/bin/sh
# Stops deploy/install.sh between any two steps of what stops, starts, changes
# or restores a server, and sees that what it left leads back to a server that
# runs, or that stays stopped where its owner stopped it: the table of marks at
# `was_cut_off` there. Docker is one of this test's own, which only remembers
# what runs, so it needs no Docker and takes a few minutes. A disk that is full
# is a real one of 1 MB, so without root it asks the kernel for a room of its own.
#
#   scripts/install-test-marks.sh [<case>]...
set -eu
cd "$(dirname "$0")/.."
[ "$(id -u)" = 0 ] || exec unshare -rm sh "scripts/$(basename "$0")" "$@"
WORK="$(mktemp -d)"
trap 'for m in "$WORK"/*/moose; do umount "$m" 2>/dev/null || :; done; rm -rf "$WORK"' EXIT
sed '$d' "${INSTALLER:-deploy/install.sh}" > "$WORK/install.sh"
mkdir "$WORK/bin"

# Each program that changes something is a step. The script is killed before
# the one whose number is in $KILL, with all it started.
cat > "$WORK/step" <<'EOF'
n=$(($(cat "$M/steps") + 1))
echo "$n" > "$M/steps"
[ "$n" != "$KILL" ] || { echo "killed before: ${0##*/} $*" > "$M/killed"; kill -KILL "-$(cat "$M/group")"; exit 137; }
EOF
for f in mv rm cp sync touch ln; do printf '#!/bin/sh\n. "%s/step"\nexec %s "$@"\n' "$WORK" "$(command -v $f)" > "$WORK/bin/$f"; done
printf '#!/bin/sh\n' > "$WORK/bin/sleep"
# $M/c/<service> says how it is, $M/runs what the server runs from, and
# $M/db/<database> what is in it.
cat > "$WORK/bin/docker" <<'EOF'
#!/bin/sh
all="postgres valkey livekit moosed caddy"
[ ! -e "$M/c/own" ] || all="$all own" # a service of the owner's own
is() { cat "$M/c/$1" 2>/dev/null; }
made_from() { echo "$(sed -n 's/^MOOSE_X=//p' "$MOOSE_DIR/.env") $(cat "$MOOSE_DIR/compose.yaml")"; }
up() { # up <service>
    if [ "$1" = moosed ] && [ -e "$M/fills" ]; then cat /dev/zero > "$MOOSE_DIR/filler" 2>/dev/null; fi
    if [ "$1" = moosed ] && ! ls "$M/db/moose" >/dev/null 2>&1; then echo exited > "$M/c/$1"; return 1; fi
    if [ "$1" = moosed ] && [ -e "$M/broken" ] && grep -q new "$M/runs"; then echo exited > "$M/c/$1"; return 1; fi
    echo running > "$M/c/$1"
}
step() { . "$WORK/step"; }
did="$*"
[ ! -e "$M/silent" ] || exit 1
case "$1" in
    info) echo "$M" ;;
    ps)
        for s in $all; do
            [ -e "$M/c/$s" ] || continue
            case "$did" in *service=*) case "$did" in *"service=$s "* | *"service=$s") ;; *) continue ;; esac ;; esac
            case "$did" in *health=unhealthy*) [ "$(is $s)" = hung ] || continue ;; esac
            case "$2" in -aq) ;; *) [ "$(is $s)" != exited ] || continue ;; esac
            echo "$s"
        done ;;
    inspect)
        how="$(is "$4")"
        case "$how" in hung) status=running health=unhealthy ;; starting) status=running health=starting ;; running) status=running health=healthy ;; *) status=exited health=unhealthy ;; esac
        case "$3" in
            *StartedAt*FailingStreak* | *FailingStreak*StartedAt*) echo "$status $health 9 2020-01-01T00:00:00Z" ;;
            '{{.State.Status}}/'*) echo "$status/$health" ;;
            '{{.State.Status}}') echo "$status" ;;
            '{{.Image}}') echo "img-$(cut -d ' ' -f 2 "$M/runs")" ;;
            *ExitCode*) echo 0 ;;
        esac ;;
    image) case "$did" in *moose-good*) cat "$M/tag" ;; *) for a in "$@"; do last="$a"; done; echo "$last" ;; esac ;;
    tag) step "$@"; echo "$2" > "$M/tag" ;;
    volume) case "$2" in ls) echo moose_postgres ;; *) echo "$M" ;; esac ;;
    stop | start | restart)
        did=0
        for s in "$@"; do
            case " $all " in *" $s "*) ;; *) continue ;; esac
            (step "$1" "$s") || exit 137
            if [ "$1/$s" = stop/moosed ] && [ -e "$M/refuses" ]; then did=1
            elif [ "$1/$s" = stop/moosed ] && [ -e "$M/goes-away" ]; then : > "$M/silent"; exit 1
            elif [ "$1" = stop ]; then echo exited > "$M/c/$s"; else up "$s" || did=1; fi
        done
        exit $did ;;
    exec)
        for a in "$@"; do last="$a"; done
        case "$did" in *pg_isready*) [ "$(is postgres)" = running ]; exit ;; *psql*) [ "$(is postgres)" = running ] || exit 1 ;; *) exit 0 ;; esac
        swap() { mv "$M/db/$1" "$M/db/$2"; }
        PATH="${PATH#*:}"
        case "$last" in
            'SELECT count'*) for d in moose_before moose_restore; do case "$last" in *"'$d'"*) if [ -e "$M/db/$d" ]; then echo 1; else echo 0; fi ;; esac; done ;;
            DROP*) set -- $last; (step drop "$5") || exit 137; rm -f "$M/db/$5" ;;
            CREATE*) (step create) || exit 137; echo restored > "$M/db/moose_restore" ;;
            BEGIN*)
                (step rename) || exit 137
                set -- $(echo "$last" | sed 's/BEGIN;//; s/COMMIT//; s/ALTER DATABASE//g; s/RENAME TO//g; s/;//g')
                [ -e "$M/db/$1" ] && [ ! -e "$M/db/$2" ] || exit 1
                swap "$1" "$2"
                [ -z "${3:-}" ] || swap "$3" "$4" ;;
        esac ;;
    compose)
        case "$did" in
            *' config --hash'*) echo "moosed $(made_from | tr ' ' -)" ;;
            *' config'*) printf '  moosed:\n    image: img-%s\n  x:\n' "$(cat compose.yaml)" ;;
            *' ps -aq'*) for s in $all; do [ ! -e "$M/c/$s" ] || echo "$s"; done ;;
            *' up '*)
                (step "$@") || exit 137
                which="$all"
                case "$did" in *' postgres') which=postgres ;; *' caddy') which=caddy ;; *)
                    # Made anew where what it runs from is another.
                    [ "$(made_from)" = "$(cat "$M/runs")" ] || { made_from > "$M/runs"; echo exited > "$M/c/moosed"; } ;; esac
                case "$did" in *--no-start*) exit 0 ;; esac
                for s in $which; do (step up "$s") || exit 137; [ "$(is $s)" = running ] || up $s || exit 1; done ;;
        esac ;;
esac
exit 0
EOF
chmod +x "$WORK"/bin/*

# What each case begins with, and what it does. `whole` is a server that runs;
# `down` stops it, and `half` leaves its files half changed.
cat > "$WORK/cases.sh" <<'EOF'
as() { echo "$2" > "$1/compose.yaml"; echo x > "$1/Caddyfile"; echo x > "$1/livekit.yaml"; printf 'MOOSE_DOMAIN=a.example\nMOOSE_X=%s\n' "$2" > "$1/.env"; } # as <folder> <old or new>
whole() {
    mkdir -p "$M/c" "$M/db" "$MOOSE_DIR/good" "$MOOSE_DIR/backups/b"
    as "$MOOSE_DIR" old; as "$MOOSE_DIR/good" old
    echo img-old > "$MOOSE_DIR/good/image"; echo 1.0.0 > "$MOOSE_DIR/good/version"; echo ran > "$MOOSE_DIR/good/ran"
    for s in postgres valkey livekit moosed caddy; do echo running > "$M/c/$s"; done
    echo old > "$M/db/moose"; echo 'old old' > "$M/runs"; echo img-old > "$M/tag"
}
down() { for s in ${*:-postgres valkey livekit moosed caddy}; do echo exited > "$M/c/$s"; done; }
half() { echo new > "$MOOSE_DIR/compose.yaml"; echo 2026-01-01T00:00:00Z > "$MOOSE_DIR/.changing"; }
to_start() { printf '2026-01-01T00:00:00Z\nstart\n0\n' > "$MOOSE_DIR/$1"; }
swapped() { : > "$MOOSE_DIR/.loading"; echo 2026-01-01T00:00:00Z > "$MOOSE_DIR/.restoring"; mv "$M/db/moose" "$M/db/moose_before"; echo restored > "$M/db/moose"; }
change() { begin; mkdir -p "$NEXT"; as "$NEXT" new; switch a.example yes; }
bring_back() { begin; mkdir -p "$NEXT"; as "$NEXT" new; domain=a.example yes=1; restore_here "$DIR/backups/b"; }

before() { # before <case>
    case "$1" in *-full-disk) mkdir -p "$MOOSE_DIR"; mount -t tmpfs -o size=1m tmpfs "$MOOSE_DIR"; : > "$M/fills" ;; esac
    whole
    case "$1" in
        stop | change | change-fails | restore | restore-fails | *-full-disk) ;;
        stop-refused | restore-refused) : > "$M/refuses" ;;
        stop-refused-with-a-part-down) down caddy; to_start .changing; : > "$M/refuses" ;;
        stop-again-as-docker-goes-away) down; to_start .stopped; : > "$M/goes-away" ;;
        stop-beside-another-service) echo running > "$M/c/own" ;;
        stop-as-docker-goes-away) : > "$M/goes-away" ;;
        boot-of-one-cut-off-*) down moosed; half ;;
        boot-of-one-to-start-*) down moosed; to_start .changing ;;
        stop-of-one-to-start) down moosed; to_start .changing ;;
        stop-of-one-cut-off) down moosed; half ;;
        start-*stopped | change-of-one-stopped | restore-of-one-stopped) down; to_start .stopped ;;
        start-of-one-stopped-without-room) down; : > "$MOOSE_DIR/.stopped" ;;
        start-of-one-to-start | minute-of-one-to-start) down moosed; to_start .changing ;;
        start-of-one-cut-off | minute-of-one-cut-off) down moosed; half ;;
        start-of-one-cut-off-and-stopped) down; half; to_start .stopped ;;
        minute-of-one-that-hangs) echo hung > "$M/c/moosed" ;;
        another-of-one-started-by-hand) to_start .stopped ;;
        minute-of-one-started-by-hand) down caddy livekit; to_start .stopped ;;
        minute-of-a-restore) down moosed; swapped ;;
        minute-of-a-restore-that-was-to-stay) as "$MOOSE_DIR" new; echo 'new new' > "$M/runs"; swapped; to_start .changing; down moosed ;;
        *) echo "no case $1"; exit 1 ;;
    esac
    case "$1" in *-fails) : > "$M/broken" ;; esac
}
does() { # does <case>
    case "$1" in
        stop*) stop ;;
        start*) start ;;
        change*) change ;;
        restore*) bring_back ;;
        minute*) each_minute ;;
        boot*) start --at-boot ;;
        another*) begin ;;
    esac
}
EOF
cat > "$WORK/run.sh" <<'EOF'
# run.sh <case>: in a session of its own
echo $$ > "$M/group"
. "$WORK/install.sh"
. "$WORK/cases.sh"
# What has no part in this, or needs a real server.
need_tools() { :; }
is_full() { return 1; }
tell() { :; }
make_asked() { :; }
make_page() { :; }
caddy_first() { :; }
use_caddyfile() { :; }
use_file() { :; }
look_if_renewed() { :; }
asked_for() { :; }
wait_healthy() { all_run; }
https_now() { HTTPS=yes; }
wait_https() { all_run; }
say_https() { :; }
check_settings() { :; }
check_door() { :; }
keep_door() { KEPT=""; }
# How long it is waited for has no part in this.
docker_is_up() { docker info > /dev/null 2>&1; }
# Its owner stops the server while this waits for the lock.
case "$1" in *-stopped-meanwhile) stops_first=1 ;; *) stops_first="" ;; esac
eval "$(sed -n '/^lock() {/,/^}/p' "$WORK/install.sh" | sed '1s/^lock/lock_it/')"
lock() {
    if [ -n "$stops_first" ]; then
        local n
        stops_first="" n="$(cat "$M/steps")"
        KILL=0 sh "$WORK/run.sh" stop || exit 1
        echo "$n" > "$M/steps"; echo $$ > "$M/group"
    fi
    lock_it "$@"
}
version_of() { echo 1.0.0; }
take_backup() { BACKUP=b; }
say_what_goes() { :; }
put_files_back() { :; }
load_database() { : > "$DIR/.loading"; drop_database moose_restore && query "CREATE DATABASE moose_restore" postgres; }
does "$1"
EOF
runs_all() { for s in postgres valkey livekit moosed caddy; do [ "$(cat "$M/c/$s")" = running ] || { echo "$s: $(cat "$M/c/$s")"; return 1; }; done; }
run() { KILL="$1" MOOSE_DIR="$M/moose" setsid -w sh "$WORK/run.sh" "$2" > "$M/out" 2>&1 < /dev/null; } # run <killed before which step> <case>
is_well() { # nothing is left to be done, and what runs belongs together
    runs_all || return 1
    for f in .changing .restoring .stopped .stopping .loading good/late; do [ ! -e "$M/moose/$f" ] || { echo "$f is left"; return 1; }; done
    [ -e "$M/moose/good/ran" ] || { echo "what runs is noted as never seen running, so no rollback goes to it"; return 1; }
    with="$(cat "$M/runs") $(cat "$M/moose/compose.yaml") $(cat "$M/moose/good/compose.yaml") $(cat "$M/db/moose") $(ls "$M/db" | tr '\n' ' ')"
    case "$1/$with" in
        restore-on-*/'old old old old old moose ') [ -n "$n_cut" ] || { echo "it went back"; return 1; } ;;
        */'old old old old old moose ') ;;
        change*/'new new new new old moose ') ;;
        restore*/'new new new new restored moose ' | *to-stay/'new new new new restored moose ') ;;
        *) echo "it runs a mixture: $with"; return 1 ;;
    esac
}
goes_on() { # goes_on <case>: after what stopped it
    # Before anything goes on: it runs, or a mark says that it doesn't.
    runs_all > /dev/null || [ "$(cat "$M/c/moosed")" = hung ] || [ -e "$M/moose/.changing" ] || [ -e "$M/moose/.stopped" ] || [ -e "$M/moose/.restoring" ] || { echo "it is down, and no mark says so"; runs_all; return 1; }
    case "$1" in *-stopped-meanwhile) [ -e "$M/moose/.stopped" ] && [ "$(cat "$M/c/moosed")" = exited ] || { echo "its owner stopped it, and it isn't"; return 1; } ;; esac
    case "$1" in stop-again-*) [ -e "$M/moose/.stopped" ] || { echo "it was stopped before, and no longer is"; return 1; } ;; esac
    rm -f "$M/silent" "$M/goes-away" "$M/refuses" "$M/fills"
    if [ "$then" = boot ]; then
        # Docker starts what ran, which takes a moment. A full disk is still full.
        for s in livekit moosed caddy; do [ "$(cat "$M/c/$s")" != running ] || echo starting > "$M/c/$s"; done
        run 0 boot || :
        for s in livekit moosed caddy; do [ "$(cat "$M/c/$s")" != starting ] || echo running > "$M/c/$s"; done
    fi
    rm -f "$M/moose/filler"
    for i in 1 2 3; do
        [ ! -e "$M/moose/.changing" ] || touch -d '-1 day' "$M/moose/.changing"
        run 0 minute || { echo "the job each minute failed"; return 1; }
    done
    if [ -e "$M/moose/.stopped" ]; then
        case "$1" in *stop*) ;; *) echo "nobody stopped it"; return 1 ;; esac
        [ "$(cat "$M/c/moosed")" != running ] || { echo "it was stopped, and runs"; return 1; }
        ! grep -l running "$M"/c/* | grep -v '/own$' || { echo "it was stopped, and that runs on for nothing"; return 1; }
        [ ! -e "$M/moose/.stopping" ] || { echo ".stopping is left, so what its owner starts by hand would be stopped"; return 1; }
        [ ! -e "$M/c/own" ] || [ "$(cat "$M/c/own")" = running ] || { echo "a service of the owner's own was stopped"; return 1; }
        run 0 start || { echo "it can't be started"; return 1; }
    fi
    run 0 another || { echo "no other command can be given"; return 1; }
    is_well "$1"
}
new_case() { umount "$M/moose" 2>/dev/null || :; rm -rf "$M"; mkdir -p "$M"; echo 0 > "$M/steps"; (. "$WORK/cases.sh"; MOOSE_DIR="$M/moose"; before "$1"); }
cut_at_each() { # cut_at_each <case>
    export M="$WORK/$1" WORK
    then="" n=0 n_cut=""
    new_case "$1"
    ran=0
    PATH="$WORK/bin:$PATH" run 0 "$1" || ran=$?
    steps="$(cat "$M/steps")"
    case "$1" in *-fails | *-refused* | *-goes-away) [ "$ran" != 0 ] ;; *) [ "$ran" = 0 ] ;; esac && case "$1" in *-meanwhile | stop-again-*) ;; *) [ "$steps" -gt 2 ] ;; esac || { cat "$M/out"; echo "FAIL $1 ended with $ran after $steps steps"; return 1; }
    case "$1" in *-refused* | *-goes-away | *-full-disk | *-meanwhile) then=minute; (PATH="$WORK/bin:$PATH"; goes_on "$1") > "$M/why" 2>&1 || { cat "$M/out" "$M/why"; echo "FAIL $1 without a cut"; return 1; } ;; stop*) [ -e "$M/moose/.stopped" ] || { echo "FAIL $1 left no mark"; return 1; } ;; *hangs) ;; *) is_well "$1" > "$M/why" || { cat "$M/out" "$M/why"; echo "FAIL $1 without a cut"; return 1; } ;; esac
    n_cut=1
    while [ "$n" -lt "$steps" ]; do
        n=$((n + 1))
        for then in minute boot; do
            new_case "$1"
            PATH="$WORK/bin:$PATH" run "$n" "$1" || :
            [ -e "$M/killed" ] || { echo "FAIL $1 wasn't cut off at step $n of $steps"; return 1; }
            cp -r "$M" "$M.then"
            (PATH="$WORK/bin:$PATH"; goes_on "$1") > "$M.why" 2>&1 || {
                echo "FAIL $1, step $n of $steps, then $then, $(cat "$M.then/killed")"
                (cd "$M.then/moose" && for f in .changing .restoring .stopped; do [ ! -e $f ] || echo "$f: $(tr '\n' ' ' < $f)"; done; cd ../c && grep . *)
                cat "$M.why" "$M/out"
                [ -n "${ALL:-}" ] || return 1
            }
            rm -rf "$M.then"
        done
    done
    echo "ok   $(echo "$1" | tr - ' '), cut off before each of its $steps steps, leads to a server that runs or stays stopped"
}

[ "$#" -gt 0 ] || set -- stop stop-of-one-to-start stop-of-one-cut-off start-of-one-stopped start-of-one-stopped-without-room start-of-one-to-start \
    start-of-one-cut-off start-of-one-cut-off-and-stopped change change-fails change-of-one-stopped restore restore-fails restore-of-one-stopped \
    minute-of-one-to-start minute-of-one-cut-off minute-of-one-that-hangs minute-of-one-started-by-hand another-of-one-started-by-hand minute-of-a-restore minute-of-a-restore-that-was-to-stay \
    boot-of-one-cut-off-and-stopped-meanwhile boot-of-one-to-start-and-stopped-meanwhile stop-refused stop-refused-with-a-part-down stop-as-docker-goes-away stop-again-as-docker-goes-away stop-beside-another-service \
    restore-refused restore-on-a-full-disk change-on-a-full-disk
# Four at a time.
cases="$*" bad=""
while [ "$#" -gt 0 ]; do
    now=""
    while [ "$#" -gt 0 ] && [ "$(echo "$now" | wc -w)" -lt "${AT_ONCE:-4}" ]; do (cut_at_each "$1") > "$WORK/$1.said" 2>&1 & now="$now $1"; shift; done
    wait
done
for f in $cases; do cat "$WORK/$f.said"; ! grep -q ^FAIL "$WORK/$f.said" && grep -q '^ok' "$WORK/$f.said" || bad=1; done
[ -z "$bad" ] || exit 1
echo "test of what a cut-off command leaves passed"
