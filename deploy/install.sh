#!/bin/sh
# Installs a Moose server, and looks after one.
#
#   sudo sh install.sh chat.example.org
#
# That leaves this script in /opt/moose and the command `moose`, which
# runs it: `sudo moose update`, say. `sudo sh /opt/moose/install.sh
# --update` does the same. Without arguments it lists its commands.
#
# Needs Docker with Compose, DNS for the domain pointing at this machine,
# and ports 80, 443, 7881 and UDP 7882 free here and open to the internet.
#
# Settings for the script itself, all optional:
#   MOOSE_DIR     where the server's files live (default /opt/moose)
#   MOOSE_RELEASE where a release's files are, a URL or a folder; they are
#                   checked all the same (default the newest release on this
#                   repository's page at GitHub)
#   MOOSE_SOURCE  for a server built from source: the folder deploy of that
#                   source, whose files are used unchecked. With it goes
#   MOOSE_IMAGE   the server image built from that source; kept in .env
#   MOOSE_TLS     public (default) or internal, Caddy's own CA, for tests;
#                   kept in .env
#   MOOSE_PULL    never: MOOSE_IMAGE is on this machine, so it isn't looked
#                   for elsewhere. The other parts' images, which
#                   compose.yaml names by digest, are downloaded where missing
#   MOOSE_PUBLIC_IP  the address clients send call media to (default the
#                   address the domain points at); kept in .env
# The server's own settings are in .env: `moose set` lists and changes them.
#
# What it installs is a release signed with a key this script names
# (docs/releases.md). Nothing of a release is used or run before that is
# checked, so whoever controls the page it comes from can hold a newer
# version back, but can't have a server run something else.
#
# How a change is made safe: what's to run is put together in next/ and
# checked while the server runs on. Only then does it replace the files in
# use. good/ holds what last ran well, and a change that doesn't start goes
# back to it. The file .changing is there from the first replaced file until
# one of the two runs, so a run after a power cut knows to go back too. A
# restore fills a database beside the one in use and then swaps their names,
# so it can be taken back the same way until it runs. The server is never
# stopped without such a mark, and none goes before it was seen running:
# whatever stops the script meanwhile, the job each minute goes on from there.
# But .stopped says that its owner stopped it, and then none of them starts it.
# All these marks, and which of them wins, are at `was_cut_off`.
#
# Not in POSIX, but in each sh there is here: `local`.
# shellcheck disable=SC3043

set -eu

# The version this script is released with: from there it can always get what
# it needs by itself.
OWN_VERSION=0.17.1
DIR="${MOOSE_DIR:-/opt/moose}"
SOURCE="${MOOSE_SOURCE:-}"
IMAGE="${MOOSE_IMAGE:-}"
# Compose would take these before .env, so what runs could be another image
# than the one checked. Only ensure_env writes IMAGE down, once it's allowed.
unset MOOSE_IMAGE COMPOSE_FILE COMPOSE_PROJECT_NAME
RELEASES=https://github.com/commvnist/Moose/releases
# The keys a release may be signed with: the lines of deploy/release-signers.
SIGNERS='
releases@moose namespaces="git,moose-release" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN8+Jg/CYpprK1fN+DpYk7j0f6tQ25aHpBWLiE3JAdbv Moose releases
'
# The server image among a release's files.
IMAGE_FILE=moose-image-linux-amd64.tar.gz
# age (https://age-encryption.org), which encrypts backups and opens them,
# and the file of a release that holds it.
AGE_DIR="$DIR/.age"
AGE="$AGE_DIR/age"
AGE_KEYGEN="$AGE_DIR/age-keygen"
AGE_FILE=moose-age.tar.gz
# What the machine tells the server, for its owner (see "What the owner is
# told").
TOLD="$DIR/state/state"
# There once the owner confirmed a key for backups: when it was made and its
# id, then its public half, which encrypts and can't open.
RECIPIENT="$DIR/backup-recipient"
# Keys, the settings a backup holds, and how the terminal was before a key was
# typed. No key is ever in a file, an argument or the environment: a name that
# came from the environment would go on to each program, so it's unset first.
unset BACKUP_KEY SETTINGS TYPING PROBE NEW_KEY
# From .env alone: Compose would take these over it, and show a hidden server.
unset MOOSE_PRIVATE MOOSE_DOOR MOOSE_DOOR_BEFORE
BACKUP_KEY="" SETTINGS="" TYPING="" PROBE="" NEW_KEY=""
# Whether a key is on the screen.
KEY_SHOWS=""
KEY_FILE=""
NEXT="$DIR/next"
GOOD="$DIR/good"
LOG="$DIR/last.log"
COMMAND=/usr/local/bin/moose
# The same command, there on every server.
OWN_COMMAND="$DIR/moose"
# What to type after sudo. Another program is called moose too.
MOOSE=moose
# What runs the nightly backup, by systemd or else cron.
TIMER=/etc/systemd/system/moose-backup.timer
TIMED=/etc/systemd/system/moose-backup.service
CRON=/etc/cron.d/moose-backup
# What goes on with a change that a power cut stopped, once the machine is
# back, by the same two.
RECOVERS=/etc/systemd/system/moose-recover.service
RECOVERS_CRON=/etc/cron.d/moose-recover
# The files the server runs from, besides .env.
STACK="compose.yaml Caddyfile livekit.yaml"
# What this script needs besides: itself, and what a restore runs.
TOOLS="install.sh after-restore.sql"
# With these two they make a version. .held is there after a rollback: its
# date, the MOOSE_IMAGE line to go back to following, and "release" if what it
# went back to is a signed one. .newest-ran is the newest version that ever
# ran well here.
STATE="$STACK .env .held .newest-ran"
SKIP_DNS_CHECK=""
# Files of STACK and TOOLS this run put in a folder that lacked them.
MADE=""
# What a failure or Ctrl-C means for the server, until a command says more.
SAFE="Nothing was changed."
# What the owner is told has failed if this script ends now, and why, where the
# one who comes to know it is the one to say: see `job_failed`.
JOB="" WHY_WORD=""
# Whether this is the night's update, the version that is put in, and whether the
# lock was let go already.
AT_NIGHT="" TRYING="" UNLOCKED=""

# ---- Saying what happens ----

# Where no one is left to read (the connection dropped), the work goes on.
say() { printf '%s\n' "$*" 2>/dev/null || :; }

doing() { if [ -t 1 ]; then printf ' … %s' "$1" || :; fi; }
clear_line() { if [ -t 1 ]; then printf '\r\033[K' 2>/dev/null || :; fi; }
ok() { clear_line; say " ✓ $*"; }
warn() { clear_line; say " ! $*"; }
fail() {
    clear_line
    printf '\n ✗ %s\n' "$*" >&2 || :
    # Then even Docker can't look at anything, and gives reasons of its own.
    case "$*" in *' MB free'* | *' MB. '* | *'disk is full'*) ;; *) ! is_full || printf '\n   The disk is full, which is likely why. Free some space first: old backups in\n   %s can go, say.\n' "$DIR/backups" >&2 || : ;; esac
    job_failed
    exit 1
}

# Without colours, and without what else would have a terminal do things: others
# choose some of what is in a log.
only_text() { LC_ALL=C sed -u 's/\x1b\[[0-9;]*m//g; s/[\x01-\x08\x0b-\x1f\x7f]//g'; }
# The last line of what a command said.
last_line() { only_text | grep -v -e '^[[:space:]]*$' -e '^age: report unexpected' | tail -n 1 | cut -c 1-300; }

# What a program in a container says goes to the log if there's room for it. One
# whose words can't be written counts as failed, though it did what it was told,
# so it never writes to a full disk itself.
noted() { # noted <command> [<its arguments>]
    local said code
    code=0
    said="$("$@" 2>&1 > /dev/null)" || code=$?
    { [ -z "$said" ] || printf '%s\n' "$said" >> "$LOG"; } 2> /dev/null || :
    return "$code"
}

ask() { # ask <question>: the answer typed at the terminal, or fails without one
    local answer
    { printf '%s ' "$1" > /dev/tty; } 2>/dev/null || return 1
    read -r answer < /dev/tty || return 1
    printf '%s' "$answer"
}

# Not with `:`, whose failed redirection would end this script.
has_terminal() { { true > /dev/tty; } 2>/dev/null; }

# A line from the terminal. Fails after 5 minutes: nobody may be there. Killed
# a second later where signals are ignored, as Ubuntu 26.04's timeout waits.
typed() { timeout --foreground -k 1 "${1:-300}" head -n 1 < /dev/tty; }

# Sets BACKUP_KEY to what is typed at the terminal, which doesn't show it.
# Fails without a terminal or a key, or once `typed` gives up.
ask_key() { # ask_key <question>
    BACKUP_KEY=""
    TYPING="$({ stty -g < /dev/tty; } 2>/dev/null)" || return 1
    { stty -echo < /dev/tty && printf '%s ' "$1" > /dev/tty; } 2>/dev/null || return 1
    BACKUP_KEY="$(typed | tr -d '[:space:]')"
    restore_terminal
    [ -n "$BACKUP_KEY" ]
}
restore_terminal() {
    # That screen, what it scrolled away, and back to the one before.
    [ -z "$KEY_SHOWS" ] || { printf '\033[H\033[2J\033[3J\033[?1049l' > /dev/tty; } 2>/dev/null || :
    KEY_SHOWS=""
    [ -n "$TYPING" ] || return 0
    stty "$TYPING" < /dev/tty 2>/dev/null || :
    TYPING=""
    { echo > /dev/tty; } 2>/dev/null || :
}

# The keys among the lines of a file age-keygen wrote, say.
keys_in() { sed -n 's/^[[:space:]]*\(AGE-SECRET-KEY-[0-9A-Za-z-]*\).*/\1/p'; }

# ---- Docker ----

# While nothing may interrupt this script (no_interrupt), nor may Ctrl-C end
# what Docker does for it: Compose takes that signal even where it is ignored,
# and gets it with all else that runs at the terminal. In a session of its own
# it doesn't. HELD goes before a `docker` that xargs runs.
HELD=""
docker() { if [ -n "$HELD" ]; then setsid -w docker "$@"; else command docker "$@"; fi; }

compose() { (cd "$DIR" && docker compose "$@"); }

# As `compose`, for what next/ holds. Paths in it mean files in $DIR, as
# they will once it is in use, so what Compose works out is the same.
compose_next() {
    local files f
    files="$(setting COMPOSE_FILE "$NEXT/.env")"
    # shellcheck disable=SC2046 # one -f for each name between the colons
    docker compose --project-directory "$DIR" --env-file "$NEXT/.env" \
        $(printf '%s\n' "${files:-compose.yaml}" | tr ':' '\n' | while read -r f; do
            case "$f" in /*) printf -- '-f %s ' "$f" ;; *) printf -- '-f %s ' "$NEXT/$f" ;; esac
        done) "$@"
}

# A service's containers, running or not, whatever .env and compose.yaml say.
containers() {
    local label
    docker ps -aq --filter label=com.docker.compose.project=moose \
        --filter "label=com.docker.compose.service=$1" \
        --filter label=com.docker.compose.oneoff=False
}
container() { containers "$1" | head -n 1; }

is_healthy() { # is_healthy <container>
    case "$(docker inspect -f '{{.State.Status}}/{{if .State.Health}}{{.State.Health.Status}}{{end}}' "$1" 2>/dev/null)" in
        running/healthy | running/) return 0 ;;
    esac
    return 1
}

image_id() { docker image inspect -f '{{.Id}}' "$1" 2>/dev/null; }
image_of() { docker inspect -f '{{.Image}}' "$(container "$1")" 2>/dev/null; } # image_of <service>

version_of() { # version_of <image>: 0.8.0, say
    local v
    v="$(docker run --rm --network none "$1" version 2>/dev/null | sed -n 's/^moosed //p')" || v=""
    printf '%s' "${v:-an unknown version}"
}

# A setting's value in .env, or in the file named (-: what comes in).
setting() { sed -n "s/^$1=//p" "${2:-$DIR/.env}" 2>/dev/null | tail -n 1 | sed "s/^\(['\"]\)\(.*\)\1\$/\2/"; }

# Files that nothing works without are written whole, beside what is there, and
# only then put in its place: on a full disk that stays. Both return 1 then, as
# `set -e` counts for nothing in what an `if`, `!` or `||` calls.
#
# Linux writes to the disk when it suits, and a new name may get there before
# what the file holds. After a power cut that file is empty, or the change is
# as if it never was. So `sync` has the file itself written before it gets its
# name, and the folder, which holds the names, after.
put_text() { # put_text <file> <text>
    if (umask 077; printf '%s\n' "$2" > "$1.new") 2>> "$LOG" && printf '%s\n' "$2" | cmp -s - "$1.new" && put_in_use "$1.new" "$1"; then return 0; fi
    rm -f "$1.new"
    return 1
}
copy_whole() { # copy_whole <file> <what to call the copy>
    if cp -p "$1" "$2" 2>> "$LOG" && cmp -s "$1" "$2" && sync "$2" 2>> "$LOG"; then return 0; fi
    rm -f "$2"
    return 1
}
# Gives a file its name, in place of the one that has it.
put_in_use() { # put_in_use <file> <name>
    sync "$1" 2>> "$LOG" && mv -f "$1" "$2" 2>> "$LOG" && write_names "$(dirname "$2")"
}
# It is in place by then, so nothing is undone where this fails.
write_names() { sync "$1" 2>> "$LOG" || :; } # write_names <folder>
no_room() {
    local free
    free="$(free_kb "$DIR")"
    printf "Couldn't write in %s, whose disk has %s MB free." "$DIR" "$((${free:-0} / 1024))"
}

# ---- Starting and stopping this script ----

need_tools() {
    local tool
    [ "$(id -u)" = 0 ] || fail "This needs root. Run the same command with sudo in front."
    (unset -f docker; command -v docker) >/dev/null 2>&1 \
        || fail "Docker isn't installed. Install it (https://docs.docker.com/engine/install/), then run this again."
    docker info >/dev/null 2>&1 \
        || fail "Docker isn't running. Start it (sudo systemctl start docker), then run this again."
    docker compose version >/dev/null 2>&1 \
        || fail "Docker Compose isn't installed. Install its plugin (the package docker-compose-v2 on Ubuntu, docker-compose on Debian 13, docker-compose-plugin from Docker's own repository), then run this again."
    for tool in curl flock; do
        command -v "$tool" >/dev/null 2>&1 || fail "$tool isn't installed. Install it, then run this again."
    done
    setsid -w true 2>/dev/null || fail "setsid isn't installed, or is one that can't wait (-w). Install the package util-linux, then run this again."
}

# Whoever can open a lock can take it, and these logs name what goes wrong here.
for_root() { # for_root <file>...: makes it where it's missing, and nobody else can read it
    local f
    for f in "$@"; do { [ -e "$f" ] || (umask 077; : >> "$f"); chmod 600 "$f"; } 2>/dev/null || :; done
}

# One change at a time: another run is told so. The lock ends with this
# script, however it ends.
lock() { # lock [<seconds to wait>]
    mkdir -p "$DIR" 2>/dev/null || fail "Couldn't make the folder $DIR."
    local wait
    # Who only looks whether it is free has it for a moment too.
    wait="${1:-0}"
    [ -n "$MAKES_WAY" ] || [ "$wait" -ge 2 ] || wait=2
    for_root "$DIR/.lock" "$DIR/.wanted" "$DIR/.minding"
    exec 9>"$DIR/.lock" || fail "Couldn't write in $DIR."
    if ! flock -n 9; then
        # What the machine does by itself makes way for this one: see `makes_way`.
        if [ -z "$MAKES_WAY" ] && [ -r "$DIR/.wanted" ]; then exec 6< "$DIR/.wanted"; flock -w 2 -s 6 || :; fi
        if [ "$wait" -lt 120 ] && is_minding; then wait=120; doing "Waiting for the machine, which is just starting or stopping a part of the server"; fi
        flock -w "$wait" 9 || {
            WHY_WORD=busy
            ! is_minding || fail "The machine is just starting or stopping the server by itself. Run this again in some minutes. $SAFE"
            fail "Another update, backup or change of this server is running. Wait until it's done, then run this again. $SAFE"
        }
        exec 6>&-
        clear_line
    fi
    if [ -n "$MAKES_WAY" ] && [ -r "$DIR/.minding" ]; then exec 6< "$DIR/.minding"; flock -w 2 -s 6 || :; fi
}
# Set for what the machine does by itself with a server that doesn't run, each
# minute or as it starts. Who has the lock for that holds .minding too, and lets
# go of it as soon as another command waits, which holds .wanted meanwhile.
MAKES_WAY=""
is_locked() { local code; code=0; flock -n -E 9 "$1" true 2>/dev/null || code=$?; [ "$code" = 9 ]; } # is_locked <file>
is_minding() { is_locked "$DIR/.minding"; }
makes_way() { [ -n "$MAKES_WAY" ] && is_locked "$DIR/.wanted"; }

# Lets other runs go ahead while someone is asked, who may not be there. From
# here on this one leaves the server's folder alone, until it calls `lock`.
unlock() {
    # Once is enough. After that, what lies there may be another command's.
    [ -z "$UNLOCKED" ] || return 0
    UNLOCKED=1
    tidy_up
    trap restore_terminal EXIT
    flock -u 9
    unset MOOSE_HANDED_OVER
}

begin() { # begin [<seconds to wait for another run>]
    local f
    need_tools
    UNLOCKED=""
    # A script this one handed over to holds its lock already.
    if [ -z "${MOOSE_HANDED_OVER:-}" ]; then
        lock "$@"
        (umask 077; : > "$LOG")
    fi
    [ "$DOES" = stop ] || started_by_hand || :
    trap tidy_up EXIT
    let_interrupt
    # cron makes them readable by all where they are missing.
    for f in "$CRON=backup.log" "$RECOVERS_CRON=start.log"; do [ ! -s "${f%=*}" ] || for_root "$DIR/${f#*=}"; done
    recover
    renew_good
    forget_loaded
}

let_interrupt() { HELD=""; trap 'JOB=""; restore_terminal; clear_line; say "Stopped. $SAFE"; exit 130' INT TERM HUP QUIT; }
# From here it goes on to its end, also when the terminal goes away or
# Ctrl-C is pressed.
no_interrupt() { HELD="setsid -w"; trap '' INT TERM HUP QUIT; }

tidy_up() {
    local f
    job_failed
    restore_terminal
    forget_loaded
    # The database runs for a backup of a server that is stopped, and no longer.
    ! is_stopped || stop_parts || :
    rm -rf "${NEXT:?}" "${AGE_DIR:?}.part" "${DIR:?}/backups/"*.part
    docker rm -f moose-dns-check moose-port-check >/dev/null 2>&1 || :
    # Nothing is installed: leave no trace.
    if [ ! -e "$DIR/.env" ] && [ ! -e "$DIR/backups" ]; then
        for f in $MADE .auto-update last.log .lock .wanted .minding .tell-lock backup.log start.log; do rm -f "${DIR:?}/${f:?}"; done
        rm -rf "${AGE_DIR:?}"
        rmdir "$DIR" 2>/dev/null || :
    fi
}

# Sets what a failure says as long as nothing was changed.
untouched() {
    SAFE="Nothing was changed."
    ! is_healthy "$(container moosed)" || SAFE="Nothing was changed, and your server runs on as it was."
}

need_server() {
    [ -f "$DIR/.env" ] || fail "No server is installed in $DIR. To install one: sudo sh install.sh chat.example.org, with your own domain."
}

# ---- Settings (.env) ----

random_hex() { od -An -N32 -tx1 /dev/urandom | tr -d ' \n'; }
is_door() { printf '%s\n' "$1" | grep -qx '[0-9a-f]\{32\}'; }

# The settings an owner may change: name, value when not set, what it does.
settings_list() {
    cat <<'EOF'
MOOSE_OPEN_SIGNUP|false|Whether anyone may make an account here without an invite
MOOSE_BOTS|false|Whether admins may add bots and webhooks
MOOSE_MAX_FILE_MB|100|The largest file a member may attach, in MB
MOOSE_MEDIA_MAX_GB|20|All members' files together, in GB
MOOSE_NETWORK_BANS|false|Whether a ban also holds the network last connected from; keeps members' addresses for 30 days
MOOSE_PROCESSES|1|How many server processes share the load
MOOSE_MEMORY_MB|1024|The most memory each part of the server may take, in MB
MOOSE_BACKUP_TIME|03:30|When it is backed up each night, by this machine's clock; within half an hour after
MOOSE_BACKUP_WEEKS|4|How many weeks back one backup of each week is kept, 1 to 104
MOOSE_UPDATE_DAYS|3|How many days a new version waits before it is installed at night, 1 to 30
MOOSE_NOTICE_URL||An https address of yours that is told when something is wrong with the server
MOOSE_PUBLIC_IP||The address apps send calls to: this machine's public one
MOOSE_HUB_MOVES|true|Whether conversations may move between this server and others
MOOSE_REPLICAS|true|Whether this server keeps copies of its members' conversations on other servers
MOOSE_RELAY|true|Whether members' traffic to those conversations goes through this server
MOOSE_FAILOVER|true|Whether a conversation may go on here when its own server is gone
MOOSE_HOST_FOR_MEMBERS|false|Whether conversations between members without an account here may move here
MOOSE_ACCOUNTS_FOR_HOSTED|true|Whether people invited to a community that moved here may make an account
MOOSE_CALLS_ON_443||Whether calls also work on networks that allow only web pages (yes or no)
MOOSE_FEDERATED_CALLS|true|Whether calls may use another server's call service, and others this one's
MOOSE_NETWORK_SERVERS||The other servers of a network this server keeps, with commas between
MOOSE_NETWORK||The invite of a network this server joined
MOOSE_GROUP_MODE|shared|How channels are encrypted: shared, or per-channel if sharing must be off
EOF
}

# These are for this script alone, so no part of the server is started anew for
# them. Whoever edits .env may write anything: what can't be right counts as not
# set.
is_whole() { case "$1" in '' | *[!0-9]* | 0* | ?????*) return 1 ;; esac; [ "$1" -ge "$2" ] && [ "$1" -le "$3" ]; } # is_whole <value> <least> <most>
is_time() { printf '%s\n' "$1" | grep -qx '\([01][0-9]\|2[0-3]\):[0-5][0-9]'; }
backup_weeks() { local n; n="$(setting MOOSE_BACKUP_WEEKS)"; if is_whole "$n" 1 104; then echo "$n"; else echo 4; fi; }
update_days() { local n; n="$(setting MOOSE_UPDATE_DAYS)"; if is_whole "$n" 1 30; then echo "$n"; else echo 3; fi; }
check_value() { # check_value <name> <value>
    case "$1" in
        MOOSE_BACKUP_TIME) is_time "$2" || fail "MOOSE_BACKUP_TIME is a time of day like 03:30. $SAFE" ;;
        MOOSE_BACKUP_WEEKS) is_whole "$2" 1 104 || fail "MOOSE_BACKUP_WEEKS is a number of weeks from 1 to 104. $SAFE" ;;
        MOOSE_UPDATE_DAYS) is_whole "$2" 1 30 || fail "MOOSE_UPDATE_DAYS is a number of days from 1 to 30. To install new versions yourself: sudo $MOOSE auto-update off. $SAFE" ;;
    esac
}

# Adds what .env lacks (a first install, or a setting a newer version
# needs) and keeps the rest. Only root can read the file.
ensure_env() { # ensure_env <domain> <file> [<server image, if it's to be another>]
    local env ip name value what image text calls
    env="$2" image="${3:-}"
    # Off where a server runs already: it changes the way in for everyone.
    calls=""
    [ -f "$env" ] || calls=true
    # Kept once found, unless given again.
    ip=""
    if [ -n "${MOOSE_PUBLIC_IP:-}" ] || [ -z "$(setting MOOSE_PUBLIC_IP "$env")" ]; then
        ip="$(public_ip "$1")" || exit 1
    fi
    has() { grep -qs "^$1=" "$env"; }
    text="$(
        # A value given again replaces the one kept.
        [ ! -f "$env" ] || sed -e '/^MOOSE_DOOR=$/d' ${ip:+-e '/^MOOSE_PUBLIC_IP=/d'} ${image:+-e '/^MOOSE_IMAGE=/d'} "$env"
        # A file edited without a final newline would join the next line.
        [ -z "$(tail -c1 "$env" 2>/dev/null)" ] || echo
        has MOOSE_DOMAIN || printf 'MOOSE_DOMAIN=%s\n' "$1"
        has POSTGRES_PASSWORD || printf 'POSTGRES_PASSWORD=%s\n' "$(random_hex)"
        has MOOSE_TLS || printf 'MOOSE_TLS=%s\n' "$TLS"
        has LIVEKIT_API_SECRET || printf 'LIVEKIT_API_SECRET=%s\n' "$(random_hex)"
        has MOOSE_MEDIA_MAX_GB || printf 'MOOSE_MEDIA_MAX_GB=%s\n' "$(media_cap)"
        has MOOSE_MEMORY_MB || printf 'MOOSE_MEMORY_MB=%s\n' "$(memory_share)"
        [ -n "$(setting MOOSE_DOOR "$env")" ] || printf 'MOOSE_DOOR=%s\n' "$(first_door)"
        [ -z "$image" ] || printf 'MOOSE_IMAGE=%s\n' "$image"
        [ -z "$calls" ] || printf 'MOOSE_CALLS_ON_443=%s\n' "$calls"
        [ -z "$ip" ] || printf 'MOOSE_PUBLIC_IP=%s\n' "$ip"
    )"
    printf '%s\n' "$text" | grep -q '^# Settings' || text="$text
$(
        printf '\n# Settings. Change one with: sudo %s set NAME=value\n' "$MOOSE"
        settings_list | while IFS='|' read -r name value what; do
            ! printf '%s\n' "$text" | grep -q "^$name=" || continue
            printf '# %s\n#%s=%s\n' "$what" "$name" "$value"
        done
    )"
    put_text "$env" "$text" || fail "$(no_room) $SAFE"
}

# The secret in this server's links (private mode): the one it last ran with,
# if .env lost it, so that nobody is locked out.
first_door() {
    local door
    door="$(setting MOOSE_DOOR "$GOOD/.env")"
    is_door "$door" || door="$(random_hex | cut -c 1-32)"
    printf '%s' "$door"
}

# Sets a value in next/, or in the file named, in place of the line that has it,
# so the file keeps its order. Returns 1, with the file as it was, if it can't.
put_setting() { # put_setting <name> <value> [<file>]
    if (umask 077; name="$1" line="$1=$2" awk '
        # Not as arguments, which everyone on the machine can read.
        BEGIN { name = ENVIRON["name"]; line = ENVIRON["line"] }
        index($0, name "=") == 1 { if (!set) print line; set = 1; next }
        index($0, "#" name "=") == 1 && !set { print line; set = 1; next }
        { print } END { if (!set) print line }' "${3:-$NEXT/.env}" > "${3:-$NEXT/.env}.new") 2>> "$LOG" \
        && put_in_use "${3:-$NEXT/.env}.new" "${3:-$NEXT/.env}"; then return 0; fi
    rm -f "${3:-$NEXT/.env}.new"
    return 1
}

# How many gigabytes of files members may store: half the space free now
# where Docker keeps its volumes (at least 1). The rest is for the database,
# and for what backups keep of files members deleted (bound_old_files).
media_cap() {
    local root free gb
    root="$(docker info -f '{{.DockerRootDir}}' 2>/dev/null || :)"
    [ -d "$root" ] || root="$DIR"
    free="$(free_kb "$root")"
    [ -n "$free" ] || { echo 20; return; }
    gb=$((free * 1024 / 2000000000))
    [ "$gb" -ge 1 ] || gb=1
    echo "$gb"
}

# How many megabytes each part of the server may take: a fifth of the
# machine's memory, so one that runs wild ends alone and not the machine.
memory_share() { awk '/^MemTotal:/ { mb = int($2 / 1024 / 5) } END { print (mb < 512 ? 512 : mb) }' /proc/meminfo; }

# Whether the disk with the server's folder, or Docker's, has no room at all.
is_full() {
    local f free
    for f in "$DIR" "$(docker info -f '{{.DockerRootDir}}' 2>/dev/null || :)"; do
        free="$(free_kb "${f:-/}")"
        [ "${free:-1024}" -ge 1024 ] || return 0
    done
    return 1
}
free_kb() { df -Pk "$1" 2>/dev/null | awk 'NR == 2 && $4 ~ /^[0-9]+$/ { print $4 }'; }

# Points out names in .env that aren't settings: a misspelt one does
# nothing, and nothing else would say so.
name_unknown_settings() { # name_unknown_settings <the folder .env is in>
    local known name plain meant k
    # A version from before private mode doesn't name its settings, which wait.
    known="$({ grep -ho '\${MOOSE_[A-Z0-9_]*' "$1"/*.yaml | cut -c 3-; printf 'MOOSE_%s\n' DOOR DOOR_BEFORE DOOR_UNDONE PRIVATE BACKUP_TIME BACKUP_WEEKS UPDATE_DAYS; } | sort -u)"
    sed -n 's/^\(MOOSE_[A-Za-z0-9_]*\)=.*/\1/p' "$1/.env" | sort -u | while read -r name; do
        ! printf '%s\n' "$known" | grep -qx "$name" || continue
        plain="$(printf '%s' "$name" | tr -d _ | tr '[:lower:]' '[:upper:]')"
        meant="$(printf '%s\n' "$known" | while read -r k; do
            [ "$(printf '%s' "$k" | tr -d _)" != "$plain" ] || printf ' Did you mean %s?' "$k"
        done)"
        warn "$name in $DIR/.env isn't a setting, so it does nothing.$meant"
    done
}

# Asks the image in next/ whether the settings there can work. Changes
# nothing.
check_settings() {
    local said why
    check_door "$NEXT"
    if said="$(compose_next run --rm --no-deps -T moosed check-config 2>&1)"; then return 0; fi
    printf '%s\n' "$said" >> "$LOG"
    why="$(printf '%s\n' "$said" | sed -n 's/^moosed: //p' | last_line)"
    [ -z "$why" ] || fail "The settings can't work: $why. $SAFE"
    fail "The server's program couldn't be run to check the settings. Docker said: $(printf '%s\n' "$said" | last_line) $SAFE"
}

# Refuses settings of private mode that aren't what the Caddyfile takes them
# for: one could open the server to anyone. Doesn't show them.
check_door() { # check_door <the folder .env is in>
    local before
    check_shared "$1"
    knows_door "$1" || return 0
    is_door "$(setting MOOSE_DOOR "$1/.env")" || fail "MOOSE_DOOR in .env isn't 32 characters of 0-9 and a-f. It is the secret in this server's links, so put back what it was$([ ! -f "$GOOD/.env" ] || printf '; %s has it as it last worked' "$GOOD/.env"). $SAFE"
    before="$(setting MOOSE_DOOR_BEFORE "$1/.env")"
    [ -z "$before" ] || is_door "$before" || fail "MOOSE_DOOR_BEFORE in .env isn't 32 characters of 0-9 and a-f. Put back what it was, or take the line out. $SAFE"
    case "$(setting MOOSE_PRIVATE "$1/.env")" in '' | true | false) ;; *) fail "MOOSE_PRIVATE in .env is neither true nor false. $SAFE" ;; esac
}

# Any word would turn it on, `false` too.
check_shared() { # check_shared <the folder .env is in>
    case "$(setting MOOSE_CALLS_ON_443 "$1/.env")" in
        '' | true) ;;
        yes) put_setting MOOSE_CALLS_ON_443 true "$1/.env" || fail "$(no_room) $SAFE" ;;
        false | no) put_setting MOOSE_CALLS_ON_443 "" "$1/.env" || fail "$(no_room) $SAFE" ;;
        *) fail "MOOSE_CALLS_ON_443 in .env is neither yes nor no. $SAFE" ;;
    esac
}
# Whether port 443 is shared with calls, by what a folder has.
shares() { grep -qs '^  front:' "$1/compose.yaml" && [ -n "$(setting MOOSE_CALLS_ON_443 "$1/.env")" ]; } # shares <folder>

say_unshared() {
    say "   Calls don't get through on networks that allow only web pages. To let them:"
    say "   sudo $MOOSE set MOOSE_CALLS_ON_443=yes"
}

# Whether the version whose files a folder has knows private mode.
knows_door() { grep -qs MOOSE_DOOR "$1/Caddyfile"; } # knows_door <folder>
# Whether strangers get an empty page from what a folder has.
hides() { knows_door "$1" && [ "$(setting MOOSE_PRIVATE "$1/.env")" = true ]; } # hides <folder>

# ---- Addresses and ports ----

is_private() {
    case "$1" in
        127.* | 10.* | 192.168.* | 169.254.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].* | 100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].* | ::1 | [fF][cCdD]* | [fF][eE]80:*) return 0 ;;
    esac
    return 1
}

resolve() { # resolve <domain>: its address, IPv4 if it has one
    local a
    a="$(getent ahostsv4 "$1" 2>/dev/null | awk 'NR == 1 { print $1 }')"
    [ -n "$a" ] || a="$(getent hosts "$1" 2>/dev/null | awk 'NR == 1 { print $1 }')"
    printf '%s' "$a"
}

# Where clients send call media: MOOSE_PUBLIC_IP, else the address the
# domain points at. A loopback or private address (a hosts file naming this
# machine, say) would reach no one outside.
public_ip() {
    local ip why
    ip="${MOOSE_PUBLIC_IP:-}"
    why="MOOSE_PUBLIC_IP is $ip"
    if [ -z "$ip" ]; then
        ip="$(resolve "$1")"
        [ -n "$ip" ] || fail "$1 doesn't resolve. Point an A record for $1 at this machine, then run this again. $SAFE"
        why="$1 resolves to $ip here (this machine's hosts file may name it)"
    fi
    [ "$TLS" = internal ] || ! is_private "$ip" \
        || fail "$why, which callers outside can't reach. Run this again with MOOSE_PUBLIC_IP set to this machine's public address: sudo MOOSE_PUBLIC_IP=203.0.113.7 sh … $SAFE"
    printf '%s' "$ip"
}

# This machine's own address towards the internet.
own_address() { ip -4 route get 192.0.2.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1; }

# "port 80 (nginx)" for each port something here holds already.
ports_taken() { # ports_taken <tcp|udp>:<port>...
    local taken p proto port flags label held who
    taken=""
    for p in "$@"; do
        proto="${p%%:*}" port="${p#*:}" flags=-Hltnp label="port ${p#*:}"
        [ "$proto" = tcp ] || { flags=-Hlunp; label="UDP port $port"; }
        held="$(ss "$flags" "sport = :$port" 2>/dev/null | head -n 1)"
        [ -n "$held" ] || continue
        who="$(docker ps --filter "publish=$port/$proto" --format '{{.Names}}' 2>/dev/null | head -n 1)"
        who="${who:+the Docker container $who}"
        [ -n "$who" ] || who="$(printf '%s' "$held" | sed -n 's/.*users:(("\([^"]*\)".*/\1/p')"
        taken="${taken:+$taken, }$label${who:+ ($who)}"
    done
    printf '%s' "$taken"
}

ports_fail() { # ports_fail <what Docker said> <tcp|udp>:<port>...
    local said taken
    said="$(printf '%s\n' "$1" | last_line)"
    shift
    taken="$(ports_taken "$@")"
    if [ -n "$taken" ]; then
        fail "Something on this machine already uses $taken. Moose needs ports 80 and 443 for HTTPS, 7881 and UDP port 7882 for calls, and 14443 on this machine alone. Stop what uses it, then run this again. $SAFE"
    fi
    fail "Couldn't take ports 80, 443, 7881 and UDP port 7882, which Moose needs. Docker said: $said $SAFE"
}

# The Caddy image next/ names, which the checks of ports and DNS use too.
caddy_image() { sed -n 's/^ *image: *\(caddy:.*\)$/\1/p' "$NEXT/compose.yaml"; }

# Calls need 7881 and UDP 7882 free: checked by holding them, as an update
# to a server whose call server doesn't run does.
check_call_ports() {
    local err
    docker rm -f moose-port-check >/dev/null 2>&1 || :
    err="$(docker run -d --rm --name moose-port-check -p 7881:7881 -p 7882:7882/udp "$(caddy_image)" \
        caddy respond --listen :80 ok 2>&1 >/dev/null)" || ports_fail "$err" tcp:7881 udp:7882
    docker rm -f moose-port-check >/dev/null 2>&1 || :
}

# The domain must resolve, and reach this machine on port 80, before
# anything starts: a temporary responder answers with a fresh token.
check_dns() {
    local domain address err token seen i ip url caddy
    domain="$1"
    doing "Checking that $domain points at this machine"
    address="$(resolve "$domain")"
    [ -n "$address" ] \
        || fail "$domain doesn't resolve yet. Point an A record (and AAAA, if this machine has IPv6) for $domain at this machine, wait a few minutes, then run this again. $SAFE"
    caddy="$(caddy_image)"
    image_id "$caddy" >/dev/null || err="$(docker pull -q "$caddy" 2>&1)" \
        || fail "Couldn't download Caddy from Docker Hub. Docker said: $(printf '%s\n' "$err" | last_line) $SAFE"
    token="$(random_hex)"
    # A responder left by an interrupted run would hold the ports.
    docker rm -f moose-dns-check >/dev/null 2>&1 || :
    # Holding every port also shows they're free. 7881 answers too, so the
    # call address can be tried below.
    err="$(docker run -d --rm --name moose-dns-check -p 80:80 -p 443:443 -p 127.0.0.1:14443:443 \
        -p 7881:80 -p 7882:7882/udp "$caddy" \
        caddy respond --listen :80 "$token" 2>&1 >/dev/null)" || ports_fail "$err" tcp:80 tcp:443 tcp:14443 tcp:7881 udp:7882
    seen=""
    i=0
    while [ "$i" -lt 10 ] && [ "$seen" != "$token" ]; do
        [ "$i" = 0 ] || sleep 1
        seen="$(curl -fsS --connect-timeout 3 --max-time 5 "http://$domain/" 2>/dev/null || :)"
        i=$((i + 1))
    done
    if [ "$seen" = "$token" ]; then
        ok "$domain points at this machine ($address)"
    elif [ -n "$SKIP_DNS_CHECK" ]; then
        warn "$domain ($address) didn't reach this machine from here; going on, as you asked"
    else
        dns_fail "$domain" "$address"
    fi
    ip="$(public_ip "$domain")" || exit 1
    case "$ip" in *:*) url="http://[$ip]:7881/" ;; *) url="http://$ip:7881/" ;; esac
    # Only a warning, since a router may not let a machine reach its own
    # public address.
    if [ -z "$SKIP_DNS_CHECK" ] && [ "$(curl -fsS --connect-timeout 3 --max-time 5 "$url" 2>/dev/null || :)" != "$token" ]; then
        warn "Calls will be sent to $ip, and that didn't reach this machine on port 7881."
        say "   If $domain goes through a proxy (such as Cloudflare's), calls won't work: run"
        say "   this again with MOOSE_PUBLIC_IP set to this machine's own public address."
        say "   Otherwise check that a firewall allows TCP 7881 and UDP 7882."
    fi
    docker rm -f moose-dns-check >/dev/null 2>&1 || :
}

# Why the domain may not reach this machine, by the likeliest case.
dns_fail() { # dns_fail <domain> <its address>
    local mine anyway to
    mine="$(own_address)"
    anyway="If you're sure it reaches this machine from outside, run the same command with --skip-dns-check at the end. $SAFE"
    to="$(curl -sS -o /dev/null -w '%{http_code} %{redirect_url}' --connect-timeout 3 --max-time 5 "http://$1/" 2>/dev/null || :)"
    case "$to" in
        30?' https://'*)
            fail "$1 ($2) sends visitors on to HTTPS before they reach this machine, as a proxy such as Cloudflare's does. Turn the proxy off for this name (\"DNS only\"), then run this again. $anyway" ;;
    esac
    if [ "$mine" = "$2" ]; then
        fail "$1 points here ($2), but doesn't reach this machine on port 80. Check its firewall: ports 80 and 443 must be open, and 7881 and UDP 7882 for calls. $anyway"
    elif [ -n "$mine" ] && is_private "$mine"; then
        fail "$1 ($2) doesn't reach this machine from here. Its own address is $mine, so it's behind a router or a provider's network. Either that doesn't pass ports 80, 443, 7881 and UDP 7882 on to this machine, or it does, and only this machine can't use its own public name. $anyway"
    fi
    fail "$1 doesn't reach this machine on port 80: it points to $2, and this machine is ${mine:-elsewhere}. Change its DNS record to this machine, wait a few minutes, then run this again. $anyway"
}

# ---- HTTPS ----

# Sets HTTPS to yes, here (it answers on this machine, but not under its
# public address from here, as behind some routers) or no.
https_now() { # https_now <domain>
    if healthz "$1" >/dev/null 2>&1; then HTTPS=yes
    elif HTTPS_SAID="$(healthz "$1" --resolve "$1:443:127.0.0.1" 2>&1 >/dev/null)"; then HTTPS=here
    else HTTPS=no; fi
}

# Asked through the door of the Caddy that runs, if it has one: in private mode
# there's no other way in, and .env may have another door by now. On standard
# input, as others on this machine can read a program's arguments.
healthz() { # healthz <domain> [<option of curl>...]
    local domain door insecure
    domain="$1" insecure=""
    shift
    [ "$TLS" != internal ] || insecure=-k
    door="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$(container caddy)" 2>/dev/null | sed -n 's/^MOOSE_DOOR=//p')"
    # shellcheck disable=SC2086 # $insecure is one option or none
    printf 'url = "https://%s/%shealthz"\n' "$domain" "${door:+$door/}" | curl -fsS $insecure --max-time 5 "$@" -K -
}

wait_https() { # wait_https <domain> <seconds>
    local until_then
    until_then=$(($(date +%s) + $2))
    while https_now "$1"; [ "$HTTPS" = no ]; do
        [ "$(date +%s)" -lt "$until_then" ] || return 1
        sleep 2
    done
}

why_no_https() {
    local said
    said="$(why_no_certificate)"
    printf '%s' "${said:-$(printf '%s\n' "$HTTPS_SAID" | last_line)}"
}
why_no_certificate() {
    docker logs --tail 300 "$(container caddy)" 2>&1 | grep '"level":"error"' | grep -i 'certificate\|acme\|challenge' \
        | sed -n 's/.*"error":"\(\([^"\\]\|\\.\)*\)".*/\1/p' | last_line
}

# When the certificate that this machine shows ends, in seconds, and how much
# of its time is left, in percent. The web server renews it with a third left.
# Nothing where it is the machine's own, or none is shown.
certificate() { # certificate <domain>
    [ "$(setting MOOSE_TLS)" = internal ] || time_of_certificate "$1" -k --resolve "$1:443:127.0.0.1"
}
# A proxy of the owner's in front shows one of its own. Whether that one checks
# this machine's can't be seen from here, so an end of this one is told all the
# same. The sure sign: under its public name the server shows another
# certificate, one that browsers take.
is_behind_proxy() { # is_behind_proxy <domain>
    local own shown
    own="$(certificate "$1")" shown="$(time_of_certificate "$1")"
    [ -n "$own" ] && [ -n "$shown" ] && [ "${own% *}" != "${shown% *}" ]
}
time_of_certificate() { # time_of_certificate <domain> [<option of curl>...]
    local domain from ends now
    domain="$1"
    shift
    from="$(curl -sSvo /dev/null --max-time 5 "$@" "https://$domain/healthz" 2>&1 | sed -n 's/^\* *\(start\|expire\) date: /\1 /p')"
    ends="$(seconds_of "$(printf '%s\n' "$from" | sed -n 's/^expire //p')")" from="$(seconds_of "$(printf '%s\n' "$from" | sed -n 's/^start //p')")" now="$(date +%s)"
    [ "$ends" -gt "$from" ] && [ "$from" -gt 0 ] || return 0
    echo "$ends $(((ends - now) * 100 / (ends - from)))"
}

say_https() { # say_https <domain>: what https_now or wait_https found
    case "$HTTPS" in
        yes) ok "HTTPS works: https://$1" ;;
        here) warn "HTTPS works on this machine, but https://$1 couldn't be reached from here. Open it on a phone off your Wi-Fi." ;;
        no) warn "https://$1 doesn't work: $(why_no_https)" ;;
    esac
}

# ---- Getting the files and images ----

# Everything is put in next/ first, and checked there.

# Whether an image is of a release: one this script loaded, or named as
# releases before 0.9.0 were to be published.
is_release_image() {
    case "$1" in moose-release:* | ghcr.io/commvnist/moose | ghcr.io/commvnist/moose[:@]*) return 0 ;; esac
    return 1
}

# Stops unless it's plain what the server is to run: the signed releases, or
# what its owner built, which nothing here can check, so they have to name it.
# Said before anything is asked of who installs, such as a name in DNS.
runs_here() {
    [ -z "$SOURCE" ] && [ "$(uname -m)" != x86_64 ] || return 0
    fail "Moose's releases run on 64-bit Intel and AMD processors, and this machine has another kind: $(uname -m), as a Raspberry Pi and many small rented machines do. Use a machine with an Intel or AMD processor. If you know how to build software, \"Building it yourself\" in docs/self-hosting.md may work here, but nobody has tried. $SAFE"
}

# Makes the folder in which everything new is put together first, and sees that
# what is small fits in it: on a full disk each step would fail in its own way.
make_next() {
    { mkdir -p -m 700 "$NEXT" && head -c 262144 /dev/zero > "$NEXT/.room" && rm "$NEXT/.room"; } 2>> "$LOG" || fail "$(no_room) $SAFE"
}

choose_software() { # choose_software <the image it followed until now, if any> <command to go over to releases>
    local image build
    image="${IMAGE:-$1}"
    build="MOOSE_IMAGE=${image:-moose} MOOSE_SOURCE=/path/to/Moose/deploy MOOSE_PULL=never"
    if [ -n "$SOURCE" ]; then
        [ -f "$SOURCE/compose.yaml" ] || fail "MOOSE_SOURCE is $SOURCE, which isn't a folder here with a compose.yaml. It's for a server you build from source, and names the folder deploy of that source. For the signed releases, leave it out. $SAFE"
        { [ -n "$image" ] && ! is_release_image "$image"; } || fail "With MOOSE_SOURCE, name the server image you built from the same source too: MOOSE_IMAGE=moose, say. For the signed releases, leave both out. $SAFE"
    elif [ -n "$IMAGE" ]; then
        fail "MOOSE_IMAGE names an image of your own, which can't be checked here. To run it all the same, name the source it was built from too: $build. For the signed releases, leave it out. $SAFE"
    elif [ -n "$image" ] && ! is_release_image "$image"; then
        fail "This server runs an image its owner built or chose ($image), not a signed release. To go over to the signed releases: sudo $2. To go on with your own, build it again and run the same command with: $build. $SAFE"
    fi
}

# A rollback holds until --newest ends it: a build named without that would
# run while the server still says it is held.
refuse_while_held() {
    [ -z "$IMAGE$SOURCE" ] || fail "This server stays at $(cat "$GOOD/version" 2>/dev/null) since the rollback on $(sed -n 1p "$DIR/.held"), so the build that MOOSE_IMAGE and MOOSE_SOURCE name wasn't used. To go over to it, give both again with: sudo $MOOSE update --newest. To stay, leave both out. $SAFE"
}

not_the_signed() { # not_the_signed <name>
    fail "$1 from $FROM isn't the file that was signed, so it wasn't used. It was damaged or changed on the way: run this again. If it stays so, someone may have changed it there: SECURITY.md in the repository says how to report it. $SAFE"
}

download() { # download <name> <to> <most bytes>
    local said code had tries ends left
    if [ -d "$FROM" ]; then
        [ -e "$FROM/$1" ] || true > "$NEXT/.gone"
        cp "$FROM/$1" "$2" 2>/dev/null || fail "Couldn't copy $1 from $FROM. $SAFE"
    else
        rm -f "$2"
        tries=0
        # Other commands wait meanwhile, so it ends: after 10 minutes, and 20
        # seconds more for each MB. That is a line of 400 kbit/s.
        ends=$(($(date +%s) + 600 + $3 / 50000))
        # Where the network breaks off, what came stays and the rest is asked
        # for, as long as each try brings some. The whole is checked later.
        while :; do
            code=0 had="$(stat -c %s "$2" 2>/dev/null || echo 0)" tries=$((tries + 1)) left=$((ends - $(date +%s)))
            [ "$left" -gt 0 ] || { code=28 said="It took longer than $(((600 + $3 / 50000) / 60)) minutes"; break; }
            # shellcheck disable=SC2046 # an option and its value, or nothing
            # Nor does it write more than the most bytes, which a curl before 8.4
            # doesn't see to where the other side names no length.
            said="$(ulimit -c 0; ulimit -f $(($3 / 512 + 1)); curl -fsSL --connect-timeout 20 --speed-limit 1000 --speed-time 60 --max-time "$left" --max-filesize "$3" $([ "$had" = 0 ] || echo -C -) "$FROM/$1" -o "$2" 2>&1)" || code=$?
            case "$code" in 18 | 28 | 35 | 52 | 55 | 56 | 92) ;; *) break ;; esac
            [ "$tries" -lt 30 ] && [ "$(stat -c %s "$2" 2>/dev/null || echo 0)" -gt "$had" ] || break
            sleep 2
        done
        # 63, or 153 where the system stopped it: longer than the most bytes, which the signed one isn't.
        case "$code" in 63 | 153) not_the_signed "$1" ;; esac
        # Not there, which is another thing than no answer: see `offered`.
        case "$said" in *'returned error: 404'*) true > "$NEXT/.gone" ;; esac
        [ "$code" = 0 ] || fail "Couldn't download $1 from $FROM. $(printf '%s\n' "$said" | last_line) $SAFE"
    fi
}

# Fills next/ with what a release says of itself, checked. Sets VERSION and
# FROM, where its other files are.
get_release() { # get_release <newest | its version>
    local said f
    case "$1" in newest) FROM="$RELEASES/latest/download" ;; *) FROM="$RELEASES/download/v$1" ;; esac
    FROM="${MOOSE_RELEASE:-$FROM}"
    command -v ssh-keygen >/dev/null 2>&1 || fail "ssh-keygen isn't installed, and it checks who signed a release. Install it (the package openssh-client on Debian and Ubuntu), then run this again. $SAFE"
    # Asked for nothing it can do, one that knows signatures says what's missing.
    case "$(ssh-keygen -Y verify 2>&1 < /dev/null || :)" in
        *'unknown option'* | *'illegal option'*) fail "This machine's ssh-keygen is too old to check who signed a release: it takes OpenSSH 8.1 or later$(ssh -V 2>&1 | sed -n 's/^\(OpenSSH_[^ ,]*\).*/, and this is \1/p'). Update the system, then run this again. $SAFE" ;;
    esac
    make_next
    for f in SHA256SUMS SHA256SUMS.sig; do download "$f" "$NEXT/$f" 1000000; done
    : > "$NEXT/.answered"
    printf '%s' "$SIGNERS" > "$NEXT/.signers" || fail "$(no_room) $SAFE"
    said="$(ssh-keygen -Y verify -f "$NEXT/.signers" -I releases@moose -n moose-release -s "$NEXT/SHA256SUMS.sig" < "$NEXT/SHA256SUMS" 2>&1)" \
        || fail "The release at $FROM isn't signed with a key this server trusts, so none of it was used. Someone may have changed it, or the release key was replaced. Don't get past this with another install script or key from that page or its repository: they may have been changed too. Ask people you know who run a server, or the maintainers elsewhere. More: \"If a release is refused\" in docs/releases.md. ssh-keygen said: $(printf '%s\n' "$said" | last_line) $SAFE"
    rm -f "${NEXT:?}/RELEASE"
    fetch RELEASE
    read_release
    [ "$1" = newest ] || [ "$VERSION" = "$1" ] || fail "The release at $FROM is $VERSION, not $1, so it wasn't used. $SAFE"
}

read_release() {
    VERSION="$(sed -n '1s/^Moose v\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)$/\1/p' "$NEXT/RELEASE")"
    [ -n "$VERSION" ] || fail "The release's file RELEASE doesn't say which version it is. $SAFE"
    # No longer by the name "latest", which may come to mean another.
    FROM="${MOOSE_RELEASE:-$RELEASES/download/v$VERSION}"
}

# An old release is signed too: whoever offers one could bring back what a
# newer one mended, and the database may be past it.
refuse_older() { # refuse_older <the newest version that ran here, or nothing if that isn't known>
    case "$1" in
        '') fail "Which version this server runs couldn't be told, so neither could whether $VERSION is newer. What's wrong: sudo $MOOSE doctor. $SAFE" ;;
    esac
    [ "$(printf '%s\n' "$1" "$VERSION" | sort -V | head -n 1)" = "$1" ] \
        || fail "The release offered is $VERSION, which is older than $1, which has run here, so it wasn't used. Look at $RELEASES: if it shows $1 or a newer one, run this again later; if not, something is wrong there, and SECURITY.md in the repository says how to report it. To go back a version on purpose: sudo $MOOSE rollback. $SAFE"
}

# The newest of the versions given, a line each. Others than those of a
# release ("an unknown version") don't count.
newest_of() { grep -x '[0-9][0-9.]*' | sort -V | tail -n 1; }

# What files say a version is, a line each: 0.8.1 ended its own without a
# newline. One that isn't there says nothing.
versions_in() { # versions_in <file>...
    local f
    for f in "$@"; do [ ! -f "$f" ] || { cat "$f"; echo; }; done
}

size_of() { sed -n "s/^size \([0-9][0-9]*\) $1\$/\1/p" "$NEXT/RELEASE" 2>/dev/null || :; } # size_of <file of the release>: in bytes

# Puts one file in next/: from the release if it is the one signed, or from
# the source the owner named.
fetch() { # fetch <name>
    local sum size
    if [ -n "$SOURCE" ]; then
        cp "$SOURCE/$1" "$NEXT/$1.new" 2>/dev/null || fail "Couldn't copy $1 from $SOURCE to $NEXT. $SAFE"
    else
        sum="$(awk -v f="$1" 'substr($0, 65) == "  " f { print $1 }' "$NEXT/SHA256SUMS")"
        [ -n "$sum" ] || fail "The release at $FROM has no $1, so it can't be installed this way, as those before 0.9.0 can't. If a newer one is on its way, run this again later. $SAFE"
        size="$(size_of "$1")"
        download "$1" "$NEXT/$1.new" "${size:-1000000}"
        [ "$(sha256sum < "$NEXT/$1.new" | cut -d ' ' -f 1)" = "$sum" ] || not_the_signed "$1"
    fi
    [ "$1" != compose.yaml ] || fit_docker "$NEXT/$1.new"
    chmod 644 "$NEXT/$1.new"
    mv "$NEXT/$1.new" "$NEXT/$1"
}

# A Docker before 25, or a Compose of then, doesn't take a file with
# start_interval. There a part is asked every 5 seconds all the time.
fit_docker() { # fit_docker <compose.yaml>
    local api
    grep -q '^  start_interval:' "$1" || return 0
    api="$(docker version -f '{{.Server.APIVersion}}' 2>> "$LOG")" || api=""
    if [ -n "$api" ] && [ "$(printf '%s\n' 1.44 "$api" | sort -V | head -n 1)" = 1.44 ] \
        && printf 'services:\n  a:\n    image: a\n    healthcheck:\n      test: ["CMD", "a"]\n      start_period: 1m\n      start_interval: 1s\n' \
        | docker compose -p moose -f - config -q >> "$LOG" 2>&1; then return 0; fi
    sed -i -e '/^  start_interval:/d' -e 's/^  interval: 30s$/  interval: 5s/' -e 's/^  retries: 4$/  retries: 20/' "$1" 2>> "$LOG" || fail "$(no_room) $SAFE"
}

# The newest version's own script, which knows best which files that version
# has: get_rest, in that script, fetches them.
get_newest() { # get_newest [<the newest version that ran here>]
    make_next
    if [ -z "$SOURCE" ]; then
        get_release newest
        # Nothing ran here yet, but this script is of a release too.
        if [ "$#" != 0 ]; then refuse_older "$1"
        elif [ -z "${MOOSE_RELEASE:-}" ] && [ "$(printf '%s\n' "$OWN_VERSION" "$VERSION" | sort -V | head -n 1)" != "$OWN_VERSION" ]; then
            fail "The release offered is $VERSION, which is older than this script, of $OWN_VERSION, so it wasn't used. Look at $RELEASES: if it shows $OWN_VERSION or a newer one, run this again later; if not, something is wrong there, and SECURITY.md in the repository says how to report it. $SAFE"
        fi
    fi
    fetch install.sh
}

# Has that script go on, if it isn't the one that runs. It is told 2: what
# next/ has of a release is checked. A script from before 0.9.0 says 1, and
# checked nothing.
is_handed_over() { [ "${MOOSE_HANDED_OVER:-}" = 2 ]; }
hand_over() { # hand_over <command> [<argument>...]
    [ "${MOOSE_HANDED_OVER:-}" = 1 ] || ! cmp -s "$NEXT/install.sh" "$0" || return 0
    [ -z "$IMAGE" ] || export MOOSE_IMAGE="$IMAGE"
    if [ -n "$BACKUP_KEY" ]; then
        # Through a pipe: others can read an argument, and a file stays on
        # the disk.
        set -- "$@" --key-file -
        # One is left where this was cut off before.
        rm -f "$NEXT/.key"
        mkfifo -m 600 "$NEXT/.key" || fail "Couldn't hand the key on to the newest script. $SAFE"
        printf '%s\n' "$BACKUP_KEY" > "$NEXT/.key" &
        exec < "$NEXT/.key"
    fi
    MOOSE_HANDED_OVER=2 MOOSE_DIR="$DIR" exec sh "$NEXT/install.sh" "$@"
}

get_rest() {
    local f
    [ -n "$SOURCE" ] || read_release
    for f in $STACK $TOOLS; do [ "$f" = install.sh ] || fetch "$f"; done
}

# Docker says it has an image before all of it is on the disk. After a power cut
# soon after that, it would hold one whose programs are empty, and take it for
# whole for ever.
flush_images() {
    local f
    for f in "$(docker info -f '{{.DockerRootDir}}' 2>/dev/null)" /var/lib/containerd; do
        [ ! -d "$f" ] || sync -f "$f" 2>> "$LOG" || sync
    done
}

# Has Docker hold the server image of the release next/ is about.
get_image() {
    local size mb free folder state
    if image_id "moose-release:$VERSION" >/dev/null; then
        [ "$(version_of "moose-release:$VERSION")" = "an unknown version" ] || return 0
        # A power cut left it without its programs. As long as a container of it
        # is there, one that never ran too, Docker takes the same broken files again.
        for state in created exited dead restarting; do docker ps -aq --filter "ancestor=moose-release:$VERSION" --filter "status=$state"; done \
            | sort -u | xargs -r docker rm -f >> "$LOG" 2>&1 || :
        docker rmi -f "moose-release:$VERSION" >> "$LOG" 2>&1 || :
    fi
    runs_here
    size="$(size_of "$IMAGE_FILE")" mb=$((${size:-0} / 1000000))
    # The file, and what Docker makes of it: unpacked it's a few times that.
    for folder in "$DIR" "$(docker info -f '{{.DockerRootDir}}' 2>/dev/null)"; do
        free="$(free_kb "$folder")"
        [ -z "$free" ] || [ "$free" -gt $((mb * 8000 + 1048576)) ] \
            || fail "The disk is nearly full: the new version needs $((mb * 8)) MB while it's put in place and must leave 1 GB free, and $folder has $((free / 1024)) MB. $SAFE"
    done
    doing "Downloading the server $VERSION ($mb MB)"
    fetch "$IMAGE_FILE"
    docker load -q -i "$NEXT/$IMAGE_FILE" >> "$LOG" 2>&1 || fail "Docker couldn't load the server image. $(last_line < "$LOG") $SAFE"
    rm -f "${NEXT:?}/${IMAGE_FILE:?}"
    flush_images
    image_id "moose-release:$VERSION" >/dev/null || fail "The release's image isn't called moose-release:$VERSION, so it wasn't used. $SAFE"
    ok "Downloaded the server $VERSION ($mb MB), signed with the release key"
}

age_works() { "$AGE" --version && "$AGE_KEYGEN" --version; } >/dev/null 2>&1

# Puts the age an image on this machine has beside the one in use.
age_of() { # age_of <image>
    rm -rf "${AGE_DIR:?}.part"
    mkdir -m 755 "$AGE_DIR.part" 2>> "$LOG" || return 1
    [ -z "$1" ] || docker run --rm --pull never --network none --entrypoint tar "$1" -C /usr/local/bin -cf - age age-keygen 2>> "$LOG" \
        | tar -xf - --no-same-owner -C "$AGE_DIR.part" 2>> "$LOG" || :
    [ -s "$AGE_DIR.part/age" ] && [ -s "$AGE_DIR.part/age-keygen" ]
}

# After an update, uses the age of its image where one is in use. That stays
# if the image has none that runs here.
renew_age() {
    [ -d "$AGE_DIR" ] || return 0
    if age_of "$(setting MOOSE_IMAGE)" && ! { cmp -s "$AGE_DIR.part/age" "$AGE" && cmp -s "$AGE_DIR.part/age-keygen" "$AGE_KEYGEN"; } \
        && { "$AGE_DIR.part/age" --version && "$AGE_DIR.part/age-keygen" --version; } >/dev/null 2>&1; then
        { rm -rf "${AGE_DIR:?}" && mv "$AGE_DIR.part" "$AGE_DIR"; } 2>> "$LOG" || warn "Couldn't write $AGE_DIR. The next backup gets age again"
    fi
    rm -rf "${AGE_DIR:?}.part"
}

# Gets age if it isn't there or doesn't run: from the server image on this
# machine, or else, as a server held at a version before 0.10.0 or a new
# machine has none with it, from the signed release this script is part of.
ensure_age() {
    ! age_works || return 0
    doing "Getting age, which encrypts backups and opens them"
    if ! age_of "${IMAGE:-$(setting MOOSE_IMAGE)}"; then
        # Apart from what next/ is being filled with.
        (
            NEXT="$NEXT/age" SOURCE=""
            # A folder or page the owner names may have another version.
            get_release "$([ -n "${MOOSE_RELEASE:-}" ] && echo newest || echo "$OWN_VERSION")"
            fetch "$AGE_FILE"
            tar -xzf "$NEXT/$AGE_FILE" --no-same-owner -C "$AGE_DIR.part" 2>> "$LOG" || fail "Couldn't unpack $AGE_FILE. $(last_line < "$LOG") $SAFE"
        ) || exit 1
    fi
    { rm -rf "${AGE_DIR:?}" && mv "$AGE_DIR.part" "$AGE_DIR"; } 2>> "$LOG" || fail "Couldn't write $AGE_DIR. $(last_line < "$LOG") $SAFE"
    age_works || fail "The program age, which encrypts backups and opens them, doesn't run here: $("$AGE" --version 2>&1 | last_line) $SAFE"
    clear_line
}

# Whether an image has a name only this machine gives, so no registry has it.
is_ours() { case "$1" in moose-release:* | moose-backup:* | moose-good:*) return 0 ;; esac; return 1; }

# Whether the version that runs is a signed release. After a rollback the
# third line of .held says so, as its image has another name then.
runs_release() {
    case "$(setting MOOSE_IMAGE)" in moose-release:*) return 0 ;; moose-backup:*) [ "$(sed -n 3p "$DIR/.held" 2>/dev/null)" = release ] ;; *) return 1 ;; esac
}

# A release's image that was cleaned up since: its page still has it.
bring_back() { # bring_back <image> <its version>
    # What a source folder has is unchecked, and this is to be a release's.
    SOURCE=""
    get_release "$2"
    get_image
    [ "$1" = "moose-release:$2" ] || docker tag "moose-release:$2" "$1" >> "$LOG" 2>&1 || fail "Docker couldn't name the image $1. $(last_line < "$LOG") $SAFE"
}

# Lets go of the images of releases before the one that runs. Those a backup
# goes back to have a name of their own too.
drop_old_releases() {
    docker images --format '{{.Repository}}:{{.Tag}}' moose-release 2>/dev/null \
        | grep -vxF "$(setting MOOSE_IMAGE)" | xargs -r docker rmi >/dev/null 2>&1 || :
}

pull() { # pull <compose|compose_next> [--policy missing]
    local how said
    how="$1"
    shift
    if [ "${MOOSE_PULL:-}" = never ] || is_ours "$(image_name "$how")"; then
        set -- --policy missing postgres valkey livekit caddy
    fi
    said="$("$how" pull --quiet "$@" 2>&1)" && { flush_images; return 0; }
    printf '%s\n' "$said" >> "$LOG"
    fail "Couldn't download the server. Docker said: $(printf '%s\n' "$said" | last_line) $SAFE"
}

# Copies files from next/ to where the server runs from.
put_in_place() { # put_in_place <file>...
    local f
    for f in "$@"; do
        [ -e "$DIR/$f" ] || MADE="$MADE $f"
        cp "$NEXT/$f" "$DIR/$f.new" 2>> "$LOG" && put_in_use "$DIR/$f.new" "$DIR/$f" || fail "Couldn't write $DIR/$f. $SAFE"
    done
}

# ---- Running it ----

# PostgreSQL sets its database up as it starts for the first time, and takes one
# for finished that a power cut left half done. So it does that by itself, and
# until it is done and on the disk .first is there. One that is found so is
# made anew, if nothing at all says that a server used it.
first_database() {
    local there
    there="$(docker volume ls -q 2>> "$LOG")" || return 1
    there="$(printf '%s\n' "$there" | grep -x moose_postgres)" || there=""
    if [ -e "$DIR/.first" ] && [ -n "$there" ]; then
        if never_used; then
            { compose down && docker volume rm moose_postgres; } >> "$LOG" 2>&1 || return 1
            there=""
        else
            rm -f "${DIR:?}/.first" 2>> "$LOG" || return 1
            write_names "$DIR"
        fi
    fi
    if [ -z "$there" ]; then put_text "$DIR/.first" "$(date -u +%FT%TZ)" || return 1; fi
    [ -e "$DIR/.first" ] || return 0
    compose up -d --wait postgres >> "$LOG" 2>&1 && sync -f "$(docker volume inspect -f '{{.Mountpoint}}' moose_postgres)" 2>> "$LOG" || return 1
    # Nothing uses the database while that says it may be thrown away.
    rm -f "${DIR:?}/.first" 2>> "$LOG" || return 1
    write_names "$DIR"
}

# Whether no server ever used the database: nothing here is of one, and on the
# disk the database has no table of anyone's. What PostgreSQL makes for itself
# has numbers below 16384.
never_used() {
    local at files theirs
    [ ! -d "$GOOD" ] && [ ! -d "$GOOD.old" ] && theirs="$(containers moosed)" && [ -z "$theirs" ] && { is_half_restored || [ -z "$(backups)" ]; } || return 1
    at="$(docker volume inspect -f '{{.Mountpoint}}' moose_postgres 2>> "$LOG")" && [ -d "$at" ] || return 1
    files="$(find "$at" -type f -path '*/base/*' -name '[1-9]*' 2>> "$LOG")" || return 1
    [ -z "$(printf '%s\n' "$files" | sed 's|.*/||; s/[^0-9].*//' | awk '$1 >= 16384')" ]
}

start_stack() {
    { mkdir -p "$DIR/state" && chmod 755 "$DIR/state"; } 2>> "$LOG" || :
    make_asked || :
    # Compose waits for the parts that others need, but starts none again that
    # hangs. It gives up on that one.
    make_page \
        && restart_ill \
        && wait_for_data \
        && ! makes_way \
        && caddy_first \
        && first_database \
        && compose up -d >> "$LOG" 2>&1 \
        && restart_ill \
        && wait_healthy \
        && use_caddyfile \
        && { use_file livekit livekit.yaml /etc/livekit.yaml || case " $BROKEN " in *' livekit '*) ;; *) false ;; esac; }
}

# The database and the link between processes, where they run but aren't well
# yet: they were just started again, or the database is putting itself right.
wait_for_data() {
    local s c until_then
    for s in postgres:600 valkey:60; do
        until_then=$(($(date +%s) + ${s#*:})) c="$(container "${s%:*}")"
        while [ -n "$c" ] && [ "$(docker inspect -f '{{.State.Status}}' "$c" 2>/dev/null)" = running ] && ! is_healthy "$c" && [ "$(date +%s)" -lt "$until_then" ] && ! makes_way; do sleep 1; done
    done
    return 0
}

# Docker starts a part again that ended, but not one that runs and no longer
# answers. A database that answers "not yet" is putting itself right after a
# power cut, and needs the time. The parts that need another are left until that
# one is well: it may be all that is wrong with them. The two at the door
# and the link between processes need none.
restart_ill() { # restart_ill [<checks that failed in a row> <seconds it runs already>]
    local s c well code
    well=1
    for s in postgres valkey livekit moosed caddy front; do
        for c in $(containers "$s"); do
            ! is_healthy "$c" || continue
            ! makes_way || return 0
            if is_ill "$c" "${1:-1}" "${2:-0}" && { [ -n "$well" ] || case "$s" in valkey | caddy | front) ;; *) false ;; esac; }; then
                code=2
                [ "$s" != postgres ] || { code=0; timeout 10 docker exec "$c" pg_isready -q -U moose -d moose 2>> "$LOG" || code=$?; }
                if [ "$code" -gt 1 ]; then
                    was_cut_off || { only_start && note_try; } || :
                    # shellcheck disable=SC2086 # setsid and its option, or nothing
                    $HELD docker restart -t 30 "$c" >> "$LOG" 2>&1 && RESTARTED="$RESTARTED $s"
                fi
            fi
            case "$s" in postgres | valkey) well="" ;; esac
        done
    done
    return 0
}
RESTARTED=""
is_ill() { # is_ill <container> <checks that failed in a row> <seconds it runs already>
    local state
    state="$(docker inspect -f '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}} {{.State.Health.FailingStreak}}{{else}}- 0{{end}} {{.State.StartedAt}}' "$1" 2>/dev/null)" || return 1
    # shellcheck disable=SC2086 # its words
    set -- "$2" "$3" $state
    [ "${3:-}/${4:-}" = running/unhealthy ] && [ "$5" -ge "$1" ] && [ $(($(date +%s) - $(seconds_of "$6"))) -ge "$2" ]
}

# What the machine does each minute.
each_minute() {
    # Left by what was cut off as it had the server start again.
    [ ! -e "$DIR/.stopping" ] || [ -e "$DIR/.stopped" ] || is_locked "$DIR/.lock" || rm -f "${DIR:?}/.stopping"
    if [ -e "$DIR/.stopped" ] && ! is_locked "$DIR/.lock"; then
        if ! any_runs; then
            [ ! -e "$DIR/.stopping" ] || (MAKES_WAY=1; lock; end_stop) || :
            return 0
        fi
        # With the lock, as `moose stop` may be about to stop it.
        (MAKES_WAY=1; lock; started_by_hand) || :
    fi
    end_cut_off
    restart_stuck
    look_if_renewed
    asked_for
}

# Each minute: a change that was cut off is undone, also where only the command
# that made it was stopped, or Docker, and the machine ran on. One that doesn't
# start is tried again and again, after 1 minute, 2, 4 and so on up to 64, and
# each minute is looked whether it runs by now.
end_cut_off() {
    was_cut_off && ! is_half_restored && { is_only_start || [ -d "$GOOD" ] || [ -d "$GOOD.old" ]; } && { is_time_again || { is_only_start && all_run; }; } && docker_is_up || return 0
    ! is_locked "$DIR/.lock" || return 0
    # In a process of its own, which gives the lock back.
    (TRY_AGAIN=1 MAKES_WAY=1; begin) || :
}
TRY_AGAIN=""
# "stop", "start" or "private" for these commands: what a cut-off change needs differs.
DOES=""
is_time_again() {
    local tries since
    since=$(($(date +%s) - $(stat -c %Y "$DIR/.changing" 2>/dev/null || echo 0)))
    # A time to come is of a try that couldn't be counted (`note_try`), or, where
    # it is further off, of a clock that was wrong.
    [ "$since" -ge 0 ] || { [ "$since" -lt -480 ]; return; }
    tries="$(tries)"
    [ "$tries" -gt 0 ] || return 0
    [ "$tries" -le 7 ] || tries=7
    [ "$since" -ge $((60 << (tries - 1))) ]
}

# One such try. It has the lock for some minutes at most, and lets go of it where
# a command waits: whether the server runs by then is seen the next minute. A
# part that hangs is started again only after 10 minutes, as one may have much
# to do in a big database.
try_to_start() {
    local i
    all_run || { note_try; restart_ill 6 600; }
    # Starts nothing twice, and waits for none, as `up -d` would.
    { mkdir -p "$DIR/state" && chmod 755 "$DIR/state"; } 2>> "$LOG" || :
    make_asked || :
    ! makes_way && make_page && first_database && compose up --no-start >> "$LOG" 2>&1 || return 1
    compose ps -aq 2>> "$LOG" | xargs -r docker start >> "$LOG" 2>&1 || return 1
    i=0
    until all_run; do
        [ "$i" -lt 60 ] && ! makes_way || return 1
        i=$((i + 1))
        sleep 1
    done
    # A Caddyfile that Caddy refuses is no reason to start all again.
    { use_caddyfile && use_file livekit livekit.yaml /etc/livekit.yaml; } || :
    seen_running
}
# Counts a try in the mark, up to 9, so that it never grows. Without room for
# that, 8 minutes pass before the next all the same.
note_try() {
    local n
    n=$(($(tries) + 1))
    [ "$n" -le 9 ] || n=9
    if is_only_start && put_text "$DIR/.changing" "$(sed -n '1,2p' "$DIR/.changing")
$n"; then return 0; fi
    touch -d '+8 minutes' "$DIR/.changing" 2>> "$LOG" || :
}

# Each minute: one that hasn't answered for some minutes. At most once in ten
# minutes, as it may be the machine that is too slow. Whether it is well then is
# seen the next minute, by the mark that stays until it is.
restart_stuck() {
    [ -n "$(docker ps -q --filter health=unhealthy --filter label=com.docker.compose.project=moose 2>/dev/null)" ] || return 0
    ! was_cut_off && ! is_locked "$DIR/.lock" || return 0
    MAKES_WAY=1
    lock
    was_cut_off || [ -e "$DIR/.stopped" ] || restart_ill 6 600
    exec 6>&- 9>&-
    MAKES_WAY=""
    [ -z "$RESTARTED" ] || { tell restarted "$(date -u +%FT%TZ)$RESTARTED"; ok "Started again, as it no longer answered:$RESTARTED"; }
}

# Each minute while it is said that the certificate wasn't renewed: once it was,
# that is no longer said.
look_if_renewed() {
    local seen
    [ -n "$(told certificate-ends)" ] || return 0
    seen="$(certificate "$(setting MOOSE_DOMAIN)")"
    if [ -n "$seen" ] && [ "${seen#* }" -ge 25 ]; then tell; fi
}

# The page strangers get in private mode, an empty file that Caddy serves as it
# would any. Caddy tells its time, so that isn't the same on every server: it is
# worked out from this one's own secret, and so comes out the same after a
# restore. An update leaves the file alone.
make_page() {
    local at
    [ ! -f "$DIR/page/index.html" ] || [ -s "$DIR/page/index.html" ] || return 0
    # Some second of two years.
    at=$((1672531200 + 0x$(printf 'page %s' "$(setting LIVEKIT_API_SECRET)" | sha256sum | cut -c 1-8) % 63072000))
    { mkdir -p "$DIR/page" && chmod 755 "$DIR/page" && true > "$DIR/page/.new" && chmod 644 "$DIR/page/.new" \
        && touch -d "@$at" "$DIR/page/.new" && mv "$DIR/page/.new" "$DIR/page/index.html"; } 2>> "$LOG"
}

# ---- What the owner is told (state/) ----
#
# Who runs a server doesn't look at it each day. So the server shows its owner,
# and nobody else, what the machine has to say: when the last backup was made,
# whether the last try failed, which version is the newest. It reads that in
# state/state, a "name: value" in each line. Every program here can read it, so
# it holds no server's name, address or path, and says why something failed in
# one word of a few. Its folder is what the server's container has, since a file
# that is replaced would stay the old one there.

told() { sed -n "s/^$1: //p" "$TOLD" 2>/dev/null | head -n 1; } # told <name>
seconds_of() { date -u -d "$1" +%s 2>/dev/null || echo 0; } # seconds_of <time>
day_of() { date -u -d "$1" '+%-d %b %Y' 2>/dev/null; } # day_of <time>

# Writes it anew: what the machine has now, the names given with their values
# (none takes the line out), and of the others what it said before. Where it
# can't, nothing else fails for it.
tell() { # tell [<name> <value>]...
    (umask 022; mkdir -p "$DIR/state") 2>> "$LOG" || return 0
    # A copy to another machine may end while a command is at work.
    for_root "$DIR/.tell-lock"
    [ -w "$DIR/.tell-lock" ] || return 0
    { flock -w 10 7 || :; tell_it "$@"; } 7> "$DIR/.tell-lock"
}
tell_it() {
    local given text name value
    given=""
    while [ "$#" -gt 0 ]; do
        given="$given$1: $2
"
        shift 2
    done
    text="$(
        now="$(date -u +%FT%TZ)"
        line() { [ -z "$2" ] || printf '%s: %s\n' "$1" "$2"; }
        still() { if printf '%s' "$given" | grep -q "^$1:"; then printf '%s' "$given" | sed -n "s/^$1: //p"; else told "$1"; fi; }
        echo "format: 1"
        line written "$now"
        runs="$(versions_in "$GOOD/version" | newest_of)" newest="$(still newest)"
        line runs "$runs"
        if [ -n "$newest" ]; then
            line newest "$newest"
            line newest-date "$(still newest-date)"
            [ -z "$runs" ] || line newer "$(is_newer "$newest" "$runs" && echo yes || echo no)"
            line asked "$(still asked)"
        fi
        last="$(backups | tail -n 1)"
        [ -z "$last" ] || line backup "$(date -u -d "@$(made_at "$DIR/backups/$last")" +%FT%TZ)"
        line updates "$(updates_on && echo on || echo off)"
        line update-days "$(update_days)"
        say_offer
        say_behind
        last="$(certificate "$(setting MOOSE_DOMAIN)")"
        # One that can't be seen now, as the web server is down, say, isn't renewed for that.
        if [ -z "$last" ]; then [ "$(setting MOOSE_TLS)" = internal ] || line certificate-ends "$(still certificate-ends)"
        elif [ "${last#* }" -lt 25 ]; then line certificate-ends "$(date -u -d "@${last% *}" +%FT%TZ)"; fi
        [ ! -f "$DIR/.held" ] || line held yes
        ! asks_on || line buttons on
        if is_nightly_on; then line nightly yes; line backup-at "$(nightly_at)"; else line nightly no; fi
        line backup-weeks "$(backup_weeks)"
        line encrypted "$(has_key && echo yes || echo no)"
        ! are_away || line away yes
        for name in no-look asked-nothing call-nights updated update-failed update-stuck backup-failed copied copy-failed undone restarted; do line "$name" "$(still "$name")"; done
        line gap "$(gap_until "$now")"
        df -Pk "$(docker info -f '{{.DockerRootDir}}' 2>/dev/null)" "$DIR" 2>/dev/null \
            | awk 'NR > 1 { share = $5 + 0; if (share >= used) { used = share; free = int($4 / 1024) } } END { if (NR > 1) printf "disk-used-percent: %d\ndisk-free-mb: %d\n", used, free }'
    )" || return 0
    # On a full disk this is to be written all the same. So it takes the place
    # of the one before the last, which has its room on the disk already, and
    # all are of one size.
    { printf '%s\n' "$text"; head -c 4096 /dev/zero | tr '\0' '\n'; } | head -c 4096 \
        | dd of="$TOLD.next" bs=4096 count=1 iflag=fullblock conv=notrunc status=none 2>> "$LOG" || return 0
    chmod 644 "$TOLD.next"
    rm -f "$TOLD.last"
    [ ! -f "$TOLD" ] || ln "$TOLD" "$TOLD.last" 2>> "$LOG" || return 0
    put_in_use "$TOLD.next" "$TOLD" || return 0
    [ ! -f "$TOLD.last" ] || mv -f "$TOLD.last" "$TOLD.next"
}

# A time without a sign of life: nothing was written here for more than 36
# hours, though it is each night, and the server was started since. The machine
# was off then, or its disk was put back to an earlier state, which it can't
# tell apart. Its owner can, by `restored`: until then, or for 30 days, it asks.
gap_until() { # gap_until <now>: called where `tell_it` has its `still`
    local before gap c
    before="$(told written)" gap="$(still gap)"
    c="$(container moosed)"
    if [ -n "$before" ] && ! printf '%s' "$given" | grep -q '^gap:' && [ $(($(seconds_of "$1") - $(seconds_of "$before"))) -gt 129600 ] \
        && is_nightly_on && [ -n "$c" ] && [ "$(seconds_of "$(docker inspect -f '{{.State.StartedAt}}' "$c" 2>/dev/null)")" -gt "$(seconds_of "$before")" ]; then
        printf '%s %s' "$before" "$1"
    elif [ -n "$gap" ] && [ $(($(seconds_of "$1") - $(seconds_of "${gap#* }"))) -lt 2592000 ]; then printf '%s' "$gap"; fi
}

is_newer() { [ "$1" != "$2" ] && [ "$(printf '%s\n' "$1" "$2" | sort -V | tail -n 1)" = "$1" ]; } # is_newer <version> <than>

# Notes that JOB failed, if there is one, with a word for why: the one at hand,
# or what is seen to be wrong here.
job_failed() {
    local job
    [ -n "$JOB" ] || return 0
    job="$JOB" JOB=""
    [ -n "$WHY_WORD" ] || WHY_WORD="$(backup_trouble)"
    (tell "$job-failed" "$(date -u +%FT%TZ) $WHY_WORD") 2>/dev/null || :
}
backup_trouble() {
    local free
    free="$(free_kb "$DIR")"
    if [ "${free:-0}" -lt 1048576 ]; then echo disk-full
    elif has_key && ! is_whole_recipient; then echo key-damaged
    elif ! docker info >/dev/null 2>&1; then echo docker
    elif ! is_healthy "$(container postgres)"; then echo database
    elif [ ! -d "$(files_folder)" ]; then echo files
    else echo other; fi
}
say_word() { # say_word <one of those words>: ", as the disk is full", or nothing
    case "$1" in
        disk-full) printf ', as the disk is full' ;;
        key-damaged) printf ', as the public half of the backup key is damaged' ;;
        docker) printf ", as Docker didn't answer" ;;
        database) printf ", as the database didn't run" ;;
        files) printf ", as members' files weren't there" ;;
        busy) printf ', as another command was at work on the server for an hour' ;;
    esac
}

released_on() { sed -n 's/^date \([0-9]\{4\}-[0-9][0-9]-[0-9][0-9]\)$/\1/p' "$NEXT/RELEASE" 2>/dev/null; }

# Waits for each of the server's containers to be well: up to 10 minutes, for a version
# that has much to change in a big database, but not for one that keeps
# stopping.
#
# BROKEN names parts that didn't run before either, and that a change of who
# sees the server doesn't wait for.
BROKEN=""
needed() {
    local c
    for c in $(compose ps -aq 2>/dev/null); do
        [ -z "$BROKEN" ] || case " $BROKEN " in *" $(docker inspect -f '{{index .Config.Labels "com.docker.compose.service"}}' "$c" 2>/dev/null) "*) continue ;; esac
        echo "$c"
    done
}
wait_healthy() {
    local until_then restarts ill c
    until_then=$(($(date +%s) + 600)) restarts="$(count_restarts)"
    while :; do
        ill=""
        for c in $(needed); do is_healthy "$c" || ill=1; done
        [ -n "$ill" ] || return 0
        [ "$(count_restarts)" -lt $((restarts + 4)) ] && [ "$(date +%s)" -lt "$until_then" ] && ! makes_way || return 1
        sleep 2
    done
}

# How often Docker started the containers again because they stopped.
count_restarts() {
    # shellcheck disable=SC2086 # setsid and its option, or nothing
    needed | xargs -r $HELD docker inspect -f '{{.RestartCount}}' 2>/dev/null \
        | awk '{ n += $1 } END { print n + 0 }'
}

# A Caddy that runs takes its new files before the server is replaced, and
# then holds people's requests for the moment the server is away. In the
# other order some of them fail.
#
# The two take port 443 from each other as sharing it is turned on or off, so
# whoever has it no more goes first, and the other comes at once.
caddy_first() {
    local c
    shares "$DIR" || containers front | xargs -r docker rm -f >> "$LOG" 2>&1 || return 1
    c="$(container caddy)"
    [ -n "$c" ] && [ "$(docker inspect -f '{{.State.Status}}' "$c")" = running ] || return 0
    compose up -d --wait --wait-timeout 60 --no-deps caddy >> "$LOG" 2>&1 \
        && { ! shares "$DIR" || compose up -d --wait --wait-timeout 60 --no-deps front >> "$LOG" 2>&1; } && use_caddyfile
}

# Caddy takes a new file while it runs, so nobody is turned away. Its
# container goes on holding the one it started with, so that one doesn't
# say what Caddy runs from; telling Caddy again what it has changes nothing.
use_caddyfile() {
    noted compose exec -T caddy caddy reload --config - --adapter caddyfile < "$DIR/Caddyfile" && return 0
    # One that answers goes on as it was: it refused the file, or couldn't run
    # by it, as with a port that's taken. It listens on 127.0.0.1 alone.
    ! compose exec -T caddy wget -q -O /dev/null http://127.0.0.1:2019/config/ 2>/dev/null || return 1
    # One told not to answer (`admin off`) has to start again.
    if compose exec -T caddy true 2>/dev/null; then
        noted compose exec -T caddy caddy adapt --config - --adapter caddyfile < "$DIR/Caddyfile" || return 1
    fi
    use_file caddy Caddyfile /etc/caddy/Caddyfile
}

# Compose starts a container again when compose.yaml changes, not when a
# file it reads does, and that file was replaced, so the container still
# holds the earlier one.
use_file() { # use_file <service> <file in $DIR> <the file in the container>
    compose exec -T "$1" cat "$3" 2>/dev/null | cmp -s - "$DIR/$2" && return 0
    compose up -d --wait --wait-timeout 60 --no-deps --force-recreate "$1" >> "$LOG" 2>&1
}

# The likeliest reason the server doesn't run: the last error of the first
# container that isn't well, else the last thing Docker said.
why_not() {
    local s c said code silent
    silent=""
    for s in postgres valkey livekit moosed caddy front; do
        c="$(container "$s")"
        [ -n "$c" ] || continue
        ! is_healthy "$c" || continue
        said="$(docker logs --tail 60 "$c" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' \
            | grep -i 'error\|fatal\|panic\|moosed: ' | last_line | sed "s/^[0-9][0-9TZ:.-]* *//; s/^$s: //")"
        [ -z "$said" ] || { printf '%s: %s' "$s" "$said"; return; }
        code="$(docker inspect -f '{{.State.ExitCode}}' "$c" 2>/dev/null)"
        [ "${code:-0}" = 0 ] || silent="${silent:-$s stops as it starts, with exit code $code, and gives no reason.}"
    done
    if [ -n "$silent" ]; then printf '%s' "$silent"; else last_line < "$LOG"; fi
}

# ---- What ran well last (good/) ----

# Keeps what runs now as what to go back to. `ran` is there once it was
# seen running well. Returns 1, with good/ as it was, if it can't.
save_good() {
    local c id f version
    c="$(container moosed)"
    # Without one there is nothing to keep, unless Docker only didn't answer.
    [ -n "$c" ] || { docker_is_up; return; }
    id="$(image_of moosed)" version="$(version_of "$(image_of moosed)")"
    if is_healthy "$c"; then
        put_text "$DIR/.newest-ran" "$({ versions_in "$DIR/.newest-ran"; echo "$version"; } | newest_of)" || return 1
    fi
    rm -rf "${GOOD:?}.part"
    mkdir -m 700 "$GOOD.part" 2>> "$LOG" || return 1
    for f in $STATE; do
        [ ! -f "$DIR/$f" ] || copy_whole "$DIR/$f" "$GOOD.part/$f" || { rm -rf "${GOOD:?}.part"; return 1; }
    done
    { put_text "$GOOD.part/image" "$id" && put_text "$GOOD.part/version" "$version" \
        && { ! is_healthy "$c" || put_text "$GOOD.part/ran" "$(date -u +%FT%TZ)"; }; } || { rm -rf "${GOOD:?}.part"; return 1; }
    write_names "$GOOD.part"
    # Where Docker went away meanwhile, that says less than what is there.
    docker_is_up && [ -n "$id" ] || { rm -rf "${GOOD:?}.part"; return 1; }
    # A name of its own, so cleaning up old images doesn't take it.
    docker tag "$id" moose-good:latest 2>> "$LOG" || :
    rm -rf "${GOOD:?}.old"
    [ ! -d "$GOOD" ] || mv "$GOOD" "$GOOD.old" || return 1
    mv "$GOOD.part" "$GOOD" || return 1
    write_names "$DIR"
    rm -rf "${GOOD:?}.old"
    tell
}

# What a full disk kept from it, or a cut, once there is room and the server is
# seen running. Before that it would be noted as one that never ran well, and
# `rollback` would pass it over for good.
renew_good() { [ ! -f "$GOOD/late" ] || ! is_healthy "$(container moosed)" || save_good || :; }

# After a change that is in place. Where good/ can't be made anew, `late` says
# in the one there that it holds what ran before. Renaming takes no room.
keep_good() {
    ! save_good || return 0
    [ ! -d "$GOOD" ] || mv "$GOOD/ran" "$GOOD/late" 2>/dev/null || (: > "$GOOD/late") 2>/dev/null || :
    warn "What runs now couldn't be kept as what to go back to. $(no_room) Make room: until then no other change is made"
}

# Before a change: what runs now is there to go back to.
need_good() {
    if [ -d "$GOOD" ] && [ ! -f "$GOOD/late" ]; then return 0; fi
    save_good || fail "What runs now has to be kept first, to go back to. $(no_room) $SAFE"
}

# Puts next/ to work. Returns 1, with WHY set, when it didn't run and what
# ran before is back; BACK says whether that runs.
switch() { # switch <domain> <whether HTTPS worked before: yes, here or no>
    local f
    no_interrupt
    OWN_EDITS="" WHY=""
    if ! cmp -s "$DIR/.env" "$GOOD/.env"; then
        # The second line of .changing, for the run that undoes this one.
        OWN_EDITS=edits
        copy_whole "$DIR/.env" "$DIR/.env.failed" || WHY="$(no_room)"
    fi
    [ -n "$WHY" ] || put_text "$DIR/.changing" "$(date -u +%FT%TZ)${OWN_EDITS:+
$OWN_EDITS}" || WHY="$(no_room)"
    if [ -n "$WHY" ]; then
        # A restore has swapped the databases by now.
        [ -f "$DIR/.restoring" ] || fail "$WHY $SAFE"
        go_back "$1"
        return 1
    fi
    no_longer_stopped
    for f in $STATE; do [ ! -f "$NEXT/$f" ] || put_in_use "$NEXT/$f" "$DIR/$f" || WHY="$(no_room)"; done
    [ ! -f "$NEXT/.newest" ] || rm -f "${DIR:?}/.held"
    # Noted before it is tried: if even that stops the machine, it isn't tried
    # again each night.
    # Told again, as what comes next goes by what is noted.
    [ -n "$WHY" ] || [ -z "$TRYING" ] || { tell update-failed "$(date -u +%FT%TZ) $TRYING"; tell; }
    if [ -n "$WHY" ]; then :
    elif start_stack; then
        wait_https "$1" 120 || [ "$2" = no ] || WHY="https://$1 stopped answering: $(why_no_https)"
    else
        WHY="$(why_not)"
        WHY="${WHY:-Docker gave no reason}"
    fi
    if [ -z "$WHY" ]; then
        # From here on it stays, and whoever goes on after a cut only starts it.
        # Until good/ is made anew, `late` says there that it is of before.
        # Renaming takes no room.
        [ ! -d "$GOOD" ] || (: > "$GOOD/late") 2>> "$LOG" || mv "$GOOD/ran" "$GOOD/late" 2>> "$LOG" || :
        put_text "$DIR/.changing" "$(date -u +%FT%TZ)
start
0" || {
            # On a full disk it can't say that. The mark of a restore goes last
            # then: with it all goes back, the database too. Alone, this one would
            # bring back the files and leave the restored database.
            if [ -f "$DIR/.restoring" ]; then rm -f "${DIR:?}/.changing"; write_names "$DIR"; fi
        }
        if [ -f "$DIR/.restoring" ]; then
            # The way back ends before what it leads to goes: a power cut between
            # the two leaves a database too many (forget_loaded), not one too few.
            rm -f "${DIR:?}/.restoring"
            write_names "$DIR"
            drop_database moose_before || :
        fi
        keep_good
        # A part that was ill before is still to be started.
        [ -n "$BROKEN" ] && is_only_start && ! all_run || rm -f "${DIR:?}/.changing"
        rm -f "${DIR:?}/.env.failed"
        write_names "$DIR"
        return 0
    fi
    go_back "$1"
    return 1
}

# Runs what good/ holds, with the database as it is now, or as it was
# before a restore this is taking back.
without_docker() { fail "The server has to go back to what ran before, and Docker doesn't run, so the server is stopped. Nothing is lost. Start Docker (sudo systemctl start docker): the server then goes back by itself within some minutes, or at once with: sudo $MOOSE start.${WHY:+ Why it has to go back: $WHY}"; }

go_back() { # go_back <domain>
    local want
    # There until all is back, so the next command goes on if this is cut off.
    # Not one that says that the files are as they are to be.
    { [ -f "$DIR/.changing" ] && [ "$(sed -n 2p "$DIR/.changing")" != start ]; } || put_text "$DIR/.changing" "$(date -u +%FT%TZ)" || go_back_later
    docker_is_up 300 || without_docker
    swap_back || fail "The restore was stopped, and the database from before it couldn't be put back yet$(! surely_down || printf ', so the server is stopped'). That database is still here, whole. To try again: sudo $MOOSE start. Why: $(last_line < "$LOG")"
    keep_door
    good_files || go_back_later
    # Its image's name may mean the new version by now.
    want="$(image_name compose)"
    if [ "$(image_id "$want")" != "$(cat "$GOOD/image")" ]; then
        case "$want" in
            *@*) ;; # names one version for good
            *) docker tag moose-good:latest "$want" >> "$LOG" 2>&1 || : ;;
        esac
    fi
    BACK=no
    if start_marked; then
        BACK=yes
        wait_https "$1" 30 || :
    else
        docker_is_up || without_docker
    fi
}

# An app or a server that was told the link of the change that is undone would
# be shut out without it. So it works on as the one before does, though it is
# the newer: everyone who comes is told the one there is again, and nobody is
# told this one any more. MOOSE_DOOR_UNDONE says so in .env, where a backup has
# it too. Sets KEPT to what the owner is to know of it. All that goes into good/
# first, so that a run cut off here goes on with it. Not one that a backup
# brought: its owner may have ended it since.
keep_door() {
    local made is before
    KEPT=""
    knows_door "$GOOD" || return 0
    made="$(setting MOOSE_DOOR)" is="$(setting MOOSE_DOOR "$GOOD/.env")" before="$(setting MOOSE_DOOR_BEFORE "$GOOD/.env")"
    is_door "$made" && is_door "$is" && [ "$made" != "$is" ] && [ "$(setting MOOSE_DOOR_BEFORE)" = "$is" ] || return 0
    case "$before" in
        '' | "$made")
            { put_setting MOOSE_DOOR_UNDONE true "$GOOD/.env" && put_setting MOOSE_DOOR_BEFORE "$made" "$GOOD/.env"; } || go_back_later
            KEPT="$(undone_link)" ;;
        *) KEPT="People whose app was open during that change may be shut out, as it may have the link that change made. For them: sudo $MOOSE private link." ;;
    esac
}

# Whether the server runs. 1: it doesn't. 2: Docker didn't say.
any_runs() {
    local seen
    seen="$(docker ps -q --filter label=com.docker.compose.project=moose --filter label=com.docker.compose.service=moosed --filter label=com.docker.compose.oneoff=False 2>> "$LOG")" || return 2
    [ -n "$seen" ]
}
# That it doesn't, only where Docker says so.
surely_down() { # surely_down [<seconds to wait for Docker>]
    local code
    code=0
    docker_is_up "${1:-0}" || return 1
    any_runs || code=$?
    [ "$code" = 1 ]
}

# What says that a change isn't over stays, so `start` goes on with it.
go_back_later() { fail "The server has to go back to what ran before, and can't yet. $(no_room) Nothing is lost.$(! surely_down || printf ' The server is stopped until then.') Make room, then: sudo $MOOSE start.${WHY:+ Why it has to go back: $WHY}"; }

# Puts the files good/ holds back in place: all of them, or returns 1.
good_files() {
    local f
    for f in $STATE; do rm -f "${DIR:?}/$f.new"; done
    for f in $STATE; do
        # What is the same already needs no room.
        [ ! -f "$GOOD/$f" ] || cmp -s "$GOOD/$f" "$DIR/$f" || copy_whole "$GOOD/$f" "$DIR/$f.new" || {
            for f in $STATE; do rm -f "${DIR:?}/$f.new"; done
            return 1
        }
    done
    [ -f "$GOOD/.held" ] || rm -f "${DIR:?}/.held"
    for f in $STATE; do [ ! -f "$DIR/$f.new" ] || put_in_use "$DIR/$f.new" "$DIR/$f" || return 1; done
}

# Whether good/ has all it is for. A script from before 0.10.0 may have left
# files empty there, on a full disk.
is_whole_good() {
    local f
    for f in $STACK .env image; do [ -s "$GOOD/$f" ] || return 1; done
    [ -n "$(setting MOOSE_DOMAIN "$GOOD/.env")" ]
}

image_name() { # image_name <compose|compose_next>: the server image it names
    "$1" config moosed 2>/dev/null | sed -n '/^  moosed:$/,/^  [^ ]/s/^    image: //p' | head -n 1
}

# Docker may be updated, or start again, in the middle of anything.
docker_is_up() { # docker_is_up [<seconds to wait for it>]
    local until_then
    until_then=$(($(date +%s) + ${1:-0}))
    until docker info >/dev/null 2>&1; do
        [ "$(date +%s)" -lt "$until_then" ] || return 1
        sleep 2
    done
}

# .stopped is there where its owner stopped the server with `moose stop`, from
# when it says on. Nothing starts it by itself then, nor while Docker doesn't
# say whether it runs.
is_stopped() { [ -e "$DIR/.stopped" ] && ! any_runs; }
# One that runs all the same was started by hand since, or a `moose stop` was cut
# off before it stopped it. Either way the rest of it is to run too.
started_by_hand() { [ ! -e "$DIR/.stopped" ] || ! any_runs || to_be_started; }
stopped_on() { day_of "$(date -u -r "$DIR/.stopped" +%FT%TZ)"; }
# For a command that has the server run.
no_longer_stopped() {
    [ -e "$DIR/.stopped" ] || return 0
    [ "$DOES" = start ] || ! is_stopped || { clear_line; say "The server was stopped on purpose. This starts it."; }
    to_be_started
}
# .stopped says what .changing says of a server that only has to be started. So
# the one becomes the other by its name, and at no moment there is neither.
to_be_started() {
    if was_cut_off; then rm -f "${DIR:?}/.stopped"; else mv -f "$DIR/.stopped" "$DIR/.changing" 2>> "$LOG" || return 1; fi
    rm -f "${DIR:?}/.stopping"
    write_names "$DIR"
}
# The server first: a stop that is cut off before that didn't stop it, and one
# that is cut off after did. Where Docker doesn't stop that, the rest runs on
# for it.
PARTS="moosed caddy front livekit valkey postgres"
stop_parts() {
    local s
    for s in $PARTS; do
        containers "$s" | xargs -r docker stop -t 60 >> "$LOG" 2>&1 || :
        [ "$s" != moosed ] || ! any_runs || return 1
    done
    return 0
}
# Of a stopped server, what a command that was cut off left running for nothing.
# Without .stopping its owner started that, to look into the database, say.
end_stop() {
    is_stopped && surely_down || return 0
    stop_parts || return 0
    stop_is_done
}
stop_is_done() {
    local s seen
    # Not what its owner runs beside them, by a compose file of their own.
    for s in $PARTS; do
        seen="$(docker ps -q --filter label=com.docker.compose.project=moose --filter "label=com.docker.compose.service=$s" --filter label=com.docker.compose.oneoff=False 2>> "$LOG")" && [ -z "$seen" ] || return 0
    done
    rm -f "${DIR:?}/.stopping"
}

# Every mark there is, in this folder. Whatever stops the script, power or a
# kill, the next command, the job each minute and the one at a start go by
# these alone (scripts/install-test-marks.sh stops it between any two steps).
#
#   mark              written by                      taken away by
#   .stopped          stop, before it stops anything  start, and what changes what runs: by its new name,
#                                                     .changing. Also where the server runs all the same,
#                                                     and by stop, where Docker doesn't stop it or say so
#   .stopping         stop, before .stopped;          stop, once no part runs; the job each minute, which
#                     ensure_postgres, for a backup   stops them where that was cut off. It counts only
#                     or restore of a stopped one     beside .stopped, and goes with it or a minute later
#   .changing         switch, before the first file   switch, once it is seen to run; go_back likewise
#     "edits" in      likewise, where .env was
#     its 2nd line    changed by hand
#     "start" there   only_start and to_be_started: the files and the database are as they are to be.
#                     Any that stops the server or restarts a part of it, and switch and
#                     restore once what they did is to stay. By seen_running, or `stop` once all is stopped
#   .restoring        restore_here, before it swaps   swap_back, once the database from before is back;
#                     the databases                   switch, once the new one is to stay: after .changing
#                                                     where a full disk keeps "start" from that
#     "new" in it     restore on a new machine        only_start, once all is in place
#   good/late         switch, before what it did is   save_good, which makes good/ anew once the server is
#                     to stay; keep_good              seen running: what is in it ran before what runs now
#   good.old          save_good, for a moment         save_good; recover, which gives it its name back
#   .shown            recover: private mode was       private, or say_shown once the server is hidden
#                     undone and strangers see it
#   .first            first_database                  first_database, once the new database is whole
#   .loading          load_database                   forget_loaded, with the databases left over
#
# Which wins, from the top:
#   .restoring "new"  nothing runs yet, and only the same restore goes on
#   .stopped, and no server runs: nothing starts it but its owner. A change that
#                     was cut off waits for that too. One that only had to be
#                     started is over, so that mark goes
#   .stopped, and it runs: that is .changing with "start"
#   .stopped, and Docker doesn't say: it stays, and nothing is started. A `stop` that
#                     can't tell leaves it too, if it was there before
#   .restoring, or .changing without "start": all goes back to good/
#   .changing with "start": what is there is started. No command waits for that
#                     where the server runs or where it was tried before
#   none: the server runs, and Docker starts it with the machine
#
# The locks say who is at work, and end with it: .lock (any change), .wanted (a
# person waits), .minding (the machine by itself), .copy-lock and .tell-lock.
was_cut_off() { [ -f "$DIR/.changing" ] || [ -f "$DIR/.restoring" ]; }

# With "start" in its second line, .changing says that the files and the database
# are as they are to be, and the server only has to be started. The first line
# is when it was stopped, the third how often it was tried in vain.
is_only_start() { [ ! -f "$DIR/.restoring" ] && [ "$(sed -n 2p "$DIR/.changing" 2>/dev/null)" = start ]; }
tries() {
    local n
    n="$(sed -n 3p "$DIR/.changing" 2>/dev/null)"
    case "$n" in '' | *[!0-9]* | ?????*) n=0 ;; esac
    echo "$n"
}
cut_at() { { sed -n 1p "$DIR/.changing" || :; sed -n 1p "$DIR/.restoring" || :; date -u +%FT%TZ; } 2>/dev/null | grep -m 1 '^[0-9]'; }
only_start() {
    ! is_only_start || return 0
    if put_text "$DIR/.changing" "$(cut_at)
start
0"; then rm -f "${DIR:?}/.restoring"; write_names "$DIR"; return 0; fi
    # Without room it is a mark all the same, only of more to be done.
    [ ! -f "$DIR/.restoring" ] || mv -f "$DIR/.restoring" "$DIR/.changing"
    return 1
}

# The only ones to stop the server and to start it by itself: not without a
# mark, and that stays until it runs. Returns 1 where it may run on, and nobody
# may touch its database then.
stop_server() {
    was_cut_off || only_start || return 1
    no_longer_stopped
    # shellcheck disable=SC2086 # setsid and its option, or nothing
    containers moosed | xargs -r $HELD docker stop -t 30 >> "$LOG" 2>&1 || :
    surely_down 20
}
why_not_stopped() { if was_cut_off; then printf "Docker didn't stop the server. %s" "$(last_line < "$LOG")"; else no_room; fi; }
start_marked() {
    no_longer_stopped
    only_start || :
    if [ -n "$TRY_AGAIN" ]; then try_to_start; return; fi
    if start_stack || { ! docker_is_up && docker_is_up 300 && start_stack; }; then seen_running; return 0; fi
    [ -n "$NOTED" ] || ! is_only_start || ! docker_is_up || note_try
    return 1
}
NOTED=""
seen_running() { rm -f "${DIR:?}/.changing"; write_names "$DIR"; renew_good; }

# A change cut off half way (a power cut, a killed script) left files of
# two versions, so what ran before is put back before anything else.
recover() {
    local cut good edits said
    if [ ! -d "$GOOD" ] && [ -d "$GOOD.old" ]; then mv "$GOOD.old" "$GOOD"; fi
    # What there is now is all there is then.
    if [ -d "$GOOD" ] && ! is_whole_good && [ -n "$(setting MOOSE_DOMAIN)" ]; then rm -rf "${GOOD:?}"; fi
    # A restore on a new machine has nothing to go back to: it's run again.
    ! is_half_restored && was_cut_off && [ "$DOES" != stop ] || return 0
    # Not for the job at a start: its owner may have stopped the server while that
    # waited for the lock.
    if [ "$DOES" = start ] && [ -z "$MAKES_WAY" ]; then no_longer_stopped
    elif is_stopped && is_only_start; then
        # A stop that was cut off before it took that away.
        rm -f "${DIR:?}/.changing"
        return 0
    elif is_stopped; then
        [ -z "$MAKES_WAY" ] || return 0
        fail "A change of this server was cut off half way, and then the server was stopped on purpose. To put back what ran before that change, and start it: sudo $MOOSE start. Nothing was changed."; fi
    # Where the server runs, a part of it at most is still to be started. That
    # keeps no command waiting: the job each minute sees to it.
    if is_only_start && [ -z "$TRY_AGAIN" ] && any_runs; then
        ! all_run || seen_running
        return 0
    fi
    [ -d "$GOOD" ] || { is_only_start && [ -n "$TRY_AGAIN" ]; } || return 0
    # Nor does one that was tried in vain.
    if is_only_start && [ "$(tries)" != 0 ] && [ -z "$TRY_AGAIN" ]; then return 0; fi
    if ! has_volume; then
        # Nothing to run: need_database says so, and a restore brings it back.
        [ ! -d "$GOOD" ] || good_files || go_back_later
        rm -f "${DIR:?}/.changing" "${DIR:?}/.restoring"
        return 0
    fi
    cut="$(cut_at)"
    if is_only_start; then
        # `start` does it itself.
        case "$DOES" in private | start) return 0 ;; esac
        doing "Starting the server, which was stopped on $cut"
        read_tls
        # Who gave another command can press Ctrl-C: the mark stays, and says
        # that it was tried, so the next command goes on at once.
        if [ -n "$TRY_AGAIN" ]; then no_interrupt; else note_try; NOTED=1; fi
        start_marked || {
            said="The server was stopped on $cut and doesn't start. Messages and files are untouched. It is tried again by itself, or at once with: sudo $MOOSE start. Why: $(why_not)"
            [ -z "$TRY_AGAIN" ] || fail "$said"
            NOTED=""
            warn "$said"
            return 0
        }
        NOTED=""
        let_interrupt
        ok "The server runs again"
        return 0
    fi
    good="$(cat "$GOOD/version")"
    # A restore changes none of the files, so what its owner wrote is still there.
    edits="$(sed -n '2{/^edits$/p;}' "$DIR/.changing" 2>/dev/null)" || edits=""
    if [ ! -f "$DIR/.changing" ] && ! cmp -s "$DIR/.env" "$GOOD/.env"; then edits=1; copy_whole "$DIR/.env" "$DIR/.env.failed" || go_back_later; fi
    doing "Putting back $good, as a change was cut off half way"
    no_interrupt
    read_tls
    if hides "$DIR" && ! hides "$GOOD"; then put_text "$DIR/.shown" "$cut" || go_back_later; fi
    go_back "$(setting MOOSE_DOMAIN "$GOOD/.env")"
    let_interrupt
    tell undone "$(date -u +%FT%TZ)"
    [ "$BACK" = yes ] || fail "A change was cut off half way ($cut), and $good doesn't start either. Messages and files are untouched. To start it: sudo $MOOSE start.${KEPT:+ $KEPT} Why: $(why_not)"
    ok "Back on $good, as a change was cut off half way ($cut)"
    # One from before that change is of an earlier one, and was told of then.
    [ -z "$edits" ] || [ ! -f "$DIR/.env.failed" ] || warn "What you had changed in .env by hand is in $DIR/.env.failed; .env is as it last worked"
    [ -z "$KEPT" ] || warn "$KEPT"
    say_shown
}

# Where that change was to hide the server, strangers see it again. The run that
# undid it may be the nightly backup, which nobody watches, so each command says
# it until the owner decides.
say_shown() {
    local hide
    [ -f "$DIR/.shown" ] || return 0
    if hides "$DIR"; then rm -f "${DIR:?}/.shown" 2>/dev/null || :; return 0; fi
    hide="private on"
    # A version from before private mode, which a rollback brought: the next
    # one hides it by itself.
    knows_door "$DIR" || hide="update --newest"
    warn "STRANGERS CAN SEE THIS SERVER. The change that was to hide it was cut off half way ($(cat "$DIR/.shown" 2>/dev/null)) and is undone. To hide it: sudo $MOOSE $hide. To leave it so: sudo $MOOSE private off"
}

# Whoever made another link because one got out may take that one for ended. So
# each command says that it isn't, until the links are changed again.
is_undone() { knows_door "$DIR" && [ "$(setting MOOSE_DOOR_UNDONE)" = true ] && [ -n "$(setting MOOSE_DOOR_BEFORE)" ]; }
undone_link() {
    printf '%s' "The new link was undone. The link from before is still the one that counts, and both work. If that one got out: sudo $MOOSE private new-link, which makes the new one count and shuts nobody out, and once your people have opened the app: sudo $MOOSE private forget-old. If it didn't, forget-old alone ends the new one."
}

# ---- Backups: $DIR/backups/<UTC time> ----
#
# Each holds postgres.dump (the database), files/ (members' files),
# files.list (their sizes), .env, the files of STACK, and image and version
# (what ran, if it ran well). Files never change once stored, so a
# backup links to those the volume or the last backup has where it can, and
# takes next to no room until members delete some. An older one whose files/
# was deleted to save room has the file files-not-kept.
#
# An encrypted one has postgres.dump.age and env.age in place of the first and
# .env, and key: when the key that opens it was made, and its id. The key is
# with the owner alone. Members' files are encrypted by the apps already.

# Complete ones, oldest first. One being made is called <time>.part.
backups() {
    local b
    for b in "$DIR/backups/"*Z; do
        [ ! -s "$b/postgres.dump" ] && [ ! -s "$b/postgres.dump.age" ] || basename "$b"
    done | grep -x '[0-9]\{8\}T[0-9]\{6\}Z' | sort \
        | awk -v now="$(date -u +%Y%m%dT%H%M%SZ)" '($0 "") > now { print; next } { past[++n] = $0 } END { for (i = 1; i <= n; i++) print past[i] }'
}
newest_first() { backups | sed '1!G;h;$!d'; }
is_to_come() { [ "$1" != "$(printf '%s\n' "$1" "$(date -u +%Y%m%dT%H%M%SZ)" | sort | head -n 1)" ]; } # is_to_come <backup>

# Where a backup has both kinds, as when encrypting it was cut off, what its
# sums name counts.
is_encrypted() { # is_encrypted <the backup's folder>
    [ ! -s "$1/postgres.dump" ] || grep -qsx '[0-9a-f]\{64\}  postgres\.dump\.age' "$1/SHA256SUMS"
}

# "made on 22 Dec 2026, id 4f21a0c3", or nothing if the file doesn't say.
say_key() { # say_key <file whose first line has the date and id>
    local said
    said="$(sed -n '1s/^\(# \)\{0,1\}\([0-9]\{4\}-[0-9][0-9]-[0-9][0-9]\) \([0-9a-f]\{8\}\)$/\2 \3/p' "$1" 2>/dev/null)" || :
    [ -z "$said" ] || printf 'made on %s, id %s' "$(date -u -d "${said% *}" '+%-d %b %Y' 2>/dev/null)" "${said#* }"
}

# The image a backup holds to go back to: only one that ran well has any. A
# second line says "release" if it is a signed one's.
backup_image() { sed -n 1p "$DIR/backups/$1/image" 2>/dev/null || :; }

# ---- Encrypting backups ----

# Whether backups are to be encrypted, also where what that takes is damaged.
has_key() { [ -e "$RECIPIENT" ] || [ -L "$RECIPIENT" ]; }

key_id() { printf '%s' "$1" | sha256sum | cut -c 1-8; } # key_id <public half>

write_recipient() { # write_recipient <public half> <date the key was made>
    (umask 077; printf '# %s %s\n%s\n' "$2" "$(key_id "$1")" "$1" > "$RECIPIENT.new") 2>> "$LOG" \
        && put_in_use "$RECIPIENT.new" "$RECIPIENT" || fail "Couldn't write $RECIPIENT. $(last_line < "$LOG") $SAFE"
}

# Whether the public half is what its owner confirmed.
is_whole_recipient() {
    local half
    half="$(sed -n '2s/^age1pq1[0-9a-z]*$/&/p' "$RECIPIENT" 2>/dev/null)" || return 1
    [ -n "$half" ] && [ "$(cat "$RECIPIENT")" = "# $(sed -n '1s/^# \([0-9-]*\) .*/\1/p' "$RECIPIENT") $(key_id "$half")
$half" ]
}

check_recipient() {
    is_whole_recipient || fail "The public half of the backup key, $RECIPIENT, is damaged, so backups can't be encrypted and none is made. To make a new key: sudo $MOOSE backup-key new. $SAFE"
}

# Gets ready to encrypt. PROBE is a key of this run alone, which opens what
# it encrypts too: with that it reads it back, as the owner's isn't here.
start_encrypting() {
    check_recipient
    ensure_age
    PROBE="$("$AGE_KEYGEN" 2>> "$LOG" | keys_in)"
    PROBE_HALF="$(printf '%s\n' "$PROBE" | "$AGE_KEYGEN" -y 2>> "$LOG")" && [ -n "$PROBE" ] && [ -n "$PROBE_HALF" ] \
        || fail "age couldn't make a key to check the backup with. $(last_line < "$LOG") $SAFE"
}

encrypted() { "$AGE" -R "$RECIPIENT" -r "$PROBE_HALF"; }

# Encrypts a backup that is readable. Which of its files count changes with
# SHA256SUMS, once those encrypted were read back from the disk.
encrypt_backup() { # encrypt_backup <its folder>
    local f to
    for f in postgres.dump .env; do
        to="$1/postgres.dump.age"
        [ "$f" != .env ] || to="$1/env.age"
        encrypted < "$1/$f" > "$to.part" && sync "$to.part" \
            && [ "$(opened "$to.part" "$PROBE" | sha256sum)" = "$(sha256sum < "$1/$f")" ] \
            && touch -r "$1/$f" "$to.part" && mv -f "$to.part" "$to" || return 1
    done
    sed -n '1s/^# //p' "$RECIPIENT" > "$1/key" && sync "$1/key" && sum_up "$1" && sync "$1"
}

# Encrypts the backups from before there was a key, oldest first. Cut off
# anywhere, the next backup goes on with it.
encrypt_old_backups() {
    local b d done free
    done=0
    for b in $(backups); do
        d="$DIR/backups/$b"
        if ! is_encrypted "$d"; then
            free="$(free_kb "$d")"
            if [ "${free:-0}" -le $(($(du -k "$d/postgres.dump" | cut -f 1) + 1048576)) ]; then
                warn "The disk is too full to encrypt the older backups, so they stay readable. The next backup tries again"
                break
            fi
            doing "Encrypting the backup of $(backup_time "$d")"
            [ -n "$PROBE" ] || start_encrypting
            if [ -f "$d/SHA256SUMS" ] && ! (cd "$d" && sha256sum -c --quiet SHA256SUMS) >> "$LOG" 2>&1 || ! (umask 077; encrypt_backup "$d") 2>> "$LOG"; then
                rm -f "$d/"*.part
                warn "The backup $b is damaged or couldn't be encrypted, so it stays as it is, readable. Why: $(last_line < "$LOG")"
                continue
            fi
            done=$((done + 1))
        fi
        if [ -s "$d/postgres.dump.age" ] && [ -s "$d/env.age" ] && { [ -e "$d/postgres.dump" ] || [ -e "$d/.env" ]; }; then
            # On the disk too, or a power cut brings them back.
            rm -f "$d/postgres.dump" "$d/.env"
            write_names "$d"
        fi
    done
    PROBE=""
    [ "$done" != 0 ] || return 0
    ok "$done older backup$(s_if "$done") here $([ "$done" = 1 ] && echo is || echo are) encrypted now too"
    say "If you copied any to another machine, those copies are still readable. Once a"
    say "newer, encrypted one is there, delete each folder there that holds a"
    say "postgres.dump. Those that are still here are then copied anew, encrypted."
}

# How many backups here hold readable files.
readable_backups() {
    local b
    for b in $(backups); do [ ! -e "$DIR/backups/$b/postgres.dump" ] && [ ! -e "$DIR/backups/$b/.env" ] || echo "$b"; done | wc -l
}

# Shows NEW_KEY, on the terminal alone and on a screen of its own, until its
# owner has saved it.
show_new_key() {
    KEY_SHOWS=1
    {
        printf '\033[?1049h\033[H\033[2J'
        printf '%s\n' \
            "This is the key that opens your backups. It is shown once and isn't kept on" \
            "this machine:" \
            "" \
            "    $NEW_KEY" \
            "" \
            "Save it in your password manager, or write it down, and NOT only on this" \
            "machine. If you lose it, nobody can open these backups, and nobody can help" \
            "you. Your server runs on without it: only if the machine is lost too is" \
            "everything lost." \
            ""
        printf '%s' "Saved? Press Enter. It goes from the screen, and then you paste it back: "
    } > /dev/tty
    if typed > /dev/null; then restore_terminal; else restore_terminal; return 1; fi
}

# Makes a key, and encrypts with it from here on once its owner has shown to
# have it: a backup nobody can open is worse than a readable one.
set_key() { # set_key [new]
    local half tries dir made
    made="$(date -u +%F)"
    NEW_KEY="$("$AGE_KEYGEN" 2>> "$LOG" | keys_in)"
    half="$(printf '%s\n' "$NEW_KEY" | "$AGE_KEYGEN" -y 2>> "$LOG")" || half=""
    case "$NEW_KEY/$half" in AGE-SECRET-KEY-PQ-1*/age1pq1*) ;; *) fail "age couldn't make a key. $(last_line < "$LOG") $SAFE" ;; esac
    has_terminal || fail "This shows a key and asks for it back, so it needs a terminal. $SAFE"
    unlock
    if [ "${1:-}" = new ]; then SAFE="No key was set: backups go on as they were."; else SAFE="No key was set: backups go on as they were, readable. To try again: sudo $MOOSE backup-key"; fi
    show_new_key || fail "Nobody pressed Enter. $SAFE"
    dir="$(mktemp -d)" || fail "Couldn't make a file to try the key on. $SAFE"
    printf 'opened\n' | "$AGE" -r "$half" > "$dir/try" 2>/dev/null || :
    tries=0
    while :; do
        ask_key "Paste the key back:" || { rm -rf "${dir:?}"; fail "No key was given. $SAFE"; }
        [ "$(opened "$dir/try" 2>/dev/null)" != opened ] || break
        tries=$((tries + 1))
        [ "$tries" -lt 3 ] || { rm -rf "${dir:?}"; fail "That isn't the key that was shown. $SAFE"; }
        warn "That isn't the key that was shown"
    done
    rm -rf "${dir:?}"
    NEW_KEY=""
    doing "Noting the key's public half"
    lock 3600
    trap tidy_up EXIT
    need_server
    [ "${1:-}" = new ] || ! has_key || fail "Another key was set meanwhile, so this one isn't used. $SAFE"
    write_recipient "$half" "$made"
    ok "From now on backups are encrypted, with the key $(say_key "$RECIPIENT")"
}

# On a new machine, backups go on being encrypted with the key that opened
# this one, which its owner has at hand.
keep_key() { # keep_key <the backup's folder>
    local said half
    [ -n "$BACKUP_KEY" ] && is_encrypted "$1" && ! has_key || return 0
    said="$(sed -n '1s/^\([0-9-]* [0-9a-f]*\)$/\1/p' "$1/key" 2>/dev/null)" || return 0
    for half in $(printf '%s\n' "$BACKUP_KEY" | "$AGE_KEYGEN" -y 2>> "$LOG"); do
        [ "$(key_id "$half")" = "${said#* }" ] || continue
        write_recipient "$half" "${said% *}"
        ok "Backups here are encrypted with the same key, $(say_key "$RECIPIENT")"
    done
}

ensure_postgres() {
    local c i
    c="$(container postgres)"
    [ -n "$c" ] || return 1
    ! is_healthy "$c" || return 0
    ! is_stopped || (umask 077; : > "$DIR/.stopping") 2>> "$LOG" || :
    docker start "$c" >> "$LOG" 2>&1 || return 1
    i=0
    until docker exec "$c" pg_isready -q -U moose -d moose 2>/dev/null; do
        [ "$i" -lt 60 ] || return 1
        i=$((i + 1))
        sleep 1
    done
}

postgres() { docker exec -i "$(container postgres)" "$@"; }
query() { postgres psql -U moose -d "${2:-moose}" -v ON_ERROR_STOP=1 -Atqc "$1" 2>> "$LOG"; } # query <SQL> [<database>]

# Where members' files are on this machine.
files_folder() { docker volume inspect -f '{{.Mountpoint}}' moose_media 2>/dev/null; }

# Copies members' files into a backup: after the database, so each file it
# names that is still there is in it.
copy_files() { # copy_files <the backup's folder>
    local from last b need f free
    from="$(files_folder)"
    [ -d "$from" ] || fail "Members' files (the Docker volume moose_media) aren't on this machine's disk, so they couldn't be backed up. $SAFE"
    last="$(for b in $(backups); do [ ! -d "$DIR/backups/$b/files" ] || echo "$DIR/backups/$b/files"; done | tail -n 1)"
    if cp -al "$from" "$1/files" 2>/dev/null; then :; else
        # Another disk: what the last backup has is linked, the rest copied.
        rm -rf "${1:?}/files"
        mkdir "$1/files" 2>> "$LOG" || fail "$(no_room) $SAFE"
        [ -z "$last" ] || cp -al "$last/." "$1/files/" 2>> "$LOG" || fail "Couldn't link members' files. $(last_line < "$LOG") $SAFE"
        need="$( (cd "$from" && find . -type f ! -name '*.part') | while read -r f; do [ -e "$1/files/$f" ] || du -k "$from/$f"; done | awk '{ n += $1 } END { print n + 0 }')"
        free="$(free_kb "$1")" WHY_WORD=disk-full
        [ "${free:-0}" -gt $((need + 1048576)) ] \
            || fail "The disk is nearly full: members' new files need $((need / 1024)) MB in the backup, which must leave 1 GB free, and $DIR/backups has $((${free:-0} / 1024)) MB. $SAFE"
        WHY_WORD=""
        cp -an "$from/." "$1/files/" 2>> "$LOG" || fail "Couldn't copy members' files. $(last_line < "$LOG") $SAFE"
        (cd "$1/files" && find . -type f | while read -r f; do [ -e "$from/$f" ] || rm -f "${f:?}"; done)
    fi
    # Uploads still under way, and the key over where accounts signed in from
    # (.places-key.part), so that no backup tells that (places.rs).
    find "$1/files" -name '*.part' -type f -delete
    # Nor what is no file: the server makes none, and `check_plain` refuses it.
    find "$1/files" ! -type f ! -type d -delete
}

# The size and name of each of a backup's files: enough to notice a copy
# that was cut short, without reading many gigabytes.
list_files() { (cd "$1/files" && find . -type f -printf '%s %P\n' | LC_ALL=C sort); } # list_files <the backup's folder>

# Saves the database, members' files, the server's settings and which
# version ran, then reads the copy back. Sets BACKUP to its name. Fails,
# with nothing changed, if any of it can't be done.
take_backup() {
    local part old_umask f need free encrypts
    encrypts="" JOB=backup WHY_WORD=""
    # Never a readable one because something is wrong with the key.
    if has_key; then encrypts=1; start_encrypting; fi
    BACKUP="$(date -u +%Y%m%dT%H%M%SZ)"
    part="$DIR/backups/$BACKUP.part"
    old_umask="$(umask)"
    umask 077
    { mkdir -p "$DIR/backups" && chmod 700 "$DIR/backups" && mkdir "$part"; } 2>> "$LOG" \
        || fail "Couldn't make a folder for the backup in $DIR/backups. $(last_line < "$LOG") $SAFE"
    for f in $STATE; do
        if [ "$encrypts$f" = 1.env ]; then
            encrypted < "$DIR/.env" > "$part/env.age" 2>> "$LOG" && opened "$part/env.age" "$PROBE" 2>> "$LOG" | cmp -s - "$DIR/.env" \
                && sed -n '1s/^# //p' "$RECIPIENT" > "$part/key" || fail "Couldn't encrypt the settings into the backup. $(last_line < "$LOG") $SAFE"
        elif [ -f "$DIR/$f" ]; then
            cp -p "$DIR/$f" "$part/$f" || fail "Couldn't copy $f into the backup. $SAFE"
        fi
    done
    # Not one of STATE, which a change that fails takes back: its owner may have
    # chosen anew since.
    [ ! -f "$NIGHTLY_UPDATES" ] || cp -p "$NIGHTLY_UPDATES" "$part/.auto-update" || fail "Couldn't copy .auto-update into the backup. $SAFE"
    ensure_postgres || fail "The database doesn't run, so it couldn't be backed up. $(why_not) $SAFE"
    need="$(query "SELECT pg_database_size('moose') / 1024")" \
        || fail "The database didn't answer, so it couldn't be backed up. $(last_line < "$LOG") $SAFE"
    free="$(free_kb "$part")"
    # It must leave 1 GB free, for the database.
    WHY_WORD=disk-full
    [ "${free:-0}" -gt $((need + 1048576)) ] \
        || fail "The disk is nearly full: a backup needs up to $((need / 1024)) MB and must leave 1 GB free, and $DIR/backups has $((${free:-0} / 1024)) MB. Free some space, then run this again (older backups in $DIR/backups can go). $SAFE"
    WHY_WORD=""
    # What is read back is all of what is on the disk, so a copy cut short or
    # damaged is found now. A pipe says only how its last part ended: .whole
    # says that the first did well too.
    if [ -n "$encrypts" ]; then
        { postgres pg_dump -U moose -d moose --format=custom 2>> "$LOG" && : > "$part/.whole"; } | encrypted > "$part/postgres.dump.age" 2>> "$LOG" \
            && [ -f "$part/.whole" ] && rm "$part/.whole" || fail "Couldn't back up the database. $(last_line < "$LOG") $SAFE"
        { opened "$part/postgres.dump.age" "$PROBE" 2>> "$LOG" && : > "$part/.whole"; } | postgres pg_restore -f /dev/null 2>> "$LOG" \
            && [ -f "$part/.whole" ] && rm "$part/.whole" || fail "The backup of the database can't be read back. $(last_line < "$LOG") $SAFE"
        PROBE=""
    else
        postgres pg_dump -U moose -d moose --format=custom > "$part/postgres.dump" 2>> "$LOG" \
            || fail "Couldn't back up the database. $(last_line < "$LOG") $SAFE"
        postgres pg_restore -f /dev/null < "$part/postgres.dump" 2>> "$LOG" \
            || fail "The backup of the database can't be read back. $(last_line < "$LOG") $SAFE"
    fi
    copy_files "$part"
    keep_image "$part" || fail "Couldn't finish the backup. $(no_room) $SAFE"
    list_files "$part" > "$part/files.list" && sum_up "$part" || fail "Couldn't finish the backup. $SAFE"
    # On the disk itself before anything is changed: only what's new here, as
    # flushing everything waits for other programs' writing too.
    find "$part" \( -type d -o -type f -links 1 \) -exec sync {} + 2>> "$LOG" || fail "Couldn't write the backup to the disk. $(last_line < "$LOG") $SAFE"
    mv "$part" "$DIR/backups/$BACKUP" 2>> "$LOG" && sync "$DIR/backups" 2>> "$LOG" || fail "Couldn't finish the backup. $(last_line < "$LOG") $SAFE"
    umask "$old_umask"
    JOB=""
    tell backup-failed ""
}

# Writes a backup's SHA256SUMS: of the encrypted files if they are there.
sum_up() { # sum_up <the backup's folder>
    (
        cd "$1" || exit 1
        set -- postgres.dump .env
        [ ! -s postgres.dump.age ] || set -- postgres.dump.age env.age key
        [ ! -f files.list ] || set -- "$@" files.list
        sha256sum "$@" > SHA256SUMS.new && sync SHA256SUMS.new && mv SHA256SUMS.new SHA256SUMS
    ) 2>> "$LOG"
}

# Notes in a backup the version that runs, if it ran well, so that going
# back never lands on one that didn't.
keep_image() { # keep_image <the backup's folder>
    local id digest
    id="$(image_of moosed)" || return 0
    [ -f "$GOOD/ran" ] && [ "$id" = "$(cat "$GOOD/image")" ] || return 0
    copy_whole "$GOOD/version" "$1/version" || return 1
    # By its registry digest, which can be pulled again once gone here; else
    # (an image built or loaded here, whose name has no registry or account)
    # by a tag that keeps it.
    digest="$(docker image inspect -f '{{range .RepoDigests}}{{println .}}{{end}}' "$id" 2>/dev/null | grep / | sed -n 1p)"
    if [ -z "$digest" ]; then
        digest="moose-backup:$BACKUP"
        docker tag "$id" "$digest" >> "$LOG" 2>&1 || return 0
    fi
    put_text "$1/image" "$digest$(! runs_release || printf '\nrelease')"
}

# The newest backup of a version that ran well, other than the one running.
last_other_version() {
    local now b image
    now="$(cat "$GOOD/image" 2>/dev/null || :)"
    for b in $(newest_first); do
        image="$(backup_image "$b")"
        [ -n "$image" ] && [ "$(image_id "$image")" != "$now" ] || continue
        printf '%s' "$b"
        return
    done
}

# Deletes backups past their time. Kept are those of the last 24 hours, the
# newest of each of the last 7 days and 4 weeks (MOOSE_BACKUP_WEEKS) that have
# one, and the newest of an earlier version that ran well, which `rollback` goes back to.
# Then takes files/ from the oldest left, if they take too much room.
drop_old_backups() {
    local other days weeks most last_day last_week a_day_ago b day week wanted
    most="$(backup_weeks)"
    other="$(last_other_version)"
    days=0 weeks=0 last_day="" last_week="" a_day_ago="$(date -u -d '24 hours ago' +%Y%m%d%H%M%S)"
    for b in $(newest_first); do
        day="${b%%T*}"
        week="$(date -u -d "$day" +%G%V)"
        wanted=""
        if [ "$day" != "$last_day" ] && [ "$days" -lt 7 ]; then days=$((days + 1)) last_day="$day" wanted=1; fi
        if [ "$week" != "$last_week" ] && [ "$weeks" -lt "$most" ]; then weeks=$((weeks + 1)) last_week="$week" wanted=1; fi
        [ "$b" != "$other" ] || wanted=1
        # The clock is wrong, or was. While it is, no backup goes that would stay
        # otherwise; once it's right, one from then goes when the others fill up.
        if is_to_come "$b"; then [ "$days" -ge 7 ] && [ "$weeks" -ge "$most" ] || wanted=1
        else [ "$(printf '%s' "$b" | tr -d TZ)" -lt "$a_day_ago" ] || wanted=1; fi
        [ -z "$wanted" ] || continue
        rm -rf "${DIR:?}/backups/${b:?}"
        # After a rollback to it, that is the name the server runs under.
        [ "$(setting MOOSE_IMAGE)" = "moose-backup:$b" ] || docker rmi "moose-backup:$b" >/dev/null 2>&1 || :
    done
    bound_old_files
}

# What backups hold of files members have deleted since: those the newest
# one doesn't have. Prints their size in KB, then the backups to take files/
# from, oldest first, to have at most <kB> of them and <kB> more free disk.
# Never named are the newest, the one `rollback` goes back to, and any that
# would free nothing because these two hold the same.
old_files() { # old_files <kB they may take> <kB the disk lacks>
    local all b
    all="$(backups)"
    for b in $all; do
        [ ! -d "$DIR/backups/$b/files" ] || find "$DIR/backups/$b/files" -type f -printf "%k $b %P\n"
    done | awk -v may="$1" -v lacks="$2" -v newest="$(printf '%s\n' "$all" | tail -n 1)" -v other="$(last_other_version)" '
        # By name: a file has one for good, also where a copy has no links.
        { b = $2; name = substr($0, length($1 " " $2) + 2); size[name] = $1 }
        b == newest { live[name]; next }
        b == other { stays[name]; next }
        { if (!(b in files)) order[++n] = b; held[b, ++files[b]] = name; holders[name]++ }
        END {
            for (i in size) if (!(i in live)) old += size[i]
            printf "%.0f\n", old
            for (k = 1; k <= n && (old > may + 0 || lacks > 0); k++) {
                frees = 0
                for (j = 1; j <= files[order[k]]; j++) {
                    i = held[order[k], j]
                    if ((i in live) || (i in stays)) continue
                    frees = 1
                    if (--holders[i] == 0) { old -= size[i]; lacks -= size[i] }
                }
                if (frees) print order[k]
            }
        }'
}

# Deleting files makes room for new ones, but the backups keep the old: with
# no bound, members who delete and send again would fill the disk. So they
# may take a quarter of what members' files may, and none of the last tenth
# of the disk.
bound_old_files() {
    local cap lacks b dropped
    cap="$(setting MOOSE_MEDIA_MAX_GB)"
    case "$cap" in '' | *[!0-9]*) cap=20 ;; esac
    # To the shell a number that starts with 0 is octal, and 08 none at all.
    cap="${cap#"${cap%%[!0]*}"}"
    lacks="$(df -Pk "$DIR/backups" 2>/dev/null | awk 'NR == 2 { printf "%.0f", $2 / 10 - $4 }')"
    dropped=0
    for b in $(old_files $((${cap:-0} * 1000000000 / 4 / 1024)) "${lacks:-0}" | sed 1d); do
        # First, so that a backup cut off half way isn't taken for damaged.
        date -u +%FT%TZ > "$DIR/backups/$b/files-not-kept" 2>/dev/null || [ -f "$DIR/backups/$b/files-not-kept" ] || continue
        rm -rf "${DIR:?}/backups/${b:?}/files"
        dropped=$((dropped + 1))
    done
    [ "$dropped" = 0 ] || ok "To save room, members' files were taken out of $dropped older backup$(s_if "$dropped"). The databases stay"
}

# How many of the files a backup names are neither in it nor on this server.
files_gone() { # files_gone <the backup's folder>
    local f
    [ -f "$1/files.list" ] || { echo 0; return; }
    { for f in "$1/files" "$(files_folder)"; do [ ! -d "$f" ] || (cd "$f" && find . -type f -printf '%s %P\n'); done; echo; cat "$1/files.list"; } \
        | awk '!named && $0 == "" { named = 1; next } !named { here[$0]; next } !($0 in here) { n++ } END { print n + 0 }'
}

# ---- Putting a database back ----
#
# It is loaded as moose_restore while moose is in use. The swap renames
# moose to moose_before, which stays until the restored one runs.

count_database() { query "SELECT count(*) FROM pg_database WHERE datname = '$1'" postgres; } # 1 if there is one, else 0
drop_database() { query "DROP DATABASE IF EXISTS $1 WITH (FORCE)" postgres; }

# A copy loaded for a restore that didn't happen. .loading is there while
# one may be.
forget_loaded() {
    [ -f "$DIR/.loading" ] || return 0
    # The one from before a restore has no use either once that is done.
    [ -f "$DIR/.restoring" ] || drop_database moose_before 2>/dev/null || return 0
    ! drop_database moose_restore 2>/dev/null || rm -f "${DIR:?}/.loading"
}

# What age opens with the key at hand, or another.
opened() { printf '%s\n' "${2:-$BACKUP_KEY}" | "$AGE" -d -i - "$1"; } # opened <file> [<key>]

# A backup's database, as pg_dump wrote it.
dump_of() { # dump_of <the backup's folder>
    if is_encrypted "$1"; then opened "$1/postgres.dump.age"; else cat "$1/postgres.dump"; fi
}

# A setting of the backup that open_backup opened.
backup_setting() { printf '%s\n' "$SETTINGS" | setting "$1" -; }

# Reads a backup's settings into SETTINGS. An encrypted one's key is asked
# for, once, and kept in BACKUP_KEY for its database.
is_domain() { # is_domain <name>
    case "$1" in *[!a-z0-9.-]* | .* | *. | *..* | -* | "") return 1 ;; *.*) return 0 ;; esac
    return 1
}
open_backup() { # open_backup <the backup's folder>
    local which asked
    if is_encrypted "$1"; then
        ensure_age
        clear_line
        which="$(say_key "$1/key")" asked=0
        if [ -n "$KEY_FILE" ] && [ "$KEY_FILE" != - ]; then
            [ -r "$KEY_FILE" ] || fail "Couldn't read $KEY_FILE. $SAFE"
            BACKUP_KEY="$(keys_in < "$KEY_FILE")"
        fi
        [ -z "$KEY_FILE" ] || [ -n "$BACKUP_KEY" ] || fail "There's no key in what --key-file names: a line that starts with AGE-SECRET-KEY-. $SAFE"
        while :; do
            if [ -z "$KEY_FILE" ]; then
                asked=$((asked + 1))
                ask_key "This backup is encrypted. Paste its key${which:+ ($which)}:" \
                    || fail "This backup is encrypted, and only its key${which:+ ($which)} opens it: paste it at a terminal, or name a file that holds it with --key-file. $SAFE"
            fi
            ! SETTINGS="$(opened "$1/env.age" 2>/dev/null)" || break
            BACKUP_KEY=""
            [ -z "$KEY_FILE" ] && [ "$asked" -lt 3 ] || fail "That key doesn't open this backup.${which:+ It needs the one $which.} $SAFE"
            warn "That key doesn't open this backup"
        done
    else
        [ -z "$KEY_FILE" ] || fail "You named a key, but $1 isn't encrypted, so it isn't a backup that this key was made for. If it is the one you mean, give the command without --key-file. $SAFE"
        SETTINGS="$(cat "$1/.env")"
    fi
    [ -n "$(backup_setting MOOSE_DOMAIN)" ] || fail "The backup $1 is from 0.7.0 or earlier, or its .env was changed: it doesn't name its server as MOOSE_DOMAIN. This version can't read such a backup. $SAFE"
    is_domain "$(backup_setting MOOSE_DOMAIN)" || fail "What the backup $1 has as MOOSE_DOMAIN isn't a domain name. $SAFE"
    ! is_encrypted "$1" || return 0
    if has_key; then
        warn "This backup isn't encrypted, though this server's have been since $(day_of "$(head -n 1 "$RECIPIENT" | grep -o '20[0-9]*-[0-9]*-[0-9]*' || echo now)")"
        say "It is one from before, or somebody else's: nothing shows who wrote it. So put it"
    else
        case "$1" in "$DIR/backups/"*) return 0 ;; esac
        warn "This backup isn't encrypted, so nothing shows who wrote it"
        say "What is in it can do anything on this server once it is put back. So put it"
    fi
    say "back only if you know where it was all the time."
    agree "Go on with it?"
}

load_database() { # load_database <the backup's folder>
    local need size free said numbered dump made
    # The server's own database must not run out of room meanwhile. A dump
    # is packed: unpacked it's a few times its size.
    dump="$1/postgres.dump"
    ! is_encrypted "$1" || dump="$dump.age"
    need=$(($(du -k "$dump" | cut -f 1) * 5))
    size="$(query "SELECT pg_database_size('moose') / 1024" 2>/dev/null)" && [ "$size" -le "$need" ] || need="${size:-$need}"
    free="$(free_kb "$(docker volume inspect -f '{{.Mountpoint}}' moose_postgres 2>/dev/null)")"
    [ -z "$free" ] || [ "$free" -gt $((need + 1048576)) ] \
        || fail "The disk is nearly full: loading the backup needs about $((need / 1024)) MB and must leave 1 GB free, and there's $((free / 1024)) MB. Free some space, then run this again. $SAFE"
    # The last message number in use here, which may be past the backup's.
    numbered="$(query "SELECT coalesce(max(last_value), 0) FROM pg_sequences WHERE sequencename = 'messages_id_seq'")" \
        || fail "The database didn't answer. $(last_line < "$LOG") $SAFE"
    # A date that is wrong says less than the backup's newest message.
    made="$(made_at "$1")"
    [ -z "${wrong_date:-}" ] || [ "$made" -le "$(date +%s)" ] || made=""
    : > "$DIR/.loading"
    rm -f "${NEXT:?}/.read"
    # A pipe says only how its last part ended: .read says all was read.
    drop_database moose_restore && query "CREATE DATABASE moose_restore" postgres \
        && { dump_of "$1" 2>> "$LOG" && : > "$NEXT/.read"; } | postgres pg_restore -U moose -d moose_restore --no-owner --exit-on-error 2>> "$LOG" \
        && [ -f "$NEXT/.read" ] \
        && postgres psql -U moose -d moose_restore -v ON_ERROR_STOP=1 -q -c "SET moose.backup_made = '$made'" -c "SET moose.numbered = '$numbered'" -c "SET moose.went_back = 'yes'" -f - < "$AFTER_RESTORE" >> "$LOG" 2>&1 && return 0
    said="$(grep -i 'error:' "$LOG" | last_line)"
    fail "The backup's database couldn't be loaded: ${said:-$(last_line < "$LOG")}. $SAFE"
}

rename_databases() { # rename_databases <from> <to> [<from> <to>]
    local d
    for d in "$@"; do query "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '$d'" postgres > /dev/null || return 1; done
    query "BEGIN; ALTER DATABASE $1 RENAME TO $2; ${3:+ALTER DATABASE $3 RENAME TO $4;} COMMIT" postgres
}

# Puts the database from before a restore back, if one waits to be. Returns
# 1 if it couldn't, and the next command tries again: running on whichever
# database is there would lose what people write, one way or the other.
swap_back() {
    local waits
    [ -f "$DIR/.restoring" ] || return 0
    stop_server || return 1
    ensure_postgres || compose up -d --wait postgres >> "$LOG" 2>&1 || return 1
    # One that was being deleted when the power went is there by name only. It
    # goes once the restored one runs, so that one stays.
    waits="$(query "SELECT count(*) FROM pg_database WHERE datname = 'moose_before' AND datconnlimit <> -2" postgres)" || return 1
    if [ "$waits" = 1 ]; then
        drop_database moose_restore && rename_databases moose moose_restore moose_before moose || return 1
        drop_database moose_restore || :
    fi
    rm -f "${DIR:?}/.restoring"
    write_names "$DIR"
}

# Where backups were copied to, members' files lie once, in files/ beside them.
# Puts those of one backup into it, without taking a name for more than a file
# in there.
gather_files() { # gather_files <the backup's folder>
    local pool size f to
    pool="$(cd "$(dirname "$1")" && pwd -P)/files"
    [ -f "$1/files.list" ] && [ -d "$pool" ] && [ ! -L "$pool" ] && [ ! -L "$1/files" ] || return 0
    check_owned "$pool"
    mkdir -p "$1/files" 2>> "$LOG" || fail "$(no_room) $SAFE"
    while read -r size f; do
        case "/$f/" in *[!A-Za-z0-9/._-]* | */../* | */./* | *//*) continue ;; esac
        to="$1/files/$f"
        # What an earlier try took over stays.
        [ "$(stat -c %s "$to" 2>/dev/null)" != "$size" ] || continue
        [ -f "$pool/$f" ] && [ "$(realpath -e "$pool/$f" 2>/dev/null)" = "$pool/$f" ] && [ "$(stat -c %s "$pool/$f")" = "$size" ] || continue
        { mkdir -p "$(dirname "$to")" && rm -f "$to" && { ln "$pool/$f" "$to" 2>/dev/null || cp "$pool/$f" "$to"; }; } 2>> "$LOG" || fail "$(no_room) $SAFE"
    done < "$1/files.list"
}

# Puts a backup's files back beside those there now. None are deleted:
# what the database doesn't name, the server leaves alone.
put_files_back() { # put_files_back <the backup's folder>
    local to owner mode
    to="$(files_folder)"
    [ -d "$to" ] || fail "Members' files have no folder on this machine's disk (the Docker volume moose_media). $SAFE"
    # The folder in the backup gives its own to it.
    owner="$(stat -c %u:%g "$to")" mode="$(stat -c %a "$to")"
    if [ -d "$1/files" ]; then
        cp -aln "$1/files/." "$to/" 2>/dev/null || cp -an "$1/files/." "$to/" 2>> "$LOG" || return 1
    fi
    # A copy made by another account belongs to that one, and may be for it
    # alone. Every file is the server's own here.
    chown -R "$owner" "$to" && chmod "$mode" "$to" && chmod -R u+rwX "$to" || return 1
    # The database that names them is on the disk by itself.
    sync -f "$to" 2>> "$LOG"
}

# Checks that a backup is whole, before anything is done with it. Sets
# NO_FILES if members' files were taken out of it to save room. A copy made
# elsewhere before that still has them, whatever its mark says.
# A backup holds files and folders, and nobody else can change it meanwhile. One
# that was elsewhere may be otherwise.
check_plain() { # check_plain <the backup's folder>
    local odd
    [ -d "$1" ] && [ ! -L "$1" ] || fail "$1 isn't a folder. $SAFE"
    check_owned "$1"
    odd="$(find "$1" ! -type f ! -type d -print -quit 2>> "$LOG")" || fail "Couldn't look through $1. $(last_line < "$LOG") $SAFE"
    [ -z "$odd" ] || fail "There is something in the backup that is neither a file nor a folder, which none made by a server has, so it isn't put back: $odd. $SAFE"
}
check_owned() { # check_owned <folder>: only root, who uses sudo or the server can change what is in it, or put another in its place
    local odd at me server
    me="${SUDO_UID:-0}"
    # Docker may give the server's files another number than it has inside (userns-remap).
    server="$(files_folder)" && server="$(stat -c %u "$server" 2>/dev/null)" || server=10001
    odd="$(find "$1" \( ! -uid 0 ! -uid "$me" ! -uid 10001 ! -uid "$server" -o ! -type l -perm -0002 \) -print -quit 2>> "$LOG")" || fail "Couldn't look through $1. $(last_line < "$LOG") $SAFE"
    at="$(cd "$1" && pwd -P)" || fail "Couldn't look through $1. $SAFE"
    while [ -z "$odd" ] && [ "$at" != / ]; do
        at="$(dirname "$at")"
        # In one like /tmp nobody can move what is another's.
        odd="$(find "$at" -maxdepth 0 \( ! -uid 0 ! -uid "$me" -o ! -perm -1000 \( -perm -0002 -o -perm -0020 ! -gid 0 ! -gid "${SUDO_GID:-0}" \) \) 2>> "$LOG")" || fail "Couldn't look at $at. $(last_line < "$LOG") $SAFE"
    done
    [ -z "$odd" ] || fail "$odd belongs to another account or can be changed by one, also while the backup is put back. If you know what the backup holds, copy it to where only root can write first (with the folder 'files' beside it, if there is one), as with: sudo cp -r $1 /root/ Then restore it from there. $SAFE"
}

check_backup() { # check_backup <its folder>
    if is_encrypted "$1"; then
        [ -s "$1/postgres.dump.age" ] && [ -s "$1/env.age" ] || fail "$1 isn't a whole backup of a server: it has neither postgres.dump and .env nor, encrypted, postgres.dump.age and env.age. $SAFE"
    else
        [ -s "$1/.env" ] || fail "$1 isn't a whole backup of a server: it has no .env. Copied with scp or rsync, names that start with a dot may have stayed behind. $SAFE"
    fi
    [ ! -f "$1/SHA256SUMS" ] || (cd "$1" && sha256sum -c --quiet SHA256SUMS) >> "$LOG" 2>&1 \
        || fail "The backup $1 is damaged: its files aren't what they were when it was made. Use another one. $SAFE"
    NO_FILES=""
    if [ -f "$1/files.list" ] && ! list_files "$1" 2>> "$LOG" | cmp -s - "$1/files.list"; then
        [ -f "$1/files-not-kept" ] \
            || fail "The backup $1 isn't whole: some of members' files are missing from it or cut short. Copy it again or use another one. $SAFE"
        NO_FILES="$(files_gone "$1")"
        warn "Members' files weren't kept in this backup, to save room. Of those it names, $NO_FILES aren't on this server either: messages come back without them"
    fi
}

# How many rows are here now that the backup being restored doesn't have, by
# what names each for good. Comparing how many there are would miss those
# that came while as many went.
missing_from_backup() { # missing_from_backup <table> <column>
    local d
    for d in moose moose_restore; do
        query "SELECT $2 FROM $1" "$d" > "$NEXT/.rows" && LC_ALL=C sort "$NEXT/.rows" > "$NEXT/.$d" || { echo unknown; return; }
    done
    LC_ALL=C comm -23 "$NEXT/.moose" "$NEXT/.moose_restore" | wc -l
}

# ---- Commands ----

# The command `moose`, in the server's folder, and in the path unless
# another program has that name. The server runs without it, so where it can't
# be written that is only said.
add_command() {
    put_text "$OWN_COMMAND" "#!/bin/sh
# Runs the script that installed this server, so there is one to keep.
$(command_line)" && chmod 755 "$OWN_COMMAND" || { warn "The command moose couldn't be renewed. $(no_room) To look after the server without it: sudo sh $DIR/install.sh"; return 0; }
    name_command
    if [ "$MOOSE" != moose ]; then
        say "Another program on this machine is called moose. To look after the server, use: sudo $MOOSE"
        return 0
    fi
    if mkdir -p "$(dirname "$COMMAND")" && copy_whole "$OWN_COMMAND" "$COMMAND.new.$$" && mv -f "$COMMAND.new.$$" "$COMMAND"; then return 0; fi 2>> "$LOG"
    rm -f "$COMMAND.new.$$"
    warn "The command moose couldn't be written to $COMMAND. To look after the server without it: sudo $OWN_COMMAND"
}

# "a", "a and b", "a, b and c".
joined() {
    local out=""
    while [ $# -gt 0 ]; do
        if [ $# = 1 ]; then out="$out${out:+ and }$1"; else out="$out${out:+, }$1"; fi
        shift
    done
    printf '%s' "$out"
}

command_line() { printf '%s\n' "MOOSE_DIR='$DIR' exec sh '$DIR/install.sh' \"\$@\""; }

is_our_command() { [ -f "$1" ] && grep -qxF "$(command_line)" "$1"; }

# Sets MOOSE to what runs this server's command, and not another program.
name_command() {
    local at
    MOOSE=moose
    at="$(command -v moose)" || at=""
    for at in "$at" "$COMMAND"; do
        { [ ! -e "$at" ] && [ ! -L "$at" ]; } || is_our_command "$at" || MOOSE="$OWN_COMMAND"
    done
}

# Another server here, or the data of one whose .env is gone, shares this
# one's names, ports and volumes, and would be laid hands on.
refuse_second_server() {
    local c theirs name good
    c="$(container moosed)"
    if [ -n "$c" ]; then
        theirs="$(docker inspect -f '{{index .Config.Labels "com.docker.compose.project.working_dir"}}' "$c")"
        name="$(running_domain)"
        fail "This machine already has a server${name:+, for $name}, in $theirs. Two servers on one machine aren't supported: use another machine for the second. $SAFE"
    fi
    has_volume || return 0
    fail "This machine still holds a server's data (the Docker volume moose_postgres), but its settings aren't in $DIR. If its folder is elsewhere, run this with MOOSE_DIR set to it. If you have a backup, copy its .env to $DIR/.env and run this again. To delete that data for good instead: sudo docker volume rm moose_postgres moose_media. $SAFE"
}

# A server whose database is gone would start as a new, empty one, and
# nobody would know why.
need_database() {
    ! is_half_restored || fail "A restore on this machine didn't finish, so there's no server to run yet. Run the same restore command again. Nothing was changed."
    # Without either, this is an install that stopped before it had one.
    [ -d "$GOOD" ] || [ -n "$(backups)" ] || return 0
    has_volume || fail "This server's database (the Docker volume moose_postgres) is gone, and without it the server would start empty.$(last_backup_text) Nothing was changed."
}

has_volume() {
    local all
    all="$(docker volume ls -q 2>> "$LOG")" || fail "Docker didn't answer: $(last_line < "$LOG") Nothing was changed."
    printf '%s\n' "$all" | grep -qx moose_postgres
}

# Whether a restore on a new machine stopped before everything was in place.
is_half_restored() { [ "$(cat "$DIR/.restoring" 2>/dev/null)" = new ]; }

last_backup_text() {
    local b
    b="$(backups | tail -n 1)"
    if [ -n "$b" ]; then
        printf ' The newest backup is from %s. To put it back: sudo sh %s restore latest.' "$(backup_time "$DIR/backups/$b")" "$DIR/install.sh"
    else
        printf " There is no backup in %s/backups. If you have one elsewhere: sudo sh %s restore /path/to/it." "$DIR" "$DIR/install.sh"
    fi
}

# The domain the server runs under now, whatever .env says by now.
running_domain() {
    local c
    c="$(container moosed)"
    [ -z "$c" ] || docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$c" | sed -n 's/^MOOSE_DOMAIN=//p'
}

# A server's name is in its members' accounts and links.
keep_domain() { # keep_domain <the domain .env names>
    local runs
    runs="$(running_domain)"
    [ -z "$runs" ] || [ "$runs" = "$1" ] || fail "This server is $runs, and its name can't change: members' accounts and invite links carry it. Put MOOSE_DOMAIN=$runs back in $DIR/.env and keep that name pointing here. (A server no one has set up yet can start over: sudo $MOOSE uninstall --delete-data, then install.) $SAFE"
}

read_tls() { TLS="${MOOSE_TLS:-$(setting MOOSE_TLS)}"; TLS="${TLS:-public}"; }

# From .env alone from here on: Compose would take these over it.
forget_environment() {
    unset MOOSE_TLS MOOSE_PUBLIC_IP MOOSE_DOMAIN MOOSE_PROCESSES MOOSE_CALLS_ON_443
}

install() { # install <domain>
    local domain
    domain="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
    case "$domain" in
        *[!a-z0-9.-]* | .* | *. | *..* | -* | "") fail "'$1' isn't a domain name or a command. Use the name people will reach the server at, like chat.example.org. For the commands: sh install.sh --help" ;;
        *.*) ;;
        *) fail "'$1' isn't a command, and a domain name has a dot in it, like chat.example.org. For the commands: sh install.sh --help" ;;
    esac
    begin
    read_tls
    if [ -f "$DIR/.env" ]; then finish_install "$domain"; return; fi
    refuse_second_server
    choose_software "" ""
    runs_here
    [ -z "$(backups)" ] || fail "There are backups of a server in $DIR/backups.$(last_backup_text) To start a new, empty server instead, move that folder away first. $SAFE"
    doing "Fetching the newest version"
    if ! is_handed_over; then
        get_newest
        hand_over "$domain" ${SKIP_DNS_CHECK:+--skip-dns-check}
    fi
    get_rest
    clear_line
    say "Installing a server at https://$domain. The name is for good: accounts and"
    say "invite links carry it, so choose one you'll keep."
    say ""
    ok "Docker $(docker version -f '{{.Server.Version}}'), Compose $(docker compose version --short)"
    check_dns "$domain"
    if [ -z "$SOURCE" ]; then get_image; IMAGE="moose-release:$VERSION"; fi
    # shellcheck disable=SC2086 # a list of names
    put_in_place $STACK $TOOLS
    # `offer_updates` makes on or off of it, once the server runs.
    put_text "$NIGHTLY_UPDATES" "$([ -n "$SOURCE${MOOSE_RELEASE:-}" ] && echo off || echo new)" || fail "$(no_room) $SAFE"
    # From here a run that stopped can be finished by running it again.
    ensure_env "$domain" "$DIR/.env" "$IMAGE"
    SAFE="Nothing is lost: run the same command again to finish."
    forget_environment
    doing "Downloading the database, the call server and the web server"
    pull compose
    ok "Everything is downloaded"
    run_installed "$domain"
}

# The same command again: finishes an install that stopped part way, or
# makes a new setup link.
finish_install() { # finish_install <domain>
    local installed image
    installed="$(setting MOOSE_DOMAIN)"
    [ "$installed" = "$1" ] || fail "This machine already has a server, for $installed. Two servers on one machine aren't supported, and a server's name can't change: use another machine for $1. $SAFE"
    keep_domain "$1"
    need_database
    [ ! -f "$DIR/.held" ] || refuse_while_held
    [ -z "$IMAGE" ] || choose_software "" ""
    SAFE="Nothing is lost: run the same command again to finish."
    ensure_env "$1" "$DIR/.env" "$IMAGE"
    check_door "$DIR"
    forget_environment
    image="$(setting MOOSE_IMAGE)"
    case "$image" in moose-release:*) image_id "$image" >/dev/null || bring_back "$image" "${image#*:}" ;; esac
    # Only what's missing: a newer image may need a newer compose.yaml,
    # which only an update brings.
    pull compose --policy missing
    run_installed "$1"
}

run_installed() { # run_installed <domain> [restored]
    doing "Starting the server"
    start_marked || fail "The server didn't start. $(why_not) $SAFE"
    ok "Server $(version_of "$(image_of moosed)") runs"
    doing "Waiting for its HTTPS certificate (up to 2 minutes)"
    wait_https "$1" 120 || fail "The server runs, but https://$1 doesn't work yet: $(why_no_https) Check that ports 80 and 443 are open to the internet. $SAFE"
    say_https "$1"
    keep_good
    add_command
    [ -n "${2:-}" ] || show_claim_link "$1"
    back_up_nightly
    listen
    recover_at_start
    tell undone ""
    [ -n "${2:-}" ] || { offer_key; offer_updates; }
}

show_claim_link() { # show_claim_link <domain>
    local status link
    status=0
    link="$(docker exec "$(container moosed)" moosed claim-link 2>> "$LOG")" || status=$?
    say ""
    case "$status" in
        0)
            say "Your server is ready. Open this link to set it up and become its owner:"
            say ""
            say "    $link"
            say ""
            say "The link works once. For a new one, run the same install command again."
            say ""
            say "Calls need TCP port 7881 and UDP port 7882 open to this machine, also in a"
            say "firewall in front of it (your provider's, or a router). The app tests this"
            say "when you set the server up."
            ;;
        3) say "Your server runs at https://$1 and is already set up." ;;
        *) fail "The server runs but couldn't make a setup link. $(last_line < "$LOG")" ;;
    esac
    say ""
    say "To look after it: sudo $MOOSE doctor | update | backup | restore | set | logs"
}

# Copies what the server runs from now into next/, to be changed there.
prepare_next() {
    local f
    rm -rf "${NEXT:?}"
    make_next
    for f in "$DIR"/*.yaml "$DIR/Caddyfile" "$DIR/.env"; do [ ! -f "$f" ] || cp -p "$f" "$NEXT/" 2>> "$LOG" || fail "$(no_room) $SAFE"; done
}

# Whether next/ differs from what runs: in its files, in how Compose would
# start any container, or in any image.
differs() {
    local f hashes line c n
    for f in $STACK; do cmp -s "$NEXT/$f" "$DIR/$f" || return 0; done
    hashes="$(compose_next config --hash '*' 2>> "$LOG")" || return 0
    for line in $(printf '%s\n' "$hashes" | tr ' ' '='); do
        [ "${line%%=*}" != front ] || shares "$NEXT" || continue
        c="$(container "${line%%=*}")"
        [ -n "$c" ] && is_healthy "$c" || return 0
        [ "$(docker inspect -f '{{index .Config.Labels "com.docker.compose.config-hash"}}' "$c")" = "${line#*=}" ] || return 0
        [ "$(docker inspect -f '{{.Image}}' "$c")" = "$(image_id "$(docker inspect -f '{{.Config.Image}}' "$c")")" ] || return 0
    done
    n="$(setting MOOSE_PROCESSES "$NEXT/.env")"
    [ "$(containers moosed | wc -l)" = "${n:-1}" ] || return 0
    return 1
}

# Whether next/ only has settings that this script reads, or that are the same:
# whatever runs then is what would run now. For a server that is stopped, which
# `differs` always finds something to start in.
runs_the_same() {
    local f was
    for f in $STACK; do cmp -s "$NEXT/$f" "$DIR/$f" || return 1; done
    [ "$(setting MOOSE_PROCESSES "$NEXT/.env")" = "$(setting MOOSE_PROCESSES)" ] \
        && was="$(compose config --hash '*' 2>> "$LOG")" && [ -n "$was" ] && [ "$(compose_next config --hash '*' 2>> "$LOG")" = "$was" ]
}

# Whether next/ brings other software than runs, so a way back needs a
# backup first. Settings alone don't.
brings_software() {
    local f
    for f in $STACK; do cmp -s "$NEXT/$f" "$DIR/$f" || return 0; done
    [ "$(image_id "$(image_name compose_next)")" != "$(image_of moosed)" ]
}

# Checks next/, backs up if it brings other software, and puts it to work.
apply_next() { # apply_next <domain> <what to call the change: The update, say>
    local before good
    check_settings
    https_now "$1"
    before="$HTTPS" BACKUP=""
    if brings_software; then
        doing "Backing up the database"
        take_backup
        ok "Backup taken and read back: $DIR/backups/$BACKUP"
    fi
    # Someone may have started a call since.
    if [ -n "$AT_NIGHT" ] && is_in_call && call_puts_off "$(is_urgent && echo 1 || echo 3)"; then
        warn "People are in a call, so the new version waits until tomorrow night"
        exit 0
    fi
    doing "Starting the server"
    ! switch "$1" "$before" || { tell undone ""; return 0; }
    good="$(cat "$GOOD/version")"
    [ -z "${ROLLBACK:-}" ] || WHY="$WHY If that version can't use the database as it is now, you can put back its own, which loses everything since $(backup_time "$DIR/backups/$ROLLBACK"): sudo $MOOSE rollback $ROLLBACK --with-data"
    [ "$BACK" = yes ] || fail "$2 didn't work, and $good doesn't start again either, so the server is DOWN. Messages and files are untouched.${BACKUP:+ The database from before is in $DIR/backups/$BACKUP.} To start it: sudo $MOOSE start.${KEPT:+ $KEPT} Why: $WHY. Now: $(why_not)"
    fail "$2 didn't work, so your server is back on $good and runs. Nothing was lost.${OWN_EDITS:+ What you had changed in .env is in $DIR/.env.failed; .env is as it last worked.}${KEPT:+ $KEPT} Why: $WHY"
}

# Whether a rollback holds this version, and this run doesn't end that.
is_held() { [ -f "$DIR/.held" ] && [ ! -f "$NEXT/.newest" ]; }

update() { # update [--newest] [--releases]
    local domain f was a to_newest to_releases nightly new done_text had_command had_nightly had_recover had_guide set_up
    to_newest="" to_releases="" nightly=""
    for a in "$@"; do
        case "$a" in --newest) to_newest=1 ;; --releases) to_releases=1 ;; --nightly) nightly=1 ;; esac
    done
    begin ${nightly:+3600}
    # Its owner may have stopped it while this waited.
    [ -z "$nightly" ] || ! is_stopped || exit 0
    untouched
    need_server
    read_tls
    domain="$(setting MOOSE_DOMAIN)"
    keep_domain "$domain"
    need_database
    need_good
    if ! is_handed_over; then
        prepare_next
        if [ -n "$to_releases" ]; then
            sed -i '/^MOOSE_IMAGE=/d' "$NEXT/.env"
            : > "$NEXT/.newest"
        elif [ -n "$to_newest" ] && [ -f "$DIR/.held" ]; then
            # The rollback's MOOSE_IMAGE names one version for good; this
            # puts back what was there before it.
            sed -i '/^MOOSE_IMAGE=/d' "$NEXT/.env"
            sed -n '2{/^MOOSE_IMAGE=/p;}' "$DIR/.held" >> "$NEXT/.env"
            : > "$NEXT/.newest"
        fi
        if is_held; then refuse_while_held; else
            # A script from before 0.9.0 takes an update after a rollback no
            # further than --newest says.
            choose_software "$(setting MOOSE_IMAGE "$NEXT/.env")" "$MOOSE update ${MOOSE_HANDED_OVER:+--newest }--releases"
            doing "Fetching the newest version"
            if [ -n "$nightly" ]; then get_waited; else
            # Asked again, as Docker may have been too busy to tell when the
            # version was noted.
            get_newest "$({ versions_in "$GOOD/version" "$DIR/.newest-ran"; version_of "$(image_of moosed)"; echo; } | newest_of)"
            fi
            hand_over --update "$@"
        fi
    fi
    is_held || get_rest
    # A call server that doesn't run holds nothing on its ports.
    docker ps --filter label=com.docker.compose.project=moose --format '{{.Label "com.docker.compose.service"}}' | grep -qx livekit || check_call_ports
    if [ -z "$SOURCE" ] && ! is_held; then get_image; IMAGE="moose-release:$VERSION"; fi
    ensure_env "$domain" "$NEXT/.env" "$IMAGE"
    forget_environment
    pull compose_next
    was="$(cat "$GOOD/version" 2>/dev/null || :)"
    new="$(version_of "$(image_name compose_next)")"
    if is_held; then
        warn "Held at $was since the rollback on $(sed -n 1p "$DIR/.held"), so no newer version was fetched. To follow new versions again: sudo $MOOSE update --newest"
    else
        ok "Newest version: $new$([ -n "$SOURCE" ] || sed -n 's/^date \([0-9-]*\)$/, released on \1/p' "$NEXT/RELEASE")"
    fi
    name_unknown_settings "$NEXT"
    # What this run adds because it was missing.
    had_command=""; [ ! -e "$OWN_COMMAND" ] || had_command=1
    had_nightly=""; ! { is_our_nightly "$TIMER" || is_our_nightly "$CRON"; } || had_nightly=1
    had_recover=""; ! recovers_at_start || had_recover=1
    had_guide=""; ! grep -q '^# Settings' "$DIR/.env" || had_guide=1
    if differs; then
        AT_NIGHT="$nightly"
        [ "$was" = "$new" ] || [ -n "$SOURCE" ] || is_held || TRYING="$VERSION"
        apply_next "$domain" "The update to $new"
        AT_NIGHT="" TRYING=""
        tell update-failed "" call-nights "" behind "" ${nightly:+updated "$(date -u +%FT%TZ) $was $VERSION"}
        done_text="Updated: $was → $new"
        [ "$was" != "$new" ] || done_text="Updated. The version is still $new; its files, settings or other parts changed."
    else
        # .env may have gained a setting written as it was, or comments.
        put_in_use "$NEXT/.env" "$DIR/.env" || fail "$(no_room) $SAFE"
        https_now "$domain"
        keep_good
        done_text=""
    fi
    say_https "$domain"
    for f in $TOOLS; do [ ! -f "$NEXT/$f" ] || put_in_use "$NEXT/$f" "$DIR/$f" || fail "The server runs, but $f couldn't be renewed. $(no_room) Then run the same command again."; done
    # A server that stays on its version still gets the script its owner ran
    # this with, which may know a new release key.
    if is_held && ! cmp -s "$0" "$DIR/install.sh" && grep -qxF 'main "$@"' "$0" 2>/dev/null; then
        cp "$0" "$DIR/install.sh.new" 2>> "$LOG" && chmod 644 "$DIR/install.sh.new" && put_in_use "$DIR/install.sh.new" "$DIR/install.sh" || fail "Couldn't write $DIR/install.sh. $SAFE"
        ok "The script you ran is now the server's own: $DIR/install.sh"
    fi
    is_held || { rm -f "${DIR:?}/.held"; drop_old_releases; renew_age; }
    if [ -n "${MOOSE_RELEASE:-}" ] && [ -z "$nightly" ] && updates_on && put_text "$NIGHTLY_UPDATES" off; then
        warn "You named a release yourself, so from now on none is installed at night. To have that again: sudo $MOOSE auto-update on"
        tell
    fi
    drop_old_backups
    add_command
    back_up_nightly
    listen
    recover_at_start
    forget_asked update
    # What is installed at night needn't be the newest there is.
    is_held || [ -n "$SOURCE" ] || [ -n "$nightly" ] || tell update-stuck "" no-look "" newest "$VERSION" newest-date "$(released_on)" asked "$(date -u +%FT%TZ)"
    if [ -z "$done_text" ]; then
        set_up=""
        [ -n "$had_command" ] || [ ! -e "$OWN_COMMAND" ] || set_up="the $MOOSE command"
        [ -n "$had_nightly" ] || ! { is_our_nightly "$TIMER" || is_our_nightly "$CRON"; } || set_up="$set_up|nightly backups"
        [ -n "$had_recover" ] || ! recovers_at_start || set_up="$set_up|going back by itself after a power cut"
        [ -n "$had_guide" ] || ! grep -q '^# Settings' "$DIR/.env" || set_up="$set_up|the list of settings in $DIR/.env"
        done_text="Already on $new. Nothing changed."
        [ -z "$set_up" ] || done_text="Already on $new. Set up $(IFS='|'; joined ${set_up#|})."
    fi
    say ""
    say "$done_text"
    [ "$was" = "$new" ] || say "If something is wrong with it, go back with: sudo $MOOSE rollback"
    [ "$was" = "$new" ] || shares "$DIR" || say_unshared
    offer_key
    offer_updates
}

# Fills next/ with the version a backup holds. Sets to to its name.
prepare_version() { # prepare_version <backup>
    local image f followed
    image="$(backup_image "$1")"
    case "$image" in
        '' | *[!A-Za-z0-9./:@_-]*) fail "The backup $1 doesn't say which version ran, so there's nothing to go back to in it. $SAFE" ;;
    esac
    prepare_next
    for f in $STACK; do [ ! -f "$DIR/backups/$1/$f" ] || cp -p "$DIR/backups/$1/$f" "$NEXT/$f" 2>> "$LOG" || fail "$(no_room) $SAFE"; done
    followed="$(sed -n '/^MOOSE_IMAGE=/p' "$DIR/.env" | tail -n 1)"
    [ ! -f "$DIR/.held" ] || followed="$(sed -n 2p "$DIR/.held")"
    { sed -i '/^MOOSE_IMAGE=/d' "$NEXT/.env" && printf 'MOOSE_IMAGE=%s\n' "$image" >> "$NEXT/.env" \
        && { date -u '+%-d %b %Y' && printf '%s\n' "$followed" && sed -n 2p "$DIR/backups/$1/image"; } > "$NEXT/.held"; } 2>> "$LOG" \
        || fail "$(no_room) $SAFE"
    forget_environment
    if ! image_id "$image" >/dev/null; then
        doing "Downloading the earlier version"
        if ! is_ours "$image"; then
            case "${followed#MOOSE_IMAGE=}" in
                "${image%@*}" | "${image%@*}"[:@]*) ;;
                *) is_release_image "$image" || { warn "The backup names an image that this server didn't follow, and which would be downloaded now: $image"; agree "Go on with it?"; } ;;
            esac
            pull compose_next
        elif [ "$(sed -n 2p "$DIR/backups/$1/image")" = release ]; then
            bring_back "$image" "$(cat "$DIR/backups/$1/version")"
            for f in $STACK; do fetch "$f"; done
        else fail "The image of $(cat "$DIR/backups/$1/version") that ran then was built or loaded here, and it's no longer on this machine, so there's nothing to go back to. To go back to another version, name its backup. $SAFE"; fi
    fi
    TO="$(version_of "$image")"
}

need_key_file() { [ "$1" -gt 1 ] || fail "--key-file takes the name of the file with the backup's key after it (- to read the key from standard input). Nothing was changed."; }

rollback() { # rollback [<backup>] [--with-data] [--yes] [--visible] [--key-file <file>]
    local from with_data yes visible domain was shown
    from="" with_data="" yes="" visible="" shown=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --with-data) with_data=1 ;;
            --yes) yes=1 ;;
            --visible) visible=1 ;;
            --key-file) need_key_file "$#"; KEY_FILE="$2"; shift ;;
            *) from="$(basename "$1")" ;;
        esac
        shift
    done
    begin
    untouched
    need_server
    read_tls
    domain="$(setting MOOSE_DOMAIN)"
    keep_domain "$domain"
    need_database
    need_good
    if [ -z "$from" ]; then
        from="$(last_other_version)"
        [ -n "$from" ] || fail "There's no earlier version to go back to: no backup in $DIR/backups holds another one that ran well. An update makes one before it changes anything. $SAFE"
    fi
    backups | grep -qxF "$from" || no_such_backup "$from"
    was="$(cat "$GOOD/version")"
    if hides "$DIR" && ! knows_door "$DIR/backups/$from"; then
        [ -n "$visible" ] || fail "$(cat "$DIR/backups/$from/version" 2>/dev/null || echo "That version") has no private mode: strangers would see this server, and webhooks and bots on addresses with its secret would stop. To go back all the same: sudo $MOOSE rollback $from${with_data:+ --with-data} --visible. $SAFE"
        shown=1
    fi
    if [ -n "$with_data" ]; then
        # The settings stay those of now: only its key and database are used.
        check_plain "$DIR/backups/$from"
        check_backup "$DIR/backups/$from"
        open_backup "$DIR/backups/$from"
        get_after_restore
    fi
    prepare_version "$from"
    clear_line
    if [ -n "$with_data" ]; then
        say "Going back from $was to $TO, with the messages and accounts of then."
        restore_here "$DIR/backups/$from"
    else
        say "Going back from $was to $TO, which ran on $(backup_time "$DIR/backups/$from")."
        say "Messages, files and settings stay as they are now."
        ROLLBACK="$from"
        apply_next "$domain" "Going back to $TO"
    fi
    # It stays on this one, so no update is due.
    tell update-stuck ""
    add_command
    say_https "$domain"
    [ -z "$with_data" ] || say_restored "$DIR/backups/$from"
    say ""
    say "Your server runs $TO again, and stays on it until you run: sudo $MOOSE update --newest"
    [ -z "$shown" ] || say "Until then strangers can see it, and a link with its secret in it only opens the
front page. Webhooks and bots on addresses with the secret stop until then.
After it the server is private again: a device that signed in meanwhile needs
the link then (sudo $MOOSE private link)."
}

no_such_backup() {
    local b
    fail "There's no backup $1 in $DIR/backups. $(b="$(backups | tr '\n' ' ')"; [ -n "$b" ] && printf 'There are: %s' "$b" || printf 'There are none.')"
}

# backup: takes one now. The nightly one waits for a change under way.
# Whether the newest backup was begun after the server was stopped.
is_backed_up() {
    local last
    last="$(backups | tail -n 1)"
    [ -n "$last" ] && ! is_to_come "$last" && [ "$(made_at "$DIR/backups/$last")" -ge "$(stat -c %Y "$DIR/.stopped")" ]
}
back_up() { # back_up [--nightly]
    if [ "${1:-}" = --nightly ]; then cut_asked; JOB=backup; begin 3600; else begin; fi
    untouched
    need_server
    if [ "${1:-}" = --nightly ] && is_stopped && is_backed_up; then
        JOB=""
        # That this machine was there is noted all the same (`gap`).
        tell
        say "The server is stopped, on purpose, and the last backup has all that is in it."
        return
    fi
    need_database
    doing "Backing up the database and members' files"
    take_backup
    drop_old_backups
    ok "Backup taken and read back: $DIR/backups/$BACKUP ($(du -sh "$DIR/backups/$BACKUP" | cut -f 1))"
    # What a cut-off run left readable, if anything.
    ! has_key || encrypt_old_backups
    [ -e "$DIR/backups/.copied" ] || look_at_copies
    if [ "${1:-}" = --nightly ]; then
        if ! is_stopped; then
            look_for_new
            update_at_night
        fi
        if copies_on; then
            unlock
            alone_with_copies 3600 || { tell copy-failed "$(date -u +%FT%TZ) busy"; fail "No backup was copied to another machine, as an earlier copy or a set-up was under way for an hour. The backup is here."; }
            copy_now || fail "The copy to $(copy_place) didn't work: $WHY The backup is here."
        fi
    fi
}

# backup-key: has backups encrypted. check: whether a key opens the newest.
# new: another key from here on.
backup_key() { # backup_key [check [--key-file <file>] | new]
    local what b older
    what=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            check | new) what="$1" ;;
            --key-file) need_key_file "$#"; KEY_FILE="$2"; shift ;;
            *) fail "There's no '$1' here. Use: sudo $MOOSE backup-key, backup-key check or backup-key new. Nothing was changed." ;;
        esac
        shift
    done
    begin
    untouched
    need_server
    case "$what" in
        check)
            for b in $(newest_first) ''; do [ -n "$b" ] && ! is_encrypted "$DIR/backups/$b" || break; done
            [ -n "$b" ] || fail "There's no encrypted backup here to try a key on. $SAFE"
            ensure_age
            unlock
            open_backup "$DIR/backups/$b"
            doing "Opening the backup with it"
            opened "$DIR/backups/$b/postgres.dump.age" > /dev/null 2>&1 || fail "That is its key, but the database in the backup of $(backup_time "$DIR/backups/$b") is damaged. Make a new one: sudo $MOOSE backup"
            ok "That key opens the newest encrypted backup, from $(backup_time "$DIR/backups/$b")"
            return
            ;;
        new) need_database ;;
        *)
            if has_key; then
                is_whole_recipient || fail "The public half of the backup key, $RECIPIENT, is damaged. To make a new key: sudo $MOOSE backup-key new. $SAFE"
                say "Backups are encrypted already, with the key $(say_key "$RECIPIENT")."
                say "To see whether you have it: sudo $MOOSE backup-key check"
                say "If you lost it, or someone else may have it: sudo $MOOSE backup-key new"
                return
            fi
            ;;
    esac
    ensure_age
    clear_line
    set_key "$what"
    SAFE="Backups are encrypted with the new key from now on."
    if [ "$what" = new ]; then
        older=0
        for b in $(backups); do ! is_encrypted "$DIR/backups/$b" || older=$((older + 1)); done
        doing "Backing up the database and members' files"
        take_backup
        ok "Backup taken and read back: $DIR/backups/$BACKUP"
        [ "$older" = 0 ] || say "The $older encrypted backup$(s_if "$older") made before open$([ "$older" != 1 ] || printf s) only with the key of then, so keep that too, for as long as any of them is left, here or elsewhere."
    fi
    encrypt_old_backups
}

# Tells of the key at the end of an install or update, to someone who is
# there. Nothing waits for the answer, and none leaves all as it is.
offer_key() {
    local answer
    ! has_key && [ -t 1 ] && has_terminal || return 0
    unlock
    SAFE="The server runs, and backups go on as they were, readable."
    # A change of version takes no interruption. This waits for someone, and
    # what it starts would ignore signals too, the one that ends it included.
    let_interrupt
    say ""
    say "Your backups can be encrypted, so that a copy of them tells nobody anything."
    say "You get a key to save in your password manager, which takes a minute."
    printf '%s ' "Do it now? Type yes, or press Enter to leave it:" > /dev/tty
    answer="$(typed)" || { answer=""; say ""; }
    if [ "$answer" = yes ]; then (backup_key) || :; else say "To do it later: sudo $MOOSE backup-key"; fi
}

# Has `backup` run each night, by systemd or else cron. One that was
# turned off stays off, and another program's of the same name is left alone.
back_up_nightly() {
    if [ -d /run/systemd/system ]; then
        if is_our_nightly "$TIMER"; then move_nightly; return 0; fi
        if [ ! -e "$TIMER" ] && { [ ! -e "$TIMED" ] || is_our_nightly "$TIMED"; }; then
            if put_nightly "$TIMED" "[Unit]
Description=Back up the server in $DIR
After=docker.service

[Service]
Type=oneshot
Environment=MOOSE_DIR=$DIR
ExecStart=/bin/sh $DIR/install.sh backup --nightly" && put_nightly "$TIMER" "[Unit]
Description=Back up the server in $DIR each night

[Timer]
OnCalendar=*-*-* $(wanted_time)
RandomizedDelaySec=30min
Persistent=true

[Install]
WantedBy=timers.target" \
                && systemctl daemon-reload >> "$LOG" 2>&1 && systemctl enable --now moose-backup.timer >> "$LOG" 2>&1; then
                ok "It is backed up each night, to $DIR/backups"
                return
            fi
            rm -f "$TIMER" "$TIMED"
        fi
    elif [ -d /etc/cron.d ]; then
        if is_our_nightly "$CRON"; then move_nightly; return 0; fi
        if [ ! -e "$CRON" ] && put_nightly "$CRON" "# Backs up the server each night. Empty this file to turn that off.
$(cron_time "$(wanted_time)") * * * root MOOSE_DIR=$DIR sh $DIR/install.sh backup --nightly > $DIR/backup.log 2>&1"; then
            for_root "$DIR/backup.log"
            ok "It is backed up each night, to $DIR/backups"
            return
        fi
    fi
    warn "Nightly backups couldn't be set up here. Have 'sudo $MOOSE backup' run each night yourself."
}

wanted_time() { local at; at="$(setting MOOSE_BACKUP_TIME)"; if is_time "$at"; then echo "$at"; else echo 03:30; fi; }
cron_time() { local h m; h="${1%:*}" m="${1#*:}"; echo "${m#0} ${h#0}"; } # cron_time <03:30>: 30 3
# When it runs, as 03:30, or nothing where its owner wrote another kind of time.
nightly_at() {
    if [ -d /run/systemd/system ]; then sed -n 's/^OnCalendar=\*-\*-\* \([0-2][0-9]:[0-5][0-9]\)$/\1/p' "$TIMER" 2>/dev/null | head -n 1
    else sed -n 's/^\([0-9]\{1,2\}\) \([0-9]\{1,2\}\) \* \* \* root .*/\2 \1/p' "$CRON" 2>/dev/null | head -n 1 | awk 'NF == 2 { printf "%02d:%02d\n", $1, $2 }'; fi
}
# Gives it the time in .env, if there is one: who wrote another into the file
# itself keeps it.
move_nightly() {
    local at f stamp
    at="$(setting MOOSE_BACKUP_TIME)"
    is_time "$at" && [ "$at" != "$(nightly_at)" ] || return 0
    if [ -d /run/systemd/system ]; then
        [ -s "$TIMER" ] || return 0
        put_nightly "$TIMER" "$(sed "s/^OnCalendar=.*/OnCalendar=*-*-* $at/" "$TIMER")" || { warn "Couldn't write $TIMER, so the nightly backup keeps its time"; return 0; }
        # systemd would make up at once for a night it takes for missed.
        stamp=/var/lib/systemd/timers/stamp-moose-backup.timer
        [ ! -e "$stamp" ] || touch "$stamp"
        systemctl daemon-reload >> "$LOG" 2>&1 || :
        ! systemctl is-active --quiet moose-backup.timer 2>/dev/null || systemctl restart moose-backup.timer >> "$LOG" 2>&1 || :
    else
        [ -s "$CRON" ] || return 0
        put_nightly "$CRON" "$(sed "s/^[^#]* root MOOSE_DIR=/$(cron_time "$at") * * * root MOOSE_DIR=/" "$CRON")" || { warn "Couldn't write $CRON, so the nightly backup keeps its time"; return 0; }
    fi
    ok "It is backed up each night at $at, or up to half an hour later"
}

# Whole or not at all: an empty one would count as turned off.
put_nightly() { put_text "$1" "$2" && chmod 644 "$1"; } # put_nightly <file> <text>

# ---- Copies on another machine (copies/) ----
#
# Each night, new backups go to a machine of the owner's by rsync over SSH. The
# key for it is of no other use: whatever is asked for with it, the other
# machine does one thing, which is to add files to one folder that aren't there
# yet. So whoever takes over this server can't read, change or delete what was
# copied before. Members' files lie there once, in files/, beside a folder for
# each backup.

COPIES="$DIR/copies"
copies_on() { [ -f "$COPIES/on" ]; }
COPIES_BUSY="A copy to another machine is under way, or being set up. Run this again once that is done, or press Ctrl-C where it runs."
# A copy, its set-up and `off` wait for each other, by a lock of their own, so
# that a slow copy holds up nothing else. Who has it may wait for the other lock
# (`begin`), so it is never waited for with that one in hand.
alone_with_copies() { # alone_with_copies [<seconds to wait>]
    for_root "$DIR/.copy-lock"
    exec 8> "$DIR/.copy-lock" && flock -w "${1:-0}" 8
}
# Whether these can go into the commands that copy. Nothing else is taken for
# a machine, wherever it comes from: typed here, or read from copies/to, which
# may have come with a folder that somebody else had.
can_copy_to() { # can_copy_to <user@machine> <folder there> <port>
    case "$1" in ?*@?*) ;; *) return 1 ;; esac
    case "$1" in -* | *[!A-Za-z0-9@._-]* | *@-* | *@*@*) return 1 ;; esac
    case "/$2/" in // | */.* | */-* | *[!A-Za-z0-9/._-]*) return 1 ;; esac
    case "$3" in '' | *[!0-9]* | ??????*) return 1 ;; esac
    [ "$3" -ge 1 ] && [ "$3" -le 65535 ]
}
# The only one to read copies/to. It says nothing unless all three are right.
copy_part() { # copy_part <who | folder | port> [<the folder copies>]
    local to who folder port
    to="${2:-$COPIES}/to"
    who="$(sed -n 's/^who //p' "$to" 2>/dev/null)" || return 0
    folder="$(sed -n 's/^folder //p' "$to")" port="$(sed -n 's/^port //p' "$to")"
    can_copy_to "$who" "$folder" "$port" || return 0
    case "$1" in who) printf '%s' "$who" ;; folder) printf '%s' "$folder" ;; port) printf '%s' "$port" ;; esac
}
copy_place() { # copy_place [<the folder copies>]: <who>:<folder>, for people
    if [ -n "$(copy_part who "$@")" ]; then printf '%s:%s' "$(copy_part who "$@")" "$(copy_part folder "$@")"
    else printf 'another machine, whose name %s no longer has as it should be' "${1:-$COPIES}/to"; fi
}
# Read there as it stands, whatever this machine asks for.
copies_there() { printf 'umask 077; exec rsync --server -tOre.LsfxC --ignore-existing . %s/' "$1"; } # copies_there <folder>
copy_ssh() {
    printf 'ssh -F none -i %s -p %s -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=%s -o GlobalKnownHostsFile=/dev/null -o ConnectTimeout=20 -o ServerAliveInterval=30 -o ServerAliveCountMax=4' \
        "$COPIES/key" "$(copy_part port)" "$COPIES/known"
}

# A server set up anew from a folder that was kept whole, as the guide has it
# where a database is damaged, can go on copying its backups to where it did.
# Whoever had that folder may have written another machine there, which would
# then get every backup from here on. So its owner is asked.
bring_copies() { # bring_copies <the backup's folder>
    local from who folder port again answer known print
    from="$(cd "$1/../.." 2>/dev/null && pwd -P)/copies"
    [ "$(basename "$(dirname "$1")")" = backups ] && [ -s "$from/to" ] && [ -f "$from/on" ] && [ ! -e "$COPIES" ] || return 0
    who="$(copy_part who "$from")" folder="$(copy_part folder "$from")" port="$(copy_part port "$from")"
    # The one line by which that machine is known: with another, or one more, any
    # machine could pass for it.
    known="" print=""
    if [ -f "$from/known" ] && [ ! -L "$from/known" ]; then known="$(head -c 10000 "$from/known")"; fi
    case "$known" in "${who#*@} "* | "[${who#*@}]:$port "*) print="$(printf '%s\n' "$known" | ssh-keygen -lf - 2>/dev/null | cut -d ' ' -f 2)" ;; esac
    if [ -z "$who" ] || [ "$(printf '%s\n' "$known" | wc -l)" != 1 ] || [ -z "$print" ]; then
        warn "Backups were copied to another machine each night. Which one can't be told from $from, so they aren't now. To set it up again: sudo $MOOSE backup-copy"
        return
    fi
    again="sudo $MOOSE backup-copy $who:$folder$([ "$port" = 22 ] || printf ' --port %s' "$port")"
    unlock
    say ""
    say "The folder this backup was in says that backups were copied each night to"
    say "    $who:$folder (port $port)"
    say "Whoever has that machine gets every backup made from now on. Its fingerprint:"
    say "    $print"
    if ! has_terminal; then
        say "They aren't copied there now. If that is yours: $again"
        return
    fi
    let_interrupt
    SAFE="The server runs, and its backups aren't copied. To have that: $again"
    printf '%s ' "Is it yours, and are they to go there again? Type yes, or press Enter to leave it:" > /dev/tty
    answer="$(typed)" || { answer=""; say ""; }
    if [ "$answer" != yes ]; then say "To do it later: $again"; return; fi
    # Nothing but these three comes along, each as a file of its own.
    if (check_owned "$from") >> "$LOG" 2>&1 && alone_with_copies 60 && rm -rf "${COPIES:?}.new" \
        && (
            umask 077
            [ -f "$from/key" ] && [ ! -L "$from/key" ] || exit 1
            mkdir "$COPIES.new" && cat "$from/key" > "$COPIES.new/key" && put_text "$COPIES.new/known" "$known" \
                && ssh-keygen -y -P '' -f "$COPIES.new/key" > "$COPIES.new/key.pub" \
                && put_text "$COPIES.new/to" "who $who
port $port
folder $folder" && : > "$COPIES.new/on"
        ) 2>> "$LOG" && [ ! -e "$COPIES" ] && mv "$COPIES.new" "$COPIES"; then
        ok "Backups are copied each night to $(copy_place), as before"
    else
        rm -rf "${COPIES:?}.new"
        warn "That couldn't be taken over, so set it up again: $again. Why: $(last_line < "$LOG")"
    fi
}

# backup-copy: has backups copied to another machine each night.
backup_copy() { # backup_copy [<user@machine:folder> [--port <n>] [--readable] | now | off]
    local to port readable who folder kind said answer now busy
    to="" port=22 readable=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --port) port="${2:-}"; [ "$#" = 1 ] || shift ;;
            --readable) readable=1 ;;
            *) to="$1" ;;
        esac
        shift
    done
    need_tools
    need_server
    SAFE="Nothing was changed, and the backups on this machine go on."
    busy="$COPIES_BUSY $SAFE"
    case "$to" in
        '')
            if ! copies_on; then say_how_to_copy; return; fi
            say "Each night new backups are copied to $(copy_place)."
            say "To copy now: sudo $MOOSE backup-copy now. To stop it: sudo $MOOSE backup-copy off"
            look_at_copies
            return
            ;;
        off)
            alone_with_copies || fail "$busy"
            who="$(copy_part who)" folder="$(copy_part folder)"
            rm -rf "${COPIES:?}" "$COPIES.new" "$DIR/backups/.out"
            tell copied "" copy-failed ""
            [ -n "$who" ] || { ok "Backups aren't copied to another machine"; return; }
            rm -f "$DIR/backups/.copied"
            ok "Backups are no longer copied. What is at $who:$folder stays"
            say "There, delete the line that ends in moose-backups from ~/.ssh/authorized_keys."
            return
            ;;
        now)
            copies_on || [ -f "$COPIES/to" ] || fail "No other machine is named yet. $(say_how_to_copy)"
            alone_with_copies || fail "$busy"
            copy_now || fail "The copy didn't work: $WHY $SAFE"
            say_copied
            return
            ;;
    esac
    who="${to%%:*}" folder="${to#*:}"
    folder="${folder%/}"
    case "$to" in *:*) ;; *) who="" ;; esac
    can_copy_to "$who" "$folder" 22 || fail "'$to' doesn't name a machine and a folder there, such as backup@nas.example.net:moose-backups. Letters, digits and . _ - / can be in it, and no part of it starts with a dot. $SAFE"
    can_copy_to "$who" "$folder" "$port" || fail "--port takes a number from 1 to 65535, such as 22. $SAFE"
    for said in rsync ssh ssh-keygen ssh-keyscan; do command -v "$said" >/dev/null 2>&1 || fail "$said isn't installed. Install the packages rsync and openssh-client, then run this again. $SAFE"; done
    # Before anything leaves this machine.
    if ! has_key && [ -z "$readable" ]; then
        say "A copy of a backup tells whoever gets it who is on this server, and lets them"
        say "pretend to be it. Encrypted, it tells nobody anything."
        answer="$(ask "Encrypt your backups first? Type yes, or no to copy them readable:")" \
            || fail "To encrypt them first: sudo $MOOSE backup-key. To copy them as they are: add --readable. $SAFE"
        case "$answer" in
            yes) (backup_key) && has_key || fail "The backups aren't encrypted yet, so they aren't copied either. $SAFE"; say "" ;;
            no) ;;
            *) fail "That was neither yes nor no. $SAFE" ;;
        esac
    fi
    alone_with_copies || fail "$busy"
    # What works stays until its owner has said that the new one is right, and
    # that works too: all of it is made ready beside the other.
    now="$COPIES"
    ! copies_on || COPIES="$now.new"
    doing "Asking ${who#*@} for its key"
    (umask 077; mkdir -p "$COPIES") 2>> "$LOG" || fail "$(no_room) $SAFE"
    for kind in ed25519 ecdsa rsa; do
        said="$(ssh-keyscan -T 20 -p "$port" -t "$kind" "${who#*@}" 2>/dev/null | grep -v '^#' | head -n 1)" || :
        [ -z "$said" ] || break
    done
    [ -n "$said" ] || { rm -rf "${COPIES:?}"; fail "${who#*@} doesn't answer to SSH on port $port. Check its name, that it is on and that it lets this machine in. $SAFE"; }
    clear_line
    # Another machine or folder gets a key of its own: the line for the old one
    # goes on naming the old folder. The same one keeps it.
    if [ "$(copy_part who):$(copy_part folder)" != "$who:$folder" ]; then
        rm -f "$COPIES/key" "$COPIES/key.pub"
        if [ "$COPIES" != "$now" ] && [ "$(copy_part who "$now"):$(copy_part folder "$now")" = "$who:$folder" ]; then
            cp -p "$now/key" "$now/key.pub" "$COPIES/" 2>> "$LOG" || fail "$(no_room) $SAFE"
        fi
    fi
    { [ -s "$COPIES/key" ] || ssh-keygen -q -t ed25519 -N '' -C moose-backups -f "$COPIES/key" 2>> "$LOG"; } \
        && put_text "$COPIES/known" "$said" && put_text "$COPIES/to" "who $who
port $port
folder $folder" || fail "$(no_room) $SAFE"
    if [ "$COPIES" != "$now" ] && [ "$(copy_part who "$now" | sed 's/.*@//'):$(copy_part port "$now")" = "${who#*@}:$port" ] \
        && [ "$(cut -d ' ' -f 2,3 "$now/known")" != "$(cut -d ' ' -f 2,3 "$COPIES/known")" ]; then
        warn "${who#*@} doesn't show the fingerprint it had before. Unless you set it up anew or changed its SSH, something else may answer under its name"
    fi
    say "1. Sign in on ${who#*@} as ${who%%@*}, and paste this there, all of it as one line:"
    say ""
    say_line_there "$folder" "$kind"
    say ""
    say "   It makes the folder and lets this server add backups to it. With the key for"
    say "   that, nobody can read, change or delete anything there, or do anything else."
    say ""
    say "2. It ends by showing that machine's fingerprint. It has to be this one, or"
    say "   something else answers under its name:"
    say ""
    say "   $(ssh-keygen -lf "$COPIES/known" 2>/dev/null | cut -d ' ' -f 2)"
    say ""
    SAFE="Paste that line there, then run: sudo $MOOSE backup-copy now. It copies each night once that has worked."
    [ "$COPIES" = "$now" ] || SAFE="Until this has worked, all stays as it was: copies go on to $(copy_place "$now"). To go on, give this same command again at a terminal."
    # Not for ever: while this waits, no copy is made at night.
    { printf '%s ' "Once both are done, press Enter within 30 minutes (Ctrl-C to stop):" > /dev/tty; } 2>/dev/null \
        && typed 1800 | grep -q '' || { say ""; say "$SAFE"; return; }
    copy_now || fail "The copy didn't work: $WHY $SAFE"
    if [ "$COPIES" != "$now" ]; then
        rm -rf "${now:?}" && mv "$COPIES" "$now" || fail "$(no_room) $SAFE"
        COPIES="$now"
    fi
    say_copied
}

say_line_there() { # say_line_there <folder> <kind of its host key>
    local key
    key="$(cut -d ' ' -f 1,2 "$COPIES/key.pub")"
    # The home folder, or one it is in, would let the key add files that run at
    # the next sign-in. The last line of the file with the keys may have no end.
    printf '%s\n' "mkdir -p ~/.ssh $1/files && if case \"\$(cd && pwd -P)/\" in \"\$(cd $1 && pwd -P)\"/*) true ;; *) false ;; esac; then echo 'Not into the home folder: choose a folder of its own.'; else chmod 700 ~/.ssh $1 && { grep -qsF '${key#* }' ~/.ssh/authorized_keys || { echo; echo 'restrict,command=\"$(copies_there "$1")\" $key moose-backups'; } >> ~/.ssh/authorized_keys; } && chmod 600 ~/.ssh/authorized_keys && command -v rsync && ssh-keygen -lf /etc/ssh/ssh_host_$2_key.pub; fi"
}

say_copied() {
    ok "The backups are at $(copy_place), and new ones are added each night"
    say "Nothing is deleted there, neither by this server nor by itself. The guide says"
    say "how to clear out old ones: \"Copies on another machine\" in docs/self-hosting.md."
    if crontab -l 2>/dev/null | grep -v '^ *#' | grep -q "rsync.*$DIR/backups"; then
        warn "The line with rsync that you added to sudo crontab -e copies them too. Delete it there, unless it is for yet another machine."
    fi
    warn_not_nightly
}

# Copies what isn't there yet. What goes is put together under the lock, as
# links, so other commands needn't wait for a slow line. Sets WHY and WHY_WORD
# when it fails. Called after `alone_with_copies`.
copy_now() {
    WHY="" WHY_WORD=other
    JOB=copy
    begin 3600
    JOB=""
    ! copy_them || return 0
    # One that is only being set up is told to who sits there.
    [ "$COPIES" != "$DIR/copies" ] || tell copy-failed "$(date -u +%FT%TZ) $WHY_WORD"
    return 1
}
copy_them() {
    local out b f code said names
    [ -n "$(copy_part who)" ] || { WHY="$COPIES/to doesn't name a machine, a folder there and a port as it should. To set it up again: sudo $MOOSE backup-copy."; return 1; }
    out="$DIR/backups/.out"
    rm -rf "${out:?}"
    names=""
    (umask 077; mkdir -p "$out/files") 2>> "$LOG" || { WHY="$(no_room)"; return 1; }
    for b in $(backups); do
        # One that couldn't be encrypted, for want of room, say.
        if has_key && { [ -e "$DIR/backups/$b/postgres.dump" ] || [ -e "$DIR/backups/$b/.env" ]; }; then
            warn "The backup $b is still readable, so it isn't copied. To encrypt it: sudo $MOOSE backup"
            continue
        fi
        mkdir -m 700 "$out/$b" && names="$names $b" || { WHY="$(no_room)"; return 1; }
        for f in "$DIR/backups/$b/"* "$DIR/backups/$b/".[!.]*; do
            [ ! -f "$f" ] || cp -al "$f" "$out/$b/" 2>> "$LOG" || { WHY="$(no_room)"; return 1; }
        done
        [ ! -d "$DIR/backups/$b/files" ] || cp -aln "$DIR/backups/$b/files/." "$out/files/" 2>> "$LOG" || :
    done
    [ -n "$names" ] || { WHY="there is no backup to copy yet. Make one: sudo $MOOSE backup."; return 1; }
    unlock
    doing "Copying to $(copy_part who)"
    code=0
    # Members' files first, so that a backup that is there has them too.
    said="$(cd "$out" && { rsync -rt --ignore-existing --timeout=600 -e "$(copy_ssh)" ./files "$(copy_part who):x" 2>&1 \
        && rsync -rt --ignore-existing --timeout=600 --exclude=/files -e "$(copy_ssh)" ./ "$(copy_part who):x" 2>&1; })" || code=$?
    rm -rf "${out:?}"
    clear_line
    if [ "$code" != 0 ]; then
        printf '%s\n' "$said" >> "$LOG"
        case "$said" in
            *'Permission denied'* | *'verification failed'* | *'IDENTIFICATION HAS CHANGED'*) WHY_WORD=refused WHY="$(copy_part who) doesn't let this server in, or is another machine than when this was set up. To set it up again: sudo $MOOSE backup-copy $(copy_part who):$(copy_part folder)$([ "$(copy_part port)" = 22 ] || printf ' --port %s' "$(copy_part port)")." ;;
            *'No space left'* | *'quota exceeded'*) WHY_WORD=disk-full WHY="the disk of $(copy_part who) is full." ;;
            *) case "$code" in 255 | 10 | 12 | 30 | 35) WHY_WORD=unreachable ;; esac
                WHY="$(printf '%s\n' "$said" | grep -v '^rsync error' | last_line)." ;;
        esac
        return 1
    fi
    : > "$COPIES/on"
    touch "$DIR/backups/.copied"
    tell copied "$(date -u +%FT%TZ)" copy-failed ""
}

# ---- New versions at night (.auto-update, .seen) ----
#
# .auto-update holds "on" or "off". A new server has "new" in it until its
# install is done, and then "on", unless its owner says no. Without the file,
# as on servers from before 0.16.0 whose owner was never asked, it is off.
#
# A version waits before it is installed, so that a fault others meet first, or
# a release that shouldn't be, can still be taken back. The wait is time this
# server itself saw go by since it first saw exactly these signed checksums:
# neither the date a release gives nor its number shortens it. .seen has a line
# for each that waits:
#   <SHA-256 of its SHA256SUMS> <version> <"urgent" or -> <seconds it waited>
#   and as of the last look: the clock, the id of the machine's start, and the
#   seconds since that start

NIGHTLY_UPDATES="$DIR/.auto-update"
updates_on() { [ "$(cat "$NIGHTLY_UPDATES" 2>/dev/null)" = on ]; }
SEEN="$DIR/.seen"
# Whether tonight all that waits was looked for, and there was an answer.
LOOKED=""
# So long one waits that is marked urgent, and one the owner asked for.
URGENT_WAIT=86400
ASKED_WAIT=43200
ANY=9999999999

say_wait() {
    local days
    days="$(update_days)"
    printf '%s' "New versions are installed at night, $days day$(s_if "$days") after this server first saw them$([ "$days" = 1 ] || printf ', urgent ones after 1')"
}

hash_of() { sha256sum < "$1" | cut -d ' ' -f 1; } # hash_of <file>
is_urgent() { grep -qsx 'urgent yes' "$NEXT/RELEASE"; }
clocks() { printf '%s %s %s' "$(date +%s)" "$(cat /proc/sys/kernel/random/boot_id)" "$(cut -d . -f 1 /proc/uptime)"; }

# The seconds between two of those. While the machine runs on, its clock may be
# set to anything, and doesn't count. Over a start it is all there is, so it
# counts for a day at most.
between() { # between <clock> <start> <seconds since> <the three later>
    local gone
    if [ "$2" = "$5" ]; then gone=$(($6 - $3)); else
        gone=$(($4 - $1))
        [ "$gone" -le 86400 ] || gone=86400
    fi
    [ "$gone" -gt 0 ] || gone=0
    echo "$gone"
}

# The lines of .seen that are as they should be.
seen_lines() { grep -sx '[0-9a-f]\{64\} [0-9][0-9.]* [a-z-]* [0-9]\{1,10\} [0-9]\{1,11\} [0-9a-f-]* -\{0,1\}[0-9]\{1,10\}' "$SEEN" || :; }

# What the releases' page has for a version: `same` if it's what had this hash,
# or else its hash, version, "urgent" or -, and date; `gone` if the page says
# that it isn't there; `bad` if it isn't signed or is another; nothing if
# there was no answer.
offered() { # offered <newest | version> [<hash>]
    local look
    look="$NEXT/look"
    rm -rf "${look:?}"
    (
        NEXT="$look" SOURCE=""
        if [ -n "${2:-}" ]; then
            make_next
            FROM="${MOOSE_RELEASE:-$RELEASES/download/v$1}"
            download SHA256SUMS "$NEXT/SHA256SUMS" 1000000
            [ "$(hash_of "$NEXT/SHA256SUMS")" != "$2" ] || { echo same; exit 0; }
        fi
        get_release "$1" > /dev/null
        printf '%s %s %s %s\n' "$(hash_of "$NEXT/SHA256SUMS")" "$VERSION" "$(is_urgent && echo urgent || echo -)" "$(released_on)"
    ) 2>> "$LOG" && return 0
    if [ -f "$look/.gone" ]; then echo gone; elif [ -f "$look/.answered" ]; then echo bad; fi
}

# Each night: learns which version is the newest, and asks for each one that
# waits. One that isn't there as it was is let go, and starts anew if it comes
# back. A server its owner builds has none to ask for.
look_for_new() {
    local newest now lines others blind got runs hash version urgent waited clock start up
    LOOKED=""
    if ! runs_release; then
        rm -f "$SEEN"
        tell no-look ""
        return 0
    fi
    now="$(clocks)" lines="" others="" blind=""
    newest="$(offered newest)"
    [ -n "$newest" ] || blind=1
    while read -r hash version urgent waited clock start up; do
        [ -n "$hash" ] || continue
        got=""
        # Without an answer it isn't known whether the page still has it, so
        # that time doesn't count, for this one and those not asked for.
        [ -n "$blind" ] || got="$(offered "$version" "$hash")"
        case "$got" in
            '') blind=1 ;;
            # shellcheck disable=SC2086 # three words
            same) waited=$((waited + $(between "$clock" "$start" "$up" $now))) ;;
            gone | bad) continue ;;
            *)
                others="$others$got
"
                continue ;;
        esac
        lines="$lines$hash $version $urgent $waited $now
"
    done <<EOT
$(seen_lines)
EOT
    while read -r hash version urgent got; do
        case "$hash" in '' | gone | bad) continue ;; esac
        case "$lines" in *"$hash "*) continue ;; esac
        lines="$lines$hash $version $urgent 0 $now
"
    done <<EOT
$others$newest
EOT
    runs="$(versions_in "$GOOD/version" | newest_of)"
    lines="$(printf '%s' "$lines" | sort -k 2,2V | while read -r hash version got; do
        [ -n "$runs" ] && ! is_newer "$version" "$runs" || printf '%s\n' "$hash $version $got"
    done | tail -n 100)"
    put_text "$SEEN" "$lines" || blind=1
    case "$newest" in
        '' | gone | bad) blind=1 ;;
        *)
            # shellcheck disable=SC2086 # its words
            set -- $newest
            tell newest "$2" newest-date "${4:-}" asked "$(date -u +%FT%TZ)" ;;
    esac
    if [ -z "$blind" ]; then
        LOOKED=1
        tell no-look ""
    else
        blind="$(told no-look)"
        # A time to come is of a clock that was wrong.
        if [ -z "$blind" ] || [ "$(seconds_of "$blind")" -gt "$(date +%s)" ]; then tell no-look "$(date -u +%FT%TZ)"; fi
    fi
}

# The newest version that has waited long enough: newer than all that ran here
# and than the last that didn't start. Prints it, its hash, the seconds it
# still lacks, and "urgent" or -.
choose_version() { # choose_version <seconds it may lack> [<the longest wait>]
    local ran tried now need lacks hash version urgent waited clock start up
    ran="$(versions_in "$GOOD/version" "$DIR/.newest-ran" | newest_of)" tried="$(told update-failed)" now="$(clocks)"
    [ -n "$ran" ] || return 0
    seen_lines | sort -r -k 2,2V | while read -r hash version urgent waited clock start up; do
        is_newer "$version" "$ran" && { [ -z "$tried" ] || is_newer "$version" "${tried#* }"; } || continue
        need=$(($(update_days) * 86400))
        [ "$urgent" != urgent ] || need="$URGENT_WAIT"
        [ -z "${2:-}" ] || [ "$need" -lt "$2" ] || need="$2"
        # shellcheck disable=SC2086 # three words
        lacks=$((need - waited - $(between "$clock" "$start" "$up" $now)))
        [ "$lacks" -le "$1" ] || continue
        printf '%s %s %s %s\n' "$version" "$hash" "$lacks" "$urgent"
        break
    done
}
longest_wait() { if is_asked update; then echo "$ASKED_WAIT"; fi; }

# For its owner: the version that comes next, which is the one that is
# installed tonight if they ask for it, and when it is installed by itself.
say_offer() { # called where `tell_it` has its `line`
    local next
    runs_release && [ ! -f "$DIR/.held" ] && is_nightly_on || return 0
    next="$(choose_version "$ANY")"
    [ -n "$next" ] || return 0
    # shellcheck disable=SC2086 # its words
    set -- $next
    line offer "$1"
    updates_on || return 0
    line offer-due "$(date -u -d "@$(($(date +%s) + ($3 > 0 ? $3 : 0)))" +%FT%TZ)"
}

# Where versions install themselves: since when there has been a newer one than
# runs. Each may start its wait anew and again, or be put off, so what counts is
# how long none was installed: a week longer than one waits is too long.
say_behind() { # called where `tell_it` has its `line`, `still`, `now`, `runs` and `newest`
    local behind ago
    updates_on && runs_release && [ ! -f "$DIR/.held" ] && [ -n "$newest" ] && [ -n "$runs" ] && is_newer "$newest" "$runs" || return 0
    behind="$(still behind)"
    ago=0
    [ -z "$behind" ] || ago=$(($(date +%s) - $(seconds_of "$behind")))
    # A time to come is of a clock that was wrong.
    if [ -z "$behind" ] || [ "$ago" -lt 0 ]; then behind="$now" ago=0; fi
    line behind "$behind"
    [ "$ago" -lt $((($(update_days) + 7) * 86400)) ] || line overdue yes
}

# Puts that version into next/, if it is still offered as it was when it began
# to wait. Ends this run if there is none.
get_waited() {
    local next
    { updates_on || is_asked update; } && runs_release || exit 0
    next="$(choose_version 0 "$(longest_wait)")"
    [ -n "$next" ] || exit 0
    # shellcheck disable=SC2086 # its words
    set -- $next
    case "$(offered "$1" "$2")" in
        same) ;;
        '') fail "$RELEASES didn't answer when it was asked for $1. $SAFE" ;;
        *) warn "$1 isn't offered any more as it was, so it isn't installed"; exit 0 ;;
    esac
    get_release "$1"
    [ "$(hash_of "$NEXT/SHA256SUMS")" = "$2" ] || not_the_signed SHA256SUMS
    fetch install.sh
}

auto_update() { # auto_update [on | off]
    need_tools
    need_server
    case "${1:-}" in
        on)
            begin
            untouched
            runs_release || fail "This server runs a build of yours, not a signed release, so there is nothing to install by itself. $SAFE"
            put_text "$NIGHTLY_UPDATES" on || fail "$(no_room) $SAFE"
            tell
            say_updates_on
            ;;
        off)
            begin
            put_text "$NIGHTLY_UPDATES" off || fail "$(no_room) $SAFE"
            tell
            ok "New versions are installed only when you type: sudo $MOOSE update"
            ;;
        '') if updates_on; then say_updates_on; else say "New versions are installed only when you type: sudo $MOOSE update"; say "To have it done at night: sudo $MOOSE auto-update on"; fi ;;
        *) fail "That is on or off: sudo $MOOSE auto-update on. Nothing was changed." ;;
    esac
}
say_updates_on() {
    ok "$(say_wait)"
    say "Each is checked and backed up first, as by sudo $MOOSE update. One that doesn't"
    say "start is taken back and not tried again. A call puts it off, for 3 nights at most."
    warn_not_nightly
    ! is_held || say "Since the rollback the server stays on its version, also at night, until: sudo $MOOSE update --newest"
}

# Asked once, of someone at a terminal. On a new server it is on until they say
# no; where nobody was asked before, it stays off unless they say yes.
offer_updates() {
    local answer new
    new=""
    if [ "$(cat "$NIGHTLY_UPDATES" 2>/dev/null)" = new ]; then
        if [ -n "${MOOSE_RELEASE:-}" ] || ! runs_release; then put_text "$NIGHTLY_UPDATES" off || :; return 0; fi
        put_text "$NIGHTLY_UPDATES" on || return 0
        tell
        new=1
        if [ ! -t 1 ] || ! has_terminal; then
            ok "$(say_wait)"
            say "To install them yourself instead: sudo $MOOSE auto-update off"
            return 0
        fi
    fi
    { [ -n "$new" ] || [ ! -e "$NIGHTLY_UPDATES" ]; } && runs_release && ! is_held && [ -z "${MOOSE_RELEASE:-}" ] && [ -t 1 ] && has_terminal || return 0
    unlock
    SAFE="The server runs as it is."
    let_interrupt
    say ""
    if [ -n "$new" ]; then
        say "New versions install themselves at night, $(update_days) days after this server first saw"
        say "them. One that doesn't start is taken back by itself."
        printf '%s ' "Press Enter to leave that on, or type no to update yourself:" > /dev/tty
        answer="$(typed)" || { answer=""; say ""; }
        case "$answer" in [Nn] | [Nn][Oo]) (auto_update off) || : ;; *) ok "On. To turn it off later: sudo $MOOSE auto-update off" ;; esac
        return 0
    fi
    say "New versions can install themselves at night, $(update_days) days after this server first"
    say "saw them. One that doesn't start is taken back by itself."
    printf '%s ' "Turn that on? Type yes, or press Enter to go on updating yourself:" > /dev/tty
    answer="$(typed)" || { answer=""; say ""; }
    if [ "$answer" = yes ]; then (auto_update on) || :
    else
        put_text "$NIGHTLY_UPDATES" off || :
        say "To turn it on later: sudo $MOOSE auto-update on"
    fi
}

# The call server notes each call in Valkey while someone is in it.
is_in_call() { [ "$(docker exec "$(container valkey)" valkey-cli --raw hlen rooms 2>/dev/null)" -gt 0 ] 2>/dev/null; }

# Whether a call puts a new version off for another night, which is noted. Not
# for ever: one device left in a call would keep the server as it is for good.
call_puts_off() { # call_puts_off <how many nights it may>
    local nights
    nights="$(told call-nights)"
    [ "${nights:-0}" -lt "$1" ] || return 1
    tell call-nights $((${nights:-0} + 1))
}

# After the nightly backup. Servers don't all ask at once, and a call isn't cut
# off: it waits for its end for 2 hours, and then until the next night.
update_at_night() {
    local next i
    # It was turned off, so what the app asks for isn't heard.
    asks_on || forget_asked update
    { updates_on || is_asked update; } || return 0
    if ! runs_release || is_held; then not_installed; return 0; fi
    [ -n "$LOOKED" ] || return 0
    next="$(choose_version 7200 "$(longest_wait)")"
    if [ -z "$next" ]; then
        tell update-stuck ""
        # One that was first seen tonight can be what the owner asked for.
        [ -n "$(choose_version "$ANY")" ] || not_installed
        return 0
    fi
    # shellcheck disable=SC2086 # its words
    set -- $next
    unlock
    i=$((0x$(random_hex | cut -c 1-4) % 2400))
    [ "$3" -le "$i" ] || i="$3"
    sleep "${MOOSE_NIGHT_WAIT:-$i}"
    i=0
    while is_in_call; do
        i=$((i + 1))
        if [ "$i" -gt 24 ]; then
            call_puts_off "$([ "$4" = urgent ] && echo 1 || echo 3)" || break
            warn "People were in a call all the time, so the new version waits until tomorrow night"
            return 0
        fi
        sleep "${MOOSE_NIGHT_WAIT:-300}"
    done
    MOOSE_DIR="$DIR" sh "$DIR/install.sh" update --nightly && i="" || i="$(date -u +%FT%TZ)"
    tell update-stuck "$i"
    next="$(told update-failed)"
    if [ "$(versions_in "$GOOD/version" | newest_of)" = "$1" ] || [ "${next#* }" = "$1" ]; then forget_asked update; fi
}

# ---- What the owner asks for in the app (asked/) ----
#
# The server's program can write into two files here, `backup` and `update`, and
# can't make, rename or delete any. What is in them is never read: one that
# isn't empty says that this was asked for. So whoever takes over that program
# has these two done, as often as is allowed here, and nothing else.

ASKED="$DIR/asked"
ASKED_TIMER=/etc/systemd/system/moose-asked.timer
ASKED_TIMED=/etc/systemd/system/moose-asked.service
ASKED_CRON=/etc/cron.d/moose-asked
# The least time between two backups that were asked for.
ASKED_BACKUPS=21600

is_asked() { [ -s "$ASKED/$1" ] && asks_on; } # is_asked <backup | update>
# The server's program can keep a file there from being written to, and that must
# not end this script: `:` with a failed redirection would, even before `||`.
forget_asked() { [ ! -f "$ASKED/$1" ] || (: > "$ASKED/$1") 2> /dev/null || :; } # forget_asked <backup | update>
# The owner asked for an update, and there is none to install.
not_installed() {
    ! is_asked update || tell asked-nothing "$(date -u +%FT%TZ)"
    forget_asked update
}

make_asked() {
    local f
    { mkdir -p "$ASKED" && chown 0:0 "$ASKED" && chmod 755 "$ASKED"; } 2>> "$LOG" || return 1
    for f in "$ASKED/backup" "$ASKED/update"; do
        # The user the server runs as (deploy/Dockerfile).
        { { [ -f "$f" ] || (umask 077; : > "$f"); } && chown 10001:10001 "$f" && chmod 600 "$f"; } 2>> "$LOG" || return 1
    done
}

# What was written there beyond a byte would only fill the disk.
cut_asked() {
    local f
    for f in "$ASKED/backup" "$ASKED/update"; do
        [ ! -f "$f" ] || [ "$(stat -c %s "$f")" -le 1 ] || truncate -s 1 "$f" || :
    done
}

# Each minute: makes a backup, if one was asked for and the last such isn't too
# recent. Until then, and while another command is at work, it stays asked for.
asked_for() {
    local last
    cut_asked
    [ -s "$ASKED/backup" ] || return 0
    last="$(cat "$DIR/.asked-backup" 2>/dev/null)" || last=""
    case "$last" in '' | *[!0-9]* | ????????????*) last=0 ;; esac
    last=$(($(date +%s) - last))
    # A time to come is of a clock that was wrong.
    [ "$last" -lt 0 ] || [ "$last" -ge "$ASKED_BACKUPS" ] || return 0
    ! is_locked "$DIR/.lock" || return 0
    # A server that was stopped and is still to start comes first.
    ! was_cut_off || { is_only_start && [ "$(tries)" != 0 ]; } || return 0
    begin
    untouched
    need_server
    JOB=backup
    forget_asked backup
    put_text "$DIR/.asked-backup" "$(date +%s)" || fail "$(no_room) $SAFE"
    need_database
    take_backup
    drop_old_backups
    ok "Backup taken and read back, as the owner asked in the app: $DIR/backups/$BACKUP"
}

# Whether that is looked for. Turned off as the nightly backup is: by emptying
# its file, or disabling its timer.
asks_on() {
    [ -f "$ASKED/backup" ] && [ -f "$ASKED/update" ] || return 1
    if [ -d /run/systemd/system ]; then
        [ -s "$ASKED_TIMER" ] && is_ours_asked "$ASKED_TIMER" && [ -s "$ASKED_TIMED" ] && is_ours_asked "$ASKED_TIMED" \
            && systemctl is-enabled --quiet moose-asked.timer 2>/dev/null && systemctl is-active --quiet moose-asked.timer 2>/dev/null
    else [ -s "$ASKED_CRON" ] && is_ours_asked "$ASKED_CRON"; fi
}
is_ours_asked() { # is_ours_asked <file>: this server's, or emptied to turn it off
    [ -f "$1" ] || return 1
    [ ! -s "$1" ] || grep -qF -e "$DIR/install.sh asked" -e "asked for at the server in $DIR" "$1"
}

# Has `asked` run each minute, by systemd or else cron.
listen() {
    if [ -d /run/systemd/system ]; then
        [ ! -e "$ASKED_TIMER" ] && { [ ! -e "$ASKED_TIMED" ] || is_ours_asked "$ASKED_TIMED"; } || return 0
        # Without a line in the machine's log for each minute.
        if put_nightly "$ASKED_TIMED" "[Unit]
Description=Do what the owner asked for at the server in $DIR
After=docker.service

[Service]
Type=oneshot
LogLevelMax=notice
Environment=MOOSE_DIR=$DIR
ExecStart=/bin/sh $DIR/install.sh asked" && put_nightly "$ASKED_TIMER" "[Unit]
Description=See each minute what the owner asked for at the server in $DIR

[Timer]
OnCalendar=minutely
AccuracySec=15s

[Install]
WantedBy=timers.target" \
            && systemctl daemon-reload >> "$LOG" 2>&1 && systemctl enable --now moose-asked.timer >> "$LOG" 2>&1; then
            tell
            return 0
        fi
        rm -f "$ASKED_TIMER" "$ASKED_TIMED"
    elif [ -d /etc/cron.d ]; then
        [ ! -e "$ASKED_CRON" ] || return 0
        if put_nightly "$ASKED_CRON" "# Sees each minute whether the server's owner asked for a backup in the app. Empty
# this file to turn that off, and the button for an update with it.
* * * * * root MOOSE_DIR=$DIR sh $DIR/install.sh asked > /dev/null 2>&1"; then
            tell
            return 0
        fi
    fi
    warn "The app's buttons for a backup and an update couldn't be set up here. The commands work as before."
}

# Whether that is set up, and is this server's.
recovers_at_start() {
    if [ -d /run/systemd/system ]; then is_our_recover "$RECOVERS" && systemctl is-enabled --quiet moose-recover.service 2>/dev/null
    else is_our_recover "$RECOVERS_CRON"; fi
}
is_our_recover() { grep -qsF "$DIR/install.sh start --at-boot" "$1"; } # is_our_recover <file>

# Has `start` run once the machine is up again, if a power cut stopped a
# change: until then members might have no server, or parts of two. Another
# server's or program's of the same name is left alone.
recover_at_start() {
    ! recovers_at_start || return 0
    if [ -d /run/systemd/system ]; then
        if { [ ! -s "$RECOVERS" ] || is_our_recover "$RECOVERS"; } && put_nightly "$RECOVERS" "[Unit]
Description=Undo a change of the server in $DIR that a power cut stopped
After=docker.service
ConditionPathExists=|$DIR/.changing
ConditionPathExists=|$DIR/.restoring

[Service]
Type=oneshot
Environment=MOOSE_DIR=$DIR
ExecStart=/bin/sh $DIR/install.sh start --at-boot

[Install]
WantedBy=multi-user.target" \
            && systemctl daemon-reload >> "$LOG" 2>&1 && systemctl enable moose-recover.service >> "$LOG" 2>&1; then return 0; fi
    elif [ -d /etc/cron.d ] && [ ! -s "$RECOVERS_CRON" ]; then
        ! put_nightly "$RECOVERS_CRON" "# Undoes a change of the server that a power cut stopped, once the machine is back.
@reboot root MOOSE_DIR=$DIR sh $DIR/install.sh start --at-boot > $DIR/start.log 2>&1" || { for_root "$DIR/start.log"; return 0; }
    fi
    warn "If the power goes in the middle of a change, the server won't go back by itself here. Have 'sudo $MOOSE start' run when the machine starts."
}

no_more_nightly() {
    local f
    if is_our_recover "$RECOVERS"; then systemctl disable moose-recover.service >> "$LOG" 2>&1 || :; fi
    for f in "$RECOVERS" "$RECOVERS_CRON"; do ! is_our_recover "$f" || rm -f "$f"; done
    if is_ours_asked "$ASKED_TIMER"; then systemctl disable --now moose-asked.timer >> "$LOG" 2>&1 || :; fi
    for f in "$ASKED_TIMER" "$ASKED_TIMED" "$ASKED_CRON"; do ! is_ours_asked "$f" || rm -f "$f"; done
    if is_our_nightly "$TIMER"; then systemctl disable --now moose-backup.timer >> "$LOG" 2>&1 || :; fi
    for f in "$TIMER" "$TIMED" "$CRON"; do ! is_our_nightly "$f" || rm -f "$f"; done
}

# This server's, or emptied to turn it off.
is_our_nightly() {
    [ -f "$1" ] || return 1
    [ ! -s "$1" ] || grep -qF -e "$DIR/install.sh backup --nightly" -e "Back up the server in $DIR each night" "$1"
}

# Puts a backup's messages, accounts and files back, on the version that
# runs here now; on a new machine, sets the server up again from it.
restore() { # restore [latest|<name>|<folder>] [--yes] [--key-file <file>] [--skip-dns-check] [--releases] [--wrong-date]
    local which yes folder domain installed to_releases wrong_date
    which=latest yes="" to_releases="" wrong_date=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --yes) yes=1 ;;
            --visible) ;; # as rollback takes it; a restore needs no such word
            --key-file) need_key_file "$#"; KEY_FILE="$2"; shift ;;
            --skip-dns-check) SKIP_DNS_CHECK=1 ;;
            --releases) to_releases=1 ;;
            --wrong-date) wrong_date=1 ;;
            *) which="$1" ;;
        esac
        shift
    done
    case "$which" in */*) which="$(cd "$which" 2>/dev/null && pwd -P)" || fail "There's no folder $which. Nothing was changed." ;; esac
    begin
    if [ "$which" = latest ]; then
        which="$(backups | tail -n 1)"
        [ -n "$which" ] || fail "There's no backup in $DIR/backups. To use one from elsewhere, name its folder: sudo $MOOSE restore /path/to/20261219T101500Z"
    fi
    case "$which" in
        */*) folder="$which" ;;
        *) folder="$DIR/backups/$which"; backups | grep -qxF "$which" || no_such_backup "$which" ;;
    esac
    doing "Checking the backup"
    check_plain "$folder"
    gather_files "$folder"
    check_backup "$folder"
    ok "The $([ -z "$NO_FILES" ] || echo "database of the ")backup is whole: $(backup_time "$folder")"
    open_backup "$folder"
    domain="$(backup_setting MOOSE_DOMAIN)"
    installed="$(setting MOOSE_DOMAIN)"
    [ -z "$installed" ] || [ "$domain" = "$installed" ] || fail "This backup is of $domain, and the server here is $installed. $SAFE"
    [ -z "$installed" ] || keep_domain "$domain"
    if [ ! -f "$DIR/.env" ] || is_half_restored || ! has_volume; then
        restore_new "$folder"
    else
        untouched
        read_tls
        need_good
        prepare_next
        forget_environment
        get_after_restore
        restore_here "$folder"
        tell gap ""
        say_https "$domain"
        say_restored "$folder"
    fi
}

# When a backup was made: by its name, else by its file.
made_at() { # made_at <folder>: in seconds since 1970
    local name dump
    name="$(basename "$1")" dump="$1/postgres.dump"
    [ -f "$dump" ] || dump="$dump.age"
    case "$name" in
        [0-9]*T[0-9]*Z) date -u -d "$(printf '%s' "$name" | sed 's/^\(....\)\(..\)\(..\)T\(..\)\(..\)\(..\)Z$/\1-\2-\3 \4:\5:\6/')" +%s ;;
        *) date -u -r "$dump" +%s ;;
    esac
}
backup_time() { date -u -d "@$(made_at "$1")" '+%-d %b %Y at %H:%M UTC'; } # backup_time <folder>

# The numbers given after a restore go by how long ago the backup is
# (after-restore.sql): with the clock behind, a second one could give some again
# that people's apps have seen. Where the database is still here, its own last
# number counts. What an earlier restore left tells of a clock set back since.
need_clock() { # need_clock <the backup's folder>
    local now b what
    [ -z "$wrong_date" ] || return 0
    now="$(date +%s)" what=""
    b="$(backups | head -n 1)" # those to come are first
    if [ "$(made_at "$1")" -gt "$now" ]; then what="this backup is from $(backup_time "$1")"
    elif [ -n "$b" ] && [ "$(made_at "$DIR/backups/$b")" -gt "$now" ]; then what="the backup $b here is from $(backup_time "$DIR/backups/$b")"
    elif [ -f "$DIR/.env" ] && [ "$(stat -c %Y "$DIR/.env")" -gt "$now" ]; then what="the settings here, $DIR/.env, are from $(date -u -r "$DIR/.env" '+%-d %b %Y at %H:%M UTC')"
    else return 0; fi
    fail "This machine's clock says $(date -u '+%-d %b %Y at %H:%M UTC'), and $what, a time still to come. With a wrong clock, people could miss messages written after the restore. To have the clock set itself: sudo timedatectl set-ntp true. Without internet, set it yourself, in UTC: sudo date -u -s '2027-01-31 18:30'. Then run this again. If the clock is right and that date is wrong, run it with --wrong-date added. An older install.sh takes that for the name of a backup: then download it anew first, with curl -fLO $RELEASES/latest/download/install.sh. $SAFE"
}

# The SQL a restore runs, which each update brings.
get_after_restore() {
    AFTER_RESTORE="$DIR/after-restore.sql"
    [ -f "$AFTER_RESTORE" ] || fail "$AFTER_RESTORE, which this needs, is gone. To get it again: sudo $MOOSE update. $SAFE"
}

# The server here runs on while the backup is loaded beside it.
IF_DAMAGED="https://github.com/commvnist/Moose/blob/main/docs/self-hosting.md#if-the-database-itself-is-damaged"
restore_here() { # restore_here <folder>, with next/ holding what to run then
    local before answer waits said
    https_now "$domain"
    before="$HTTPS" BACKUP=""
    ensure_postgres || compose up -d --wait postgres >> "$LOG" 2>&1 || fail "The database doesn't start. $(why_not) $SAFE If it is damaged: $IF_DAMAGED"
    waits="$(count_database moose_before)" || fail "The database didn't answer. $(last_line < "$LOG") $SAFE If it is damaged: $IF_DAMAGED"
    [ "$waits" = 0 ] || fail "The database from before an earlier restore is still here, as moose_before, and would be in the way. The backup made just before that restore holds the same. To delete it: sudo docker exec $(container postgres) dropdb -U moose --force moose_before. $SAFE"
    check_settings
    # What there is now is backed up first, once the server is stopped.
    ! has_key || check_recipient
    doing "Loading the backup beside the database in use"
    load_database "$1"
    ok "The backup is loaded; the server still runs on what it had"
    say_what_goes "$1"
    if [ -z "$yes" ]; then
        answer="$(ask "Put the backup back? Type yes:")" || fail "This needs an answer typed at a terminal, or --yes. $SAFE"
        [ "$answer" = yes ] || fail "Not done. $SAFE"
    fi
    no_interrupt
    put_text "$DIR/.restoring" "$(date -u +%FT%TZ)" || fail "$(no_room) $SAFE"
    stop_server || {
        said="$(why_not_stopped)"
        start_marked || :
        fail "$said So the backup wasn't put back. Messages and files are untouched."
    }
    doing "Backing up what there is now"
    # In a process of its own, so a failure starts the server again.
    if ! (take_backup && printf '%s' "$BACKUP" > "$NEXT/.backup"); then
        start_marked || say "The server doesn't start again yet: $(why_not) It is tried again by itself."
        say "What there is now has to be backed up before a backup takes its place. If that"
        say "can't be done because the database itself is damaged:"
        say "$IF_DAMAGED"
        ! all_run || say "Your server runs again as it was."
        exit 1
    fi
    BACKUP="$(cat "$NEXT/.backup")"
    ok "What there was is in $DIR/backups/$BACKUP"
    doing "Starting the server with the backup"
    WHY=""
    # People went on writing until now, and not only until it was loaded: that is
    # from when their apps give back what is missing.
    query "UPDATE server_settings SET value = convert_to(jsonb_set(convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb(floor(extract(epoch FROM now()))::bigint))::text, 'UTF8') WHERE name = 'restored'" moose_restore || :
    rename_databases moose moose_before moose_restore moose || WHY="the databases couldn't be swapped: $(last_line < "$LOG")"
    [ -n "$WHY" ] || put_files_back "$1" || WHY="members' files couldn't be put back: $(last_line < "$LOG")"
    if [ -n "$WHY" ]; then go_back "$domain"; else switch "$domain" "$before" && return 0; fi
    [ "$BACK" = yes ] || fail "The restore didn't work, and what ran before doesn't start again, so the server is DOWN. What there was is in $DIR/backups/$BACKUP. To start it: sudo $MOOSE start. Why: $WHY. Now: $(why_not)"
    fail "The restore didn't work, so your server is back to how it was and runs. Nothing was lost. Why: $WHY"
}

# What goes by a restore, from the two databases side by side.
say_what_goes() { # say_what_goes <folder>
    local messages accounts log locked
    locked="$(missing_from_backup device_locks id)"
    messages="$(missing_from_backup messages id)" accounts="$(missing_from_backup home_accounts name)" log="$(missing_from_backup governance_log "encode(hash, 'hex')")"
    say ""
    say "What will be gone from the server, since $(backup_time "$1"):"
    say "  messages: $messages"
    say "  accounts: $accounts"
    say "  changes to communities and groups (who is in them, channels, roles): $log"
    say ""
    say "People's apps give the changes to communities and groups back by themselves"
    say "once they connect. The messages and accounts don't come back."
    if [ "$accounts" != 0 ]; then
        say ""
        say "IMPORTANT: accounts that will then exist only on their owners' devices: $accounts."
        say "Tell those people first not to clear the app's data or erase a device."
    fi
    if [ "$locked" != 0 ]; then
        say ""
        say "IMPORTANT: devices that can't be opened any more: $locked. Remote wipe was turned on"
        say "or the PIN changed there since, and half of their key is only on the server."
        say "Tell people not to erase them: taking the restore back opens them again."
    fi
    say ""
    say "You can take the restore back the same way."
    say ""
}

# What after-restore.sql and the server noted: whether the encryption
# groups' steps were moved on, whether the database is known to have gone
# back in time, and when that was noted.
restore_mark() {
    query "SELECT concat_ws(' ', convert_from(value, 'UTF8')::json->>'steps_moved', convert_from(value, 'UTF8')::json->>'went_back', convert_from(value, 'UTF8')::json->>'at')
        FROM server_settings WHERE name = 'restored'"
}

# What to do once the server has lost what the apps still know.
say_apps_give_back() {
    say "Their apps now give back who joined, left and was removed since, and the"
    say "channels and roles. So, in this order:"
    say "  1. Open the app yourself and leave it open for two minutes, and ask people to"
    say "     do the same with theirs. Changes to members, channels and roles are"
    say "     refused until the apps gave back what they know:"
    say "     mostly for a few minutes, for a day where nobody comes who knew it. Then"
    say "     make them again. The app tries a removal or ban for nearly five minutes"
    say "     before it says so. To keep somebody with an account here out at once:"
    say "     sudo $MOOSE accounts suspend <name>"
    say "  2. People and devices you removed after the backup may be back until an app"
    say "     that saw it connects. Look, and remove again whoever is still there."
    say "Someone who joined after the backup is in again once another member's app that"
    say "saw them join has connected. If they also made their account here since, it is"
    say "gone from the server, and its keys are only on their device. Tell them not to"
    say "clear the app's data, and to open the app and press \"Make it again\"."
    say "If an app says its device's data can't be opened, remote wipe was turned on or"
    say "the PIN changed there since. Tell them not to erase it: taking this restore"
    say "back opens it again."
}

say_restored() { # say_restored <folder>
    say ""
    say "Your server is back to $(backup_time "$1")."
    say "Messages, accounts and groups made after that are gone from the server. Messages"
    say "people had received by then stay on their devices."
    say_apps_give_back
    [ -z "${BACKUP:-}" ] || say "To take this restore back: sudo $MOOSE restore $BACKUP"
}

# Sets the server up from a backup on a machine that has no database of it:
# a new one, or this one after its disk was lost. It runs the newest version
# unless the server kept to one.
# Puts into next/ what a server that was held at a version runs from. A backup's
# own copy is as good as whoever kept it, so a release's is the signed one.
take_held() { # take_held <the backup's folder> <release, or nothing for an own build>
    local f version same
    version="$(cat "$1/version" 2>/dev/null)" same=1
    if [ "$2" != release ]; then
        for f in $STACK; do cp "$1/$f" "$NEXT/$f" 2>> "$LOG" || fail "The backup has no $f. $SAFE"; done
        fit_docker "$NEXT/compose.yaml"
        warn "The version it was held at isn't a signed release. What Docker is to run comes from the backup, and nothing shows who wrote that"
        agree "Do you know where the backup was all the time?"
        return 0
    fi
    case "$version" in '' | *[!0-9.]*) fail "The backup doesn't say which version it was held at. To set up the newest one: the same command with --releases. $SAFE" ;; esac
    for f in $STACK; do cmp -s "$1/$f" "$NEXT/$f" || same=""; done
    if [ -z "$same" ]; then
        get_release "$version"
        for f in $STACK; do fetch "$f"; done
    fi
    say "The backup says that the server was held at $version, so it gets that version and"
    say "not the newest one. An old version lacks what was mended since."
    agree "Is that right?"
}

# What a backup's .held says, line by line. No key shows who wrote it, and its
# second line goes into .env once the server follows new versions again.
say_held() { # say_held <.held>
    sed -n '1{s/[^A-Za-z0-9 -]//g;p;}' "$1" | grep . || echo "a day that isn't known"
    sed -n '2s/^\(MOOSE_IMAGE=[A-Za-z0-9./:@_-]*\)$/\1/p' "$1" | grep . || echo
    sed -n '3{/^release$/p;}' "$1"
}

restore_new() { # restore_new <folder>
    local f was now image follows held keeps ran older
    held="$1/.held" older=1
    # A folder copied whole from the old machine has the settings already,
    # and they may be newer than the backup's.
    if [ -f "$DIR/.env" ]; then
        SETTINGS="$(cat "$DIR/.env")" held="$DIR/.held"
        is_half_restored || older=""
    elif printf '%s\n' "$SETTINGS" | grep -q 'COMPOSE_\|DOCKER_'; then
        # They can have Docker run anything, and the server needs none.
        SETTINGS="$(printf '%s\n' "$SETTINGS" | sed '/COMPOSE_/d; /DOCKER_/d')"
        warn "The backup's .env has settings for Docker itself (COMPOSE_... or DOCKER_...), which weren't taken over. If they are yours, add them to $DIR/.env afterwards"
    fi
    TLS="${MOOSE_TLS:-$(backup_setting MOOSE_TLS)}"
    TLS="${TLS:-public}"
    SAFE="Nothing was changed."
    is_half_restored || [ -f "$DIR/.env" ] || refuse_second_server
    need_clock "$1"
    image="$(backup_setting MOOSE_IMAGE)" follows="$image" keeps=""
    if [ -n "$to_releases" ]; then
        follows=""
    elif [ -f "$held" ]; then
        follows="$(sed -n '2s/^MOOSE_IMAGE=//p' "$held")"
        # What it kept to is here, or it's a release, whose page has it.
        case "$image" in
            moose-backup:* | *@sha256:*) ;;
            # The settings, which only the server's own key opens where they are
            # encrypted, name what it followed: so it wasn't held.
            *) held="" follows="$image" ;;
        esac
        if [ -n "$IMAGE" ] || [ -z "$held" ]; then :
        elif image_id "$image" >/dev/null || { [ -z "$SOURCE" ] && [ -f "$1/version" ] && [ "$(sed -n 3p "$held")" = release ]; }; then keeps=1
        else warn "The version it was held at was built or loaded on the old machine and isn't here, so it gets the newest one"; fi
    fi
    choose_software "$follows" "sh install.sh restore $1 --releases"
    runs_here
    ran="$(versions_in "$1/version" "$1/.newest-ran" "$DIR/.newest-ran" | newest_of)"
    doing "Fetching the newest version"
    if ! is_handed_over; then
        # shellcheck disable=SC2086 # a version or nothing
        get_newest $ran
        hand_over restore "$1" ${yes:+--yes} ${SKIP_DNS_CHECK:+--skip-dns-check} ${to_releases:+--releases} ${wrong_date:+--wrong-date}
    fi
    get_rest
    clear_line
    [ -n "$ran$SOURCE" ] || warn "The backup doesn't say which version ran, so whether $VERSION, which it gets now, is older couldn't be told. If $RELEASES shows a newer one, stop this now with Ctrl-C"
    if [ -n "$keeps" ]; then
        take_held "$1" "$(sed -n 3p "$held")"
    fi
    if ! knows_door "$NEXT" || [ "$(backup_setting MOOSE_PRIVATE)" != true ]; then
        say "The server won't be private, so strangers will see it. You can hide it once"
        say "this is done: sudo $MOOSE private on"
        say ""
    fi
    if ! is_half_restored; then
        say "Setting up $domain on this machine from the backup. If it ran on another"
        say "machine, stop it there first: two with one name would split your community."
        say ""
        # Its own web server would hold the ports this looks at.
        [ -n "$(container caddy)" ] || check_dns "$domain"
    fi
    if [ -n "$keeps" ]; then
        image_id "$image" >/dev/null || bring_back "$image" "$(cat "$1/version")"
    elif [ -z "$SOURCE" ]; then
        get_image
        IMAGE="moose-release:$VERSION"
    fi
    # shellcheck disable=SC2086 # a list of names
    put_in_place $STACK $TOOLS
    if [ -z "$keeps" ]; then rm -f "${DIR:?}/.held"
    elif [ -n "$held" ] && [ "$held" != "$DIR/.held" ]; then put_text "$DIR/.held" "$(say_held "$held")" || fail "$(no_room) $SAFE"; fi
    # What its owner chose goes along, but not onto a server that has a choice.
    case "$(cat "$1/.auto-update" 2>/dev/null)" in on) f=on ;; off) f=off ;; *) f="" ;; esac
    [ -z "$f" ] || [ -e "$NIGHTLY_UPDATES" ] || put_text "$NIGHTLY_UPDATES" "$f" || fail "$(no_room) $SAFE"
    [ -z "$ran" ] || put_text "$DIR/.newest-ran" "$ran" || fail "$(no_room) $SAFE"
    # From here a run that stopped can be finished by running it again.
    SAFE="Nothing is lost: the backup is untouched. Run the same command again to finish."
    put_text "$DIR/.restoring" new || fail "$(no_room) $SAFE"
    rm -rf "${GOOD:?}" "${DIR:?}/.changing"
    was="$(backup_setting MOOSE_PUBLIC_IP)"
    # Both are this machine's own.
    put_text "$DIR/.env" "$(printf '%s\n' "$SETTINGS" | sed -e '/^MOOSE_PUBLIC_IP=/d' -e '/^MOOSE_MEMORY_MB=/d')" || fail "$(no_room) $SAFE"
    ensure_env "$domain" "$DIR/.env" "$IMAGE"
    check_door "$DIR"
    now="$(setting MOOSE_PUBLIC_IP)"
    [ -z "$was" ] || [ "$was" = "$now" ] || ok "Calls go to $now from now on, not to $was"
    forget_environment
    doing "Downloading the server"
    pull compose
    ok "Server downloaded"
    compose down >> "$LOG" 2>&1 || :
    # Makes the volumes too, the files' one with the owner the server needs.
    first_database && compose up --no-start >> "$LOG" 2>&1 && compose up -d --wait postgres >> "$LOG" 2>&1 \
        || fail "The database doesn't start. $(why_not) $SAFE"
    doing "Loading the backup"
    AFTER_RESTORE="$DIR/after-restore.sql"
    load_database "$1"
    { drop_database moose_before && rename_databases moose moose_before moose_restore moose && drop_database moose_before; } \
        || fail "The database couldn't be put in place. $(last_line < "$LOG") $SAFE"
    put_files_back "$1" || fail "Members' files couldn't be put back. $(last_line < "$LOG") $SAFE"
    # The server is this one now. Restoring again would drop what people
    # write from here on.
    keep_key "$1"
    # What is left is to start it.
    only_start || { rm -f "${DIR:?}/.restoring"; write_names "$DIR"; }
    ok "Messages, accounts and files are in place"
    SAFE="What the backup held is in place on this machine. To go on from here: sudo sh $DIR/install.sh $domain"
    run_installed "$domain" restored
    say_restored "$1"
    say ""
    say_seen "$domain" "$older"
    bring_copies "$1"
    offer_key
    offer_updates
}

# Whether strangers see a server that was set up from a backup, and which
# links let people in.
say_seen() { # say_seen <domain> <1 if its settings are as old as the backup, or nothing>
    if hides "$DIR"; then
        say "The server is private. The link that lets people in:"
        say "    https://$1/$(setting MOOSE_DOOR)/"
    else
        say "Strangers can see this server. To hide it: sudo $MOOSE private on"
    fi
    # To others than those who used private mode, links say nothing.
    hides "$DIR" || [ -n "$(setting MOOSE_DOOR_BEFORE)" ] || return 0
    if [ -z "$2" ]; then say_old_link; return; fi
    say "If you made another link after the backup, that one doesn't work any more:"
    say "whoever got in by it needs the one there is now."
    say "A link you ended after the backup works again."
    if [ -n "$(setting MOOSE_DOOR_BEFORE)" ]; then say_old_link
    else say "To end it, with a new link in its place: sudo $MOOSE private new-link --now"; fi
}

# set: lists the settings. set NAME=value ...: checks and applies them.
change_settings() {
    local name value what now domain changed pair line
    need_tools
    need_server
    if [ "$#" = 0 ]; then
        say "Settings of $(setting MOOSE_DOMAIN). Change one with: sudo $MOOSE set NAME=value"
        settings_list | while IFS='|' read -r name value what; do
            now="$(setting "$name")"
            # An invite lets in whoever holds it, so it isn't shown.
            # Nor is an address that whoever knows it can write to.
            case "$name" in MOOSE_NETWORK | MOOSE_NOTICE_URL) now="${now:+(set)}" ;; esac
            say ""
            say "  $name=${now:-$value}$([ -n "$now" ] || printf '   (not set)')"
            say "      $what"
        done
        return
    fi
    begin
    untouched
    read_tls
    domain="$(setting MOOSE_DOMAIN)"
    keep_domain "$domain"
    need_database
    need_good
    prepare_next
    changed=""
    for pair in "$@"; do
        name="${pair%%=*}" value="${pair#*=}"
        case "$name" in MOOSE_*) ;; *) name="MOOSE_$name" ;; esac
        case "$name" in MOOSE_PRIVATE | MOOSE_DOOR | MOOSE_DOOR_BEFORE) fail "Private mode has its own command, which says first who would be shut out: sudo $MOOSE private. $SAFE" ;; esac
        settings_list | grep -q "^$name|" || fail "There's no setting $name that can be changed. For the list: sudo $MOOSE set. $SAFE"
        case "$pair" in
            MOOSE_NETWORK=?* | NETWORK=?*) fail "An invite lets in whoever sees it, and others on this machine can see what's typed here. Use: sudo $MOOSE set MOOSE_NETWORK, which asks for it. $SAFE" ;;
            MOOSE_NOTICE_URL=?* | NOTICE_URL=?*) fail "Whoever knows that address can read what is sent there, and others on this machine can see what's typed here. Use: sudo $MOOSE set MOOSE_NOTICE_URL, which asks for it. $SAFE" ;;
            *=*) ;;
            *) value="$(ask "The value for $name:")" || fail "'$pair' has no value. Use: sudo $MOOSE set $name=value. $SAFE" ;;
        esac
        changed="${changed:+$changed, }$name"
        case "$value" in *[!A-Za-z0-9_.,:/#@+=-]*) fail "The value of $name holds a character that can't be in one. $SAFE" ;; esac
        check_value "$name" "$value"
        put_setting "$name" "$value" || fail "$(no_room) $SAFE"
    done
    ensure_env "$domain" "$NEXT/.env"
    check_shared "$NEXT"
    forget_environment
    name_unknown_settings "$NEXT"
    if is_stopped && runs_the_same; then
        put_in_use "$NEXT/.env" "$DIR/.env" || fail "$(no_room) $SAFE"
        # What ran last stays noted as that, with these.
        for name in $(printf '%s' "$changed" | tr -d ,); do put_setting "$name" "$(setting "$name")" "$GOOD/.env" || :; done
        ok "Saved the new value of $changed. The server stays stopped"
    elif differs; then
        apply_next "$domain" "The change"
        ok "The server runs with the new value of $changed"
    elif ! cmp -s "$NEXT/.env" "$DIR/.env"; then
        put_in_use "$NEXT/.env" "$DIR/.env" || fail "$(no_room) $SAFE"
        keep_good
        ok "Saved the new value of $changed"
    else
        put_in_use "$NEXT/.env" "$DIR/.env" || fail "$(no_room) $SAFE"
        keep_good
        ok "The server runs with that value of $changed already"
    fi
    if is_nightly_on; then move_nightly; fi
    tell
    case ", $changed," in *', MOOSE_NOTICE_URL,'*) [ -z "$(setting MOOSE_NOTICE_URL)" ] || say "To send it a test: sudo $MOOSE notice" ;; esac
    add_command
}

# notice: sends the owner's own address a test.
notice() {
    local said status
    need_tools
    need_server
    said="" status=0
    said="$(docker exec "$(container moosed)" moosed notice 2>&1)" || status=$?
    case "$status" in
        0) ok "Sent a test to the address in MOOSE_NOTICE_URL. Look whether it came" ;;
        3) fail "No address is set. To have one of yours told when something is wrong: sudo $MOOSE set MOOSE_NOTICE_URL. It asks for one like https://ntfy.example.org/a-long-random-name" ;;
        *) fail "The test didn't get there. $(printf '%s\n' "$said" | sed -n 's/^moosed: //p' | last_line)" ;;
    esac
}

# After a database was put in place by hand: the owner says whether it went
# back in time, which the server can't tell (after-restore.sql).
restored() { # restored yes|no
    local said
    case "${1:-}" in
        yes | no) ;;
        *) fail "Say whether the database of this server went back in time.
  sudo $MOOSE restored yes    it is from a backup, or the machine's disk was put back
                             to an earlier state: what was written after that is missing
  sudo $MOOSE restored no     nothing is missing: it was only moved
Nothing was changed." ;;
    esac
    begin
    untouched
    need_server
    need_database
    query "SELECT 1" > /dev/null || fail "The database doesn't answer. Try: sudo $MOOSE start. $SAFE"
    if [ "$1" = no ]; then
        if [ -n "$(told gap)" ]; then
            tell gap ""
            case "$(restore_mark)" in 'false false '*) ;; *) ok "Noted. Nothing else has to be done"; return ;; esac
        fi
        case "$(restore_mark)" in
            'false false '*) query "DELETE FROM server_settings WHERE name = 'restored'" > /dev/null || fail "That couldn't be noted: $(last_line < "$LOG") $SAFE" ;;
            *) ok "The server had nothing to ask, so nothing was changed"; return ;;
        esac
        ok "Noted. Nothing else has to be done"
        return
    fi
    need_good
    get_after_restore
    no_interrupt
    doing "Telling the server that its database went back"
    stop_server || { said="$(why_not_stopped)"; ! was_cut_off || start_marked || :; fail "$said $SAFE"; }
    noted postgres psql -U moose -d moose -v ON_ERROR_STOP=1 -q -c "SET moose.went_back = 'yes'" -f - < "$AFTER_RESTORE" \
        || { said="$(last_line < "$LOG")"; said="${said:-the database refused it}"; }
    SAFE="Messages and files are untouched. Run the same command again to finish."
    start_marked || fail "The server didn't start. $(why_not) It is tried again by itself. $SAFE"
    [ -z "${said:-}" ] || fail "That didn't work: $said. Your server runs as before."
    tell gap ""
    ok "The server runs, and people's apps set the channels' encryption up again"
    say_apps_give_back
}

all_run() {
    local s
    for s in postgres valkey livekit moosed caddy $(! shares "$DIR" || echo front); do is_healthy "$(container "$s")" || return 1; done
}

# start: runs the server as it is, after it or a part of it stopped. With
# --at-boot, only what a change that was cut off needs: Docker may take a while
# to be up then, and the nightly backup may go first and see to it.
start() { # start [--at-boot]
    local domain
    DOES=start
    if [ "${1:-}" = --at-boot ]; then
        docker_is_up 300 || :
        ! is_stopped && was_cut_off || return 0
        MAKES_WAY=1
        begin 3600
        ! is_stopped && was_cut_off || return 0
    else begin; fi
    need_server
    read_tls
    domain="$(setting MOOSE_DOMAIN)"
    need_database
    SAFE="Messages and files are untouched. What's wrong: sudo $MOOSE doctor"
    check_door "$DIR"
    doing "Starting the server"
    if ! start_marked; then
        ! all_run || seen_running
        ! is_full || ! all_run || fail "The server runs, but its disk is full, so people can't send and nothing can be changed. Free some space (old backups in $DIR/backups can go, say), then run this again. $SAFE"
        fail "The server didn't start. $(why_not) $SAFE"
    fi
    ok "The server runs"
    wait_https "$domain" 30 || :
    say_https "$domain"
}

# stop: stops the server until `start`, also over a start of the machine. A
# server that can't be started, or a change that can't be undone, is no reason
# to refuse that.
stop() {
    local said code before
    need_tools
    need_server
    DOES=stop
    begin
    # Another run may have gone first.
    need_server
    ! is_half_restored || fail "A restore on this machine didn't finish, so there's no server to stop yet. Nothing was changed."
    SAFE="Messages and files are untouched."
    no_interrupt
    before=""
    [ ! -e "$DIR/.stopped" ] || before=1
    (umask 077; : > "$DIR/.stopping") 2>> "$LOG" || :
    # Before anything stops, so that nothing starts it again meanwhile. An empty
    # file needs no room.
    is_stopped || put_text "$DIR/.stopped" "$(date -u +%FT%TZ)
start
0" || (umask 077; : > "$DIR/.stopped") 2>> "$LOG" \
        || fail "It couldn't be noted that the server is to stay stopped, so it wasn't stopped. $(no_room)"
    doing "Stopping the server"
    stop_parts || :
    docker_is_up 20 || :
    code=0
    any_runs || code=$?
    [ "$code" = 1 ] || {
        said="Docker didn't stop the server"
        if [ "$code" != 0 ]; then
            said="Docker doesn't answer, so whether the server stopped can't be told"
            [ -z "$before" ] || fail "$said. It was to stay stopped before, and that is still so. Once Docker runs (sudo systemctl start docker), run this again to be sure. $SAFE"
        fi
        # Part of it may be stopped by now, or was before.
        to_be_started || :
        fail "$said. $(last_line < "$LOG") It isn't kept stopped: whatever of it is down is started again by itself, or at once with: sudo $MOOSE start. To stop it, run this again. $SAFE"
    }
    # It only had to be started. One that says more is for `start` to undo.
    ! is_only_start || rm -f "${DIR:?}/.changing"
    stop_is_done
    write_names "$DIR"
    # Docker's own note that these stay stopped has to be on the disk too.
    sync -f "$(docker info -f '{{.DockerRootDir}}')" 2>> "$LOG" || :
    ok "The server is stopped. Messages and files are untouched"
    say "It stays so, also when the machine starts anew, until: sudo $MOOSE start"
    ! is_nightly_on || say "One more backup is made tonight, and none after that until it runs again."
    say "No new version is installed meanwhile. A command that changes what it runs, as"
    say "update and restore do, starts it and says so."
}

# ---- Private mode ----

# private: whether strangers get an empty page. on, off; link: the address
# that lets people in; new-link: another one, beside the one there is;
# forget-old: ends that one.
private() { # private [on | off | link | new-link [--now] | forget-old] [--yes] [--cut-off <server>]...
    local what yes now cut domain half were new
    yes="" now="" cut="" what=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --yes) yes=1 ;;
            --now) now=1 ;;
            --cut-off) [ "$#" -gt 1 ] || fail "--cut-off takes the name of a server after it. Nothing was changed."; cut="$cut $2"; shift ;;
            *) what="$what$1" ;;
        esac
        shift
    done
    case "$what" in '' | on | off | link | new-link | forget-old) ;; *) fail "sudo $MOOSE private takes on, off, link, new-link or forget-old. Nothing was changed." ;; esac
    need_tools
    need_server
    DOES=private
    # After a change that was cut off, .env may not say what runs. A server that
    # only has a part to be started yet can be hidden: people may reach it.
    if was_cut_off && ! is_only_start; then
        begin
        ! was_cut_off || is_only_start || fail "A change of this server was cut off half way. First: sudo $MOOSE start. Nothing was changed."
        unlock
    fi
    read_tls
    domain="$(setting MOOSE_DOMAIN)" half="" were="$(private_settings)"
    SAFE="Nothing was changed."
    if [ "$what" = off ] && [ -f "$DIR/.shown" ]; then
        rm -f "${DIR:?}/.shown"
        if ! knows_door "$DIR"; then ok "Strangers go on seeing $domain until its next update, which hides it again"; return; fi
    fi
    knows_door "$DIR" || fail "This server runs $(cat "$GOOD/version" 2>/dev/null || echo "a version"), which has no private mode. To update it: sudo $MOOSE update$([ ! -f "$DIR/.held" ] || printf ' --newest'). $SAFE"
    case "$what" in
        '')
            if hides "$DIR"; then
                ok "$domain is private: without its link, people get an empty page"
                say "The link: sudo $MOOSE private link. Another one: sudo $MOOSE private new-link"
                say "To let anyone see the server: sudo $MOOSE private off"
            else
                say "$domain isn't private: anyone who opens it sees that it is a Moose server."
                say "To hide it from people without its link: sudo $MOOSE private on"
            fi
            # That has been said.
            is_undone || say_old_link
            ;;
        link)
            hides "$DIR" || say "$domain isn't private, so people don't need this link: https://$domain will do."
            say "$(link)"
            ;;
        on)
            if hides "$DIR"; then ok "$domain is private already"; return; fi
            say "Private mode hides this server from anyone without its link: they get an"
            say "empty page."
            say ""
            ask_who_is_out
            refuse_cut_off_servers "private on"
            say_who_is_out devices "Signed-in device%s that won't get in until the link is opened there"
            say_who_is_out elsewhere "Member%s whose app hasn't come through the link yet$(some_above)"
            say_who_is_out webhooks "Webhook%s that stop until the services get the new address"
            say_who_is_out invites "Invite link%s made before now that stop working"
            say_who_is_not_told
            if shares "$DIR"; then
                say "One packet to port 443 or 7881 still shows that calls are served here. Against"
                say "that: sudo $MOOSE set MOOSE_CALLS_ON_443=no, and close port 7881."
            fi
            say "To undo it: sudo $MOOSE private off"
            say ""
            agree "Turn it on?"
            change_private "Turning private mode on" MOOSE_PRIVATE true
            if stranger_sees "$domain"; then
                back_up_change
                fail "Private mode is on, but a stranger who opens https://$domain still sees something. Another program may answer there, such as a proxy of yours: only this server's own Caddy hides it. See: sudo $MOOSE doctor"
            fi
            ok "$domain is private"
            say "To let in a device, or a person who already has an account, give them this link."
            say "Anyone who has it can see that this server exists:"
            say "    $(link)"
            say_setup_link
            back_up_change
            ;;
        off)
            if [ "$(setting MOOSE_PRIVATE)" != true ]; then ok "$domain isn't private"; return; fi
            change_private "Turning private mode off" MOOSE_PRIVATE false
            ok "Anyone can see $domain again. People's apps and links go on working"
            back_up_change
            ;;
        new-link)
            # One that was undone is made to count now. It works already.
            new=""
            if is_undone; then new="$(setting MOOSE_DOOR_BEFORE)"
            elif [ -n "$(setting MOOSE_DOOR_BEFORE)" ]; then fail "The link before this one still works, and there can't be three. To end it first: sudo $MOOSE private forget-old. $SAFE"; fi
            [ -z "$now" ] || [ -n "$yes" ] || has_terminal || fail "This needs an answer typed at a terminal, or --yes. $SAFE"
            change_private "Changing the link" MOOSE_DOOR_BEFORE "$(setting MOOSE_DOOR)" MOOSE_DOOR "${new:-$(random_hex | cut -c 1-32)}" MOOSE_DOOR_UNDONE ""
            ok "The new link works now:"
            say "    $(link)"
            if [ -z "$now" ]; then
                say "The old one works too, until you end it. Once your people have opened the app:"
                say "sudo $MOOSE private forget-old"
                say_what_stops old new
                if ask_server; then
                    say_who_is_out banned "Banned account%s that won't get the new link, and can use the old one until it ends"
                    say_who_is_not_told
                fi
            fi
            back_up_change
            [ -n "$now" ] || return 0
            half=1 were="$(private_settings)"
            unlock
            let_interrupt
            SAFE="Both links work. To try again: sudo $MOOSE private forget-old"
            doing "Telling the other servers, and letting apps that are open change over"
            forget_old
            ;;
        forget-old)
            if [ -z "$(setting MOOSE_DOOR_BEFORE)" ]; then ok "Only one link works, so there is no old one to end"; return; fi
            forget_old
            ;;
    esac
}

link() { printf 'https://%s/%s/' "$domain" "$(setting MOOSE_DOOR)"; }
private_settings() { printf '%s/%s/%s' "$(setting MOOSE_PRIVATE)" "$(setting MOOSE_DOOR)" "$(setting MOOSE_DOOR_BEFORE)"; }

# Ends the other link than the one `private link` shows: the one before the last
# change, or that of a change which was undone (keep_door).
forget_old() {
    local i undone
    i=0 undone=""
    ! is_undone || undone=1
    # After a change, a minute for servers to answer and apps to come back.
    while ask_who_is_out; [ -n "$now" ] && [ "$i" -lt 20 ] && { [ -n "$(servers_out)" ] || [ "$(who_is_out devices)" != 0 ]; }; do
        i=$((i + 1))
        sleep 3
    done
    clear_line
    refuse_cut_off_servers "private forget-old"
    if [ -n "$undone" ]; then warn "This ends the new link, which was undone. The one from before stays, for whoever has it"
    else say "The link that stays is the one that sudo $MOOSE private link shows."; fi
    say_who_is_out devices "Signed-in device%s yet to use that link, which has to be opened there"
    say_who_is_out elsewhere "Member%s whose app hasn't come through that link yet$(some_above)"
    say_who_is_out banned "Banned account%s that won't get that link"
    say_who_is_not_told
    say_what_stops other right
    agree "End the other link?"
    change_private "Ending the other link" MOOSE_DOOR_BEFORE "" MOOSE_DOOR_UNDONE ""
    if [ -n "$undone" ]; then ok "Only the link from before the undone change works now. If it got out: sudo $MOOSE private new-link"
    else ok "Only one link works now. To see it: sudo $MOOSE private link"; fi
    say_setup_link
    back_up_change
}

# A server nobody has set up yet: the link for that was given out before, with
# an address that strangers get the empty page at now.
say_setup_link() {
    local link
    link="$(docker exec "$(container moosed)" moosed claim-link 2>> "$LOG")" || return 0
    say ""
    say "It isn't set up yet, and the link for that is another one now:"
    say "    $link"
    say ""
}

say_what_stops() { # say_what_stops <old or other> <new or right>
    say "Webhooks, bots and open invites that have the $1 link in their address stop"
    say "with it. So first give webhooks and bots the $2 address, and make new invites."
}

# After a change of private mode: a restore of the newest backup brings back
# the links there are now, not one that was ended. It deletes no older
# backup, and where it fails the change stays.
back_up_change() {
    SAFE="The change is in place, and the server runs."
    let_interrupt
    doing "Backing up, so that a restore keeps to this"
    # In a process of its own, so a failure ends only that.
    if (take_backup); then
        ok "The newest backup has this change"
    else
        warn "The newest backup in $DIR/backups doesn't have this change, so a restore of it on a new machine would undo it. To make one: sudo $MOOSE backup"
    fi
}

# Has the server run with other settings of private mode, or none for one
# whose value is empty.
change_private() { # change_private <what to call it> <name> <value>...
    local called what
    called="$1"
    shift
    # Between the halves of `new-link --now` another run may go first: the
    # nightly backup, say.
    begin ${half:+3600}
    [ -n "$half" ] || untouched
    knows_door "$DIR" || fail "The server went back to a version without private mode meanwhile, so this stops here."
    [ "$(private_settings)" = "$were" ] || fail "Private mode or its links were changed meanwhile, so this stops here. Run it again to go on from there.${half:+ To see the link: sudo $MOOSE private link}"
    keep_domain "$domain"
    need_database
    need_good
    prepare_next
    while [ "$#" -gt 0 ]; do
        if [ -n "$2" ]; then put_setting "$1" "$2"; else sed -i "/^$1=/d" "$NEXT/.env" 2>> "$LOG"; fi || fail "$(no_room) $SAFE"
        shift 2
    done
    ensure_env "$domain" "$NEXT/.env"
    forget_environment
    # Those that decide who sees the server aren't among them.
    for what in livekit front; do [ -z "$(container "$what")" ] || is_healthy "$(container "$what")" || BROKEN="$BROKEN $what"; done
    apply_next "$domain" "$called"
    BROKEN=""
}

agree() { # agree <question>
    [ -z "$yes" ] || return 0
    [ "$(ask "$1 Type yes:" || echo "?")" = yes ] || { has_terminal || fail "This needs an answer typed at a terminal, or --yes. $SAFE"; fail "Not done. $SAFE"; }
}

# What the server says of who wouldn't get in by the link there is now.
ask_who_is_out() {
    local c
    c="$(container moosed)"
    is_healthy "$c" || fail "The server isn't running, so it can't say who would be shut out. Start it: sudo $MOOSE start. $SAFE"
    ask_server || fail "The server couldn't say who would be shut out. $(last_line < "$LOG") $SAFE"
}
# Sets OUT to a line for each. One this script doesn't know is passed over, and
# one that a version doesn't give counts as 0.
ask_server() { OUT="$(docker exec "$(container moosed)" moosed private-check 2>> "$LOG")" && [ -n "$(who_is_out devices)" ]; }
who_is_out() { printf '%s\n' "$OUT" | sed -n "s/^$1: \([0-9][0-9]*\)\$/\1/p"; } # who_is_out <what>
say_who_is_out() { # say_who_is_out <what> <text, with %s for the plural>
    local n
    n="$(who_is_out "$1")"
    # shellcheck disable=SC2059 # the text is this script's own
    [ "${n:-0}" = 0 ] || say "  $(printf "$2" "$(s_if "$n")"): $n"
}

# Someone who is signed in here may be counted as a member too.
some_above() { [ "$(who_is_out devices)" = 0 ] || printf ' (some may be on the devices above)'; }

# The servers this one deals with that wouldn't get in, but for those the owner
# leaves out: "<name> <old, unopened or waiting>", a line each. One that isn't to get in
# (untold) holds nothing up.
servers_out() {
    local name state
    printf '%s\n' "$OUT" | sed -n 's/^server: //p' | while read -r name state; do
        case "$state" in ok | untold) continue ;; esac
        case " $cut " in *" $name "*) ;; *) printf '%s %s\n' "$name" "$state" ;; esac
    done
}
# The servers that aren't given the link, and hold nothing up.
say_who_is_not_told() {
    local name
    printf '%s\n' "$OUT" | sed -n 's/^server: \([^ ]*\) untold$/\1/p' | while read -r name; do
        say "  $name isn't given the link: nobody on this server has opened a"
        say "  conversation shared with it. If its people have one here, that will look"
        say "  abandoned to them, and they could take it over"
    done
}
refuse_cut_off_servers() { # refuse_cut_off_servers <the command to give again>
    local name state out
    for name in $cut; do
        printf '%s\n' "$OUT" | grep -qF "server: $name " || fail "This server doesn't deal with $name, so there's nothing to cut off. $SAFE"
    done
    out="$(servers_out)"
    [ -n "$out" ] || return 0
    cut="$cut $(printf '%s\n' "$out" | cut -d ' ' -f 1 | tr '\n' ' ')"
    say "Conversations shared with a server that can't get in would look abandoned there,"
    say "and its members could take them over. These can't:"
    printf '%s\n' "$out" | while read -r name state; do
        if [ "$state" = old ]; then say "  $name runs a version that can't reach a private server. Ask its owner to update, and try again a minute after"
        elif [ "$state" = unopened ]; then
            say "  Nobody here has opened the conversation shared with $name since the update."
            say "  Have them open Moose once, or go on with --cut-off. If nobody here knows"
            say "  $name, leave it out with --cut-off $name"
        else say "  $name hasn't answered through the link yet. It is asked again each hour"; fi
    done
    fail "To go on without $([ "$(printf '%s\n' "$out" | wc -l)" = 1 ] && echo it || echo them): sudo $MOOSE $1$(for name in $cut; do printf ' --cut-off %s' "$name"; done). $SAFE"
}

# Whether someone without the door gets more than an empty page: asks as one.
stranger_sees() { # stranger_sees <domain>
    local insecure here path want said
    insecure="" here=""
    [ "$TLS" != internal ] || insecure=-k
    [ "$HTTPS" != here ] || here="--resolve $1:443:127.0.0.1"
    for path in / /healthz /.well-known/moose/server /livekit/ /index.html; do
        case "$path" in / | /index.html) want=200 ;; *) want=404 ;; esac
        # shellcheck disable=SC2086 # one option and its value, or none
        said="$(curl -sS $insecure $here --max-time 5 -w '%{http_code}' "https://$1$path" 2>/dev/null | tr -d '\0')"
        # 000: no answer at all, which shows nothing.
        case "$said" in "$want" | 000) ;; *) return 0 ;; esac
    done
    return 1
}

say_old_link() {
    if is_undone; then warn "$(undone_link)"; return; fi
    [ -z "$(setting MOOSE_DOOR_BEFORE)" ] || say "Another link than that works too, from before or during a change. To end it: sudo $MOOSE private forget-old"
}

# ---- Looking the server over ----

# doctor: one line for each part, with what to do where one needs it. It
# changes nothing, and prints no secret and nobody's address, so an owner
# can show what it says to someone who helps.
doctor() {
    need_tools
    need_server
    read_tls
    WRONG=0 ASIDE=0
    say "How $(setting MOOSE_DOMAIN) is doing:"
    say ""
    flock -n "$DIR/.lock" true || attention "An update, backup or change is running now, so some of this may be about to change"
    if is_half_restored; then
        wrong "A restore on this machine didn't finish, so there's no server to run yet" "Run the same restore command again."
        exit 1
    fi
    if is_stopped; then
        say " - It was stopped on purpose, with sudo $MOOSE stop, on $(stopped_on)"
        say "     Nothing starts it by itself. To start it: sudo $MOOSE start"
        ! was_cut_off || is_only_start || wrong "A change was cut off half way before that" "It is undone as the server starts: sudo $MOOSE start"
        look_at_disk
        look_at_backups
        look_at_nightly
        look_at_settings
        say ""
        say "The rest can be told only while it runs."
        [ "$WRONG" = 0 ] || exit 1
        return
    fi
    look_at_change
    look_at_parts
    if is_full; then
        look_at_disk
        look_at_backups
        say ""
        say "With the disk full, nothing else can be told. Free some space, then run this again."
        exit 1
    fi
    look_at_server
    look_at_restored
    look_at_https "$(setting MOOSE_DOMAIN)"
    look_at_private "$(setting MOOSE_DOMAIN)"
    look_at_disk
    look_at_memory
    look_at_clock
    look_at_backups
    look_at_nightly
    look_at_recover
    look_at_settings
    say ""
    if [ "$WRONG" -gt 0 ]; then
        say "$WRONG thing$(s_if "$WRONG") need$([ "$WRONG" != 1 ] || printf s) mending: see the line$(s_if "$WRONG") with ✗."
        exit 1
    elif [ "$ASIDE" -gt 0 ]; then
        say "The server works. $ASIDE line$(s_if "$ASIDE") with ! $([ "$ASIDE" = 1 ] && echo is || echo are) worth a look."
    else
        say "Everything works. Only a call can tell whether calls get through from outside:"
        say "make one from a phone off your Wi-Fi."
    fi
}
s_if() { [ "$1" = 1 ] || printf s; }

wrong() { # wrong <what is wrong> <what to do>
    WRONG=$((WRONG + 1))
    say " ✗ $1"
    say "     $2"
}
attention() { # attention <what> [<what to do>]
    ASIDE=$((ASIDE + 1))
    say " ! $1"
    [ -z "${2:-}" ] || say "     $2"
}

look_at_change() {
    [ -z "$(told undone)" ] || attention "A change was cut off and then undone, on $(date -u -d "$(told undone)" '+%-d %b %Y at %H:%M UTC')" "If you still want it, give its command again."
    flock -n "$DIR/.lock" true || return 0
    if is_only_start; then
        wrong "The server was stopped, on $(day_of "$(cut_at)"), and wasn't seen running since" "It is started again by itself, or at once with: sudo $MOOSE start"
        return
    fi
    ! was_cut_off || wrong "A change was cut off half way" "To put back what ran before it: sudo $MOOSE start"
}

# Turned off, or never set up: an owner who did that on purpose reads it and
# goes on.
look_at_nightly() { is_nightly_on || attention "It isn't backed up each night$NIGHTLY_OFF" "$TURN_ON"; }
# Sets NIGHTLY_OFF and TURN_ON where it isn't.
is_nightly_on() {
    local f name
    NIGHTLY_OFF="" TURN_ON="To have that: sudo $MOOSE update"
    if [ -d /run/systemd/system ]; then
        if [ -s "$TIMER" ] && is_our_nightly "$TIMER" && [ -s "$TIMED" ] && is_our_nightly "$TIMED"; then
            ! systemctl is-enabled --quiet moose-backup.timer 2>/dev/null || ! systemctl is-active --quiet moose-backup.timer 2>/dev/null || return 0
            NIGHTLY_OFF=", as that is turned off" TURN_ON="To turn it on: sudo systemctl enable --now moose-backup.timer"
            return 1
        fi
        f="$TIMER $TIMED"
    else
        ! { [ -s "$CRON" ] && is_our_nightly "$CRON"; } || return 0
        f="$CRON"
    fi
    # An empty file means that it was turned off, so an update leaves it.
    for name in $f; do [ ! -e "$name" ] || TURN_ON="To have that: sudo rm -f $f && sudo $MOOSE update"; done
    return 1
}
# Both belong to the nightly backup.
warn_not_nightly() { is_nightly_on || warn "That comes after the nightly backup, and there is none$NIGHTLY_OFF. $TURN_ON"; }

look_at_recover() {
    recovers_at_start || attention "If the power goes in the middle of a change, the server won't go back by itself" "To set that up: sudo $MOOSE update"
}

# Docker's side: each of the containers.
look_at_parts() {
    local s c what well i said
    well=0
    # Just after the machine started, they are on their way.
    i=0
    while [ "$i" -lt 30 ] && docker ps --filter label=com.docker.compose.project=moose --format '{{.Status}}' 2>/dev/null | grep -q 'health: starting'; do i=$((i + 1)); sleep 1; done
    set -- postgres:database valkey:"link between server processes" livekit:"call server" moosed:server caddy:"web server (HTTPS)"
    ! shares "$DIR" || set -- "$@" front:"way in on port 443"
    for s in "$@"; do
        what="${s#*:}" s="${s%%:*}"
        c="$(container "$s")"
        if [ -z "$c" ]; then
            wrong "The $what isn't there (Docker has no container for $s)" "To make it again: sudo $MOOSE start"
        elif [ "$(docker inspect -f '{{.State.Status}}' "$c")" != running ]; then
            wrong "The $what doesn't run ($s: $(docker ps -a --filter "id=$c" --format '{{.Status}}'))" "To start it: sudo $MOOSE start. Why it stopped: sudo $MOOSE logs $s"
        elif ! is_healthy "$c"; then
            wrong "The $what runs but doesn't answer ($s)" "To start it again: sudo $MOOSE start. What it says: sudo $MOOSE logs $s"
        else
            well=$((well + 1))
        fi
    done
    [ "$well" != $# ] || ok "All $# parts run: database, process link, call server, server, web server$(! shares "$DIR" || echo ", way in on port 443")"
    said="$(told restarted)"
    [ -z "$said" ] || [ $(($(date +%s) - $(seconds_of "${said%% *}"))) -gt 604800 ] \
        || attention "On $(day_of "${said%% *}") a part no longer answered and was started again: ${said#* }" "If it happens again, the machine may be too small or too busy. What it said then: sudo $MOOSE logs"
    shares "$DIR" || say_unshared
    ! shares "$DIR" || ! docker logs --since 24h "$(container front)" 2>&1 | grep -q 'port 443 is as full as it may be' \
        || attention "Port 443 was as full as it may be in the last 24 hours. Connections that did nothing were closed for others" "If it goes on, someone may be keeping many open on purpose, or the server has more people than one machine can take."
}

# The server's side: what it finds when it uses each of them.
look_at_server() {
    local c said name value errors newest out tried said_stuck blind
    c="$(container moosed)"
    [ -n "$c" ] && [ "$(docker inspect -f '{{.State.Status}}' "$c")" = running ] || return 0
    said="$(docker exec "$c" moosed status 2>&1 | sed 's/\x1b\[[0-9;]*m//g')"
    value="$(printf '%s\n' "$said" | sed -n 's/^version: //p')"
    newest="$(told newest)"
    if [ -n "$newest" ] && is_newer "$newest" "$value"; then out="$newest is out, since $(day_of "$(told newest-date)")"; else out=""; fi
    tried="$(told update-failed)"
    [ -z "$tried" ] || attention "${tried#* } was tried on $(day_of "${tried% *}") and did not run here, so $value runs on" "To try again and see why: sudo $MOOSE update"
    said_stuck="$(told update-stuck)"
    [ -n "$tried" ] || [ -z "$said_stuck" ] || ! updates_on || attention "The update on the night of $(day_of "$said_stuck") didn't get as far as starting the new version" "To try again and see why: sudo $MOOSE update"
    ! updates_on || ! is_nightly_on || ok "$(say_wait)"
    blind="$(told no-look)"
    [ -z "$blind" ] || [ $(($(date +%s) - $(seconds_of "$blind"))) -lt 259200 ] || attention "Since $(day_of "$blind") it couldn't be told which versions are out, so none is installed at night" "To see why: sudo $MOOSE update"
    if is_held; then attention "It runs $value and stays on it, since a rollback${out:+. $out}" "For the newest version: sudo $MOOSE update --newest"
    elif [ -n "$out" ]; then attention "It runs version $value, and $out" "To go over to it: sudo $MOOSE update. What is new: $RELEASES"
    elif [ -n "$newest" ] && [ "$(($(date +%s) - $(seconds_of "$(told asked)")))" -lt 259200 ]; then ok "It runs version $value, the newest there was on $(day_of "$(told asked)")"
    else ok "It runs version $value. To see if there's a newer one: sudo $MOOSE update"; fi
    for name in database conversations valkey calls servers clock; do
        value="$(printf '%s\n' "$said" | sed -n "s/^$name: //p")"
        case "$name/$value" in
            database/ok*) ok "The database answers: ${value#ok, }" ;;
            # One that doesn't run has its line already.
            database/*) ! is_healthy "$(container postgres)" || wrong "The database doesn't answer: ${value:-$(printf '%s\n' "$said" | last_line)}" "See sudo $MOOSE logs postgres. If the disk is full, free some space first." ;;
            conversations/failed*)
                # Without a database, that has its line already.
                case "$said" in *'database: ok'*) wrong "Conversations: ${value#failed: }" "See: sudo $MOOSE logs moosed" ;; esac ;;
            calls/ok) ok "The call server answers" ;;
            calls/off) attention "Calls aren't set up" "To add them: sudo $MOOSE update" ;;
            calls/*) ! is_healthy "$(container livekit)" || wrong "Calls don't work, messages do: $value" "See: sudo $MOOSE logs livekit" ;;
            servers/[1-9]*)
                attention "Other servers yours works with: $value" \
                    "Which, and what to ask their owners: sudo $MOOSE logs | grep 'changed its key'" ;;
            clock/jumped*) attention "The server's clock $value" "If this machine was off for so long and its time is right (to see it: date), there is nothing to do. If not, to have it set itself: sudo timedatectl set-ntp true" ;;
            valkey/failed*) ! is_healthy "$(container valkey)" || wrong "The server processes can't reach each other: $value" "See: sudo $MOOSE logs valkey" ;;
        esac
    done
    errors="$(docker logs --since 24h "$c" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' | grep -c ' ERROR ' || :)"
    [ "${errors:-0}" = 0 ] || attention "The server logged $errors error$(s_if "$errors") in the last 24 hours" "To read them: sudo $MOOSE logs | grep ERROR"
}

look_at_restored() {
    local mark gap
    gap="$(told gap)"
    [ -z "$gap" ] || attention "Nothing ran on this machine from $(day_of "${gap% *}") to $(day_of "${gap#* }"). Only you know whether it was off or had no nightly backup then, or its disk was put back to an earlier state" \
        "If the disk was put back, so that what was written after is missing: sudo $MOOSE restored yes. If not: sudo $MOOSE restored no"
    mark="$(restore_mark 2>/dev/null)" || return 0
    case "$mark" in 'false false '*) ;; *) return 0 ;; esac
    attention "The database was put in place by hand, noticed on $(date -u -d "@${mark##* }" '+%-d %b %Y'). Only you know whether it went back in time" \
        "If what was written after a backup is missing: sudo $MOOSE restored yes. If it was only moved and nothing is missing: sudo $MOOSE restored no"
}

look_at_https() { # look_at_https <domain>
    local until_then days said how its ends
    https_now "$1"
    case "$HTTPS" in
        yes) ok "https://$1 works" ;;
        here) attention "HTTPS works on this machine, but https://$1 couldn't be reached from here" "Some routers don't let a machine use its own name. Open it on a phone off your Wi-Fi." ;;
        no)
            case "$HTTPS_SAID" in
                *'error: 50'* | *'0 bytes received'*) wrong "https://$1 answers, but the server behind it can't serve" "What's wrong is above, or in: sudo $MOOSE logs"; return ;;
            esac
            wrong "https://$1 doesn't work: $(why_no_https)" "Check that $1 points at this machine, and that ports 80 and 443 are open to it. More: sudo $MOOSE logs caddy"
            return ;;
    esac
    [ "$TLS" != internal ] || return 0
    until_then="$(certificate "$1")"
    [ -n "$until_then" ] || return 0
    days=$(((${until_then% *} - $(date +%s)) / 86400))
    if [ "${until_then#* }" -ge 25 ]; then ok "Its certificate is good for $days more days, and renews itself"
    else
        said="$(why_no_certificate)" how=wrong its="Its certificate"
        [ "$days" -lt 7 ] || how=attention
        if is_behind_proxy "$1"; then how=attention its="People see the certificate of a proxy in front of this machine. This machine's own"; fi
        if [ "${until_then% *}" -gt "$(date +%s)" ]; then ends="ends in $days days and should have renewed itself by now. Then nobody"; else ends="has ended and wasn't renewed. Nobody"; fi
        $how "$its $ends who reaches this machine directly can use the server, nor anyone through a proxy that checks it${said:+. The reason: $said}" "Check that $1 points at this machine, and that ports 80 and 443 are open to it from outside. More: sudo $MOOSE logs caddy"
    fi
}

look_at_private() { # look_at_private <domain>
    if ! knows_door "$DIR"; then
        [ "$(setting MOOSE_PRIVATE)" != true ] || attention "Strangers can see this server: the version it stays on has no private mode" "It is private again with: sudo $MOOSE update --newest"
        return
    fi
    if hides "$DIR" && [ "$HTTPS" != no ]; then
        if stranger_sees "$1"; then wrong "Private mode is on, but a stranger can see this server" "To put its rules in use again: sudo $MOOSE start. If another program answers at https://$1, such as a proxy of yours, only it can hide the server."
        else ok "Private mode is on: strangers get an empty page"; fi
    fi
    if is_undone; then attention "The new link was undone, so the link from before is still the one that counts" "If that one got out: sudo $MOOSE private new-link, then sudo $MOOSE private forget-old. If it didn't, forget-old alone."
    elif [ -n "$(setting MOOSE_DOOR_BEFORE)" ]; then attention "A second link works too, from before or during a change" "To end it: sudo $MOOSE private forget-old"; fi
}

look_at_disk() {
    local folder line used free seen
    seen=""
    for folder in "$(docker info -f '{{.DockerRootDir}}' 2>/dev/null)" "$DIR/backups"; do
        line="$(df -Pk "$folder" 2>/dev/null | awk 'NR == 2 { sub("%", "", $5); print $5, $4, $1 }')"
        [ -n "$line" ] && [ "${line##* }" != "$seen" ] || continue
        seen="${line##* }" used="${line%% *}" free="${line#* }"
        free="$((${free%% *} / 1048576)) GB free"
        if [ "$used" -ge 90 ]; then
            wrong "The disk with $folder is $used% full, $free. Once it's full, nobody can send" "Use a bigger disk or free some space. What takes most: sudo du -xh --max-depth=3 / | sort -h | tail"
        elif [ "$used" -ge 80 ]; then
            attention "The disk with $folder is $used% full, $free" "Plan for a bigger one. Once it's full, nobody can send."
        else
            ok "The disk has room: $used% used, $free"
        fi
    done
}

look_at_memory() {
    local total free
    total="$(awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo)"
    free="$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)"
    if [ "$free" -lt 150 ]; then attention "Memory is short: $free of $total MB left" "See what uses it with: top. The server itself needs about 200 MB when it's quiet."
    else ok "Memory: $free of $total MB left"; fi
}

# A server whose clock is wrong turns people away, saying theirs is. Asked
# is where updates come from.
look_at_clock() {
    local theirs off
    theirs="$(curl -skI --max-time 5 https://github.com/ 2>/dev/null | tr -d '\r' | sed -n 's/^[Dd]ate: //p' | head -n 1)"
    if [ -n "$theirs" ] && off=$(($(date +%s) - $(date -d "$theirs" +%s))); then
        off="${off#-}"
        if [ "$off" -le 30 ]; then ok "The clock is right"
        else wrong "This machine's clock is $off seconds off. From 5 minutes on, people can't join or change anything" "Have it set itself: sudo timedatectl set-ntp true"; fi
    elif [ "$(timedatectl show -p NTPSynchronized --value 2>/dev/null)" = yes ]; then ok "The clock sets itself"
    else attention "Whether the clock is right couldn't be checked; it says $(date)" "If that's wrong: sudo timedatectl set-ntp true"; fi
}

look_at_backups() {
    local last age old without b failed
    last="$(backups | tail -n 1)" failed="$(told backup-failed)"
    [ -z "$failed" ] || wrong "The last try to back up, on $(day_of "${failed% *}"), failed$(say_word "${failed#* }")" "To try again, and see what is wrong: sudo $MOOSE backup"
    if [ -z "$last" ]; then
        wrong "There's no backup" "Make one: sudo $MOOSE backup"
        return
    fi
    age=$((($(date +%s) - $(made_at "$DIR/backups/$last")) / 3600))
    if is_to_come "$last"; then wrong "The last backup says it is from $(backup_time "$DIR/backups/$last"), a time still to come: this machine's clock is wrong, or was" "Once the clock is right (sudo timedatectl set-ntp true), make one: sudo $MOOSE backup"
    elif [ "$age" -gt 48 ] && ! { is_stopped && is_backed_up; }; then wrong "The last backup is $((age / 24)) days old, from $(backup_time "$DIR/backups/$last")" "Make one: sudo $MOOSE backup. It says why if it can't."
    else ok "The last backup is from $(backup_time "$DIR/backups/$last"). Kept on this machine: $(backups | wc -l)"; fi
    old="$(old_files 0 0 | sed -n 1p)"
    [ "$old" = 0 ] || ok "Backups hold $((old / 1024)) MB of files that members deleted since"
    without="$(for b in $(backups); do [ ! -f "$DIR/backups/$b/files-not-kept" ] || echo "$b"; done | wc -l)"
    [ "$without" = 0 ] || ok "To save room, $without older backup$(s_if "$without") hold$([ "$without" != 1 ] || printf s) no files of members, only the database"
    look_at_key
    look_at_copies
}

look_at_key() {
    local readable
    if is_whole_recipient; then
        ok "Backups are encrypted with the key $(say_key "$RECIPIENT")"
        readable="$(readable_backups)"
        [ "$readable" = 0 ] || attention "$readable older backup$(s_if "$readable") here $([ "$readable" = 1 ] && echo is || echo are) still readable" "To encrypt what is left: sudo $MOOSE backup"
    elif has_key; then wrong "The public half of the backup key, $RECIPIENT, is damaged, so no backups are made" "To make a new key: sudo $MOOSE backup-key new"
    else attention "Backups aren't encrypted: whoever gets a copy can read who is on this server and pretend to be it" "To encrypt them: sudo $MOOSE backup-key"; fi
}

disk_of_backups() { df -P "$DIR/backups" 2>/dev/null | awk 'NR == 2 { print $1 }'; }
are_away() { case "$(disk_of_backups)" in *:* | //*) return 0 ;; esac; return 1; }
# Where the backups are: on the server's own disk they go with it. The line
# the owner is given leaves a mark each time it has copied them.
look_at_copies() {
    local data here failed
    failed="$(told copy-failed)"
    if [ -n "$failed" ]; then
        attention "The last try to copy the backups to another machine, on $(day_of "${failed% *}"), failed$(say_copy_word "${failed#* }")" "To try again, and see what is wrong: sudo $MOOSE backup-copy now"
        return
    fi
    if [ -n "$(find "$DIR/backups/.copied" -mtime -3 2>/dev/null)" ]; then
        ok "They were last copied to another machine on $(date -u -r "$DIR/backups/.copied" '+%-d %b %Y at %H:%M UTC')"
        return
    fi
    if [ -e "$DIR/backups/.copied" ]; then
        attention "The backups haven't been copied to another machine since $(date -u -r "$DIR/backups/.copied" '+%-d %b %Y')" "See why: $(if [ -f "$COPIES/to" ]; then echo "sudo $MOOSE backup-copy now"; else echo "run the rsync command from sudo crontab -l yourself."; fi)"
        return
    fi
    ! are_away || { ok "They are kept on another machine's disk"; return; }
    here="$(disk_of_backups)"
    data="$(df -P "$(files_folder)" 2>/dev/null | awk 'NR == 2 { print $1 }')"
    if [ "$data" = "$here" ]; then
        attention "Every backup is on the same disk as the server. If that disk breaks, the server and all its backups are lost together"
    else
        attention "Every backup is on this machine. If it's lost, the server and all its backups are lost together"
    fi
    say_how_to_copy | sed 's/^/     /'
}

say_copy_word() { # say_copy_word <why a copy failed, in a word>
    case "$1" in
        unreachable) printf ", as that machine wasn't reached" ;;
        refused) printf ", as that machine didn't let this one in" ;;
        disk-full) printf ', as the disk there is full' ;;
        busy) printf ', as an earlier copy, a set-up of it or another command was under way for an hour' ;;
    esac
}

say_how_to_copy() {
    say "To copy them to another machine each night, one that root here can reach by SSH:"
    say "sudo $MOOSE backup-copy backup@nas.example.net:moose-backups"
}

look_at_settings() {
    local said
    if [ "$(stat -c %a "$DIR/.env")" != 600 ]; then attention "Others on this machine can read the server's secrets in $DIR/.env" "Close it: sudo chmod 600 $DIR/.env"; fi
    said="$(name_unknown_settings "$DIR")"
    [ -z "$said" ] || { ASIDE=$((ASIDE + $(printf '%s\n' "$said" | wc -l))); say "$said"; }
    if ! said="$(compose run --rm --no-deps -T moosed check-config 2>&1)"; then
        wrong "The settings can't work: $(printf '%s\n' "$said" | sed -n 's/^moosed: //p' | last_line)" "Change them with sudo $MOOSE set"
    fi
}

# logs: what a part of the server wrote.
logs() { # logs [-f] [<part>]
    local a follow part c
    need_tools
    need_server
    follow="" part=moosed
    for a in "$@"; do
        case "$a" in
            -f | --follow) follow=-f ;;
            server) part=moosed ;;
            database) part=postgres ;;
            calls) part=livekit ;;
            https) part=caddy ;;
            moosed | postgres | livekit | caddy | valkey | front) part="$a" ;;
            *) fail "There are logs of: server, calls, database, https. For example: sudo $MOOSE logs calls" ;;
        esac
    done
    c="$(container "$part")"
    [ -n "$c" ] || fail "Docker has no container for $part. To make it again: sudo $MOOSE start"
    trap - INT PIPE
    # shellcheck disable=SC2086 # $follow is one option or none
    if [ -t 1 ]; then docker logs --since 48h $follow "$c" 2>&1 | only_text; else docker logs --since 48h $follow "$c" 2>&1; fi
}

# ---- The accounts here ----

# Lists them, or changes one. Deleting asks for the name in full.
accounts() { # accounts [suspend | resume | delete <name> [--owner]]
    local what name owner="" c said status typed
    need_tools
    need_server
    what="${1:-list}" name="${2:-}"
    # An address on this server does too.
    name="${name%"@$(setting MOOSE_DOMAIN)"}"
    case "$what" in
        list) name="" ;;
        suspend | resume | delete) [ -n "$name" ] || fail "Whose account? For example: sudo $MOOSE accounts $what ada. The names: sudo $MOOSE accounts" ;;
        *) fail "What to do with an account is suspend, resume or delete. For example: sudo $MOOSE accounts suspend ada" ;;
    esac
    case "$what:${3:-}" in
        *:) ;;
        delete:--owner) owner=--owner ;;
        *) fail "There is no option ${3:-} here. For example: sudo $MOOSE accounts $what ada" ;;
    esac
    c="$(container moosed)"
    is_healthy "$c" || fail "The server isn't running, so its accounts can't be read or changed. Start it: sudo $MOOSE start"
    if [ "$what" = delete ]; then
        say "This deletes the account $name for good, with its sign-ins and saved lists. What"
        say "it wrote stays with the people it wrote to, and nobody can use the name again."
        say "It stays on the member list of communities it is in: remove or ban it there."
        typed="$(ask "To go on, type $name:")" || fail "This needs an answer typed at a terminal. Nothing was deleted."
        [ "$typed" = "$name" ] || fail "That isn't $name. Nothing was deleted."
    fi
    status=0
    # shellcheck disable=SC2086 # no name or option, no word
    said="$(docker exec "$c" moosed accounts "$what" ${name:+"$name"} $owner 2>&1)" || status=$?
    case "$status" in
        0) ;;
        3) fail "No account here is named $name. The names: sudo $MOOSE accounts" ;;
        4) fail "$name owns a community on this server, and without an owner nobody can manage it. Nothing was deleted. To delete the account all the same: sudo $MOOSE accounts delete $name --owner" ;;
        *) fail "The server didn't do that. $(printf '%s\n' "$said" | last_line)" ;;
    esac
    case "$what" in
        list) say "$said" ;;
        suspend)
            ok "$name is signed out and can't sign in here until: sudo $MOOSE accounts resume $name"
            say "It stays on the member list of communities it is in. For up to 2 hours an app"
            say "changed for that could still write there: removing or banning it ends that at once."
            ;;
        resume) ok "$name can sign in again" ;;
        delete) ok "The account $name is deleted. Backups made before still hold it" ;;
    esac
}

# ---- Taking it down ----

# Takes the server off this machine. Its data stays unless told otherwise
# and the domain is typed in full.
uninstall() { # uninstall [--delete-data]
    local domain typed v f
    [ ! -f "$DIR/.env" ] || alone_with_copies || fail "$COPIES_BUSY $SAFE"
    begin
    need_server
    domain="$(setting MOOSE_DOMAIN)"
    if [ "${1:-}" = --delete-data ]; then
        say "This deletes the server $domain for good: every account, message and file, its"
        say "settings, and the backups in $DIR/backups. It can't be undone."
        ! copies_on || say "Backups are no longer copied to $(copy_place) either. Those that are there stay."
        typed="$(ask "To go on, type $domain:")" || fail "This needs an answer typed at a terminal. Nothing was deleted."
        [ "$typed" = "$domain" ] || fail "That isn't $domain. Nothing was deleted."
    fi
    SAFE="Run the same command again to finish."
    doing "Stopping the server"
    compose down --remove-orphans >> "$LOG" 2>&1 || fail "Couldn't stop the server. $(last_line < "$LOG")"
    ! is_our_command "$COMMAND" || rm -f "$COMMAND"
    rm -f "$OWN_COMMAND"
    no_more_nightly
    ok "The server is stopped and no longer starts by itself"
    if [ "${1:-}" = --delete-data ]; then
        for v in moose_postgres moose_media moose_caddy_data moose_caddy_config; do
            docker volume inspect "$v" >/dev/null 2>&1 || { docker_is_up 20 || fail "Docker doesn't answer, so the data isn't deleted yet. $SAFE"; continue; }
            docker volume rm "$v" >> "$LOG" 2>&1 || fail "Docker didn't delete the volume $v. $(last_line < "$LOG") $SAFE"
        done
        docker images --format '{{.Repository}}:{{.Tag}}' | grep -e '^moose-backup:' -e '^moose-good:' -e '^moose-release:' \
            | xargs -r docker rmi >/dev/null 2>&1 || :
        # Only what this script made: the folder may hold other things.
        for f in backups backup.log start.log state good copies copies.new .copy-lock .tell-lock .wanted .minding .auto-update .seen asked .asked-backup .first .stopped .stopping .changing .restoring .held .newest-ran .loading .env.failed .env .age backup-recipient .shown page; do rm -rf "${DIR:?}/${f:?}"; done
        ok "Everything of $domain is deleted from this machine"
        return
    fi
    say ""
    say "Its data is still here: $DIR and Docker's volumes moose_postgres and"
    say "moose_media. To run it again: sudo sh $DIR/install.sh $domain"
    say "To delete everything for good: sudo sh $DIR/install.sh --uninstall --delete-data"
}

usage() {
    say "Usage: sudo sh install.sh chat.example.org    install a server at that domain"
    say "           --skip-dns-check                   although this machine can't reach it there"
    say ""
    say "Once installed:"
    use doctor "see how the server is doing, and what to mend"
    use update "back up, then update; goes back by itself if it fails"
    use "update --newest" "the same, after a rollback"
    use "update --releases" "the same, to change from an image you built to the"
    use "" "signed releases"
    use "auto-update on|off" "have new versions installed at night by themselves"
    use notice "send a test to the address that hears of trouble"
    use "rollback [<backup>]" "go back to the version before, keeping messages as they are"
    use backup "back up now (it also happens each night)"
    use "backup-copy <user>@<machine>:<folder>"
    use "" "copy each night's backup to another machine too"
    use "restore [latest | <backup> | <folder>]"
    use "" "put a backup's messages and accounts back, here or on"
    use "" "a new machine"
    use backup-key "have backups encrypted (check: try a key; new: another)"
    use "restored yes|no" "after putting a database in place by hand: whether what"
    use "" "was written later is missing from it"
    use "set [NAME=value]" "list or change settings"
    use "private [on | off]" "hide the server from anyone without its link"
    use "private link" "show that link (new-link: another one;"
    use "" "forget-old: end the one before)"
    use start "start it, after it or a part of it stopped"
    use stop "stop it until you start it again"
    use "logs [-f] [server | calls | database | https]"
    use "" "what it wrote in the last 2 days (-f: and go on)"
    use accounts "list the accounts on this server"
    use "accounts suspend|resume|delete <name>"
    use "" "shut one out, let it back in, or delete it for good"
    use uninstall "stop it and keep its data (--delete-data deletes it)"
}

use() { # use <command> [<what it does>]
    local before
    before="sudo $MOOSE"
    [ -n "$1" ] || before="$(printf '%s' "$before" | sed 's/./ /g')"
    if [ -n "${2:-}" ]; then printf '  %s %-19s %s\n' "$before" "$1" "$2" 2>/dev/null || :
    else say "  $before $1"; fi
}

# All in one function, called on the last line, so that a download cut
# off part way (curl ... | sh) runs nothing.
main() {
    local command
    # A key that comes in is read before nothing more does.
    case " $* " in *' --key-file - '*) BACKUP_KEY="$(keys_in)" ;; esac
    # What runs this script may have more to read than this script.
    exec < /dev/null
    # Nor does it stop where no one reads what it says.
    trap '' PIPE
    name_command
    command="${1:-help}"
    # Each minute, so before anything else is looked at.
    [ "${command#--}" != asked ] || { each_minute; exit 0; }
    is_handed_over || { say_shown; [ "$command" = doctor ] || ! is_undone || warn "$(undone_link)"; }
    [ "$#" = 0 ] || shift
    case "${command#--}" in
        help | -h) usage ;;
        update) update "$@" ;;
        rollback) rollback "$@" ;;
        backup) back_up "$@" ;;
        backup-key) backup_key "$@" ;;
        restore) restore "$@" ;;
        set) change_settings "$@" ;;
        restored) restored "$@" ;;
        notice) notice ;;
        auto-update) auto_update "$@" ;;
        backup-copy) backup_copy "$@" ;;
        private) private "$@" ;;
        start) start "$@" ;;
        stop) stop ;;
        doctor) doctor ;;
        logs) logs "$@" ;;
        accounts) accounts "$@" ;;
        uninstall) uninstall "$@" ;;
        *)
            [ "${1:-}" != --skip-dns-check ] || SKIP_DNS_CHECK=1
            install "$command"
            ;;
    esac
    exit 0
}

main "$@"
