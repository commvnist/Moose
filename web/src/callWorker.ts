// LiveKit's frame worker, deaf to the call server's encrypted marks
// (callFrames.ts), and with the sound it encrypts made even before
// (callSound.ts).

import "livekit-client/e2ee-worker";
import { decryptAlways } from "./callFrames";
import { evenMessage, evenTransformer, hush, take } from "./callSound";

type Transformer = { options: unknown; readable: ReadableStream; writable: WritableStream };

declare const self: DedicatedWorkerGlobalScope & {
  onrtctransform?: ((event: { transformer: Transformer }) => void) | null;
};

const handle = self.onmessage;
if (!handle) throw new Error("livekit-client's e2ee worker didn't install its message handler");
self.onmessage = (event: MessageEvent) => {
  if (hush(event.data) || take(event.data)) return;
  decryptAlways(event.data);
  evenMessage(event.data);
  handle.call(self, event);
};

const transform = self.onrtctransform;
if (transform) {
  self.onrtctransform = (event) => {
    decryptAlways(event.transformer.options);
    transform.call(self, { transformer: evenTransformer(event.transformer) });
  };
}
