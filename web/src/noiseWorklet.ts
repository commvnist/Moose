// The audio worklet that removes background noise from the microphone
// with RNNoise (Jitsi's WebAssembly build, @jitsi/rnnoise-wasm), at 48 kHz
// mono, one 480-sample (10 ms) frame at a time. See noise.ts.

import createRNNWasmModuleSync from "@jitsi/rnnoise-wasm/dist/rnnoise-sync.js";

// The worklet scope's own names, which TypeScript's DOM types lack.
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

const FRAME = 480;
const QUEUE = 4 * FRAME;
/// Output starts once one whole frame is queued, led by this much silence:
/// 480-sample frames arrive unevenly against 128-sample render blocks
/// (four frames to fifteen blocks), and without the lead two blocks in the
/// first fifteen would find the queue short and leave a gap. With it no
/// block ever does, and the filter adds about 10 ms of delay as before.
const LEAD = 64;

class Denoiser extends AudioWorkletProcessor {
  private module = createRNNWasmModuleSync();
  private state = this.module._rnnoise_create();
  private frame = this.module._malloc(FRAME * 4);
  private input = new Float32Array(FRAME);
  private filled = 0;
  private queue = new Float32Array(QUEUE);
  private head = 0;
  private queued = 0;
  private started = false;
  /// Samples of the lead still to play.
  private lead = 0;
  private stopped = false;

  constructor() {
    super();
    this.port.onmessage = () => this.stop();
  }

  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    if (this.stopped) return false;
    const input = inputs[0]?.[0];
    const output = outputs[0][0];
    if (input) {
      for (const sample of input) {
        this.input[this.filled++] = sample;
        if (this.filled === FRAME) this.denoise();
      }
    }
    if (!this.started && this.queued >= FRAME) {
      this.started = true;
      this.lead = LEAD;
    }
    if (!this.started) return true;
    let i = 0;
    // The output starts silent; the lead stays so.
    for (; i < output.length && this.lead > 0; i++) this.lead--;
    for (; i < output.length && this.queued > 0; i++, this.queued--) {
      output[i] = this.queue[this.head];
      this.head = (this.head + 1) % QUEUE;
    }
    return true;
  }

  /// Runs one frame through RNNoise, which reads and writes samples in
  /// 16-bit range, and queues the result.
  private denoise() {
    this.filled = 0;
    // The heap's view is taken again each time: it changes if memory grows.
    const heap: Float32Array = this.module.HEAPF32;
    const at = this.frame / 4;
    for (let i = 0; i < FRAME; i++) heap[at + i] = this.input[i] * 32768;
    this.module._rnnoise_process_frame(this.state, this.frame, this.frame);
    const tail = (this.head + this.queued) % QUEUE;
    for (let i = 0; i < FRAME; i++) {
      if (this.queued === QUEUE) break;
      this.queue[(tail + i) % QUEUE] = heap[at + i] / 32768;
      this.queued++;
    }
  }

  private stop() {
    if (this.stopped) return;
    this.stopped = true;
    this.module._rnnoise_destroy(this.state);
    this.module._free(this.frame);
  }
}

registerProcessor("comvoip-denoise", Denoiser);
