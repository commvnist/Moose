// @ts-check
// How long the app waits for a server to begin its answer. The page's own
// limit doesn't reach here: Electron never tells that a page gave a request
// up. One that a server never answers would hold its connection for a quarter
// of an hour, and with six of them the server is out of reach.

/** Longer than any limit of the page's own (web/src/worker.ts). */
export const ANSWER_MS = 60_000;
/** Once all was sent, some of which may still be on its way. */
export const SENT_MS = 120_000;

/**
 * Asks by `ask`, and gives up where no answer begins in time. The answer
 * itself, like what is sent, takes as long as the connection needs.
 * @param {(request: Request, more: RequestInit) => Promise<Response>} ask
 * @param {Request} request
 */
export async function patiently(ask, request, { answer = ANSWER_MS, sent = SENT_MS } = {}) {
  const late = new AbortController();
  let answered = false;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let timer;
  const wait = (/** @type {number} */ ms) => {
    if (!answered) timer = setTimeout(() => late.abort(), ms);
  };
  const body = request.body?.pipeThrough(new TransformStream({ flush: () => wait(sent) }));
  if (!body) wait(answer);
  try {
    return await ask(request, { signal: late.signal, ...(body && { body, duplex: "half" }) });
  } finally {
    answered = true;
    clearTimeout(timer);
  }
}
