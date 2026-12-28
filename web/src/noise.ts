// Strong noise suppression: a LiveKit track processor that runs the
// microphone through RNNoise in an audio worklet (noiseWorklet.ts) on
// this device, and sends what comes out. Nothing leaves the device but the
// cleaned audio, encrypted as any other.

import type { AudioProcessorOptions, Track, TrackProcessor } from "livekit-client";
import { keepAwake } from "./awake";
import workletUrl from "./noiseWorklet.ts?worker&url";

/// RNNoise works on 48 kHz audio; the browser resamples the microphone to
/// this context's rate.
const RATE = 48_000;
/// How long the filter may take to start. LiveKit changes nothing else
/// about the microphone meanwhile.
const START_MS = 5_000;

export class NoiseFilter implements TrackProcessor<Track.Kind.Audio, AudioProcessorOptions> {
  name = "rnnoise";
  processedTrack?: MediaStreamTrack;
  /// The microphone as captured, before the filter: what a level meter
  /// reads, since LiveKit mutes by disabling it.
  input?: MediaStreamTrack;
  private context: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;

  /// `failed` is called when a filter that had started can't go on.
  constructor(private failed: (error: unknown) => void) {}

  async init({ track }: AudioProcessorOptions) {
    await this.start(track);
  }

  /// LiveKit captured the microphone again, on another device or after a
  /// new connection. Were this to throw, it would send nothing; without a
  /// processed track it sends the microphone as captured.
  async restart({ track }: AudioProcessorOptions) {
    await this.destroy();
    try {
      await this.start(track);
    } catch (e) {
      this.failed(e);
    }
  }

  async destroy() {
    this.node?.port.postMessage("stop");
    this.node?.disconnect();
    this.node = null;
    this.processedTrack?.stop();
    this.processedTrack = undefined;
    const context = this.context;
    this.context = null;
    await context?.close().catch(() => undefined);
  }

  private async start(track: MediaStreamTrack) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("the noise filter took too long to start")), START_MS);
    });
    try {
      await Promise.race([this.build(track), late]);
    } catch (e) {
      await this.destroy();
      throw e;
    } finally {
      clearTimeout(timer);
    }
  }

  private async build(track: MediaStreamTrack) {
    this.input = track;
    const context = new AudioContext({ sampleRate: RATE, latencyHint: "interactive" });
    this.context = context;
    await context.audioWorklet.addModule(workletUrl);
    if (this.context !== context) return;
    const node = new AudioWorkletNode(context, "moose-denoise", {
      numberOfInputs: 1,
      numberOfOutputs: 1,
      channelCount: 1,
      channelCountMode: "explicit",
      outputChannelCount: [1],
    });
    this.node = node;
    // It gives only silence from then on.
    node.onprocessorerror = () => {
      if (this.node === node) this.failed(new Error("the noise filter stopped"));
    };
    const out = context.createMediaStreamDestination();
    out.channelCount = 1;
    context.createMediaStreamSource(new MediaStream([track])).connect(node).connect(out);
    this.processedTrack = out.stream.getAudioTracks()[0];
    // A context made outside a click may start suspended; the call was
    // joined from one, so resuming is allowed.
    if (context.state !== "running") await context.resume();
    keepAwake(context);
  }
}
