// The people and shared screens of the call, above what is open: one
// picture large with the rest in a strip, or all of them the same size.
// Without any picture it is a row of names, in the call's conversation.

import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { sameList } from "../callState";
import { ChevronDownIcon, ChevronUpIcon, MaximizeIcon, MinimizeIcon } from "../icons";
import { Avatar } from "../ui/Avatar";
import { useBack } from "../ui/back";
import { CallBar, CallControls, CallWords } from "./CallBar";
import { CallPeople, Muted, PersonName, QualityBars, useName, Verified } from "./CallPerson";
import { calls, useCall, useCount, usePerson } from "./live";
import { grid, keyOf, largeOf, type Picture } from "./tiles";
import { newestScreens, setView, useView } from "./view";
import "../calls.css";

/// From this wide, the others stand beside the large picture, not under it.
const BESIDE = 900;

/// The call at the top of what is open: its bar where the list that holds
/// it isn't beside this, and its people. `where` is the place shown.
export const CallSide = memo(function CallSide({ where }: { where: string | null }) {
  const pictured = useCall((v) => !!v.call?.participants.some((p) => p.video || p.screen));
  const place = useCall((v) => v.call?.place);
  const { hidden } = useView();
  const ref = useRef<HTMLDivElement>(null);
  // What calls.css goes by on what holds this: whether the person writes
  // there, and whether there are pictures to stand beside it.
  useEffect(() => {
    const pane = ref.current!.parentElement!;
    const writing = () => pane.toggleAttribute("data-writing", !!document.activeElement?.closest(".composer"));
    // Focus has no place yet while it moves.
    const left = () => setTimeout(writing);
    pane.addEventListener("focusin", writing);
    pane.addEventListener("focusout", left);
    return () => {
      pane.removeEventListener("focusin", writing);
      pane.removeEventListener("focusout", left);
    };
  }, []);
  useLayoutEffect(() => {
    ref.current!.parentElement!.toggleAttribute("data-pictures", pictured && !hidden);
  }, [pictured, hidden]);
  return (
    <div ref={ref} className="call-side">
      <div className="one-pane-only pane-call">
        <CallBar />
      </div>
      {pictured ? (
        <CallStage />
      ) : (
        place &&
        place.where === where &&
        // A voice channel's people are in the list, where that is beside.
        !place.test && <CallPeople label="In this call" className={`call-people ${place.kind}`} />
      )}
    </div>
  );
});

function CallStage() {
  const title = useCall((v) => v.call?.title);
  const mine = useCall((v) => v.call?.participants.find((p) => p.me)?.device);
  // Each person once, after the screens being shared.
  const keys = useCall(
    (v) => [
      ...(v.call?.participants ?? []).filter((p) => p.screen).map((p) => keyOf({ device: p.device, kind: "screen" })),
      ...(v.call?.participants ?? []).map((p) => keyOf({ device: p.device, kind: "camera" })),
    ],
    sameList,
  );
  const count = useCount();
  const { large: chosen, hidden, whole } = useView();
  const pictures = keys.map((k) => {
    const [kind, device] = k.split(" ");
    return { device, kind } as Picture;
  });
  const large = largeOf(pictures, chosen, mine, newestScreens());
  const close = useCallback(() => setView({ whole: false }), []);
  useBack(whole, close);
  useLayoutEffect(() => {
    if (!whole) return;
    document.documentElement.dataset.call = "whole";
    return () => {
      delete document.documentElement.dataset.call;
    };
  }, [whole]);
  const toggle = useRef<HTMLButtonElement>(null);
  if (whole && hidden) setView({ hidden: false });
  useLayoutEffect(() => calls.hide(hidden), [hidden]);
  return (
    <section
      className={["call-stage", whole && "whole", hidden && "hidden-pictures"].filter(Boolean).join(" ")}
      aria-label="Video"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !whole || e.defaultPrevented) return;
        e.preventDefault();
        close();
        toggle.current?.focus();
      }}
    >
      <header className="stage-bar">
        <span className="stage-title">
          <strong>{title}</strong>
          <small className="muted">{count === 1 ? "Only you" : `${count} people`}</small>
        </span>
        {large && !hidden && pictures.length > 1 && (
          <button type="button" className="stage-button" onClick={() => setView({ large: "equal" })}>
            Same size
          </button>
        )}
        {!whole && (
          <button type="button" className="stage-button" aria-expanded={!hidden} onClick={() => setView({ hidden: !hidden })}>
            {hidden ? <ChevronDownIcon size={16} /> : <ChevronUpIcon size={16} />}
            {hidden ? "Show" : "Hide"}
          </button>
        )}
        {!hidden && (
          <button
            ref={toggle}
            type="button"
            className="icon-button"
            aria-pressed={whole}
            aria-label="Fill the window"
            title={whole ? "Back beside the chat" : "Fill the window"}
            onClick={() => setView({ whole: !whole })}
          >
            {whole ? <MinimizeIcon size={20} /> : <MaximizeIcon size={20} />}
          </button>
        )}
      </header>
      {!hidden && <Pictures pictures={pictures} large={large} />}
      {whole && (
        <footer className="stage-foot">
          <CallWords />
          <CallControls />
        </footer>
      )}
    </section>
  );
}

function Pictures({ pictures, large }: { pictures: Picture[]; large: string | null }) {
  const area = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 0, height: 0, gap: 0 });
  useLayoutEffect(() => {
    const el = area.current!;
    const read = () => {
      const { clientWidth: width, clientHeight: height } = el;
      // --space-8, which follows the text size.
      const gap = parseFloat(getComputedStyle(document.documentElement).fontSize) / 2;
      setBox((was) => (was.width === width && was.height === height && was.gap === gap ? was : { width, height, gap }));
    };
    read();
    const size = new ResizeObserver(read);
    size.observe(el);
    return () => size.disconnect();
  }, []);
  const rest = large ? pictures.filter((p) => keyOf(p) !== large) : pictures;
  const fit = grid(box.width, box.height, rest.length, box.gap);
  const main = pictures.find((p) => keyOf(p) === large);
  return (
    <div ref={area} className={["pictures", large && "with-large", large && box.width >= BESIDE && "beside"].filter(Boolean).join(" ")}>
      {main && <Tile key="large" device={main.device} kind={main.kind} large />}
      {rest.length > 0 && (
        <div className="tiles" style={large ? undefined : { maxWidth: fit.columns * (fit.width + box.gap) - box.gap }}>
          {rest.map((p) => (
            <Tile key={keyOf(p)} device={p.device} kind={p.kind} large={false} width={large ? undefined : fit.width} />
          ))}
        </div>
      )}
      {main?.kind === "screen" && <Speaker />}
    </div>
  );
}

/// Who speaks, beside a shared screen, where their own picture may be
/// scrolled away. Their picture says it to assistive technology.
function Speaker() {
  const device = useCall((v) => v.call?.participants.find((p) => p.speaking && !p.me)?.device);
  const person = usePerson(device ?? "");
  const { name } = useName(person);
  if (!person) return null;
  return (
    <span className="speaker-name" aria-hidden="true">
      {name}
    </span>
  );
}

const Tile = memo(function Tile({ device, kind, large, width }: Picture & { large: boolean; width?: number }) {
  const person = usePerson(device);
  const { name, address } = useName(person);
  if (!person) return null;
  const screen = kind === "screen";
  const track = screen ? person.screen : person.video;
  const what = screen ? (person.me ? "Your screen" : `${name}'s screen`) : person.me ? "You" : name;
  const speaking = !screen && person.speaking;
  return (
    <figure
      style={width === undefined ? undefined : { width }}
      className={["tile", large && "large", screen && "screen", track && "video", speaking && "speaking", (person.joining || person.leaving) && "joining"].filter(Boolean).join(" ")}
    >
      {track ? (
        <Video track={track} mirrored={person.me && !screen} device={device} kind={kind} remote={!person.me} />
      ) : (
        <Avatar name={name} of={address} size="large" />
      )}
      <button
        type="button"
        className="tile-cover"
        aria-pressed={large}
        aria-label={`${what}, large`}
        title={large ? "Show all the same size" : "Make large"}
        onClick={() => setView({ large: large ? "equal" : keyOf({ device, kind }) })}
      />
      <figcaption>
        {screen ? <span className="person-plain">{what}</span> : <PersonName person={person} name={what} />}
        {!screen && <Verified person={person} />}
        {speaking && <span className="visually-hidden">, speaking</span>}
        {!screen && person.leaving && <span>leaving</span>}
        {!screen && person.muted && !person.joining && !person.leaving && <Muted />}
        {!screen && (person.quality === "poor" || person.quality === "lost") && <QualityBars quality={person.quality} />}
      </figcaption>
    </figure>
  );
});

/// A picture, whole where it is upright or a screen and filling its tile
/// otherwise; the call server is told how large it is shown.
function Video({ track, mirrored, device, kind, remote }: { track: MediaStreamTrack; mirrored: boolean; device: string; kind: Picture["kind"]; remote: boolean }) {
  const ref = useRef<HTMLVideoElement>(null);
  useLayoutEffect(() => {
    const video = ref.current!;
    video.srcObject = new MediaStream([track]);
    const turned = () => video.classList.toggle("upright", video.videoHeight > video.videoWidth);
    video.addEventListener("resize", turned);
    return () => {
      video.removeEventListener("resize", turned);
      video.srcObject = null;
    };
  }, [track]);
  useLayoutEffect(() => {
    if (!remote) return;
    const video = ref.current!;
    // Scrolled out of the strip, or put away while writing, it isn't sent.
    const seen = new IntersectionObserver(([at]) => {
      const { width, height } = at.boundingClientRect;
      const size = at.isIntersecting && width > 0;
      calls.show(device, kind, size ? { width: Math.round(width * devicePixelRatio), height: Math.round(height * devicePixelRatio) } : null);
    });
    const again = new ResizeObserver(() => {
      seen.unobserve(video);
      seen.observe(video);
    });
    again.observe(video);
    return () => {
      again.disconnect();
      seen.disconnect();
      calls.show(device, kind, null);
    };
  }, [remote, device, kind]);
  return <video ref={ref} autoPlay playsInline muted className={mirrored ? "mirrored" : undefined} />;
}
