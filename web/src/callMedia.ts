// Which members' sound and pictures this device plays during a call.
//
// The call worker (callWorker.ts) decrypts every received track with
// the call's keys, whatever the call server marks. A track the call
// server marks unencrypted still stays muted and unshown, so what plays
// matches the warning; and only devices the call's group holds and the
// log still entitles play.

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
