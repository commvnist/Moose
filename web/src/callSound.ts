// Sends a call's sound so that neither the call server nor anyone watching
// the network can tell from it who speaks when, how loudly, or what is said.
//
// End-to-end encryption hides the sound itself, but not the size of each
// packet, whether one is sent at all, nor two things sent beside it: how loud
// it is, in a header extension for the call server, and the first byte of
// each Opus packet, which LiveKit's worker leaves readable and which names
// the way it was coded. So the encoder works at a constant bitrate and sends
// silence as it does speech; the loudness isn't sent; each packet is padded
// to one size before it is encrypted, in the way Opus itself has for it (RFC
// 6716, section 3.2.5), which every decoder takes, older apps' included.
//
// That first byte tells speech from silence at any rate that saves data. So
// where everyone in the call has an app that can open it, the whole packet is
// put behind two bytes that are always the same, of which LiveKit's worker
// then encrypts the second and all that follows. Where someone's can't, the
// bitrate is one at which Opus codes speech and silence alike (voice.ts).
//
// What LiveKit's page code and worker pass each other is read from
// livekit-client 2.26.3, as in callFrames.ts. Check it again on any upgrade.

const LOUDNESS = "urn:ietf:params:rtp-hdrext:ssrc-audio-level";

/// `sdp`, the other side's answer or offer, asking for sound sent evenly:
/// a constant bitrate, nothing left out in silence, no copy of the packet
/// before (its size and the way of coding would follow the sound), and no
/// word of how loud it is. With `ptime`, a packet leaves every so many
/// milliseconds rather than every 20.
export function evenly(sdp: string, ptime: number | null = null): string {
  const opus = new Set([...sdp.matchAll(/^a=rtpmap:(\d+) opus\//gim)].map((m) => m[1]));
  const wanted = ["useinbandfec=0", "usedtx=0", "cbr=1"];
  const told = new Set<string>();
  const lines = sdp
    .split("\r\n")
    .filter((line) => !(line.startsWith("a=extmap:") && line.includes(LOUDNESS)) && !(ptime && /^a=(max)?ptime:/.test(line)));
  const out = lines.map((line) => {
    const [, type, parameters] = /^a=fmtp:(\d+) (.*)$/.exec(line) ?? [];
    if (!type || !opus.has(type)) return line;
    told.add(type);
    const kept = parameters!.split(";").filter((p) => !/^\s*(useinbandfec|usedtx|cbr)=/.test(p) && p.trim());
    return `a=fmtp:${type} ${[...kept, ...wanted].join(";")}`;
  });
  return out
    .flatMap((line) => {
      const type = /^a=rtpmap:(\d+) opus\//i.exec(line)?.[1];
      const more = type && !told.has(type) ? [`a=fmtp:${type} ${wanted.join(";")}`] : [];
      return type && ptime ? [line, ...more, `a=ptime:${ptime}`] : [line, ...more];
    })
    .join("\r\n");
}

/// Has every connection this page makes from now on send its sound evenly, a
/// packet each `ptime()` milliseconds (null: 20).
export function sendEvenly(ptime: () => number | null = () => null) {
  const connection = RTCPeerConnection.prototype;
  const set = connection.setRemoteDescription as (d: RTCSessionDescriptionInit) => Promise<void>;
  connection.setRemoteDescription = function (this: RTCPeerConnection, d: RTCSessionDescriptionInit) {
    return set.call(this, d.sdp ? { type: d.type, sdp: evenly(d.sdp, ptime()) } : d);
  } as typeof connection.setRemoteDescription;
}

/// The Opus packet `packet` as one of `size` bytes that decodes to the same,
/// or as small as that form of it is where that is more. Null for what isn't
/// a whole Opus packet.
export function padded(packet: Uint8Array, size: number): Uint8Array | null {
  if (packet.length === 0) return null;
  const toc = packet[0]!;
  let count: number;
  let body: Uint8Array;
  switch (toc & 3) {
    case 0:
      [count, body] = [1, packet.subarray(1)];
      break;
    case 1:
      [count, body] = [2, packet.subarray(1)];
      break;
    case 2:
      // Two frames of different sizes, the first's told before them.
      [count, body] = [2 | 0x80, packet.subarray(1)];
      break;
    default: {
      // Any number of frames, padded already perhaps.
      if (packet.length < 2) return null;
      count = packet[1]! & ~0x40;
      let start = 2;
      let end = packet.length;
      if (packet[1]! & 0x40) {
        for (let more = 255; more === 255; ) {
          if (start >= end) return null;
          more = packet[start++]!;
          end -= more === 255 ? 254 : more;
        }
      }
      if (end < start) return null;
      body = packet.subarray(start, end);
    }
  }
  const extra = Math.max(0, size - 2 - body.length);
  const out = new Uint8Array(2 + body.length + extra);
  out[0] = toc | 3;
  out[1] = count | (extra ? 0x40 : 0);
  let at = 2;
  if (extra) {
    // Each 255 stands for itself and 254 bytes of padding; the last for
    // itself and as many as it says.
    const full = Math.floor((extra - 1) / 255);
    out.fill(255, at, at + full);
    at += full;
    out[at++] = extra - 1 - 255 * full;
  }
  out.set(body, at);
  return out;
}

/// How long the frames of a packet with the first byte `toc` are, in ms.
function frameMs(toc: number): number {
  const way = toc >> 3;
  if (way < 12) return [10, 20, 40, 60][way & 3]!;
  if (way < 16) return [10, 20][way & 1]!;
  return [2.5, 5, 10, 20][way & 3]!;
}

/// How many frames `packet`, a whole one, has.
const frameCount = (packet: Uint8Array) => [1, 2, 2, packet[1]! & 63][packet[0]! & 3]!;

/// `count` frames of silence, each coded as `toc` says: as Opus has it for
/// its low-delay coding, and else an empty frame, for which a decoder fades
/// out.
function silence(toc: number, count: number): Uint8Array {
  const frame = toc >> 3 < 16 ? [] : [0xff, 0xfe];
  return new Uint8Array([toc | 3, count, ...Array.from({ length: count }, () => frame).flat()]);
}

/// Silence as long as `packet`, a whole one, and coded as it is, which can't
/// be told from it by its first byte.
export const silent = (packet: Uint8Array): Uint8Array => silence(packet[0]!, frameCount(packet));

/// The sounds sent as silence now: with push to talk, the microphone's while
/// the key isn't held, so that a packet leaves all the same.
const hushed = new Set<unknown>();

/// What the page tells its worker (callWorker.ts) of the sound `track`.
export interface Hush {
  kind: "hush";
  track: string;
  on: boolean;
}

/// Takes a `Hush`; false for any other message.
export function hush(message: unknown): boolean {
  const m = message as Partial<Hush> | null;
  if (m?.kind !== "hush") return false;
  if (m.on) hushed.add(m.track);
  else hushed.delete(m.track);
  return true;
}

/// How packets are sent now, as the page last told the worker: `sealed`, all
/// of each behind the same two bytes; `strict`, for a bitrate at which the
/// first byte would tell, never one with another first byte than sound at a
/// high bitrate has.
let form = { sealed: false, strict: false };

/// What the page tells its worker of how to send sound.
export interface Form {
  kind: "form";
  sealed: boolean;
  strict: boolean;
}

/// Takes a `Form`; false for any other message.
export function take(message: unknown): boolean {
  const m = message as Partial<Form> | null;
  if (m?.kind !== "form") return false;
  form = { sealed: m.sealed === true, strict: m.strict === true };
  return true;
}

/// How Opus codes sound at a high bitrate: all its frequencies, 20 ms a
/// frame, and one more bit where it is in stereo.
const FULL = 0xf8;
const STEREO = 4;
/// What a sealed packet begins with. The first byte is the one that sound at
/// a high bitrate has once padded; the second says that no frame follows,
/// which no real packet does, so an app that can't open it plays nothing.
const SEAL = [FULL | 3, 0] as const;

/// `packet` behind the seal.
export function sealed(packet: Uint8Array): Uint8Array {
  const out = new Uint8Array(SEAL.length + packet.length);
  out.set(SEAL);
  out.set(packet, SEAL.length);
  return out;
}

/// What is in `packet` behind the seal, or as it is where it has none.
export function opened(packet: Uint8Array): Uint8Array {
  return packet[0] === SEAL[0] && packet[1] === SEAL[1] ? packet.slice(SEAL.length) : packet;
}

/// The step packets' size grows by, where the encoder makes a larger one.
const STEP = 32;
/// What a sealed one has from the first on, however small the encoder starts:
/// as much as one takes at the bitrate they are for.
const SEALED = 128;

/// How far apart the moments are at which packets may leave, in ms.
const BEAT = 5;
/// How many of them a packet waits, and the most, unless others wait before it.
const WAITS = 3;
const MOST_WAITS = 4;

/// Has packets leave at a steady beat, as a rule 10 to 15 ms after they come,
/// and at most 20. An encoder takes a little longer over some sounds than over
/// others, which would show in when each leaves. The beat runs by itself: a
/// timer set for each packet would pass on part of when it came.
///
/// Packets that come at once, as after the computer was busy, leave one a beat
/// until none is behind. That goes by when they came alone, never by what is
/// in them.
class Beat {
  private timer: ReturnType<typeof setInterval> | null = null;
  private began = 0;
  /// When the last one given leaves, in beats since it began.
  private last = 0;
  private waiting: { at: number; go: () => void }[] = [];

  /// By the clock and not by how often the timer came, which may be late.
  private now = () => Math.round((performance.now() - this.began) / BEAT);

  /// Has `go` send a packet of `ms` that came now.
  give(ms: number, go: () => void) {
    // Where the timer comes too seldom, as on a phone that saves power.
    this.leave(this.now() - 2);
    if (this.timer === null) {
      this.began = performance.now();
      this.last = -Infinity;
      this.timer = setInterval(() => this.leave(this.now()), BEAT);
    }
    const now = this.now();
    let at = this.last + Math.round(ms / BEAT);
    // Out of step: the first one, one that comes late, or clocks that differ.
    if (at <= now || at > now + MOST_WAITS) at = now + WAITS;
    this.last = Math.max(at, this.last + 1);
    this.waiting.push({ at: this.last, go });
  }

  /// Sends those that wait, as nothing comes after them.
  end() {
    this.leave(Infinity);
  }

  private leave(until: number) {
    while (this.waiting.length && this.waiting[0]!.at <= until) this.waiting.shift()!.go();
    // Nothing for a second: whoever speaks next starts it again.
    if (this.timer !== null && !this.waiting.length && until > this.last + 1000 / BEAT) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }
}

/// Pads each Opus packet that passes to the size of the largest so far, so
/// that all are of one size within the first few, sealed or not. Pictures
/// pass as they are.
export function evenPackets(track?: unknown): TransformStream<RTCEncodedAudioFrame | RTCEncodedVideoFrame, RTCEncodedAudioFrame | RTCEncodedVideoFrame> {
  let size = 0;
  let stereo: number | null = null;
  const beat = new Beat();
  return new TransformStream({
    transform(frame, controller) {
      if (!("type" in frame)) {
        const packet = new Uint8Array(frame.data);
        const least = padded(packet, 0);
        if (least) {
          const { sealed: seal, strict } = form;
          size = Math.max(size, seal ? SEALED : 0, Math.ceil((least.length + SEAL.length) / STEP) * STEP);
          const full = (packet[0]! & ~7) === FULL;
          if (full || stereo === null) stereo = packet[0]! & STEREO;
          const ms = frameCount(packet) * frameMs(packet[0]!);
          const sound = !seal && strict && !full ? silence(FULL | stereo, Math.max(1, Math.round(ms / 20))) : hushed.has(track) ? silent(packet) : packet;
          frame.data = (seal ? sealed(padded(sound, size - SEAL.length)!) : padded(sound, size)!).buffer as ArrayBuffer;
          // Not waited for here, or the next one would come only after it.
          return beat.give(ms, () => {
            try {
              controller.enqueue(frame);
            } catch {
              // The call ended meanwhile.
            }
          });
        } else if (hushed.has(track) || form.sealed || form.strict) return;
      }
      controller.enqueue(frame);
    },
    flush: () => beat.end(),
  });
}

/// Opens each sealed Opus packet that passes.
export function openPackets(): TransformStream<RTCEncodedAudioFrame | RTCEncodedVideoFrame, RTCEncodedAudioFrame | RTCEncodedVideoFrame> {
  return new TransformStream({
    transform(frame, controller) {
      if (!("type" in frame)) {
        const packet = new Uint8Array(frame.data);
        const inside = opened(packet);
        if (inside !== packet) frame.data = inside.buffer as ArrayBuffer;
      }
      controller.enqueue(frame);
    },
  });
}

/// `writable`, with what is written to it opened first.
function opening(writable: WritableStream): WritableStream {
  const open = openPackets();
  // LiveKit's worker sees a stream that ended by the one it writes to.
  open.readable.pipeTo(writable).catch(() => undefined);
  return open.writable;
}

/// A message LiveKit's page code sends its worker, with the packets this
/// device sends made even before the worker encrypts them, and those it gets
/// opened after it decrypted them.
export function evenMessage(message: unknown): void {
  const m = message as { kind?: unknown; data?: { readableStream?: ReadableStream; writableStream?: WritableStream; trackId?: unknown } } | null;
  if (m?.kind === "encode" && m.data?.readableStream) {
    m.data.readableStream = m.data.readableStream.pipeThrough(evenPackets(m.data.trackId));
  }
  if (m?.kind === "decode" && m.data?.writableStream) m.data.writableStream = opening(m.data.writableStream);
}

/// As `evenMessage`, for the browsers that hand the worker a transformer.
export function evenTransformer<T extends { readable: ReadableStream; writable: WritableStream; options: unknown }>(transformer: T): T {
  const options = transformer.options as { kind?: unknown; trackId?: unknown } | null;
  if (options?.kind !== "encode" && options?.kind !== "decode") return transformer;
  const own: Record<PropertyKey, unknown> =
    options.kind === "encode"
      ? { readable: transformer.readable.pipeThrough(evenPackets(options.trackId)) }
      : { writable: opening(transformer.writable) };
  // The rest of it, key frame requests among them, stays the browser's own.
  return new Proxy(transformer, {
    get(target, name) {
      if (name in own) return own[name];
      const value = Reflect.get(target, name, target) as unknown;
      return typeof value === "function" ? (value as (...a: unknown[]) => unknown).bind(target) : value;
    },
  });
}
