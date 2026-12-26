#!/bin/sh
# Installs Moose on this machine as a self-hoster would, from this
# checkout, and removes it again. Needs root (Docker, /etc/hosts) and
# free ports 80, 443, 7881 and UDP 7882.
#
# It uses the names a real server has and deletes what is under them at its
# end, so it runs only on a machine without a server or anything left of one.
#
#   scripts/install-test.sh [<part>]...
#
# Each part begins with a server of its own and takes it away again, so that
# they can also run at once, on a machine each. Without a name all run here,
# one after another.
set -eu
cd "$(dirname "$0")/.."
all="install backups private links cut-off cut-off-on full-disk go-back releases first-release care copies"
for part in "$@"; do
    case " $all " in *" $part "*) ;; *) echo "There's no part $part, only: $all" >&2; exit 1 ;; esac
done
[ "$#" -gt 0 ] || set -- $all
for part in "$@"; do sh "scripts/install-test-$part.sh"; done
echo "install test passed"
