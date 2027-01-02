#!/bin/sh
# A part of install-test.sh, on its own or among the others: signed
# releases, a server held at one, removing it, and a first install from one.
set -eu
cd "$(dirname "$0")/.."

. scripts/install-test-setup.sh

has_server
does_here update
broken_image
unset MOOSE_IMAGE
# A key from before; what it encrypts comes later.
gets_key
rm -rf "$WORK/stack/backup-recipient" "$WORK/stack/.age" "$WORK"/stack/backups/*Z

ready_to_release
ssh-keygen -q -t ed25519 -N '' -C test -f "$WORK/new-key"
release "$WORK/r1" 99.0.0 "$WORK/key" "$WORK/key"
release "$WORK/r2" 99.1.0 "$WORK/key" "$WORK/key"
release "$WORK/r3" 99.2.0 "$WORK/key" "$WORK/key" "$WORK/new-key"
release "$WORK/r4" 99.3.0 "$WORK/new-key" "$WORK/new-key"
release "$WORK/old" 98.0.0 "$WORK/key" "$WORK/key"
# As a release is once a second key has to sign.
sign_second() { # sign_second <folder> <key>
    cp "$1/SHA256SUMS" "$WORK/to-sign"
    rm -f "$WORK/to-sign.sig"
    ssh-keygen -Y sign -q -f "$2" -n moose-release "$WORK/to-sign" 2>/dev/null
    cp "$WORK/to-sign.sig" "$1/SHA256SUMS.sig2"
}
takes_two() { # takes_two <folder>: whether a script that wants both keys takes it
    sed -e '/^main "\$@"$/d' -e 's/^# Needed: 1$/# Needed: 2/' "$WORK/r3/install.sh" > "$WORK/two.sh"
    (MOOSE_DIR="$WORK/two" MOOSE_RELEASE="$1" && export MOOSE_DIR MOOSE_RELEASE && mkdir -p "$WORK/two" && . "$WORK/two.sh" && get_release newest) > "$WORK/outs" 2>&1
}
cp -r "$WORK/r2" "$WORK/by-two" && sign_second "$WORK/by-two" "$WORK/new-key"
cp -r "$WORK/r2" "$WORK/by-one-twice" && sign_second "$WORK/by-one-twice" "$WORK/key"
check "where two keys are needed, one signature is not enough, nor one key twice" "takes_two '$WORK/by-two' && ! takes_two '$WORK/r2' && ! takes_two '$WORK/by-one-twice' && grep -q 'signed twice by one key' '$WORK/outs'"
cp -r "$WORK/r2" "$WORK/bad-script" && sed -i "2i touch '$WORK/ran'" "$WORK/bad-script/install.sh"
cp -r "$WORK/r2" "$WORK/bad-image" && cp "$WORK/r1/moose-image-linux-amd64.tar.gz" "$WORK/bad-image"
cp -r "$WORK/r2" "$WORK/grown" && echo '# more' >> "$WORK/grown/install.sh"
all_as_it_was() { (cd "$WORK/stack" && sha256sum .env compose.yaml Caddyfile livekit.yaml install.sh .newest-ran && docker compose ps -aq); docker images -q moose-release; }
refused() { # refused <what> <why> <folder> [<argument of update>]
    all_as_it_was > "$WORK/was"
    if signed "$3" update ${4:+"$4"} > "$WORK/outs" 2>&1; then echo "FAIL $1 accepted"; exit 1; fi
    check "$1 is refused with nothing changed" "grep -q \"$2\" '$WORK/outs' && grep -q 'Nothing was changed, and your server runs on' '$WORK/outs' && [ ! -e '$WORK/ran' ] && all_as_it_was | cmp -s - '$WORK/was'"
}
# Checking a release by hand, against a checkout that trusts this test's key.
mkdir -p "$WORK/checkout/scripts" "$WORK/checkout/deploy" "$WORK/files"
cp scripts/verify-release.sh scripts/release-lib.sh "$WORK/checkout/scripts"
cp RELEASES "$WORK/checkout"
echo "# Needed: 1
releases@moose namespaces=\"git,moose-release\" $(cut -d ' ' -f 1,2 "$WORK/key.pub")" > "$WORK/checkout/deploy/release-signers"
verifies() { # verifies <version> <file besides those of every release>...
    rm -rf "$WORK/files" && mkdir "$WORK/files"
    printf 'Moose v%s\ncommit 0\n' "$1" > "$WORK/files/RELEASE"
    shift
    (cd "$WORK/files" && touch moosed-linux-amd64 moose-bot-linux-amd64 moose-web.tar.gz moose-image-linux-amd64.tar.gz install.sh compose.yaml Caddyfile livekit.yaml after-restore.sql "$@" && sums="$(sha256sum -- *)" && printf '%s\n' "$sums" > SHA256SUMS)
    ssh-keygen -Y sign -q -f "$WORK/key" -n moose-release "$WORK/files/SHA256SUMS" 2>/dev/null
    sh "$WORK/checkout/scripts/verify-release.sh" "$WORK/files" > "$WORK/outs" 2>&1
}
check "a release that lacks any of its files is refused" "verifies 1.0.0 moose-web.files moose-web.headers moose-age.tar.gz && ! verifies 1.0.0 moose-web.headers moose-age.tar.gz && grep -q \"doesn't list moose-web.files\" '$WORK/outs' && ! verifies 1.0.0 moose-web.files moose-web.headers && grep -q \"doesn't list moose-age\" '$WORK/outs'"
refused "a release for a server with an image of its owner's" "moose update --releases" "$WORK/r1"
(script="$WORK/r1/install.sh"; does "$WORK/r1" update --releases) || exit 1
check "a server goes over to signed releases when told to" "runs_version 99.0.0 && grep -qx MOOSE_IMAGE=moose-release:99.0.0 '$WORK/stack/.env' && curl -fsSk https://$DOMAIN/healthz >/dev/null"
refused "a changed install script" "install.sh from .* isn't the file that was signed" "$WORK/bad-script"
refused "a changed image" "moose-image-linux-amd64.tar.gz from .* isn't the file that was signed" "$WORK/bad-image"
docker run -d --rm --name moose-test-port -p 127.0.0.1:8099:80 -v "$WORK:/srv:ro" "$CADDY" caddy file-server --root /srv --listen :80 >/dev/null
curl -fsS --retry 20 --retry-delay 1 --retry-connrefused --retry-all-errors http://127.0.0.1:8099/grown/RELEASE >/dev/null
refused "a changed script that is longer, from a web page" "install.sh from .* isn't the file that was signed" http://127.0.0.1:8099/grown
docker rm -f moose-test-port >/dev/null
refused "a release signed with another key" "isn't signed with a key this server trusts" "$WORK/r4"
refused "an older release" "98.0.0, which is older than 99.0.0" "$WORK/old"
mkdir "$WORK/bin" && printf '#!/bin/sh\necho "unknown option -- Y" >&2\nexit 1\n' > "$WORK/bin/ssh-keygen" && chmod +x "$WORK/bin/ssh-keygen"
(PATH="$WORK/bin:$PATH"; refused "a release where ssh-keygen can't check it" "it takes OpenSSH 8.1 or later" "$WORK/r2") || exit 1
# What a power cut leaves of an image that Docker had just taken in.
printf 'FROM %s\nUSER 0\nRUN : > /usr/local/bin/moosed\nUSER 10001\n' "$IMAGE" | docker build --quiet -t moose-release:99.1.0 - > /dev/null
left="$(docker create moose-release:99.1.0 version)"
does "$WORK/r2" update
check "an image that is here without its programs is loaded anew" "runs_version 99.1.0"
check "with what was left of it, or Docker would take the broken files again" "! docker inspect '$left' > /dev/null 2>&1"
check "an update takes the next signed release, with its script" "runs_version 99.1.0 && cmp -s '$WORK/r2/install.sh' '$WORK/stack/install.sh' && [ \"\$(docker images --format '{{.Tag}}' moose-release)\" = 99.1.0 ]"
does "$WORK/r2" backup
cp -a "$(newest)" "$WORK/not-held"
does "$WORK/r2" rollback
check "a rollback goes back a release" "runs_version 99.0.0"

# Held at a version whose image has no age: backups go on being encrypted, and
# one of them sets the server up on a machine that has nothing of it but the
# images. There the script that was downloaded hands over to a newer one, with
# the key. Nobody is there to ask.
cp "$WORK/recipient" "$WORK/stack/backup-recipient"
note "while held"
unattended() { # unattended <folder> <command>...
    from="$1"
    shift
    env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$from" MOOSE_DIR="$WORK/stack" setsid -w sh "${script:-$WORK/stack/install.sh}" "$@" > "$WORK/outs" 2>&1 < "${stdin:-/dev/null}" || { cat "$WORK/outs"; exit 1; }
}
rm -rf "$WORK/stack/.age"
unattended "$WORK/r2" backup --nightly
sealed="$(newest)"
check "a held server's backup is encrypted, with age from the release of its script" "runs_version 99.0.0 && [ -s '$sealed/postgres.dump.age' ] && [ ! -e '$sealed/postgres.dump' ] && [ -s '$sealed/.held' ]"
unattended "$WORK/r2" rollback "$(basename "$sealed")" --with-data --yes --key-file "$WORK/keyfile"
check "a rollback with the data of then takes the key" "runs_version 99.0.0 && [ \"\$(of_note)\" = 'while held' ]"
cp -a "$sealed" "$WORK/held"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
rm -rf "$WORK/stack" "$WORK/enough"
# Nothing encrypts .held and version: whoever can write into the folder may add
# them. The settings say that it wasn't held.
printf '1 Jan 2026\nMOOSE_IMAGE=moose-release:99.0.0\nrelease\n' > "$WORK/not-held/.held"
echo 99.0.0 > "$WORK/not-held/version"
(script="$WORK/r2/install.sh"; unattended "$WORK/r2" restore "$WORK/not-held" --yes --skip-dns-check)
check "a backup that wasn't held gets the newest version, whatever is put beside it" "runs_version 99.1.0 && [ ! -e '$WORK/stack/.held' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
rm -rf "$WORK/stack" "$WORK/not-held"
# A line that isn't what the server followed, which would end in its settings.
sed -i '2s/.*/COMPOSE_FILE=elsewhere.yaml/' "$WORK/held/.held"
# What a release runs from is signed, wherever the backup was meanwhile.
cp -a "$WORK/held" "$WORK/held-other"
echo '# another' >> "$WORK/held-other/compose.yaml"
(cd "$WORK/held-other" && sed -i '/ compose\.yaml$/d' SHA256SUMS && sha256sum compose.yaml >> SHA256SUMS)
if env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$WORK/r3" MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/r3/install.sh" restore "$WORK/held-other" --yes --skip-dns-check --key-file "$WORK/keyfile" > "$WORK/outs" 2>&1 < /dev/null; then echo "FAIL a server was set up from files that aren't the release's"; exit 1; fi
check "a held version's files come from its signed release, not from the backup" "grep -q ', not 99\.0\.0, so it wasn.t used' '$WORK/outs' && [ ! -e '$WORK/stack/.env' ]"
rm -rf "$WORK/held-other"
( while [ -d "$WORK" ] && [ ! -e "$WORK/enough" ]; do ps -eo args 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; cat /proc/[0-9]*/environ 2>/dev/null | grep -a '[A]GE-SECRET-KEY-PQ-1[0-9A-Z]' || :; done > "$WORK/names" ) &
watching=$!
# The power goes as that script has just got the key. The same again goes on.
env -u MOOSE_SOURCE -u MOOSE_PULL MOOSE_RELEASE="$WORK/r3" MOOSE_DIR="$WORK/stack" setsid sh "$WORK/r2/install.sh" restore "$WORK/held" --yes --skip-dns-check --key-file "$WORK/keyfile" > "$WORK/outs" 2>&1 < /dev/null &
cut=$! i=0
until [ -p "$WORK/stack/next/.key" ]; do i=$((i + 1)); [ "$i" -lt 600 ] || { cat "$WORK/outs"; echo "FAIL no key was handed on"; exit 1; }; sleep 0.1; done
kill -KILL "-$cut"
wait "$cut" 2>/dev/null || :
[ -p "$WORK/stack/next/.key" ]
(script="$WORK/r2/install.sh" stdin="$WORK/keyfile"; unattended "$WORK/r3" restore "$WORK/held" --yes --skip-dns-check --key-file -) || { echo "FAIL a restore that was cut off doesn't go on"; exit 1; }
touch "$WORK/enough" && wait "$watching"
check "an encrypted backup of a held server sets it up on a new machine" "runs_version 99.0.0 && [ \"\$(of_note)\" = 'while held' ] && cmp -s '$WORK/r3/install.sh' '$WORK/stack/install.sh' && [ -s '$WORK/stack/.held' ] && curl -fsSk https://$DOMAIN/healthz >/dev/null"
check "the key showed in no process, output or file there" "[ ! -s '$WORK/names' ] && ! grep -rqaF '$key' '$WORK/stack' '$WORK/outs'"
check "what a held server followed is taken from a backup only as such" "[ \"\$(sed -n '2p;3p' '$WORK/stack/.held' | tr '\n' ,)\" = ,release, ]"
check "it says that strangers can see it" "grep -q 'Strangers can see this server' '$WORK/outs' && grep -q 'sudo .* private on' '$WORK/outs'"
check "backups go on being encrypted with it" "cmp -s '$WORK/recipient' '$WORK/stack/backup-recipient'"
(export MOOSE_IMAGE="$IMAGE"; refused "an unchecked image after a rollback" "moose update --newest" "$WORK/r2") || exit 1
(export MOOSE_IMAGE=moose:test-broken; does "$WORK/r2" start; does "$WORK/r2" set MOOSE_BOTS=yes) || exit 1
check "an image in the environment changes nothing for the other commands" "runs_version 99.0.0 && ! grep -q test-broken '$WORK/stack/.env'"
refused "going on to an older release than ran before the rollback" "99.0.0, which is older than 99.1.0" "$WORK/r1" --newest
# From a page, by a network that breaks off after each 5 MB.
docker rmi moose-release:99.1.0 > /dev/null 2>&1 || true
docker run -d --rm --name moose-test-port -p 127.0.0.1:8099:80 -v "$WORK:/srv:ro" "$CADDY" caddy file-server --root /srv --listen :80 > /dev/null
curl -fsS --retry 20 --retry-delay 1 --retry-connrefused --retry-all-errors http://127.0.0.1:8099/r2/RELEASE > /dev/null
mkdir "$WORK/breaks"
cat > "$WORK/breaks/curl" <<EOF
#!/bin/sh
case "\$*" in *moose-image*) ;; *) exec $(command -v curl) "\$@" ;; esac
echo x >> "$WORK/broke-off"
for a in "\$@"; do [ "\$last" != -o ] || to="\$a"; case "\$a" in http*) from="\$a" ;; esac; last="\$a"; done
had="\$(stat -c %s "\$to" 2>/dev/null || echo 0)"
$(command -v curl) -fsS -r "\$had-\$((had + 4999999))" "\$from" >> "\$to" || exit
[ "\$(stat -c %s "\$to")" = "$(stat -c %s "$WORK/r2/moose-image-linux-amd64.tar.gz")" ] || { echo "curl: (18) transfer closed with bytes remaining to read" >&2; exit 18; }
EOF
chmod +x "$WORK/breaks/curl"
(PATH="$WORK/breaks:$PATH"; does http://127.0.0.1:8099/r2 update --newest) || exit 1
docker rm -f moose-test-port > /dev/null
check "update --newest takes the signed release again, though the network breaks off" "runs_version 99.1.0 && [ \"\$(grep -c x '$WORK/broke-off')\" -gt 2 ]"
as_listed() { # as_listed [<option of curl>]: whether each file is sent as a release's lists say
    while read -r sum path; do
        [ "$(curl -sSk "$@" "https://$DOMAIN/$path" | sha256sum | cut -d ' ' -f 1)" = "$sum" ] || { echo "$path is sent with other bytes"; return 1; }
    done < "$WORK/moose-web.files"
    # The page is what answers at any other path too.
    sed -n 's|^/ |/invite |p' "$WORK/moose-web.headers" | cat "$WORK/moose-web.headers" - | while read -r path name value; do
        got="$(curl -sSk "$@" -o /dev/null -D - "https://$DOMAIN$path" | tr -d '\r' | sed -n "s/^$name //p")"
        [ "$got" = "$value" ] || { echo "$path is sent with $name $got, not $value"; exit 1; }
    done
}
check "a server sends the web app as its release lists it" "[ \"\$(grep -c . '$WORK/moose-web.files')\" = 15 ] && as_listed && as_listed --compressed"
check "a browser is sent the Brotli copy" "curl -sSk -H 'Accept-Encoding: gzip, deflate, br, zstd' https://$DOMAIN/assets/a-1.js | cmp -s - '$WORK/app/assets/a-1.js.br'"
docker images --format '{{.Repository}}:{{.Tag}}' moose-backup | xargs docker rmi >/dev/null
does "$WORK/r1" rollback "$(basename "$(dirname "$(grep -lx 99.0.0 "$WORK"/stack/backups/*Z/version | tail -n 1)")")"
check "a rollback whose image is gone takes it from its release" "runs_version 99.0.0 && grep -q 'Downloaded the server 99.0.0' '$WORK/outs'"

# The release key replaced: by a release the old one signed, or by hand.
(script="$WORK/r4/install.sh"; does "$WORK/r4" update) || exit 1
check "a held server stays on its version, and gets the script it was run with" "runs_version 99.0.0 && cmp -s '$WORK/r4/install.sh' '$WORK/stack/install.sh'"
(script="$WORK/r2/install.sh"; does "$WORK/r3" update --newest) || exit 1
check "a release the old key signed brings the new key" "runs_version 99.2.0 && cmp -s '$WORK/r3/install.sh' '$WORK/stack/install.sh'"
does "$WORK/r4" update
check "a release the new key signed is taken then" "runs_version 99.3.0"

# Uninstalling keeps the data unless told otherwise at a terminal. In a
# session of its own it has none, also when this test was started at one.
if MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/stack/install.sh" uninstall --delete-data > "$WORK/out9" 2>&1 < /dev/null; then
    echo "FAIL data deleted without an answer"; exit 1
fi
moose_here accounts > "$WORK/outa" 2>&1 || { cat "$WORK/outa"; exit 1; }
check "the accounts are listed" "grep -q 'last used' '$WORK/outa'"
if moose_here accounts suspend nobody > "$WORK/outa" 2>&1; then echo "FAIL an account that isn't there was suspended"; exit 1; fi
check "an account that isn't there is said" "grep -q 'No account here is named nobody' '$WORK/outa'"
if MOOSE_DIR="$WORK/stack" setsid -w sh "$WORK/stack/install.sh" accounts delete nobody > "$WORK/outa" 2>&1 < /dev/null; then
    echo "FAIL an account deleted without an answer"; exit 1
fi
check "deleting an account needs an answer at a terminal" "grep -q 'needs an answer typed at a terminal' '$WORK/outa'"
check "deleting the data needs an answer at a terminal" "grep -q 'needs an answer typed at a terminal' '$WORK/out9'"
MOOSE_DIR="$WORK/stack" sh "$WORK/stack/install.sh" uninstall > "$WORK/out9b" 2>&1 || { cat "$WORK/out9b"; exit 1; }
check "uninstall stops the server and keeps its data" "[ -z \"\$(docker ps -aq --filter label=com.docker.compose.project=moose)\" ] && docker volume inspect moose_postgres moose_media >/dev/null && [ -s '$WORK/stack/.env' ]"
if MOOSE_DIR="$WORK/none" sh deploy/install.sh "$DOMAIN" > "$WORK/out9c" 2>&1; then
    echo "FAIL an install over another server's data accepted"; exit 1
fi
check "an install over another server's data is refused" "grep -q \"still holds a server's data\" '$WORK/out9c'"

# A first install from a signed release.
clear_server
if (script="$WORK/r1/install.sh"; signed "$WORK/bad-script" "$DOMAIN") > "$WORK/outs" 2>&1; then echo "FAIL a changed script installed"; exit 1; fi
check "a changed release isn't installed" "grep -q \"isn't the file that was signed\" '$WORK/outs' && [ ! -e '$WORK/stack' ] && [ ! -e '$WORK/ran' ]"
(script="$WORK/r1/install.sh"; does "$WORK/r2" "$DOMAIN") || exit 1
check "a server is installed from a signed release" "runs_version 99.1.0 && grep -Eq 'https://$DOMAIN/claim#[a-z2-9]{32}\$' '$WORK/outs' && grep -qx 99.1.0 '$WORK/stack/.newest-ran'"
# Its version couldn't be told when it was noted: the server is asked again.
rm "$WORK/stack/.newest-ran" && echo 'an unknown version' > "$WORK/stack/good/version"
does "$WORK/r2" update
check "an update asks the server for a version that wasn't noted" "grep -q 'Newest version: 99.1.0' '$WORK/outs'"
does "$WORK/r2" backup
(cd "$WORK/stack" && docker compose down -v >/dev/null 2>&1)
if signed "$WORK/old" restore "$(newest)" --yes --releases > "$WORK/outs" 2>&1; then echo "FAIL a restore took an older release"; exit 1; fi
check "a restore refuses a release older than ran since" "grep -q '98.0.0, which is older than 99.1.0' '$WORK/outs'"

ends_well releases 42
