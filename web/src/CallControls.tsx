// The call this device is in: its bar of controls, and each person in it
// with their own volume.

import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { canShareScreens, type CallParticipant, type CallState, type CallStats, type Calls, type Quality } from "./call";
import { MAX_VOLUME, setPersonVolume, usePersonVolumes } from "./callVolume";
import {
  HeadphonesIcon,
  HeadphonesOffIcon,
  MicIcon,
  MicOffIcon,
  PhoneOffIcon,
  ScreenShareIcon,
  ScreenShareOffIcon,
  VideoIcon,
  VideoOffIcon,
} from "./icons";
import { hotkeyName, useVoiceSettings } from "./voice";
import "./calls.css";

const QUALITY: Record<Quality, { bars: number; name: string } | null> = {
  excellent: { bars: 3, name: "excellent" },
  good: { bars: 2, name: "good" },
  poor: { bars: 1, name: "poor" },
  lost: { bars: 0, name: "lost" },
  unknown: null,
};

/// Three bars for how well a connection carries the call; nothing until
/// the call server says.
export function QualityBars({ quality }: { quality: Quality }) {
  const shown = QUALITY[quality];
  if (!shown) return null;
  return (
    <span className={`quality q${shown.bars}`} role="img" aria-label={`Connection ${shown.name}`} title={`Connection ${shown.name}`}>
      <span />
      <span />
      <span />
    </span>
  );
}

/// A connection's figures as people read them, those known so far.
export function statsText(stats: CallStats | null): string {
  if (!stats) return "Measuring…";
  const parts = [
    stats.rttMs !== null && `${stats.rttMs} ms round trip`,
    stats.jitterMs !== null && `${stats.jitterMs} ms jitter`,
    stats.lossPercent !== null && `${stats.lossPercent}% lost`,
    stats.kbps !== null && `${stats.kbps} kbps`,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "Measuring…";
}

function statusText(call: CallState): string {
  if (call.status === "connected") return "Voice connected";
  if (call.status === "connecting") return "Connecting…";
  return call.rejoin ? `Reconnecting… (try ${call.rejoin.attempt} of ${call.rejoin.of})` : "Reconnecting…";
}

export function ActiveCall({ calls, call, error }: { calls: Calls; call: CallState; error: string | null }) {
  const voice = useVoiceSettings();
  const [details, setDetails] = useState(false);
  const detailsId = useId();
  const me = call.participants.find((p) => p.me);
  const ptt = voice.mode === "ptt" && call.canSpeak && !call.muted;
  return (
    <section className="call-bar" aria-label="Call">
      <div>
        <div className="call-status-line">
          <strong className={call.status === "connected" ? "connected" : call.status === "reconnecting" ? "reconnecting" : undefined}>
            {statusText(call)}
          </strong>
          {me && call.status === "connected" && (
            <button
              type="button"
              className="call-details-toggle"
              aria-expanded={details}
              aria-controls={detailsId}
              onClick={() => setDetails(!details)}
              title="Connection details"
            >
              <QualityBars quality={me.quality} />
              <span className="visually-hidden">Connection details</span>
            </button>
          )}
        </div>
        <small className="muted">
          {call.title}
          {call.encrypted === true && " · End-to-end encrypted"}
        </small>
        {details && me && (
          <small id={detailsId} className="muted call-details">
            {statsText(me.stats)}
          </small>
        )}
        {/* Changes in the call's state, read out as they come. */}
        <span className="call-live" aria-live="polite">
          {call.notice && <small className="call-notice">{call.notice}</small>}
          {call.mutedSpeech && (
            <small className="call-hint">
              {call.muted ? "You're muted." : voice.talkKey ? `Hold ${hotkeyName(voice.talkKey)} to talk.` : "You're not sending."}
            </small>
          )}
        </span>
        {ptt && !call.mutedSpeech && (
          <small className="muted">
            {voice.talkKey ? `Push to talk: hold ${hotkeyName(voice.talkKey)}` : "Push to talk: choose a talk key in Settings"}
            {call.talking && " · sending"}
          </small>
        )}
        {call.encrypted === false && <small className="error">Someone in this call isn't encrypting what they send.</small>}
        {error && <small className="error">{error}</small>}
        {call.audioBlocked && (
          <button type="button" className="primary call-sound" onClick={() => void calls.startAudio()}>
            Click to enable sound
          </button>
        )}
      </div>
      {/* Each control is named by what it does and shows its state by
          aria-pressed; the icon changes with it for those who see it. */}
      <div className="row call-controls">
        <button
          className={ptt && call.talking ? "call-control talking" : "call-control"}
          aria-label="Mute"
          aria-pressed={call.muted}
          onClick={() => void calls.setMuted(!call.muted)}
          disabled={call.status !== "connected" || !call.canSpeak}
          title={call.canSpeak ? (call.muted ? "Unmute" : "Mute") : "You can't speak in this channel"}
        >
          {call.muted || !call.canSpeak ? <MicOffIcon size={20} /> : <MicIcon size={20} />}
        </button>
        <button
          className="call-control"
          aria-label="Deafen"
          aria-pressed={call.deafened}
          onClick={() => calls.setDeafened(!call.deafened)}
          title={call.deafened ? "Undeafen" : "Deafen"}
        >
          {call.deafened ? <HeadphonesOffIcon size={20} /> : <HeadphonesIcon size={20} />}
        </button>
        <button
          className="call-control camera"
          aria-label="Camera"
          aria-pressed={call.camera}
          onClick={() => void calls.setCamera(!call.camera)}
          disabled={call.status !== "connected" || !call.canVideo}
          title={call.canVideo ? (call.camera ? "Turn camera off" : "Turn camera on") : "You can't show video here"}
        >
          {call.camera ? <VideoIcon size={20} /> : <VideoOffIcon size={20} />}
        </button>
        {canShareScreens && (
          <button
            className="call-control camera"
            aria-label="Share screen"
            aria-pressed={call.sharing}
            onClick={() => void calls.setSharing(!call.sharing)}
            disabled={call.status !== "connected" || !call.canShareScreen}
            title={
              call.canShareScreen ? (call.sharing ? "Stop sharing your screen" : "Share your screen") : "You can't share your screen here"
            }
          >
            {call.sharing ? <ScreenShareIcon size={20} /> : <ScreenShareOffIcon size={20} />}
          </button>
        )}
        <button className="call-control leave" aria-label="Leave call" title="Leave call" onClick={() => void calls.leave()}>
          <PhoneOffIcon size={20} />
        </button>
      </div>
    </section>
  );
}

/// One person in a call this device is in: speaking, muted, joining, how
/// well they are connected, and, for anyone but this device, a menu with
/// their volume here.
export function CallPerson({ person, name, avatar }: { person: CallParticipant; name: string; avatar: ReactNode }) {
  const className = person.speaking ? "speaking" : person.joining ? "joining" : undefined;
  return (
    <li className={className}>
      {avatar}
      {person.me || !person.identity ? <span>{name}</span> : <PersonMenu person={person} identity={person.identity} name={name} />}
      {person.speaking && <span className="visually-hidden">, speaking</span>}
      {person.joining && <small className="muted"> joining</small>}
      <span className="person-marks">
        {person.muted && !person.joining && (
          <span className="person-muted" role="img" aria-label="muted" title="Muted">
            <MicOffIcon size={16} />
          </span>
        )}
        {!person.joining && <QualityBars quality={person.quality} />}
      </span>
    </li>
  );
}

/// A person's name as a button that opens their volume, mute-for-me and
/// connection figures. Escape or a click elsewhere closes it, and focus
/// goes back to the name.
function PersonMenu({ person, identity, name }: { person: CallParticipant; identity: string; name: string }) {
  const [open, setOpen] = useState(false);
  const volumes = usePersonVolumes();
  const chosen = volumes[identity] ?? { volume: 1, muted: false };
  const panel = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
  useEffect(() => {
    if (!open) return;
    panel.current?.querySelector<HTMLElement>("input")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setOpen(false);
      button.current?.focus();
    };
    const onPointer = (e: PointerEvent) => {
      const target = e.target as Node;
      if (!panel.current?.contains(target) && !button.current?.contains(target)) setOpen(false);
    };
    addEventListener("keydown", onKey, true);
    addEventListener("pointerdown", onPointer, true);
    return () => {
      removeEventListener("keydown", onKey, true);
      removeEventListener("pointerdown", onPointer, true);
    };
  }, [open]);
  const percent = Math.round(chosen.volume * 100);
  return (
    <span className="person-menu">
      <button
        ref={button}
        type="button"
        className="person-name"
        aria-expanded={open}
        aria-controls={id}
        aria-haspopup="dialog"
        aria-label={`${name}, volume and more`}
        title={`Volume and more for ${name}`}
        onClick={() => setOpen(!open)}
      >
        {name}
        {(chosen.muted || chosen.volume !== 1) && (
          <small className="muted"> {chosen.muted ? "(muted for you)" : `(${percent}%)`}</small>
        )}
      </button>
      {open && (
        <div ref={panel} id={id} className="person-panel" role="dialog" aria-label={`${name}, in this call`}>
          <div className="person-volume">
            <span>
              <label htmlFor={`${id}-volume`}>Volume</label>
              <output htmlFor={`${id}-volume`}>{chosen.muted ? "muted" : `${percent}%`}</output>
            </span>
            <input
              id={`${id}-volume`}
              type="range"
              min={0}
              max={MAX_VOLUME * 100}
              step={5}
              value={percent}
              aria-valuetext={`${percent}%`}
              onChange={(e) => setPersonVolume(identity, { volume: Number(e.target.value) / 100 })}
            />
          </div>
          <label className="toggle">
            <input type="checkbox" checked={chosen.muted} onChange={(e) => setPersonVolume(identity, { muted: e.target.checked })} />
            <span>
              <strong>Mute for me</strong>
              <small className="muted">Only you stop hearing {name}.</small>
            </span>
          </label>
          <div className="row">
            <button type="button" disabled={chosen.volume === 1} onClick={() => setPersonVolume(identity, { volume: 1 })}>
              Reset to 100%
            </button>
          </div>
          <p className="fine">
            <QualityBars quality={person.quality} /> {statsText(person.stats)}
          </p>
          <p className="fine">Kept on this device for {name}.</p>
        </div>
      )}
    </span>
  );
}
