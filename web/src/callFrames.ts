// Makes LiveKit's frame worker decrypt every track this device receives.
//
// LiveKit decrypts a received track only while the call server's
// signalling marks it encrypted; a track marked unencrypted is passed on
// as it arrives. The call server could therefore flip a member's mark and
// have its own frames play under that member's name until the app next
// notices. Every member of a ComVOIP call encrypts what it sends, so here
// each received frame must decrypt with the call's keys or it is dropped;
// LiveKit still passes on empty frames and its fixed blank frames (an 8x8
// black VP8 keyframe, 2x2 H.264, Opus silence) carrying the trailer the
// call server names at join, which show nothing of anyone's.
//
// The worker's messages and transform options are LiveKit's internal
// protocol between its page code and its worker, read from
// livekit-client 2.26.3 (src/e2ee/worker/e2ee.worker.ts): `decode`,
// `setEncrypted` and `updateCodec` (operation not `encode`) carry
// `encrypted` for a received track, as do the options of an
// RTCRtpScriptTransform whose kind is `decode`. Check them again on any
// livekit-client upgrade.

/// A worker message or transform option set, with `encrypted` set for
/// every received track; any other message is returned untouched.
export function decryptAlways<T>(message: T): T {
  if (typeof message !== "object" || message === null) return message;
  const m = message as { kind?: unknown; encrypted?: unknown; data?: { operation?: unknown; encrypted?: unknown } };
  // RTCRtpScriptTransform options.
  if (m.kind === "decode" && "encrypted" in m) m.encrypted = true;
  // Messages from LiveKit's page code: { kind, data }.
  const received =
    m.kind === "decode" || m.kind === "setEncrypted" || (m.kind === "updateCodec" && m.data?.operation !== "encode");
  if (received && typeof m.data === "object" && m.data !== null) m.data.encrypted = true;
  return message;
}
