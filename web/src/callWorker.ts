// LiveKit's frame worker, deaf to the call server's encrypted marks
// (callFrames.ts), with the sound it encrypts made even before
// (callSound.ts), and telling the page whose frames don't open (callOpens.ts).

import "livekit-client/e2ee-worker";
import { decryptAlways } from "./callFrames";
import { Openings } from "./shared/callOpens";
import { evenMessage, evenTransformer, hush } from "./shared/callSound";

type Transformer = { options: unknown; readable: ReadableStream; writable: WritableStream };

declare const self: DedicatedWorkerGlobalScope & {
  onrtctransform?: ((event: { transformer: Transformer }) => void) | null;
};

const openings = new Openings((word) => self.postMessage(word));
const passed = openings.opened.bind(openings);

const handle = self.onmessage;
if (!handle) throw new Error("livekit-client's e2ee worker didn't install its message handler");
self.onmessage = (event: MessageEvent) => {
  if (hush(event.data)) return;
  decryptAlways(event.data);
  openings.message(event.data);
  evenMessage(event.data, passed);
  handle.call(self, event);
};

const transform = self.onrtctransform;
if (transform) {
  self.onrtctransform = (event) => {
    decryptAlways(event.transformer.options);
    const counted = openings.transformer(event.transformer);
    transform.call(self, { transformer: evenTransformer(event.transformer, passed, counted) });
  };
}
