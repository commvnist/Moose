// @ts-check
// How long the app waits for a server to begin its answer. The page's own
// limit doesn't reach here: Electron never tells that a page gave a request
// up. One that a server never answers would hold its connection for a quarter
// of an hour, and with six of them the server is out of reach.
//
// The wait counts only while nothing comes from that server: a request may
// itself be waiting, unsent, for one of its six connections. How much of a
// body is sent Electron doesn't tell either (it takes all of it first), so a
// large one, or a file, has no limit, and no other has while a file is sent.

/** Longer than any limit of the page's own (web/src/worker.ts). */
export const ANSWER_MS = 60_000;
/** With something small to send, and for each byte of it. */
export const SENT_MS = 120_000;
export const BYTE_MS = 1;
export const SMALL = 64 * 1024;

/** For each origin: when something last came from it, and how many files are on their way to it.
 * @type {Map<string, { moved: number, files: number }>} */
const servers = new Map();

/** `body` as it is, with `moved` told of each part. */
function watched(/** @type {ReadableStream<Uint8Array>} */ body, /** @type {() => void} */ moved) {
  const parts = body.getReader();
  return new ReadableStream(
    {
      async pull(to) {
        const { done, value } = await parts.read();
        moved();
        if (done) to.close();
        else to.enqueue(value);
      },
      cancel: (why) => parts.cancel(why),
    },
    { highWaterMark: 0 },
  );
}

/**
 * Asks by `ask`, and gives up where no answer begins in time. The answer
 * itself, like what is sent, takes as long as the connection needs.
 * @param {(request: Request, more: RequestInit) => Promise<Response>} ask
 * @param {Request} request
 */
export async function patiently(ask, request, { answer = ANSWER_MS, sent = SENT_MS, byte = BYTE_MS } = {}) {
  const { origin, pathname } = new URL(request.url);
  const server = servers.get(origin) ?? { moved: 0, files: 0 };
  servers.set(origin, server);
  const moved = () => void (server.moved = performance.now());
  const late = new AbortController();
  let answered = false;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let timer;
  const wait = (/** @type {number} */ ms) => {
    const since = performance.now();
    const look = () => {
      if (answered) return;
      const left = server.files ? ms : Math.max(since, server.moved) + ms - performance.now();
      if (left <= 0) late.abort();
      else timer = setTimeout(look, left);
    };
    look();
  };
  // Also by way of another server's door (web/src/ways.ts).
  const file = !!request.body && pathname.includes("/v1/media/");
  let bytes = 0;
  const body = file
    ? request.body
    : request.body?.pipeThrough(
        new TransformStream({
          transform: (part, to) => {
            bytes += part.byteLength;
            to.enqueue(part);
          },
          flush: () => {
            if (bytes <= SMALL) wait(sent + bytes * byte);
          },
        }),
      );
  if (file) server.files += 1;
  else if (!body) wait(answer);
  try {
    const response = await ask(request, { signal: late.signal, ...(body && { body, duplex: "half" }) });
    moved();
    // Electron reads the answer from here.
    if (response.body) Object.defineProperty(response, "body", { value: watched(response.body, moved) });
    return response;
  } finally {
    answered = true;
    if (file) server.files -= 1;
    clearTimeout(timer);
  }
}
