// Work that can wait, such as rows far from the screen, done in small steps
// while nothing else goes on: not while somebody types, points or scrolls,
// nor while messages arrive. A list that scrolls by itself is nobody's doing.

/// How long nothing must have happened: by the person's hand, and on the
/// screen by itself.
const AFTER_HAND = 300;
const AFTER_NEWS = 150;
/// In a place where something always arrives, one step goes ahead this often.
const PATIENCE = 1000;

const tasks = new Set<() => void>();
let hand = -Infinity;
let news = -Infinity;
let last = -Infinity;
let timer: ReturnType<typeof setTimeout> | undefined;
let listening = false;

const touched = () => (hand = performance.now());

/// Tells that something came in, which is to show before anything else is done.
export const stirred = () => (news = performance.now());

function listen() {
  if (listening) return;
  listening = true;
  for (const type of ["keydown", "pointerdown", "wheel", "touchmove"]) {
    addEventListener(type, touched, { capture: true, passive: true });
  }
}

const idle = (step: () => void) => (typeof requestIdleCallback === "function" ? requestIdleCallback(step, { timeout: 20 }) : setTimeout(step, 0));

function next(wait = 0) {
  if (timer !== undefined || tasks.size === 0) return;
  timer = setTimeout(() => {
    const now = performance.now();
    const left = Math.max(hand + AFTER_HAND, Math.min(news + AFTER_NEWS, last + PATIENCE)) - now;
    if (left > 0) {
      timer = undefined;
      return next(left);
    }
    idle(() => {
      timer = undefined;
      const [task] = tasks;
      // The hand may have moved while this waited.
      if (task && performance.now() - hand >= AFTER_HAND) {
        tasks.delete(task);
        last = performance.now();
        task();
      }
      next();
    });
  }, wait);
}

/// Does `task`, one short step, once it is quiet and those before it are
/// done. Gives back what calls it off.
export function whenQuiet(task: () => void): () => void {
  listen();
  const own = () => task();
  tasks.add(own);
  next();
  return () => void tasks.delete(own);
}
