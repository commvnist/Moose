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
// 6716, section 3.2.5), which every decoder takes, older apps' included; and
// the bitrate (voice.ts) is one at which Opus codes speech and silence alike.
//
// What LiveKit's page code and worker pass each other is read from
// livekit-client 2.26.3, as in callFrames.ts. Check it again on any upgrade.

const LOUDNESS = "urn:ietf:params:rtp-hdrext:ssrc-audio-level";

/// `sdp`, the other side's answer or offer, asking for sound sent evenly:
/// a constant bitrate, nothing left out in silence, no copy of the packet
/// before (its size and the way of coding would follow the sound), and no
/// word of how loud it is.
export function evenly(sdp: string): string {
  const opus = new Set([...sdp.matchAll(/^a=rtpmap:(\d+) opus\//gim)].map((m) => m[1]));
  const wanted = ["useinbandfec=0", "usedtx=0", "cbr=1"];
  const told = new Set<string>();
  const lines = sdp.split("\r\n").filter((line) => !(line.startsWith("a=extmap:") && line.includes(LOUDNESS)));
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
      return type && !told.has(type) ? [line, `a=fmtp:${type} ${wanted.join(";")}`] : [line];
    })
    .join("\r\n");
}

/// Has every connection this page makes from now on send its sound evenly.
export function sendEvenly() {
  const connection = RTCPeerConnection.prototype;
  const set = connection.setRemoteDescription as (d: RTCSessionDescriptionInit) => Promise<void>;
  connection.setRemoteDescription = function (this: RTCPeerConnection, d: RTCSessionDescriptionInit) {
    return set.call(this, d.sdp ? { type: d.type, sdp: evenly(d.sdp) } : d);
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

/// Silence coded as `packet` is, which can't be told from it by its first
/// byte: as Opus has it for its low-delay coding, and else an empty frame,
/// for which a decoder fades out.
export function silent(packet: Uint8Array): Uint8Array {
  const alone = packet[0]! & ~3;
  return new Uint8Array(packet[0]! >> 3 < 16 ? [alone] : [alone, 0xff, 0xfe]);
}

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

/// The step packets' size grows by, where the encoder makes a larger one.
const STEP = 32;

/// Pads each Opus packet that passes to the size of the largest so far, so
/// that all are of one size within the first few. Pictures pass as they are.
export function evenPackets(track?: unknown): TransformStream<RTCEncodedAudioFrame | RTCEncodedVideoFrame, RTCEncodedAudioFrame | RTCEncodedVideoFrame> {
  let size = 0;
  return new TransformStream({
    transform(frame, controller) {
      if (!("type" in frame)) {
        const packet = new Uint8Array(frame.data);
        const least = padded(packet, 0);
        if (least) {
          size = Math.max(size, Math.ceil(least.length / STEP) * STEP);
          frame.data = padded(hushed.has(track) ? silent(packet) : packet, size)!.buffer as ArrayBuffer;
        } else if (hushed.has(track)) return;
      }
      controller.enqueue(frame);
    },
  });
}

/// A message LiveKit's page code sends its worker, with the packets this
/// device sends made even before the worker encrypts them.
export function evenMessage(message: unknown): void {
  const m = message as { kind?: unknown; data?: { readableStream?: ReadableStream; trackId?: unknown } } | null;
  if (m?.kind === "encode" && m.data?.readableStream) {
    m.data.readableStream = m.data.readableStream.pipeThrough(evenPackets(m.data.trackId));
  }
}

/// As `evenMessage`, for the browsers that hand the worker a transformer.
export function evenTransformer<T extends { readable: ReadableStream; writable: WritableStream; options: unknown }>(transformer: T): T {
  const options = transformer.options as { kind?: unknown; trackId?: unknown } | null;
  if (options?.kind !== "encode") return transformer;
  const readable = transformer.readable.pipeThrough(evenPackets(options.trackId));
  // The rest of it, key frame requests among them, stays the browser's own.
  return new Proxy(transformer, {
    get(target, name) {
      if (name === "readable") return readable;
      const value = Reflect.get(target, name, target) as unknown;
      return typeof value === "function" ? (value as (...a: unknown[]) => unknown).bind(target) : value;
    },
  });
}
