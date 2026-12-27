// The call this device is in, or how the last one ended: what is
// happening in words, the controls, and a way on. At the foot of the list,
// or above what is open where the window has room for one pane.

import { memo, useContext, useRef, useState } from "react";
import { canShareScreens } from "../call";
import { same, WAY_ON, type CallEnd, type CallState } from "../callState";
import {
  CloseIcon,
  HeadphonesIcon,
  HeadphonesOffIcon,
  MicIcon,
  MicOffIcon,
  PhoneOffIcon,
  ScreenShareIcon,
  ScreenShareOffIcon,
  SettingsIcon,
  VideoIcon,
  VideoOffIcon,
} from "../icons";
import { CallAround, goOnAnyway, OpenedWords, remedyOf } from "../Opened";
import { client } from "../session";
import { orSay } from "../ui/Notice";
import { Popover } from "../ui/Popover";
import { CallDevices } from "../VoiceSettings";
import { hotkeyName, setVoiceSettings, useVoiceSettings } from "../voice";
import { Connection, QualityBars } from "./CallPerson";
import { calls, useCall, useRings } from "./live";
import "../calls.css";

/// The call without its people, whose changes the bar doesn't show.
type Head = Omit<CallState, "participants">;

const headOf = (call: CallState | null): Head | null => {
  if (!call) return null;
  const { participants: _, ...head } = call;
  return head;
};

const useHead = () => useCall((v) => headOf(v.call), (a, b) => a === b || (!!a && !!b && same(a, b)));
const useMe = () => useCall((v) => v.call?.participants.find((p) => p.me));

/// The call's state in a word or two.
function statusText(call: Head): string {
  if (call.status === "reconnecting") return call.rejoin ? `Reconnecting… (try ${call.rejoin.attempt} of ${call.rejoin.of})` : "Reconnecting…";
  if (call.calling === "calling") return "Calling…";
  if (call.calling === "unanswered") return "No answer yet";
  if (call.status === "connected" && !call.settling) return "Connected";
  // With the call's keys still to come, no one is heard yet.
  return call.rejoined ? "Reconnecting…" : "Connecting…";
}

/// How a call ended.
function endText({ how, place }: CallEnd): string {
  switch (how) {
    case "declined":
      return `${place.title} declined`;
    case "noAnswer":
      return `${place.title} didn't answer`;
    case "failed":
      return "The call couldn't connect";
    case "dropped":
      return "The call was cut off";
    case "removed":
      return "You're no longer in the call";
  }
}

/// How the engine begins to say that it left a call with someone let in
/// against the rules (`LET_IN`, crates/client/src/call.rs).
const LET_IN = /^You left the call: someone in it was let into this channel/;

/// Left for someone let into the channel: who let them in, and the way on.
/// In another place than the call's, what the engine said of it stands.
function LeftForLetIn({ ended: { place, text } }: { ended: CallEnd }) {
  const around = useContext(CallAround);
  const channel = around?.where === place.where ? around.channels.find((c) => c.id === place.channel) : undefined;
  const opened = !!channel?.opened;
  const remedy = opened ? remedyOf(channel, around!) : undefined;
  // The call shows from the press on: with none to be seen, an update might
  // reload the page before the server has answered.
  const join = () => calls.join(place, null, opened ? () => goOnAnyway(client, channel) : undefined);
  return (
    <section className="call-bar ended" aria-label="Call">
      <div className="call-words" role="alert">
        <strong>You left the call</strong>
        <small className="muted">{place.title}</small>
        <small>
          {opened ? (
            <OpenedWords channel={channel} me={around!.me} nameOf={around!.nameOf} may={!!remedy} />
          ) : channel ? (
            "Someone in it shouldn't have been able to see this channel."
          ) : (
            text
          )}
        </small>
        {remedy && (
          <button type="button" className="link" onClick={remedy.act}>
            {remedy.does}
          </button>
        )}
      </div>
      <div className="call-ways">
        <button type="button" onClick={calls.dismiss}>
          Close
        </button>
        {channel && (
          <button type="button" className="primary" onPointerEnter={calls.warm} onClick={() => orSay(join())}>
            {opened ? "Join anyway" : "Join again"}
          </button>
        )}
      </div>
    </section>
  );
}

function Ended({ ended }: { ended: CallEnd }) {
  const { how, place, text } = ended;
  // While the conversation's call rings, its card offers to answer it.
  const rings = useRings(place.where);
  const again = rings ? null : WAY_ON[how];
  return (
    <section className="call-bar ended" aria-label="Call">
      <div className="call-words" role={how === "declined" || how === "noAnswer" ? "status" : "alert"}>
        <strong>{endText(ended)}</strong>
        {(how === "failed" || how === "dropped" || how === "removed") && <small className="muted">{place.title}</small>}
        {text && <small>{text}</small>}
      </div>
      <div className="call-ways">
        <button type="button" onClick={calls.dismiss}>
          Close
        </button>
        {again && (
          <button
            type="button"
            className="primary"
            onPointerEnter={calls.warm}
            // A call cut off may go on without this device; joining it
            // again calls the others only if no one is left in it.
            onClick={() => void calls.join(how === "dropped" ? { ...place, underWay: true } : place)}
          >
            {again}
          </button>
        )}
      </div>
    </section>
  );
}

/// Which microphone, speaker and camera the call uses, how a screen is
/// shared, and how well the connection carries it.
function Devices() {
  const me = useMe();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const encrypted = useCall((v) => v.call?.encrypted);
  return (
    <>
      <button
        ref={button}
        type="button"
        className="call-details-toggle"
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-label="Devices and connection"
        title="Devices and connection"
        onClick={() => setOpen(!open)}
      >
        {me && <QualityBars quality={me.quality} />}
        <SettingsIcon size={16} />
      </button>
      {open && (
        <Popover anchor={button} side="above" align="end" label="Devices and connection" className="call-devices" onClose={() => setOpen(false)}>
          <CallDevices />
          {me && <Connection person={me} />}
          {encrypted === true && <p className="fine">End-to-end encrypted: only the people in the call can hear and see it.</p>}
        </Popover>
      )}
    </>
  );
}

/// The call's controls. Each is named by what it does and shows its state
/// by aria-pressed; the icon changes with it for those who see it.
export const CallControls = memo(function CallControls() {
  const call = useHead();
  const voice = useVoiceSettings();
  if (!call) return null;
  // The camera and the screen need the connection; the microphone and the
  // sound can be shut at any time.
  const ready = call.status === "connected";
  const sends = voice.mode === "ptt" && call.canSpeak && !call.muted && call.talking;
  return (
    <div className="call-controls">
      <button
        className={sends ? "call-control talking" : "call-control"}
        aria-label="Mute"
        aria-pressed={call.muted}
        onClick={() => void calls.setMuted(!call.muted)}
        disabled={!call.canSpeak}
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
        disabled={!ready || !call.canVideo}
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
          disabled={!ready || !call.canShareScreen}
          title={call.canShareScreen ? (call.sharing ? "Stop sharing your screen" : "Share your screen") : "You can't share your screen here"}
        >
          {call.sharing ? <ScreenShareIcon size={20} /> : <ScreenShareOffIcon size={20} />}
        </button>
      )}
      <button className="call-control leave" aria-label="Leave call" title="Leave call" onClick={() => void calls.leave()}>
        <PhoneOffIcon size={20} />
      </button>
    </div>
  );
});

/// The call in words: its state, where it is, and what needs the person.
export function CallWords() {
  const call = useHead();
  const error = useCall((v) => v.error);
  // A conversation's call, once the others left it.
  const alone = useCall(
    ({ call: c }) => !!c && c.place.kind !== "community" && c.status === "connected" && !c.calling && !c.settling && c.participants.filter((p) => !p.leaving).length === 1,
  );
  const voice = useVoiceSettings();
  if (!call) return null;
  const ptt = voice.mode === "ptt" && call.canSpeak && !call.muted;
  const here = call.status === "connected" && !call.settling;
  const good = here && !call.calling;
  return (
    <div className="call-words">
      <div className="call-status-line">
        <strong role="status" className={good ? "connected" : call.status === "reconnecting" || (call.settling && call.rejoined) ? "reconnecting" : undefined}>
          {statusText(call)}
        </strong>
        <Devices />
      </div>
      <small className="muted">
        {call.place.test ? `Test call in ${call.title}` : call.title}
        {call.encrypted === true && " · End-to-end encrypted"}
      </small>
      {call.calling === "unanswered" && <small className="muted">People can still join while you're here.</small>}
      {alone && <small className="muted">Only you are in this call.</small>}
      {/* Changes in the call, read out as they come. */}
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
      {error && (
        <small className="error" role="alert">
          {error}
        </small>
      )}
      {here && (call.cameraStopped || call.sharingStopped) && <Stopped camera={call.cameraStopped} sharing={call.sharingStopped} />}
      {here && call.weak && <Weak saves={call.weak === "saves"} />}
      {call.audioBlocked && (
        <button type="button" className="primary call-sound" onClick={() => void calls.startAudio()}>
          Turn sound on
        </button>
      )}
    </div>
  );
}

/// The connection carries the call badly, and what may help where it can.
function Weak({ saves }: { saves: boolean }) {
  return (
    <div className="call-stopped">
      <small role="status">
        {`Your connection is weak, so you and the others may not hear each other well.${saves ? " Sending less data may help." : ""}`}
      </small>
      {saves && (
        <div className="call-ways">
          <button type="button" onClick={() => setVoiceSettings({ quality: "low" })}>
            Use less data
          </button>
        </div>
      )}
    </div>
  );
}

/// What went off as the call dropped and was joined again. It comes back
/// only when the person says so: they may have moved on meanwhile.
function Stopped({ camera, sharing }: { camera: boolean; sharing: boolean }) {
  return (
    <div className="call-stopped">
      <div className="call-stopped-words">
        <small role="status">
          {`The call dropped, so ${camera && sharing ? "your camera is off and your screen isn't shared" : camera ? "your camera is off" : "your screen isn't shared"}.`}
        </small>
        <button type="button" className="icon-button small" aria-label="Close this message" title="Close" onClick={() => calls.leaveOff()}>
          <CloseIcon size={16} />
        </button>
      </div>
      <div className="call-ways">
        {camera && (
          <button type="button" onClick={() => void calls.setCamera(true)}>
            Turn camera on
          </button>
        )}
        {sharing && (
          <button type="button" onClick={() => void calls.setSharing(true)}>
            Share again
          </button>
        )}
      </div>
    </div>
  );
}

export function CallBar() {
  const on = useCall((v) => v.call !== null);
  const ended = useCall((v) => v.ended);
  if (on) {
    return (
      <section className="call-bar" aria-label="Call">
        <CallWords />
        <CallControls />
      </section>
    );
  }
  if (!ended || ended.place.test) return null;
  return LET_IN.test(ended.text) ? <LeftForLetIn ended={ended} /> : <Ended ended={ended} />;
}
