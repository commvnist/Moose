#!/bin/sh
# Runs the checks a change must pass, the same ones CI runs on every push
# and release.sh on the commit it releases.
#
#   scripts/check.sh [rust | web | desktop | android | install | advisories]...
#
# Without a name it runs them all, one after another, and stops at the first
# that fails. Needs what README.md, "Build and test from source" lists, for
# the checks named; Node 24 runs all of them. A database, a Valkey and the
# call server are started or fetched with Docker unless the MOOSE_TEST_
# variables name them.
set -eu
cd "$(dirname "$0")/.."
export PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
all="rust web desktop android install advisories"
for name in "$@"; do
    case " $all " in *" $name "*) ;; *) echo "There's no check $name, only: $all" >&2; exit 1 ;; esac
done
[ "$#" -gt 0 ] || set -- $all

# The install test takes any container named after Moose for a server's.
case " $* " in *" install "*)
    left="$(docker ps -a --format '{{.Names}}' | grep -x -e moose-test-db -e moose-test-valkey | tr '\n' ' ' || :)"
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

# PostgreSQL and Valkey, for the checks that need them. Those started here are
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
    docker rm -f moose-test-db moose-test-valkey >/dev/null 2>&1 || :
    started=""
    unset MOOSE_TEST_DATABASE_URL MOOSE_TEST_VALKEY_URL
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

# The engine is built for the web app by the version Cargo.lock pins.
wasm_bindgen() {
    want="$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' Cargo.lock)"
    [ "$(wasm-bindgen --version 2>/dev/null)" = "wasm-bindgen $want" ] \
        || cargo install --locked wasm-bindgen-cli --version "$want"
}

rust() {
    livekit
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo clippy -p moose-wasm --target wasm32-unknown-unknown --locked -- -D warnings
    cargo test --workspace --locked
}

web() {
    livekit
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
    if [ -n "${DISPLAY:-}" ]; then npm test; else xvfb-run -a npm test; fi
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
    [ -n "${MOOSE_TEST_IMAGE:-}" ] || cargo build --release --locked -p moose-server
    if [ "$(id -u)" = 0 ]; then sh scripts/install-test.sh
    else sudo env "PATH=$PATH" "HOME=$HOME" "MOOSE_TEST_IMAGE=${MOOSE_TEST_IMAGE:-}" sh scripts/install-test.sh; fi
}

# Known vulnerabilities in what the project is built from (deny.toml,
# scripts/npm-audit.mjs). The answer changes with the day, not only the code.
advisories() {
    deny=0.21.0
    [ "$(cargo deny --version 2>/dev/null)" = "cargo-deny $deny" ] || cargo install --locked cargo-deny --version "$deny"
    cargo deny --locked check advisories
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
