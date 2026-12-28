/// Has a call's `context` go on where the browser stopped it. Safari does so
/// while a phone call or another app has the sound ("interrupted"), and may
/// leave it stopped after.
export function keepAwake(context: AudioContext) {
  const go = () => {
    if (context.state === "closed") document.removeEventListener("visibilitychange", go);
    // Refused while the other still has the sound.
    else if (context.state !== "running") void context.resume().catch(() => undefined);
  };
  context.addEventListener("statechange", go);
  document.addEventListener("visibilitychange", go);
}
