// The parts of Jitsi's RNNoise build (@jitsi/rnnoise-wasm) that
// noiseWorklet.ts uses: an Emscripten module whose WebAssembly is inlined,
// so it loads without a fetch, as an audio worklet needs.
declare module "@jitsi/rnnoise-wasm/dist/rnnoise-sync.js" {
  export interface RNNoiseModule {
    HEAPF32: Float32Array;
    _malloc(bytes: number): number;
    _free(pointer: number): void;
    _rnnoise_create(): number;
    _rnnoise_destroy(state: number): void;
    /// Denoises 480 samples at `input` into `output`; returns the chance
    /// (0 to 1) that the frame holds speech.
    _rnnoise_process_frame(state: number, output: number, input: number): number;
  }
  export default function createRNNWasmModuleSync(): RNNoiseModule;
}
