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

/// Reads a sealed file's answer, which must be exactly `expected` bytes:
/// refused by its stated length before any of it is read, or as soon as it
/// runs past `expected`, so a server or a sender can't make a reader take
/// more than the message says.
export async function readSealed(response: Response, expected: number): Promise<Uint8Array> {
  const length = response.headers.get("content-length");
  if (!response.body || (length !== null && Number(length) !== expected)) {
    void response.body?.cancel();
    throw new WrongLength();
  }
  const sealed = new Uint8Array(expected);
  let at = 0;
  const reader = response.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (at + value.length > expected) {
      void reader.cancel();
      throw new WrongLength();
    }
    sealed.set(value, at);
    at += value.length;
  }
  if (at !== expected) throw new WrongLength();
  return sealed;
}
