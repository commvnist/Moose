// Strong noise suppression (src/noiseWorklet.ts): the built worklet,
// loaded on the app's own origin under the server's content security
// policy, removes steady noise and lets a voice through. A voice-like
// sound here is a 140 Hz tone with its harmonics, a few raised as vowels'
// formants raise them, swelling three times a second.

import { readdirSync } from "node:fs";
import { test, expect } from "@playwright/test";
import { watchConsole } from "./console";

watchConsole();

const worklet = readdirSync(new URL("../dist/assets", import.meta.url)).find((f) => /^noiseWorklet-.*\.js$/.test(f));

test("the noise filter removes steady noise and keeps a voice", async ({ page }) => {
  expect(worklet, "build the app first: npm run build").toBeDefined();
  await page.goto("/");
  const level = await page.evaluate(async (url) => {
    const rate = 48_000;
    const samples = rate * 2;
    /// The RMS level of what comes out, over the second half (the filter
    /// adapts over the first), for `sound` at sample i.
    const through = async (sound: (i: number) => number) => {
      const context = new OfflineAudioContext(1, samples, rate);
      await context.audioWorklet.addModule(url);
      const buffer = context.createBuffer(1, samples, rate);
      buffer.getChannelData(0).forEach((_, i, data) => (data[i] = sound(i)));
      const source = context.createBufferSource();
      source.buffer = buffer;
      const filter = new AudioWorkletNode(context, "comvoip-denoise", {
        channelCount: 1,
        channelCountMode: "explicit",
        outputChannelCount: [1],
      });
      source.connect(filter).connect(context.destination);
      source.start();
      const out = (await context.startRendering()).getChannelData(0).slice(samples / 2);
      return Math.sqrt(out.reduce((sum, x) => sum + x * x, 0) / out.length);
    };
    let seed = 1;
    const random = () => ((seed = (seed * 1_103_515_245 + 12_345) % 2 ** 31) / 2 ** 31) * 2 - 1;
    const voice = (i: number) => {
      const t = i / rate;
      let v = 0;
      for (let h = 1; h < 20; h++) v += (Math.sin(2 * Math.PI * 140 * h * t) / h) * (h === 5 || h === 6 || h === 14 ? 3 : 1);
      return v * 0.08 * (0.6 + 0.4 * Math.sin(2 * Math.PI * 3 * t));
    };
    return { noise: await through(() => random() * 0.3), voice: await through(voice) };
  }, `/assets/${worklet}`);
  // In: noise at RMS 0.17, the voice at 0.055.
  expect(level.noise).toBeLessThan(0.002);
  expect(level.voice).toBeGreaterThan(0.03);
});

test("once the noise filter's output starts, it never drops a stretch of samples", async ({ page }) => {
  expect(worklet, "build the app first: npm run build").toBeDefined();
  await page.goto("/");
  // A 128-sample render block that finds fewer than 128 filtered samples
  // queued leaves the rest of the block silent: a click in the voice.
  const gaps = await page.evaluate(async (url) => {
    const rate = 48_000;
    const samples = rate / 2;
    const context = new OfflineAudioContext(1, samples, rate);
    await context.audioWorklet.addModule(url);
    const buffer = context.createBuffer(1, samples, rate);
    buffer.getChannelData(0).forEach((_, i, data) => {
      const t = i / rate;
      let v = 0;
      for (let h = 1; h < 20; h++) v += Math.sin(2 * Math.PI * 140 * h * t) / h;
      data[i] = v * 0.1;
    });
    const source = context.createBufferSource();
    source.buffer = buffer;
    const filter = new AudioWorkletNode(context, "comvoip-denoise", {
      channelCount: 1,
      channelCountMode: "explicit",
      outputChannelCount: [1],
    });
    source.connect(filter).connect(context.destination);
    source.start();
    const out = (await context.startRendering()).getChannelData(0);
    const first = out.findIndex((x) => x !== 0);
    // Runs of 16 or more exact zeros after the first sound.
    const found: number[] = [];
    let run = 0;
    for (let i = first; i < out.length; i++) {
      run = out[i] === 0 ? run + 1 : 0;
      if (run === 16) found.push(i - 15);
    }
    return { first, found };
  }, `/assets/${worklet}`);
  expect(gaps.first).toBeGreaterThanOrEqual(0);
  expect(gaps.found).toEqual([]);
});
