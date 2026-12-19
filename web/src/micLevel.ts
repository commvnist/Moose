// How loud a microphone is right now, for the speaking light, the "you're
// muted" hint and the microphone test.

/// Measures `track` through an analyser in `context`. Holds its nodes, so
/// the page keeps them alive as long as the meter.
export class LevelMeter {
  private source: MediaStreamAudioSourceNode;
  private analyser: AnalyserNode;
  private samples: Float32Array<ArrayBuffer>;

  constructor(context: AudioContext, track: MediaStreamTrack) {
    this.source = context.createMediaStreamSource(new MediaStream([track]));
    this.analyser = context.createAnalyser();
    this.analyser.fftSize = 2048;
    this.samples = new Float32Array(this.analyser.fftSize);
    this.source.connect(this.analyser);
  }

  /// The RMS of the latest 2048 samples, in -1..1 units (0 to 1).
  level(): number {
    this.analyser.getFloatTimeDomainData(this.samples);
    let sum = 0;
    for (const x of this.samples) sum += x * x;
    return Math.sqrt(sum / this.samples.length);
  }

  stop() {
    this.source.disconnect();
  }
}

/// A level as a share of a meter's width: -60 dBFS (0) to 0 dBFS (1).
export function levelShare(rms: number): number {
  if (rms <= 0) return 0;
  return Math.min(1, Math.max(0, (20 * Math.log10(rms) + 60) / 60));
}
