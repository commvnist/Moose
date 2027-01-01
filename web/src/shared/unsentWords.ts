import type { PendingMessage } from "./protocol";

/// The text of a message that wasn't sent and has no place any more, with what
/// its files were called: they are not kept, only it.
export function unsentWords({ text, files }: Pick<PendingMessage, "text" | "files">): string {
  const names = files.map((f) => f.name).join(", ");
  return [text, names && `(Not sent with ${files.length === 1 ? "the file" : "the files"} ${names})`].filter(Boolean).join("\n");
}
