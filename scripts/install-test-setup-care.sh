# What the parts about a server left to itself share: `.` it after
# install-test-setup.sh.

# The server runs signed releases, and MOOSE_RELEASE stands for the page they are on.
unset MOOSE_SOURCE MOOSE_IMAGE MOOSE_PULL
ready_to_release
release "$WORK/r1" 99.1.0 "$WORK/key" "$WORK/key"
export MOOSE_RELEASE="$WORK/r1"
# The page releases are on, for a server that names none: page/v<version>.
mkdir "$WORK/page" "$WORK/page-bin"
cat > "$WORK/page-bin/curl" <<EOF
#!/bin/sh
case "\$*" in *https://github.com/commvnist/Moose/releases/*) ;; *) exec "$(command -v curl)" "\$@" ;; esac
while [ "\$#" -gt 0 ]; do case "\$1" in -o) to="\$2"; shift ;; https://*) url="\$1" ;; esac; shift; done
at="\${url%/*}"
case "\$at" in */latest/download) at="\$(cat "$WORK/page/latest")" ;; *) at="\${at##*/}" ;; esac
[ ! -f "$WORK/page/\$at/\${url##*/}" ] || exec cp "$WORK/page/\$at/\${url##*/}" "\$to"
echo 'curl: (22) The requested URL returned error: 404' >&2
exit 22
EOF
chmod +x "$WORK/page-bin/curl"
offer() { ln -sfn "$1" "$WORK/page/v$2" && echo "v$2" > "$WORK/page/latest"; } # offer <release> <version>

does_here() { moose_here "$@" > "$WORK/out" 2>&1 < /dev/null || { cat "$WORK/out"; echo "FAIL moose $1"; exit 1; }; }
doctor_says() { moose_here doctor > "$WORK/out" 2>&1 < /dev/null || true; grep -q "$1" "$WORK/out" || { cat "$WORK/out"; return 1; }; } # doctor_says <pattern>
of_env() { sed -n "s/^MOOSE_$1=//p" "${2:-$WORK/stack}/.env"; } # of_env <setting without MOOSE_> [<folder>]
docker="$(command -v docker)"
mkdir "$WORK/stand-in"

echo "127.0.0.1 $DOMAIN" >> /etc/hosts
# What the server is told for its owner, as its container has it.
told() { docker exec moose-moosed-1 cat /var/lib/moose/host/state | sed -n "s/^$1: //p"; } # told <name>
# What it can ask the machine for, as whoever took over its program would try.
in_asked() { docker exec moose-moosed-1 sh -c "cd /var/lib/moose/asked && $1" >/dev/null 2>&1; }
fails_here() { if moose_here "$@" > "$WORK/out" 2>&1 < /dev/null; then cat "$WORK/out"; echo "FAIL moose $1 should have failed"; exit 1; fi; }
# Whoever took over the server's program runs a file it can ask in, so that it can't be written to.
keeps_running() {
    in_asked "cat /bin/sleep > $1 && chmod 700 $1" && docker exec -d moose-moosed-1 "/var/lib/moose/asked/$1" 900 && sleep 1
    if (: > "$WORK/stack/asked/$1") 2>/dev/null; then echo "FAIL $1 can be written to while it runs"; exit 1; fi
}
in_files() { docker exec moose-moosed-1 sh -c "echo '$2' > /var/lib/moose/media/$1"; } # in_files <name> <what is in it>
