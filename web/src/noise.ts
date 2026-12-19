// Strong noise suppression: a LiveKit track processor that runs the
// microphone through RNNoise in an audio worklet (noiseWorklet.ts) on
// this device, and sends what comes out. Nothing leaves the device but the
// cleaned audio, encrypted as any other.

import type { AudioProcessorOptions, Track, TrackProcessor } from "livekit-client";
import workletUrl from "./noiseWorklet.ts?worker&url";

/// RNNoise works on 48 kHz audio; the browser resamples the microphone to
/// this context's rate.
const RATE = 48_000;

export class NoiseFilter implements TrackProcessor<Track.Kind.Audio, AudioProcessorOptions> {
  name = "rnnoise";
  processedTrack?: MediaStreamTrack;
  /// The microphone as captured, before the filter: what a level meter
  /// reads, since LiveKit mutes by disabling it.
  input?: MediaStreamTrack;
  private context: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;

  async init({ track }: AudioProcessorOptions) {
    await this.build(track);
  }

  async restart({ track }: AudioProcessorOptions) {
    await this.destroy();
    await this.build(track);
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

  private async build(track: MediaStreamTrack) {
    this.input = track;
    const context = new AudioContext({ sampleRate: RATE, latencyHint: "interactive" });
    this.context = context;
    await context.audioWorklet.addModule(workletUrl);
    const node = new AudioWorkletNode(context, "comvoip-denoise", {
      numberOfInputs: 1,
      numberOfOutputs: 1,
      channelCount: 1,
      channelCountMode: "explicit",
      outputChannelCount: [1],
    });
    this.node = node;
    const out = context.createMediaStreamDestination();
    out.channelCount = 1;
    context.createMediaStreamSource(new MediaStream([track])).connect(node).connect(out);
    this.processedTrack = out.stream.getAudioTracks()[0];
    // A context made outside a click may start suspended; the call was
    // joined from one, so resuming is allowed.
    if (context.state === "suspended") await context.resume();
  }
}
