// LiveKit's frame worker, deaf to the call server's encrypted marks: see
// callFrames.ts.

import "livekit-client/e2ee-worker";
import { decryptAlways } from "./callFrames";

declare const self: DedicatedWorkerGlobalScope & {
  onrtctransform?: ((event: { transformer: { options: unknown } }) => void) | null;
};

const handle = self.onmessage;
if (!handle) throw new Error("livekit-client's e2ee worker didn't install its message handler");
self.onmessage = (event: MessageEvent) => {
  decryptAlways(event.data);
  handle.call(self, event);
};

const transform = self.onrtctransform;
if (transform) {
  self.onrtctransform = (event) => {
    decryptAlways(event.transformer.options);
    transform.call(self, event);
  };
}
