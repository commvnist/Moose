import type { ReactNode } from "react";

/// A page that is one card in the middle (card.css): signing in, an
/// invite, a locked device, something that went wrong.
export function Centered({ children }: { children: ReactNode }) {
  return (
    <main className="centered">
      <div className="card">{children}</div>
    </main>
  );
}

/// The app's mark, at the head of a card.
export function Logo() {
  return <img className="logo" src="/favicon.svg" width={48} height={48} alt="" />;
}
