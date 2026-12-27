// What the app reads of a text its engine gives to be kept (client.proto,
// `QueuedSince`): which one it is, since when, and whether it still waits.

/// The fields of a protobuf message, those with a length as their bytes.
function* fields(from: Uint8Array): Generator<[field: number, value: number | Uint8Array]> {
  let at = 0;
  const number = () => {
    // Past 2^53 the value is off, but not where the next field starts.
    for (let value = 0, unit = 1; ; unit *= 128) {
      if (at >= from.length) throw new Error("cut short");
      const byte = from[at++];
      value += (byte & 127) * unit;
      if (byte < 128) return value;
    }
  };
  while (at < from.length) {
    const tag = number();
    const field = Math.floor(tag / 8);
    if (tag % 8 === 0) {
      yield [field, number()];
      continue;
    }
    const length = tag % 8 === 2 ? number() : tag % 8 === 1 ? 8 : 4;
    if (at + length > from.length) throw new Error("cut short");
    yield [field, from.subarray(at, (at += length))];
  }
}

/// The send id of `text`, when it was queued (Unix seconds, where it says
/// so), and whether it is done with: the server has it, or it was given up.
/// Null where it names none.
export function queuedText(text: Uint8Array): { sendId: Uint8Array; at?: number; done: boolean } | null {
  let sendId: Uint8Array | null = null;
  let at: number | undefined;
  let done = false;
  for (const [field, value] of fields(text)) {
    if (field === 3) done = value === 1;
    if (field !== 2 || !(value instanceof Uint8Array)) continue;
    for (const [inner, its] of fields(value)) {
      if (inner === 2 && its instanceof Uint8Array) sendId = its;
      if (inner === 5 && typeof its === "number") at = its;
    }
  }
  return sendId?.length ? { sendId, ...(at ? { at } : {}), done } : null;
}
