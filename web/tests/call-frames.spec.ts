// LiveKit's frame worker is told to decrypt every received track, so a
// call server's "unencrypted" mark never lets its own frames play. The
// browser check is in onboarding.spec.ts ("A call server's unencrypted
// track").

import { test, expect } from "@playwright/test";
import { decryptAlways } from "../src/callFrames";
import { watchConsole } from "./console";

watchConsole();

const received: { name: string; message: () => Record<string, unknown>; read: (m: any) => unknown }[] = [
  {
    name: "a received track's transform",
    message: () => ({ kind: "decode", data: { participantIdentity: "d", trackId: "t", encrypted: false } }),
    read: (m) => m.data.encrypted,
  },
  {
    name: "a received track's new mark",
    message: () => ({ kind: "setEncrypted", data: { participantIdentity: "d", trackId: "t", encrypted: false } }),
    read: (m) => m.data.encrypted,
  },
  {
    name: "a received track's codec change",
    message: () => ({ kind: "updateCodec", data: { trackId: "t", encrypted: false } }),
    read: (m) => m.data.encrypted,
  },
  {
    name: "a received track's codec change naming its operation",
    message: () => ({ kind: "updateCodec", data: { trackId: "t", operation: "decode", encrypted: false } }),
    read: (m) => m.data.encrypted,
  },
  {
    name: "a received track's script transform options",
    message: () => ({ kind: "decode", participantIdentity: "d", trackId: "t", encrypted: false }),
    read: (m) => m.encrypted,
  },
];

for (const c of received) {
  test(`decrypts ${c.name} whatever the call server marks`, () => {
    expect(c.read(decryptAlways(c.message()))).toBe(true);
  });
}

test("leaves what this device sends and every other message as they are", () => {
  const sent = { kind: "updateCodec", data: { trackId: "t", operation: "encode", encrypted: false } };
  expect(decryptAlways(structuredClone(sent))).toEqual(sent);
  const encode = { kind: "encode", data: { trackId: "t" } };
  expect(decryptAlways(structuredClone(encode))).toEqual(encode);
  const key = { kind: "setKey", data: { participantIdentity: "d", keyIndex: 3 } };
  expect(decryptAlways(structuredClone(key))).toEqual(key);
  expect(decryptAlways(null)).toBe(null);
});
