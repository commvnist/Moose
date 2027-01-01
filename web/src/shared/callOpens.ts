// Notices in LiveKit's worker (callWorker.ts) whose frames come and don't open,
// so that the engine asks for that device's key anew and the person is told.
//
// What LiveKit's page code tells its worker is read from livekit-client 2.26.3,
// as in callFrames.ts. Check it again on any upgrade.

type Frame = RTCEncodedAudioFrame | RTCEncodedVideoFrame;

/// What the worker tells the page: `opens` false each second while frames of
/// `device` come and none opens, true once one does again.
export interface Opens {
  kind: "opens";
  device: string;
  opens: boolean;
}

/// How long frames come unopened before that is said, and how often. Those with
/// more than this between them don't count as coming all the time.
export const UNOPENED_MS = 1_000;

interface Person {
  /// Since when frames have come and none opened, and the last one came.
  since: number | null;
  last: number;
  /// When it was last said that none opens; null while some do.
  said: number | null;
}

interface Asked {
  kind?: unknown;
  operation?: unknown;
  trailer?: Uint8Array;
  trackId?: string;
  previousTrackId?: string;
  participantIdentity?: string;
  readableStream?: ReadableStream<Frame>;
}

export class Openings {
  private people = new Map<string, Person>();
  /// Whose each track is: LiveKit may use one for somebody else later on.
  private tracks = new Map<string, { device: string }>();
  private trailer: Uint8Array | null = null;
  private whose = new WeakMap<Frame, string>();
  /// Frames that show nothing of whether a key is right: empty ones, and those
  /// the call server makes itself.
  private plain = new WeakSet<Frame>();

  constructor(
    private tell: (word: Opens) => void,
    private now: () => number = () => performance.now(),
  ) {}

  /// Takes note of a message of LiveKit's page code, and counts what comes by
  /// the stream in it.
  message(message: unknown) {
    const m = message as { kind?: unknown; data?: Asked } | null;
    const data = m?.data;
    if (typeof data !== "object" || data === null) return;
    if (m!.kind === "setSifTrailer" && data.trailer) this.trailer = data.trailer;
    const received = m!.kind === "decode" || m!.kind === "setEncrypted" || (m!.kind === "updateCodec" && data.operation !== "encode");
    if (!received) return;
    const track = this.track(data);
    if (m!.kind === "decode" && track && data.readableStream) data.readableStream = data.readableStream.pipeThrough(this.counts(track));
  }

  /// As `message`, for the browsers that hand the worker a transformer: what
  /// comes by it, counted.
  transformer(transformer: { options: unknown; readable: ReadableStream<Frame> }): ReadableStream<Frame> | null {
    const options = transformer.options as Asked | null;
    const track = options?.kind === "decode" && this.track(options);
    return track ? transformer.readable.pipeThrough(this.counts(track)) : null;
  }

  private track({ trackId, previousTrackId, participantIdentity }: Asked) {
    if (!trackId || !participantIdentity) return null;
    const track = this.tracks.get(trackId) ?? (previousTrackId ? this.tracks.get(previousTrackId) : undefined) ?? { device: "" };
    if (previousTrackId && previousTrackId !== trackId) this.tracks.delete(previousTrackId);
    track.device = participantIdentity;
    this.tracks.set(trackId, track);
    return track;
  }

  private counts(track: { device: string }) {
    return new TransformStream<Frame, Frame>({
      transform: (frame, controller) => {
        this.came(track.device, frame);
        controller.enqueue(frame);
      },
    });
  }

  private came(device: string, frame: Frame) {
    this.whose.set(frame, device);
    if (this.isPlain(new Uint8Array(frame.data))) return void this.plain.add(frame);
    const now = this.now();
    const person = this.people.get(device) ?? { since: null, last: now, said: null };
    this.people.set(device, person);
    if (person.since === null || now - person.last > UNOPENED_MS) person.since = now;
    person.last = now;
    if (now - person.since < UNOPENED_MS || (person.said !== null && now - person.said < UNOPENED_MS)) return;
    person.said = now;
    this.tell({ kind: "opens", device, opens: false });
  }

  /// `frame` came out of LiveKit's worker, opened.
  opened(frame: Frame) {
    const device = this.whose.get(frame);
    const person = device !== undefined && !this.plain.has(frame) && this.people.get(device);
    if (!person) return;
    person.since = null;
    if (person.said === null) return;
    person.said = null;
    this.tell({ kind: "opens", device: device!, opens: true });
  }

  private isPlain(data: Uint8Array): boolean {
    const { trailer } = this;
    if (data.length === 0) return true;
    return !!trailer?.length && data.length >= trailer.length && trailer.every((byte, i) => byte === data[data.length - trailer.length + i]);
  }
}
