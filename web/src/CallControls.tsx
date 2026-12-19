// The call this device is in: its bar of controls.

import { canShareScreens, type CallState, type Calls } from "./call";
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

export function ActiveCall({ calls, call, error }: { calls: Calls; call: CallState; error: string | null }) {
  return (
    <section className="call-bar" aria-label="Call">
      <div>
        <strong className={call.status === "connected" ? "connected" : undefined}>
          {call.status === "connected" ? "Voice connected" : "Connecting…"}
        </strong>
        <small className="muted">
          {call.title}
          {call.encrypted === true && " · End-to-end encrypted"}
        </small>
        {call.encrypted === false && <small className="error">Someone in this call isn't encrypting what they send.</small>}
        {error && <small className="error">{error}</small>}
      </div>
      {/* Each control is named by what it does and shows its state by
          aria-pressed; the icon changes with it for those who see it. */}
      <div className="row call-controls">
        <button
          className="call-control"
          aria-label="Mute"
          aria-pressed={call.muted}
          onClick={() => void calls.setMuted(!call.muted)}
          disabled={call.status !== "connected" || !call.canSpeak}
          title={call.canSpeak ? (call.muted ? "Unmute" : "Mute") : "You can't speak in this channel"}
        >
          {call.muted || !call.canSpeak ? <MicOffIcon /> : <MicIcon />}
        </button>
        <button
          className="call-control"
          aria-label="Deafen"
          aria-pressed={call.deafened}
          onClick={() => calls.setDeafened(!call.deafened)}
          title={call.deafened ? "Undeafen" : "Deafen"}
        >
          {call.deafened ? <HeadphonesOffIcon /> : <HeadphonesIcon />}
        </button>
        <button
          className="call-control camera"
          aria-label="Camera"
          aria-pressed={call.camera}
          onClick={() => void calls.setCamera(!call.camera)}
          disabled={call.status !== "connected" || !call.canVideo}
          title={call.canVideo ? (call.camera ? "Turn camera off" : "Turn camera on") : "You can't show video here"}
        >
          {call.camera ? <VideoIcon /> : <VideoOffIcon />}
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
            {call.sharing ? <ScreenShareIcon /> : <ScreenShareOffIcon />}
          </button>
        )}
        <button className="call-control leave" aria-label="Leave call" title="Leave call" onClick={() => void calls.leave()}>
          <PhoneOffIcon />
        </button>
      </div>
    </section>
  );
}
