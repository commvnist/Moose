// Which members' sound and pictures this device plays during a call.
//
// LiveKit decrypts a remote track's frames only when the track's
// published info marks it end-to-end encrypted; a track marked
// unencrypted passes through untouched. That mark comes from the call
// server, so a call server could otherwise play any sound or picture it
// likes under a member's name.

/// Whether media another device sends may play here: only a track
/// marked encrypted, from a device the call's group holds and the log
/// still entitles. This device's own camera always shows as its preview.
export function mayPlay(
  device: string,
  me: string | null,
  sent: { encrypted: boolean },
  keys: { inGroup: boolean; unentitled: boolean },
): boolean {
  if (device === me) return true;
  return sent.encrypted && keys.inGroup && !keys.unentitled;
}
