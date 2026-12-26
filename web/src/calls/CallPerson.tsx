// One person in the call, wherever they are listed: their name, what it
// says of them (speaking, muted, joining, how well they are connected),
// and how loud they play here.

import { memo, useId, useRef, useState, useSyncExternalStore } from "react";
import { useBlocked } from "../Blocking";
import type { CallParticipant, CallStats, Quality } from "../callState";
import { MAX_VOLUME, setPersonVolume, usePersonVolumes } from "../callVolume";
import { MicOffIcon } from "../icons";
import { client } from "../session";
import { Avatar } from "../ui/Avatar";
import { Popover } from "../ui/Popover";
import { VerifiedBadge } from "../Verify";
import { useDevices, useNamed, usePerson, useStats } from "./live";
import "../calls.css";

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
function statsText(stats: CallStats | null): string {
  const parts = [
    stats && stats.rttMs !== null && `${stats.rttMs} ms round trip`,
    stats && stats.jitterMs !== null && `${stats.jitterMs} ms jitter`,
    stats && stats.lossPercent !== null && `${stats.lossPercent}% lost`,
    stats && stats.kbps !== null && `${stats.kbps} kbps`,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "Measuring…";
}

/// The connection of `person`, kept up to date while it is shown.
export function Connection({ person }: { person: CallParticipant }) {
  const stats = useStats(person.device);
  return (
    <p className="fine connection">
      <QualityBars quality={person.quality} /> {statsText(stats)}
    </p>
  );
}

/// What `person` is called: "Joining…" until the call's group knows them.
export function useName(person: CallParticipant | undefined): { name: string; address: string | undefined } {
  const known = useNamed(person);
  if (!person?.identity) return { name: "Joining…", address: undefined };
  return { name: known?.name ?? "Someone", address: known?.address };
}

/// A person's name; for another's, a button that opens their volume.
export function PersonName({ person, name }: { person: CallParticipant; name: string }) {
  if (person.me || !person.identity) return <span className="person-plain">{name}</span>;
  return <PersonMenu person={person} identity={person.identity} name={name} />;
}

/// The mark of someone this account verified.
export function Verified({ person }: { person: CallParticipant }) {
  const identity = useNamed(person)?.identity;
  const contacts = useSyncExternalStore(client.subscribeScreen, () => client.screen()?.contacts);
  return identity && contacts && !person.me ? <VerifiedBadge identity={identity} contacts={contacts} /> : null;
}

export function Muted() {
  return (
    <span className="person-muted" role="img" aria-label="muted" title="Muted">
      <MicOffIcon size={16} />
    </span>
  );
}

const Person = memo(function Person({ device }: { device: string }) {
  const person = usePerson(device);
  const { name, address } = useName(person);
  if (!person) return null;
  const className = person.speaking ? "speaking" : person.joining || person.leaving ? "joining" : undefined;
  return (
    <li className={className}>
      <Avatar name={name} of={address} size="small" />
      <PersonName person={person} name={name} />
      <Verified person={person} />
      {person.speaking && <span className="visually-hidden">, speaking</span>}
      <span className="person-marks">
        {person.leaving && <small>leaving</small>}
        {person.muted && !person.joining && !person.leaving && <Muted />}
        {!person.joining && !person.leaving && <QualityBars quality={person.quality} />}
      </span>
    </li>
  );
});

/// Everyone in the call this device is in.
export function CallPeople({ label, className = "" }: { label: string; className?: string }) {
  const devices = useDevices();
  if (devices.length === 0) return null;
  return (
    <ul className={`voice-people ${className}`.trim()} aria-label={label}>
      {devices.map((d) => (
        <Person key={d} device={d} />
      ))}
    </ul>
  );
}

/// A person's name as a button that opens their volume, mute-for-me and
/// connection figures. Escape or a click elsewhere closes it, and focus
/// goes back to the name.
function PersonMenu({ person, identity, name }: { person: CallParticipant; identity: string; name: string }) {
  const [open, setOpen] = useState(false);
  const volumes = usePersonVolumes();
  const chosen = volumes[identity] ?? { volume: 1, muted: false };
  const blocked = useBlocked().has(identity);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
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
        <span>
          {name}
          {(blocked || chosen.muted || chosen.volume !== 1) && <small> {blocked ? "(blocked)" : chosen.muted ? "(muted for you)" : `(${percent}%)`}</small>}
        </span>
      </button>
      {open && (
        <Popover anchor={button} id={id} label={`${name}, in this call`} onClose={() => setOpen(false)} className="person-panel">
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
          <Connection person={person} />
          <p className="fine">Kept on this device for {name}.</p>
        </Popover>
      )}
    </span>
  );
}
