#!/bin/sh
# Moves a real server to another address, on the Docker and the systemd that are
# here: the part `address` of install-test.sh alone.
#
#   sudo sh scripts/install-test-move.sh
exec sh "$(dirname "$0")/install-test.sh" address
