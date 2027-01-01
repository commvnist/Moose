// The mark of someone's state: a shape of its own for each, so that the
// colour says nothing alone.

import type { Choice } from "../shared/status";

const SHAPES: Record<Choice, React.ReactNode> = {
  online: <circle cx="5" cy="5" r="5" />,
  away: <path d="M5.4 0a5 5 0 1 0 4.55 6.05A4 4 0 0 1 5.4 0Z" />,
  dnd: <path fillRule="evenodd" d="M5 0a5 5 0 1 0 0 10A5 5 0 0 0 5 0ZM2.2 4h5.6v2H2.2Z" />,
  offline: <path fillRule="evenodd" d="M5 0a5 5 0 1 0 0 10A5 5 0 0 0 5 0Zm0 2.2a2.8 2.8 0 1 1 0 5.6 2.8 2.8 0 0 1 0-5.6Z" />,
};

export function StatusMark({ state }: { state: Choice }) {
  return (
    <svg className={`status-mark ${state}`} viewBox="0 0 10 10" aria-hidden="true">
      {SHAPES[state]}
    </svg>
  );
}
