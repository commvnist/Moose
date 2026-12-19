// Settings › Voice: this device's noise suppression and mute key.

import { useEffect, useState } from "react";
import { desktop } from "./desktop";
import { hotkeyName, hotkeyOf, setVoiceSettings, useVoiceSettings, type NoiseSuppression } from "./voice";

const NOISE: { value: NoiseSuppression; name: string; about: string }[] = [
  { value: "off", name: "Off", about: "Your microphone as it is." },
  { value: "standard", name: "Standard", about: "Your browser's own noise suppression." },
  {
    value: "strong",
    name: "Strong",
    about: "Removes typing, fans and other steady noise with RNNoise, run on this device. Uses a little more battery.",
  },
];

/// Noise suppression and the mute key.
export function VoiceSettingsSection() {
  const voice = useVoiceSettings();
  const [listening, setListening] = useState(false);
  const [refused, setRefused] = useState(false);
  useEffect(() => {
    if (!listening) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      // Escape cancels; Tab moves on as ever.
      if (e.code === "Tab") return;
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape") {
        setListening(false);
        return;
      }
      const key = hotkeyOf(e);
      if (!key) {
        setRefused(true);
        return;
      }
      setRefused(false);
      setListening(false);
      setVoiceSettings({ muteKey: key });
    };
    // Captured before the dialog's own Escape handling closes it.
    addEventListener("keydown", onKey, true);
    return () => removeEventListener("keydown", onKey, true);
  }, [listening]);
  const about = NOISE.find((n) => n.value === voice.noise)?.about;
  return (
    <>
      <h3 className="dialog-section">Voice</h3>
      <div className="setting">
        <span id="noise-label">
          <strong>Noise suppression</strong>
          <small className="muted">{about}</small>
        </span>
        <div role="radiogroup" aria-labelledby="noise-label" className="segmented">
          {NOISE.map((n) => (
            <label key={n.value} className={voice.noise === n.value ? "on chosen" : undefined}>
              <input
                type="radio"
                name="noise"
                checked={voice.noise === n.value}
                onChange={() => setVoiceSettings({ noise: n.value })}
              />
              {n.name}
            </label>
          ))}
        </div>
      </div>
      <div className="setting">
        <span>
          <strong id="mute-key-label">Mute key</strong>
          <small className="muted" aria-live="polite">
            {listening
              ? refused
                ? "Hold Ctrl or ⌘ with a letter or digit, or press a function key. Escape cancels."
                : "Press the keys to use…"
              : voice.muteKey
                ? desktop
                  ? "Mutes and unmutes you in a call, even while ComVOIP is in the background."
                  : "Mutes and unmutes you in a call while this page is in front."
                : "A key that mutes and unmutes you in a call."}
          </small>
        </span>
        <div className="row">
          <button
            type="button"
            id="mute-key"
            aria-labelledby="mute-key-label mute-key"
            onClick={() => setListening(true)}
            disabled={listening}
          >
            {listening ? "Listening…" : voice.muteKey ? hotkeyName(voice.muteKey) : "Set key"}
          </button>
          {voice.muteKey && !listening && (
            <button type="button" onClick={() => setVoiceSettings({ muteKey: null })}>
              Remove
            </button>
          )}
        </div>
      </div>
    </>
  );
}
