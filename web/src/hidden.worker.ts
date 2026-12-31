// Takes the hidden data out of one file (hidden.ts), in a worker of its own,
// which ends with it: what a damaged file, or one made to do harm, takes in
// time and memory holds up neither the account's worker nor the page
// (cleaning.ts).

import type { CleanAnswer, CleanAsk } from "./shared/cleaning";
import { lookInto, Uncleanable, withoutHidden } from "./shared/hidden";

onmessage = async ({ data: { file, name, songs } }: MessageEvent<CleanAsk>) => {
  let answer: CleanAnswer;
  try {
    const how = await lookInto(file);
    if (how === null || typeof how === "string") throw new Uncleanable();
    answer = { file: await withoutHidden(file, how, name, songs) };
  } catch (e) {
    answer = e instanceof Uncleanable ? { uncleanable: true } : { failed: e instanceof Error ? e.message : String(e) };
  }
  postMessage(answer);
};
