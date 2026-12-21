#!/bin/sh
# Checks that install-test.sh stops before it changes anything on a machine
# that has a Moose server. Needs neither root nor Docker: a stand-in for
# docker shows a server and notes what it is asked to do.
set -eu
cd "$(dirname "$0")/.."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cat > "$work/docker" <<EOF
#!/bin/sh
echo "\$*" >> "$work/asked"
case "\$*" in
    "ps -a"*) [ "\$SERVER" != containers ] || echo 0123456789ab ;;
    "volume ls"*) [ "\$SERVER" != volumes ] || echo moose_postgres ;;
esac
EOF
printf '#!/bin/sh\nexit 1\n' > "$work/curl"
chmod +x "$work/docker" "$work/curl"

for server in containers volumes; do
    : > "$work/asked"
    if SERVER="$server" MOOSE_TEST_IMAGE=none PATH="$work:$PATH" sh scripts/install-test.sh > "$work/said" 2>&1; then
        echo "FAIL install-test.sh ran beside a server's $server"; exit 1
    fi
    if grep -v -e '^ps ' -e '^volume ls' "$work/asked"; then
        echo "FAIL beside a server's $server, install-test.sh asked Docker for the above"; exit 1
    fi
    grep -q 'has a Moose server' "$work/said" || { cat "$work/said"; echo "FAIL install-test.sh doesn't say why it stops"; exit 1; }
    echo "ok   install-test.sh stops beside a server's $server"
done
