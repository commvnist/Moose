#!/bin/sh
# Runs the checks a change must pass, the same ones release.sh runs on the
# commit it releases.
#
#   scripts/check.sh [rust | fuzz | web | desktop | android | install | advisories | borders]...
#
# Without a name it runs them all, one after another, and stops at the first
# that fails; `borders`, the first part of `rust`, is for running by itself.
# Needs what README.md, "Build and test from source" lists, for the checks
# named; Node 24 runs all of them. A database and the
# call server are started or fetched with Docker unless the MOOSE_TEST_
# variables name them.
set -eu
cd "$(dirname "$0")/.."
export PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
all="rust fuzz web desktop android install advisories"
for name in "$@"; do
    case " $all borders " in *" $name "*) ;; *) echo "There's no check $name, only: $all borders" >&2; exit 1 ;; esac
done
[ "$#" -gt 0 ] || set -- $all

# The install test takes any container named after Moose for a server's.
case " $* " in *" install "*)
    left="$(docker ps -a --format '{{.Names}}' | grep -x -e moose-test-db | tr '\n' ' ' || :)"
    [ -z "$left" ] || { echo "The install check needs the test databases gone: ${left% }. Remove them first: docker rm -f $left" >&2; exit 1; } ;;
esac

now=""
started=""
finish() {
    status=$?
    stop_databases
    [ "$status" = 0 ] || echo "check.sh: ${now:-setting up} failed" >&2
}
trap finish EXIT

# PostgreSQL, for the checks that need them. Those started here are
# removed again, also before the install test, which wants no container named
# after Moose.
databases() {
    [ -z "${MOOSE_TEST_DATABASE_URL:-}" ] || return 0
    docker inspect moose-test-db >/dev/null 2>&1 || started=1
    said="$(sh scripts/test-db.sh)"
    eval "$said"
}
stop_databases() {
    [ -n "$started" ] || return 0
    docker rm -f moose-test-db >/dev/null 2>&1 || :
    started=""
    unset MOOSE_TEST_DATABASE_URL
}

# The LiveKit server the deployment runs, for the call tests.
livekit() {
    [ -z "${MOOSE_TEST_LIVEKIT:-}" ] || return 0
    image="$(sed -n 's|^ *image: *\(livekit/livekit-server:.*\)$|\1|p' deploy/compose.yaml)"
    MOOSE_TEST_LIVEKIT="$PWD/target/livekit-server-${image##*:}"
    export MOOSE_TEST_LIVEKIT
    [ ! -x "$MOOSE_TEST_LIVEKIT" ] || return 0
    mkdir -p target
    docker pull -q "$image"
    id="$(docker create "$image")"
    docker cp "$id:/livekit-server" "$MOOSE_TEST_LIVEKIT"
    docker rm "$id" >/dev/null
}

# The Caddy the deployment runs, for the tests of private mode.
caddy() {
    [ -z "${MOOSE_TEST_CADDY:-}" ] || return 0
    image="$(sed -n 's|^ *image: *\(caddy:.*\)$|\1|p' deploy/compose.yaml)"
    MOOSE_TEST_CADDY="$PWD/target/caddy-${image##*:}"
    export MOOSE_TEST_CADDY
    [ ! -x "$MOOSE_TEST_CADDY" ] || return 0
    mkdir -p target
    docker pull -q "$image"
    id="$(docker create "$image")"
    docker cp "$id:/usr/bin/caddy" "$MOOSE_TEST_CADDY"
    docker rm "$id" >/dev/null
}

# The engine is built for the web app by the version Cargo.lock pins.
wasm_bindgen() {
    want="$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' Cargo.lock)"
    [ "$(wasm-bindgen --version 2>/dev/null)" = "wasm-bindgen $want" ] \
        || cargo install --locked wasm-bindgen-cli --version "$want"
}

# The rules on what may use what, and on what is saved: quick, and nothing to build.
borders() {
    node scripts/server-dependencies.mjs
    node scripts/crate-dependencies.mjs
    node scripts/log-no-openmls.mjs
    node scripts/table-writers.mjs
    node scripts/engine-borders.mjs
    node scripts/host-borders.mjs
    node scripts/client-state.mjs
    node scripts/reader-cases.mjs --check
    node --test scripts/check-scripts.test.mjs scripts/release.test.mjs scripts/same-apps.test.mjs
}

rust() {
    borders
    livekit
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo clippy -p moose-wasm --target wasm32-unknown-unknown --locked -- -D warnings
    node scripts/rust-tests.mjs
}

web() {
    livekit
    caddy
    wasm_bindgen
    (cd sdk/bot && npm test)
    cargo build --locked -p moose-server -p moose-bot
    cd web
    npm ci --ignore-scripts
    npx playwright install ${CI:+--with-deps} chromium
    npm run build
    npm test
}

desktop() {
    wasm_bindgen
    cargo build --locked -p moose-server
    (cd web && npm ci --ignore-scripts && npm run build)
    cd desktop
    npm ci --ignore-scripts
    node node_modules/electron/install.js
    npm run web
    npx tsc -p .
    if [ -n "${DISPLAY:-}" ]; then npm test; else npm run test:xvfb; fi
}

android() {
    wasm_bindgen
    (cd web && npm ci --ignore-scripts)
    cd android
    npm ci --ignore-scripts
    npm run web
    npx cap sync android
    cd native
    # And a release build, shrunk as the one people get, with a key for this alone.
    key="$(mktemp -d)"
    trap 'rm -rf "$key"' EXIT
    keytool -genkeypair -keystore "$key/key.p12" -storetype PKCS12 -alias moose -keyalg RSA -validity 1 \
        -dname CN=check -storepass throwaway
    MOOSE_ANDROID_KEY="$key/key.p12" MOOSE_ANDROID_KEY_PASSWORD=throwaway MOOSE_ANDROID_OWN_KEY=1 \
        ./gradlew --no-daemon testDebugUnitTest assembleDebug assembleRelease
}

install() {
    sh scripts/install-test-refusal.sh
    sh scripts/install-test-nights.sh
    [ -n "${MOOSE_TEST_IMAGE:-}" ] || cargo build --release --locked -p moose-server
    if [ "$(id -u)" = 0 ]; then sh scripts/install-test.sh
    else sudo env "PATH=$PATH" "HOME=$HOME" "MOOSE_TEST_IMAGE=${MOOSE_TEST_IMAGE:-}" sh scripts/install-test.sh; fi
}

# Changed input for everything that reads what others send (fuzz/), each target
# for as long as fuzz/targets says, or for MOOSE_FUZZ_SECONDS. An input that
# breaks one is a weakness until it is fixed: it stays in target/fuzz/found, and
# where the output is for others to read (CI), only the target is named. Keys are
# made anew in each run, so a longer run finds it again, not the same one.
fuzz() {
    want=0.13.2
    case "${MOOSE_FUZZ_SECONDS=}" in *[!0-9]*) MOOSE_FUZZ_SECONDS=0 ;; esac
    [ -z "$MOOSE_FUZZ_SECONDS" ] || { [ "$MOOSE_FUZZ_SECONDS" -ge 1 ] && [ "$MOOSE_FUZZ_SECONDS" -le 600 ]; } || { echo "MOOSE_FUZZ_SECONDS is 1 to 600" >&2; exit 1; }
    # Fuzzed with what ships: a crate both name has a version the root's has.
    crates() { awk '$1 == "name" { name = $3 } $1 == "version" && name { print name, $3 }' "$1"; }
    mkdir -p target/fuzz
    crates Cargo.lock > target/fuzz/shipped
    other="$(crates fuzz/Cargo.lock | awk 'NR == FNR { has[$1]; pair[$0]; next } ($1 in has) && !($0 in pair)' target/fuzz/shipped -)"
    [ -z "$other" ] || { echo "fuzz/Cargo.lock holds other versions than Cargo.lock; fuzz/Cargo.toml says how to update it:" "$other" >&2; exit 1; }
    cargo metadata -q --locked --manifest-path fuzz/Cargo.toml --format-version 1 >/dev/null
    [ "$(cargo fuzz --version 2>/dev/null)" = "cargo-fuzz $want" ] || cargo install --locked cargo-fuzz --version "$want"
    host="$(rustc -vV | sed -n 's/^host: //p')"
    # Without a sanitizer, a stable compiler builds it.
    cargo fuzz build --sanitizer none --no-cfg-fuzzing --target "$host" --target-dir "$PWD/target/fuzz/build"
    built="target/fuzz/build/$host/release"
    rm -rf target/fuzz/corpus target/fuzz/log target/fuzz/found
    mkdir -p target/fuzz/found target/fuzz/log
    failed=""
    running=""
    collect() {
        for one in $running; do wait "${one#*:}" || failed="$failed ${one%%:*}"; done
        running=""
    }
    grep -v '^#' fuzz/targets > target/fuzz/list
    while read -r target longest seconds; do
        mkdir -p "target/fuzz/corpus/$target"
        # It runs every seed first, and writes only to the first folder.
        "$built/$target" -max_total_time="${MOOSE_FUZZ_SECONDS:-$seconds}" -timeout=10 -rss_limit_mb=2048 \
            -max_len="$longest" -artifact_prefix="target/fuzz/found/$target-" \
            "target/fuzz/corpus/$target" "fuzz/seeds/$target" > "target/fuzz/log/$target" 2>&1 &
        running="$running $target:$!"
        set -- $running
        [ "$#" -lt 4 ] || collect
    done < target/fuzz/list
    collect
    rm -rf target/fuzz/corpus
    if [ -n "$failed" ]; then
        for target in $failed; do
            echo "check.sh: the fuzz target $target failed" >&2
            [ -z "${CI:-}" ] || { echo "Run it on your own machine for longer: MOOSE_FUZZ_SECONDS=300 scripts/check.sh fuzz" >&2; continue; }
            tail -n 40 "target/fuzz/log/$target" >&2
            for input in target/fuzz/found/"$target"-*; do [ ! -e "$input" ] || echo "Again: $built/$target $input" >&2; done
        done
        exit 1
    fi
    # Several gigabytes, which only a failure needs again.
    rm -rf target/fuzz/build
}

# Known vulnerabilities in what the project is built from (deny.toml,
# scripts/npm-audit.mjs). The answer changes with the day, not only the code.
advisories() {
    deny=0.21.0
    [ "$(cargo deny --version 2>/dev/null)" = "cargo-deny $deny" ] || cargo install --locked cargo-deny --version "$deny"
    cargo deny --locked check advisories
    cargo deny --locked --manifest-path fuzz/Cargo.toml --config deny.toml check advisories
    node scripts/npm-audit.mjs web desktop android
}

for now in "$@"; do
    echo "check.sh: $now"
    case "$now" in
        rust | web | desktop) databases ;;
        install) stop_databases ;;
    esac
    # In a process of its own, for the folders it goes to.
    ("$now")
done
echo "check.sh: passed $*"
