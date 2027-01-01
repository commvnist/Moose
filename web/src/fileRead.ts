// What a reader of a message's files keeps and reads, apart from the
// sealing (files.ts), so it runs without the engine.

/// A file's secrets as the message that names it carries them.
export interface FileSecret {
  blob: string;
  readSecret: string;
  key: string;
  type: string;
  size: number;
  /// What the file was padded to before sealing; absent or 0 if it wasn't.
  paddedSize?: number;
  /// One this tab sent, until it is first shown: it needn't be fetched.
  sent?: Blob;
}

/// The files of messages shown, kept by the message that carries each and
/// its place there, never by blob alone: any reader of a file can send a
/// message naming its blob with other secrets, which must change nothing
/// of the first message's file.
export class FileSecrets {
  private kept = new Map<string, FileSecret>();

  private static key(where: string, channel: number, message: number, index: number): string {
    return `${where}|${channel}|${message}|${index}`;
  }

  set(where: string, channel: number, message: number, index: number, secret: FileSecret) {
    this.kept.set(FileSecrets.key(where, channel, message, index), secret);
  }

  delete(where: string, channel: number, message: number, index: number) {
    this.kept.delete(FileSecrets.key(where, channel, message, index));
  }

  get(where: string, channel: number, message: number, index: number): FileSecret | undefined {
    return this.kept.get(FileSecrets.key(where, channel, message, index));
  }
}

export class WrongLength extends Error {}
/// This device has no room in memory for a file of that size.
export class FileTooLarge extends Error {}
/// The answer ended before all of the file was there.
class CutShort extends WrongLength {}

/// What came of a sealed file so far: the first `at` of its bytes. The room
/// for it is made once a server says it has a file of that size, as a message
/// can name any.
interface Part {
  sealed: Uint8Array | null;
  at: number;
}

/// Ends an answer nobody reads on: it would hold its connection.
export function letGo(response: Response) {
  void response.body?.cancel().catch(() => undefined);
}

/// Reads a sealed file's answer, which must be exactly `expected` bytes:
/// refused by its stated length before any of it is read, or as soon as it
/// runs past `expected`, so a server or a sender can't make a reader take
/// more than the message says. Given a `part`, it goes on from there, and
/// what comes stays in it where the answer breaks off.
export async function readSealed(response: Response, expected: number, part: Part = { sealed: null, at: 0 }): Promise<Uint8Array> {
  const length = response.headers.get("content-length");
  if (!response.body || (length !== null && Number(length) !== expected - part.at)) {
    letGo(response);
    throw new WrongLength();
  }
  let sealed: Uint8Array;
  try {
    sealed = part.sealed ??= new Uint8Array(expected);
  } catch {
    letGo(response);
    throw new FileTooLarge();
  }
  const reader = response.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (part.at + value.length > expected) {
      void reader.cancel().catch(() => undefined);
      throw new WrongLength();
    }
    sealed.set(value, part.at);
    part.at += value.length;
  }
  if (part.at !== expected) throw new CutShort();
  return sealed;
}

/// The waits before a download that broke off goes on; they begin anew each
/// time more of it came.
const GO_ON_MS = [500, 2_000, 5_000, 10_000, 20_000];

/// An answer other than the file, with what it says still to be read.
export class Refused extends Error {
  constructor(readonly response: Response) {
    super(`answered ${response.status}`);
  }
}

/// The sealed file of `expected` bytes that `ask` gives from the byte it is
/// told. One that breaks off goes on where it stopped, or from the start with
/// a server that gives no parts. Whatever comes, it opens only as the message
/// says (`openFile`). Fails at once where nothing of it ever came.
export async function fetchSealed(
  ask: (from: number) => Promise<Response>,
  expected: number,
  wait: (ms: number) => Promise<unknown> = (ms) => new Promise((done) => setTimeout(done, ms)),
): Promise<Uint8Array> {
  const part: Part = { sealed: null, at: 0 };
  // The most there ever was: with a server that gives no parts, only what
  // goes past it counts as more.
  let most = 0;
  let began = false;
  for (let tries = 0; ; ) {
    try {
      const response = await ask(part.at);
      if (!response.ok) throw new Refused(response);
      began = true;
      if (response.status !== 206) part.at = 0;
      else if (response.headers.get("content-range") !== `bytes ${part.at}-${expected - 1}/${expected}`) {
        letGo(response);
        throw new WrongLength();
      }
      return await readSealed(response, expected, part);
    } catch (error) {
      // A server that starts again is waited for, once some of it came.
      const passes = error instanceof Refused ? error.response.status >= 502 && error.response.status <= 504 : error instanceof CutShort || !(error instanceof WrongLength || error instanceof FileTooLarge);
      if (!began || !passes) throw error;
      if (error instanceof Refused) letGo(error.response);
      if (part.at > most) {
        most = part.at;
        tries = 0;
      }
      const ms = GO_ON_MS[tries++];
      if (ms === undefined) throw error;
      if (error instanceof Refused) letGo(error.response);
      await wait(ms);
    }
  }
}

/// The same file a sealed chunk of `chunk` bytes at a time, for one that is
/// never held whole. Nothing is read before the next chunk is asked for, so a
/// slow disk slows the fetch. One that breaks off goes on where it stopped;
/// a server that gives no parts has what came already passed over.
export async function* sealedChunks(
  ask: (from: number) => Promise<Response>,
  expected: number,
  chunk: number,
  wait: (ms: number) => Promise<unknown>,
): AsyncGenerator<Uint8Array<ArrayBuffer>, void> {
  /// The bytes taken, and how many of the chunk being filled.
  let at = 0;
  let held = 0;
  let filling = new Uint8Array(Math.min(chunk, expected));
  let began = false;
  for (let tries = 0; at < expected; ) {
    let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
    try {
      const response = await ask(at);
      if (!response.ok) throw new Refused(response);
      began = true;
      let passed = response.status === 206 ? 0 : at;
      if (response.status === 206 && response.headers.get("content-range") !== `bytes ${at}-${expected - 1}/${expected}`) {
        letGo(response);
        throw new WrongLength();
      }
      if (!response.body) throw new WrongLength();
      reader = response.body.getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        let rest = value.subarray(Math.min(passed, value.length));
        passed -= value.length - rest.length;
        if (at + rest.length > expected) throw new WrongLength();
        while (rest.length > 0) {
          const take = Math.min(rest.length, filling.length - held);
          filling.set(rest.subarray(0, take), held);
          held += take;
          at += take;
          rest = rest.subarray(take);
          tries = 0;
          if (held === filling.length) {
            const whole = filling;
            filling = new Uint8Array(Math.min(chunk, expected - at));
            held = 0;
            yield whole;
          }
        }
      }
      if (at < expected) throw new CutShort();
    } catch (error) {
      // As in `fetchSealed`.
      const passes = error instanceof Refused ? error.response.status >= 502 && error.response.status <= 504 : error instanceof CutShort || !(error instanceof WrongLength || error instanceof FileTooLarge);
      if (!began || !passes) throw error;
      const ms = GO_ON_MS[tries++];
      if (ms === undefined) throw error;
      if (error instanceof Refused) letGo(error.response);
      await wait(ms);
    } finally {
      void reader?.cancel().catch(() => undefined);
    }
  }
}
