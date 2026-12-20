// Where a call is started or joined: a conversation's header, a voice
// channel, and the line a missed call leaves in the conversation.

import { createContext, memo, useContext } from "react";
import type { CallPlace } from "../callState";
import { PhoneIcon, PhoneMissedIcon, PhoneOffIcon, SpeakerIcon } from "../icons";
import type { CallNote, Channel, ConversationCall, Member } from "../protocol";
import { Avatar } from "../ui/Avatar";
import { CallPeople } from "./CallPerson";
import { calls, useCall, useCount, useHere, useRings, useWayOn } from "./live";
import { useView } from "./view";
import "../calls.css";

/// The call of a conversation, as it would be started or joined now; null
/// where this member can't.
export function placeOf(where: string, title: string, kind: "direct" | "group", channel: Channel, call: ConversationCall | null): CallPlace | null {
  const { id, canConnect, canSpeak, canVideo, canShareScreen } = channel;
  return canConnect ? { where, channel: id, title, kind, underWay: call !== null, canSpeak, canVideo, canShareScreen } : null;
}

/// Starts or joins a conversation's call. That is offered in one place at a
/// time: while it rings, by its card; after it ended by itself, by the bar;
/// else here.
export function CallButton({ place, where, channel, call }: { place: CallPlace | null; where: string; channel: number; call: ConversationCall | null }) {
  const here = useHere(where, channel);
  const wayOn = useWayOn(where, channel);
  const offered = useRings(where) || wayOn;
  if (here) return null;
  // A call this account is in on another device is joined all the same.
  const joining = call !== null;
  return (
    <span className="call-start">
      {joining && !call.mine && <span className="call-status">Call in progress</span>}
      {!offered && (
        <button
          className={joining ? "primary accept" : "icon-button"}
          disabled={!place}
          title={place ? (joining ? undefined : "Call") : "You can't call in this conversation"}
          aria-label={joining ? "Join the call" : "Call"}
          onPointerEnter={calls.warm}
          onClick={() => place && void calls.join(place)}
        >
          <PhoneIcon size={joining ? 16 : 20} />
          {joining && "Join"}
        </button>
      )}
    </span>
  );
}

/// A voice channel: joins its call, and lists who is in it. While this
/// device is in the call, the list is the call's group, which says who
/// can hear; otherwise it is the server's word.
export function VoiceChannel({ channel, host, members }: { channel: Channel; host: string; members: Map<string, Member> }) {
  const here = useHere(host, channel.id);
  return (
    <div className="voice-channel">
      <button
        className={here ? "channel active" : "channel"}
        disabled={!channel.canConnect}
        title={channel.canConnect ? undefined : "You can't join this channel's calls"}
        aria-label={here ? `${channel.name}, you're in this call` : `Join ${channel.name}`}
        onPointerEnter={calls.warm}
        onClick={() => {
          if (here) return;
          const { id, name, canSpeak, canVideo, canShareScreen } = channel;
          void calls.join({ where: host, channel: id, title: name, kind: "community", canSpeak, canVideo, canShareScreen });
        }}
      >
        <span className="sigil" aria-hidden="true">
          <SpeakerIcon size={16} />
        </span>
        <span className="channel-name">{channel.name}</span>
      </button>
      {here ? (
        <Here name={channel.name} />
      ) : (
        channel.voice.length > 0 && (
          <ul className="voice-people" aria-label={`In ${channel.name}`}>
            {channel.voice.map((p) => {
              const member = members.get(p.identity);
              const name = member ? member.nickname || member.name : "Someone";
              return (
                <li key={p.device}>
                  <Avatar name={name} of={member?.address} size="small" />
                  <span className="person-plain">{name}</span>
                </li>
              );
            })}
          </ul>
        )
      )}
    </div>
  );
}

/// The people of the call this device is in. While the pictures beside the
/// list show each of them, the list gives way to how many they are.
function Here({ name }: { name: string }) {
  const pictured = useCall((v) => !!v.call?.participants.some((p) => p.video || p.screen));
  const { hidden } = useView();
  const count = useCount();
  const staged = pictured && !hidden;
  return (
    <>
      <CallPeople label={`In ${name}`} className={staged ? "pictured" : ""} />
      {staged && <p className="pictured-count">{count === 1 ? "Only you" : `${count} in this call`}</p>}
    </>
  );
}

/// The conversation's call, for the lines in its log to call back with.
export const CallBack = createContext<CallPlace | null>(null);

/// The line a call leaves in its conversation when it wasn't answered.
export const CallLine = memo(function CallLine({
  id,
  note,
  mine,
  name,
  time,
  iso,
  full,
  focused,
  last,
}: {
  id: number;
  note: CallNote;
  mine: boolean;
  name: string;
  time: string;
  iso: string;
  full: string;
  focused: boolean;
  /// The newest such line, which offers to call while the header offers
  /// no call to join and the bar no way back.
  last: boolean;
}) {
  const place = useContext(CallBack);
  const missed = note === "missed";
  const text = missed
    ? mine
      ? "You called. No one answered."
      : `Missed call from ${name}`
    : mine
      ? "You declined a call."
      : `${name} declined your call.`;
  return (
    <div className={`call-line${missed && !mine ? " missed" : ""}${focused ? " focused" : ""}`} id={`message-${id}`} data-message={id}>
      {missed ? <PhoneMissedIcon size={16} /> : <PhoneOffIcon size={16} />}
      <span title={text}>{text}</span>
      <time className="muted" dateTime={iso} title={full}>
        {time}
      </time>
      {last && place && !place.underWay && <Again place={place} word={missed === mine ? "Call again" : "Call back"} />}
    </div>
  );
});

function Again({ place, word }: { place: CallPlace; word: string }) {
  const here = useHere(place.where, place.channel);
  const offered = useWayOn(place.where, place.channel);
  if (here || offered) return null;
  return (
    <button type="button" className="link" onPointerEnter={calls.warm} onClick={() => void calls.join(place)}>
      {word}
    </button>
  );
}
