#!/bin/sh
# Starts LiveKit for the browser tests' calls, posting its webhooks to the
# first test server. Needs COMVOIP_TEST_LIVEKIT: a livekit-server binary at
# the version deploy/compose.yaml names.
set -eu
: "${COMVOIP_TEST_LIVEKIT:?set it to a livekit-server binary}"
port="${E2E_LIVEKIT_PORT:-7880}"
dir="$(mktemp -d)"
cat > "$dir/livekit.yaml" <<YAML
port: $port
rtc:
  tcp_port: $((port + 1))
  udp_port: $((port + 2))
  use_external_ip: false
keys:
  comvoip: e2e-livekit-secret-of-at-least-32-characters
webhook:
  api_key: comvoip
  urls: [http://127.0.0.1:${E2E_PORT:-8091}/v1/livekit/webhook]
logging:
  level: error
YAML
exec "$COMVOIP_TEST_LIVEKIT" --config "$dir/livekit.yaml" --bind 127.0.0.1
