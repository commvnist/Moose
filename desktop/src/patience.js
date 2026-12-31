// @ts-check
// How long the app waits for a server to begin its answer. The page's own
// limit doesn't reach here: Electron never tells that a page gave a request
// up before it was answered. One that a server never answers would hold its
// connection for a quarter of an hour, and with six of them the server is
// out of reach.
//
// Every limit is longer than the page's own for the same request
// (web/src/shared/ways.ts), so that nothing the page still waits for is given up:
// a request may itself wait, unsent, for one of the six connections, and
// Electron doesn't tell of that either.

/** Longer than a server may say nothing before the page takes it for lost (web/src/shared/refusal.ts). */
export const ANSWER_MS = 130_000;
/** More for each byte that is sent, on the slowest connection. */
export const BYTE_MS = 1;

/**
 * Asks by `ask`, and gives up where no answer begins in time. The answer is
 * given back as it came: Electron hands on only such a one by itself, and
 * ends its connection with the page that asked. A body read or wrapped here
 * would go on after a page that gave the download up.
 * @param {(request: Request, more: RequestInit) => Promise<Response>} ask
 * @param {Request} request
 */
export async function patiently(ask, request, { answer = ANSWER_MS, byte = BYTE_MS } = {}) {
  const late = new AbortController();
  let answered = false;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let timer;
  const wait = (bytes = 0) => {
    if (!answered) timer = setTimeout(() => late.abort(), answer + bytes * byte);
  };
  // A file that is sent has no limit: the page itself sees how much of it went, and
  // Electron, which takes all of it first, doesn't tell. Also by way of
  // another server's door (web/src/shared/ways.ts).
  const file = new URL(request.url).pathname.includes("/v1/media/");
  let bytes = 0;
  const body = file
    ? request.body
    : request.body?.pipeThrough(
        new TransformStream({
          transform: (part, to) => {
            bytes += part.byteLength;
            to.enqueue(part);
          },
          flush: () => wait(bytes),
        }),
      );
  if (!body) wait();
  try {
    return await ask(request, { signal: late.signal, ...(body && { body, duplex: "half" }) });
  } finally {
    answered = true;
    clearTimeout(timer);
  }
}
