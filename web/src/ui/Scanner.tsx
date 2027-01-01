// A QR code read with the camera, which is asked for only here.

import { useEffect, useRef } from "react";
import type { ScanFound, ScanPicture } from "../scan.worker";
import { platform } from "../platform";
import engineUrl from "../wasm/moose_wasm_bg.wasm?url";

/// The part of the Barcode Detection API used here, which TypeScript's DOM
/// types don't include yet.
interface BarcodeDetectorLike {
  detect(source: HTMLVideoElement): Promise<{ rawValue: string }[]>;
}
type BarcodeDetectorClass = new (options: { formats: string[] }) => BarcodeDetectorLike;

/// Not in the Android app, whose WebView has one that needs a Google library
/// in the app: used without it, it ends the app.
const detectorClass = () => (platform.inPhoneApp ? null : ((globalThis as { BarcodeDetector?: BarcodeDetectorClass }).BarcodeDetector ?? null));

/// Whether codes can be scanned here: where the browser reads them, and in
/// the Android app, which brings a reader.
export const canScan = () => navigator.mediaDevices !== undefined && (detectorClass() !== null || platform.inPhoneApp);

interface Reader {
  read(video: HTMLVideoElement): Promise<string | null>;
  end(): void;
}

/// Longer sides than this take longer and find no more.
const SIDE = 800;

/// How long one picture may take, and the first, which waits for the reader.
const READ_MS = 5_000;
const START_MS = 20_000;
/// So many of the app's own readers in a row that read no picture: no other
/// one will either.
const BROKEN = 3;

function ownReader(): Reader {
  const worker = new Worker(new URL("../scan.worker.ts", import.meta.url), { type: "module" });
  const engine = fetch(engineUrl).then(async (response) => {
    if (!response.ok) throw new Error(`${engineUrl}: ${response.status}`);
    const bytes = await response.arrayBuffer();
    worker.postMessage({ engine: bytes } satisfies ScanPicture, [bytes]);
  });
  // Said with the first picture.
  engine.catch(() => {});
  let started = false;
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { willReadFrequently: true })!;
  return {
    async read(video) {
      const scale = Math.min(1, SIDE / Math.max(video.videoWidth, video.videoHeight));
      const width = (canvas.width = Math.round(video.videoWidth * scale));
      const height = (canvas.height = Math.round(video.videoHeight * scale));
      if (!width || !height) return null;
      context.drawImage(video, 0, 0, width, height);
      const { data } = context.getImageData(0, 0, width, height);
      const light = new Uint8Array(width * height);
      for (let i = 0; i < light.length; i++) light[i] = (data[i * 4] * 77 + data[i * 4 + 1] * 150 + data[i * 4 + 2] * 29) >> 8;
      return new Promise((found, failed) => {
        const timer = setTimeout(() => failed(new Error("the reader didn't answer")), started ? READ_MS : START_MS);
        worker.onmessage = ({ data }: MessageEvent<ScanFound>) => {
          clearTimeout(timer);
          started = true;
          if (data.failed) failed(new Error("the reader broke"));
          else found(data.text);
        };
        worker.onerror = (event) => {
          clearTimeout(timer);
          failed(new Error(event.message));
        };
        engine.then(
          () => worker.postMessage({ width, height, light } satisfies ScanPicture, [light.buffer]),
          (error: Error) => {
            clearTimeout(timer);
            failed(error);
          },
        );
      });
    },
    end: () => worker.terminate(),
  };
}

function reader(): Reader {
  const Detector = detectorClass();
  if (!Detector) return ownReader();
  const detector = new Detector({ formats: ["qr_code"] });
  return { read: async (video) => (await detector.detect(video))[0]?.rawValue ?? null, end() {} };
}

/// The camera's picture, read for a QR code until one is found. `label`: what
/// it looks for; `instead`: what to do without a camera.
export function Scanner(props: { label: string; instead: string; onCode: (code: string) => void; onError: (message: string) => void }) {
  const { label } = props;
  const video = useRef<HTMLVideoElement>(null);
  const handlers = useRef(props);
  handlers.current = props;
  useEffect(() => {
    let codes: Reader | null = null;
    let stream: MediaStream | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let stopped = false;
    let broken = 0;
    const end = () => {
      stopped = true;
      codes?.end();
      if (timer) clearTimeout(timer);
      for (const track of stream?.getTracks() ?? []) track.stop();
    };
    const look = async () => {
      if (stopped || !video.current) return;
      try {
        codes ??= reader();
        const found = await codes.read(video.current);
        broken = 0;
        if (found !== null && !stopped) {
          stopped = true;
          handlers.current.onCode(found);
          return;
        }
      } catch {
        // A frame not ready yet, or one the reader failed on: the next one,
        // with a new reader.
        codes?.end();
        codes = null;
        if (platform.inPhoneApp && ++broken === BROKEN && !stopped) {
          end();
          handlers.current.onError(`Codes can't be read here just now. Try again later, or ${handlers.current.instead}.`);
        }
      }
      if (!stopped) timer = setTimeout(() => void look(), 250);
    };
    navigator.mediaDevices
      .getUserMedia({ video: { facingMode: "environment" } })
      .then(async (s) => {
        stream = s;
        if (stopped || !video.current) {
          for (const track of s.getTracks()) track.stop();
          return;
        }
        video.current.srcObject = s;
        await video.current.play();
        void look();
      })
      .catch(() => {
        if (!stopped) handlers.current.onError(`The camera couldn't be opened. Allow it for this ${platform.inPhoneApp ? "app" : "site"}, or ${handlers.current.instead}.`);
      });
    return end;
  }, []);
  return <video ref={video} className="scanner" muted playsInline aria-label={label} />;
}
