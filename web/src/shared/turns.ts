// One transaction at a time on each database, in Safari and in every browser
// on an iPhone or iPad. There, a page or worker that ends while it has two
// transactions on a database leaves them begun for good: from then on that
// database opens, but answers nothing, in any tab, until the browser is quit.
//
// It is WebKit's bug 324094 (https://bugs.webkit.org/show_bug.cgi?id=324094),
// seen in Safari 18.3 by whoever reported it, and mended in WebKit on 21
// September 2026 (321564@main). Which Safari has that isn't said there. Once
// each that Moose runs in does, this file can go, with what calls `turnOn`:
// the test "a page that ends again and again" in worker.spec.ts shows whether
// a WebKit still needs it. Several reads at once stall it too, so they take
// turns as well.
//
// What another page or worker does at the time doesn't matter, only what the
// one that ends had begun itself. So each keeps its own turns, and no tab,
// asleep or not, waits here for another.

/// Whether this browser is one of them.
export const ONE_AT_A_TIME =
  typeof navigator !== "undefined" && /AppleWebKit\//.test(navigator.userAgent) && !/Chrom(e|ium)\/|Android/.test(navigator.userAgent);

/// How long a transaction may take, counted in steps: a device that slept
/// counts one, as its transaction slept too.
const STEPS = 12;
const STEP_MS = 5000;

/// The browser didn't answer in that time.
export class Unanswered extends Error {
  constructor() {
    super("The browser doesn't answer for what is stored on this device.");
  }
}

export interface Turn {
  /// Has the turn end with `tx`, or once that takes too long: it is given up
  /// then, `late` hears of it, and so do all that wait.
  with(tx: IDBTransaction, late: (error: Unanswered) => void): void;
  /// Ends it. More than once does nothing.
  over(): void;
}

interface Waiting {
  go: (turn: Turn) => void;
  no: (error: Unanswered) => void;
}
/// Who waits for each database that has a transaction.
const lines = new Map<string, Waiting[]>();

function begin(name: string, line: Waiting[]): Turn {
  let steps: ReturnType<typeof setInterval> | null = null;
  let ended = false;
  const over = () => {
    if (ended) return;
    ended = true;
    if (steps !== null) clearInterval(steps);
    const next = line.shift();
    if (next) next.go(begin(name, line));
    else lines.delete(name);
  };
  return {
    over,
    with(tx, late) {
      if (ended) return;
      tx.addEventListener("complete", over);
      tx.addEventListener("abort", over);
      let step = 0;
      steps = setInterval(() => {
        if (++step < STEPS) return;
        // Whoever waits would only wait as long again.
        const waiting = line.splice(0);
        try {
          tx.abort();
        } catch {}
        over();
        late(new Unanswered());
        for (const { no } of waiting) no(new Unanswered());
      }, STEP_MS);
    },
  };
}

/// Resolves once a transaction on database `name` may begin: at once, with
/// null, where any number may. Fails where one before it had no answer.
export async function turnOn(name: string): Promise<Turn | null> {
  if (!ONE_AT_A_TIME) return null;
  const line = lines.get(name);
  if (line) return new Promise((go, no) => line.push({ go, no }));
  const first: Waiting[] = [];
  lines.set(name, first);
  return begin(name, first);
}

/// What `open` begins, on `turn`, which goes on to the next where it can't.
export function begun(turn: Turn | null, open: () => IDBTransaction, late: (error: Unanswered) => void): IDBTransaction {
  try {
    const tx = open();
    turn?.with(tx, late);
    return tx;
  } catch (error) {
    turn?.over();
    throw error;
  }
}
