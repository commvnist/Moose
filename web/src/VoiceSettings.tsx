// Settings › Voice: this device's noise suppression, how the microphone
// is opened (voice activity or push to talk) and its keys, which
// microphone, speaker and camera calls use with a microphone test, and the
// quality of the sound and shared screens it sends.

import { useCallback, useEffect, useId, useRef, useState } from "react";
import { canShareScreens } from "./call";
import { APP } from "./name";
import { desktop } from "./desktop";
import { LevelMeter, levelShare } from "./micLevel";
import {
  hotkeyName,
  hotkeyOf,
  onDevice,
  setVoiceSettings,
  useVoiceSettings,
  type AudioQuality,
  type NoiseSuppression,
  type ScreenQuality,
  type VoiceMode,
  type VoiceSettings,
} from "./voice";
import "./calls.css";

const NOISE: { value: NoiseSuppression; name: string; about: string }[] = [
  { value: "off", name: "Off", about: "Your microphone as it is." },
  { value: "standard", name: "Standard", about: "Your browser's own noise suppression." },
  {
    value: "strong",
    name: "Strong",
    about: "Removes typing, fans and other steady noise with RNNoise, run on this device. Uses a little more battery.",
  },
];

const MODES: { value: VoiceMode; name: string; about: string }[] = [
  { value: "voice", name: "Voice activity", about: "Others hear you whenever you're unmuted." },
  { value: "ptt", name: "Push to talk", about: "Others hear you only while you hold the talk key." },
];

const QUALITIES: { value: AudioQuality; name: string; detail: string }[] = [
  { value: "low", name: "Less data", detail: "24 kbps" },
  { value: "high", name: "Standard", detail: "96 kbps" },
  { value: "max", name: "High", detail: "128 kbps" },
];

const SCREENS: { value: ScreenQuality; name: string; about: string }[] = [
  { value: "720p60", name: "720p 60", about: "Smooth motion at a lower resolution: games and video on slower connections." },
  { value: "1080p30", name: "1080p 30", about: "Sharp text and detail: documents, code and slides." },
  { value: "1080p60", name: "1080p 60", about: "Sharp and smooth: games and video. Needs a fast connection." },
  { value: "source", name: "Source", about: "Your screen's own size, kept sharp. Needs a fast connection." },
];

/// A row of choices, one of which is on.
export function Choice<T extends string>({
  label,
  about,
  name,
  value,
  options,
  onChange,
}: {
  label: string;
  about?: string;
  name: string;
  value: T;
  options: { value: T; name: string; detail?: string }[];
  onChange: (value: T) => void;
}) {
  const id = useId();
  return (
    <div className="setting">
      <span id={id}>
        <strong>{label}</strong>
        {about && <small className="muted">{about}</small>}
      </span>
      <div role="radiogroup" aria-labelledby={id} className="segmented">
        {options.map((o) => (
          <label key={o.value} className={value === o.value ? "on chosen" : undefined}>
            <input type="radio" name={name} checked={value === o.value} onChange={() => onChange(o.value)} />
            {o.name}
            {o.detail && <small> {o.detail}</small>}
          </label>
        ))}
      </div>
    </div>
  );
}

/// A key setting: press the keys to use, Escape cancels.
function HotkeySetting({
  label,
  about,
  value,
  taken,
  onChange,
}: {
  label: string;
  about: string;
  value: string | null;
  /// Another setting's key, which this one may not take too.
  taken: string | null;
  onChange: (key: string | null) => void;
}) {
  const [listening, setListening] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const labelId = useId();
  const buttonId = useId();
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
        setRefused("Hold Ctrl or ⌘ with a letter or digit, or press a function key. Escape cancels.");
        return;
      }
      if (key === taken) {
        setRefused(`${hotkeyName(key)} is already your other call key. Press another. Escape cancels.`);
        return;
      }
      setRefused(null);
      setListening(false);
      onChange(key);
    };
    // Captured before the dialog's own Escape handling closes it.
    addEventListener("keydown", onKey, true);
    return () => removeEventListener("keydown", onKey, true);
  }, [listening, taken, onChange]);
  return (
    <div className="setting">
      <span>
        <strong id={labelId}>{label}</strong>
        <small className="muted" aria-live="polite">
          {listening ? (refused ?? "Press the keys to use…") : about}
        </small>
      </span>
      <div className="row">
        <button type="button" id={buttonId} aria-labelledby={`${labelId} ${buttonId}`} onClick={() => setListening(true)} disabled={listening}>
          {listening ? "Listening…" : value ? hotkeyName(value) : "Set key"}
        </button>
        {value && !listening && (
          <button type="button" onClick={() => onChange(null)}>
            Remove
          </button>
        )}
      </div>
    </div>
  );
}

/// Noise suppression, voice mode and keys, devices, and quality.
export function VoiceSettingsSection() {
  const voice = useVoiceSettings();
  const [devices, setDevices] = useState(false);
  const devicesId = useId();
  const about = NOISE.find((n) => n.value === voice.noise)?.about;
  const setMuteKey = (muteKey: string | null) => setVoiceSettings({ muteKey });
  const setTalkKey = (talkKey: string | null) => setVoiceSettings({ talkKey });
  return (
    <>
      <Choice
        label="Noise suppression"
        about={about}
        name="noise"
        value={voice.noise}
        options={NOISE}
        onChange={(noise) => setVoiceSettings({ noise })}
      />
      <Choice
        label="Input mode"
        about={MODES.find((m) => m.value === voice.mode)?.about}
        name="voice-mode"
        value={voice.mode}
        options={MODES}
        onChange={(mode) => setVoiceSettings({ mode })}
      />
      {voice.mode === "ptt" && (
        <HotkeySetting
          label="Talk key"
          about={
            voice.talkKey
              ? desktop
                ? `Hold it to talk while ${APP} is in front. Your system doesn't tell apps when a key held elsewhere is let go, so it can't work in the background.`
                : "Hold it to talk while this page is in front."
              : "The key you hold to talk."
          }
          value={voice.talkKey}
          taken={voice.muteKey}
          onChange={setTalkKey}
        />
      )}
      <HotkeySetting
        label="Mute key"
        about={
          voice.muteKey
            ? desktop
              ? `Mutes and unmutes you in a call, even while ${APP} is in the background.`
              : "Mutes and unmutes you in a call while this page is in front."
            : "A key that mutes and unmutes you in a call."
        }
        value={voice.muteKey}
        taken={voice.talkKey}
        onChange={setMuteKey}
      />
      <div className="setting">
        <span>
          <strong>Devices</strong>
          <small className="muted">{deviceSummary(voice)}</small>
        </span>
        <button type="button" aria-expanded={devices} aria-controls={devicesId} aria-label={devices ? undefined : "Choose devices…"} onClick={() => setDevices(!devices)}>
          {devices ? "Done" : "Choose…"}
        </button>
      </div>
      {devices && (
        <div id={devicesId} className="stack">
          <DevicePickers />
        </div>
      )}
      <Choice
        label="Sound quality"
        about="How your microphone is sent. Each hour takes a listener about 19 MB with Less data, 60 MB with Standard, 75 MB with High. Less data starts once everyone in the call has an up-to-date app."
        name="audio-quality"
        value={voice.quality}
        options={QUALITIES}
        onChange={(quality) => setVoiceSettings({ quality })}
      />
      <Choice
        label="Screen sharing"
        about={SCREENS.find((s) => s.value === voice.screen)?.about}
        name="screen-quality"
        value={voice.screen}
        options={SCREENS}
        onChange={(screen) => setVoiceSettings({ screen })}
      />
    </>
  );
}

function deviceSummary(voice: VoiceSettings): string {
  const chosen = [voice.microphone && "microphone", voice.speaker && "speaker", voice.camera && "camera"].filter(Boolean);
  return chosen.length === 0 ? "Calls use your system's default microphone, speaker and camera." : `Your chosen ${chosen.join(", ")}; the rest as your system sets.`;
}

/// Whether this browser can send call sound to a chosen speaker.
const canChooseSpeaker = typeof HTMLMediaElement !== "undefined" && "setSinkId" in HTMLMediaElement.prototype;

/// This device's microphones, speakers and cameras, listed again whenever
/// one is plugged in or out, or `asked` changes. Their names show once the
/// browser has been allowed the microphone or camera.
function useDevices(asked: number): MediaDeviceInfo[] {
  const [list, setList] = useState<MediaDeviceInfo[]>([]);
  useEffect(() => {
    const media = navigator.mediaDevices;
    if (!media?.enumerateDevices) return;
    let live = true;
    const read = () =>
      void media.enumerateDevices().then(
        (found) => live && setList(found),
        (e: unknown) => console.error("this device's microphones and cameras couldn't be listed", e),
      );
    read();
    media.addEventListener("devicechange", read);
    return () => {
      live = false;
      media.removeEventListener("devicechange", read);
    };
  }, [asked]);
  return list;
}

function DevicePickers() {
  const voice = useVoiceSettings();
  // Listed again once a microphone test has made the browser give names.
  const [named, setNamed] = useState(0);
  const devices = useDevices(named);
  const onNamed = useCallback(() => setNamed((n) => n + 1), []);
  const of = (kind: MediaDeviceKind) => devices.filter((d) => d.kind === kind && d.deviceId !== "");
  return (
    <>
      <DeviceSelect
        label="Microphone"
        kind="audioinput"
        devices={of("audioinput")}
        value={voice.microphone}
        onChange={(microphone) => setVoiceSettings({ microphone })}
      />
      <MicrophoneTest deviceId={voice.microphone} onNamed={onNamed} />
      {canChooseSpeaker ? (
        <DeviceSelect
          label="Speaker"
          kind="audiooutput"
          devices={of("audiooutput")}
          value={voice.speaker}
          onChange={(speaker) => setVoiceSettings({ speaker })}
        />
      ) : (
        <p className="fine">This browser plays calls on your system's speaker; choose another there.</p>
      )}
      <DeviceSelect
        label="Camera"
        kind="videoinput"
        devices={of("videoinput")}
        value={voice.camera}
        onChange={(camera) => setVoiceSettings({ camera })}
      />
      <p className="fine">A change applies at once, in a call too.</p>
    </>
  );
}

function DeviceSelect({
  label,
  kind,
  devices,
  value,
  onChange,
}: {
  label: string;
  kind: MediaDeviceKind;
  devices: MediaDeviceInfo[];
  value: string | null;
  onChange: (id: string | null) => void;
}) {
  const id = useId();
  // "default" is the browser's own entry for the system's choice, which
  // the first option stands for.
  const listed = devices.filter((d) => d.deviceId !== "default" && d.deviceId !== "communications");
  const missing = value !== null && !listed.some((d) => d.deviceId === value);
  return (
    <div className="setting device-setting">
      <label htmlFor={id}>
        <strong>{label}</strong>
      </label>
      <select id={id} value={value ?? ""} onChange={(e) => onChange(e.target.value || null)}>
        <option value="">System default</option>
        {listed.map((d, i) => (
          <option key={d.deviceId} value={d.deviceId}>
            {d.label || `${label} ${i + 1}`}
          </option>
        ))}
        {missing && <option value={value}>{`Chosen ${label.toLowerCase()} (not connected)`}</option>}
      </select>
      {kind === "audioinput" && listed.length > 0 && !listed[0].label && (
        <small className="muted">Test your microphone to see names.</small>
      )}
    </div>
  );
}

/// The devices and the shared screen's quality, short enough to open from
/// a call's controls. Settings > Voice has the rest.
export function CallDevices() {
  const voice = useVoiceSettings();
  const devices = useDevices(0);
  const of = (kind: MediaDeviceKind) => devices.filter((d) => d.kind === kind && d.deviceId !== "");
  const id = useId();
  return (
    <>
      <DeviceSelect
        label="Microphone"
        kind="audioinput"
        devices={of("audioinput")}
        value={voice.microphone}
        onChange={(microphone) => setVoiceSettings({ microphone })}
      />
      {canChooseSpeaker && (
        <DeviceSelect
          label="Speaker"
          kind="audiooutput"
          devices={of("audiooutput")}
          value={voice.speaker}
          onChange={(speaker) => setVoiceSettings({ speaker })}
        />
      )}
      <DeviceSelect
        label="Camera"
        kind="videoinput"
        devices={of("videoinput")}
        value={voice.camera}
        onChange={(camera) => setVoiceSettings({ camera })}
      />
      {canShareScreens && (
        <div className="setting device-setting">
          <label htmlFor={id}>
            <strong>Screen sharing</strong>
          </label>
          <select id={id} aria-describedby={`${id}-about`} value={voice.screen} onChange={(e) => setVoiceSettings({ screen: e.target.value as ScreenQuality })}>
            {SCREENS.map((s) => (
              <option key={s.value} value={s.value}>
                {s.name}
              </option>
            ))}
          </select>
          <small id={`${id}-about`} className="muted">
            {SCREENS.find((s) => s.value === voice.screen)?.about}
          </small>
        </div>
      )}
    </>
  );
}

/// Listens to the chosen microphone, with the browser's own processing,
/// and shows how loud it is until stopped. Nothing is sent anywhere.
function MicrophoneTest({ deviceId, onNamed }: { deviceId: string | null; onNamed: () => void }) {
  const [testing, setTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const bar = useRef<HTMLSpanElement>(null);
  const [level, setLevel] = useState(0);
  // Left with its section, it doesn't start by itself on the way back.
  useEffect(() => () => setTesting(false), []);
  useEffect(() => {
    if (!testing) return;
    let stopped = false;
    let frame = 0;
    let stream: MediaStream | null = null;
    let context: AudioContext | null = null;
    let meter: LevelMeter | null = null;
    let shown = 0;
    void (async () => {
      try {
        stream = await onDevice(deviceId, (deviceId) =>
          navigator.mediaDevices.getUserMedia({
            audio: { echoCancellation: true, autoGainControl: true, noiseSuppression: true, ...(deviceId ? { deviceId } : {}) },
          }),
        );
        // Stopped while the browser was opening it: the cleanup below saw
        // no stream, so let it go here.
        if (stopped) {
          for (const track of stream.getTracks()) track.stop();
          return;
        }
        onNamed();
        context = new AudioContext();
        await context.resume();
        if (stopped) return;
        meter = new LevelMeter(context, stream.getAudioTracks()[0]);
        const tick = () => {
          if (stopped || !meter) return;
          const share = levelShare(meter.level());
          // Rises at once, falls back slowly, as level meters do.
          shown = Math.max(share, shown - 0.02);
          if (bar.current) bar.current.style.width = `${Math.round(shown * 100)}%`;
          // Assistive technology hears it in steps of ten.
          setLevel(Math.round(shown * 10) * 10);
          frame = requestAnimationFrame(tick);
        };
        tick();
      } catch (e) {
        console.error("the microphone test couldn't start", e);
        setError("Your microphone isn't available. Check that the browser may use it.");
        setTesting(false);
      }
    })();
    return () => {
      stopped = true;
      cancelAnimationFrame(frame);
      meter?.stop();
      for (const track of stream?.getTracks() ?? []) track.stop();
      void context?.close().catch(() => undefined);
    };
  }, [testing, deviceId, onNamed]);
  return (
    <div className="setting level-setting">
      <span>
        <strong>Microphone test</strong>
        <small className="muted">{error ?? "Speak and watch the bar. Only you see it; nothing is sent."}</small>
      </span>
      <div className="mic-test">
        <div
          className="level-meter"
          role="meter"
          aria-label="Microphone level"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={testing ? level : 0}
        >
          <span ref={bar} style={{ width: 0 }} />
        </div>
        <button type="button" aria-pressed={testing} onClick={() => setTesting(!testing)}>
          {testing ? "Stop test" : "Test microphone"}
        </button>
      </div>
    </div>
  );
}
