import { APP } from "./name";
import { Centered, Logo } from "./ui/Card";
import { Dialog } from "./ui/Dialog";
import { Component, type ErrorInfo, type ReactNode } from "react";

/// Draws again what failed, and does `then` once that is there. As this type
/// it can't be a button's `onClick` by itself, which would give it the event.
export type Retry = (then?: () => void) => void;

/// Shows `fallback` in place of `children` once rendering them throws,
/// rather than React taking the whole page down with them; logs what
/// threw, named by `what`. A change of `reset` renders the children again.
export class ErrorBoundary extends Component<
  { what: string; fallback: (retry: Retry) => ReactNode; reset?: unknown; children: ReactNode },
  { failed: boolean; resetFor: unknown }
> {
  override state = { failed: false, resetFor: this.props.reset };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: { reset?: unknown }, state: { failed: boolean; resetFor: unknown }) {
    return props.reset === state.resetFor ? null : { failed: false, resetFor: props.reset };
  }

  override componentDidCatch(error: unknown, info: ErrorInfo) {
    console.error(`moose: ${this.props.what} couldn't be shown:`, error, info.componentStack);
  }

  // Anything else for `then` would be thrown at by React, where no boundary
  // catches it.
  private readonly retry: Retry = (then) => this.setState({ failed: false }, typeof then === "function" ? then : undefined);

  override render() {
    return this.state.failed ? this.props.fallback(this.retry) : this.props.children;
  }
}

/// A part of the app that fails by itself: the rest stays, and it can be
/// tried again. `beside` stands with what is said then, such as the way back
/// to the list on a phone.
export function Part({ what, reset, beside, children }: { what: string; reset?: unknown; beside?: ReactNode; children: ReactNode }) {
  return (
    <ErrorBoundary
      what={what}
      reset={reset}
      fallback={(retry) => (
        <div className="empty" role="alert">
          {beside}
          <p>Something went wrong here. The rest of {APP} still works.</p>
          <button
            type="button"
            onClick={(e) => {
              const around = e.currentTarget.closest<HTMLElement>("dialog, [tabindex]");
              // The button is gone then, and what it leaves the focus to is the page.
              retry(() => {
                if (!around || (document.activeElement && document.activeElement !== document.body)) return;
                (around.querySelector<HTMLElement>("[data-autofocus]") ?? around).focus({ preventScroll: true });
              });
            }}
          >
            Try again
          </button>
        </div>
      )}
    >
      {children}
    </ErrorBoundary>
  );
}

/// The same for one row of a list, which says so in its place.
export function Row({ what, reset, children }: { what: string; reset?: unknown; children: ReactNode }) {
  return (
    <ErrorBoundary what={what} reset={reset} fallback={() => <p className="fine">This can't be shown.</p>}>
      {children}
    </ErrorBoundary>
  );
}

/// The same for a dialog that can't be opened at all. `reset`: which is open.
export function DialogPart({ reset, onClose, children }: { reset: unknown; onClose: () => void; children: ReactNode }) {
  return (
    <ErrorBoundary
      what="a dialog"
      reset={reset}
      fallback={(retry) => (
        <Dialog title="This can't be shown" onClose={onClose}>
          <p>Something went wrong here. The rest of {APP} still works.</p>
          <div className="actions">
            <button type="button" onClick={() => retry()}>
              Try again
            </button>
          </div>
        </Dialog>
      )}
    >
      {children}
    </ErrorBoundary>
  );
}

/// What the page shows when the app itself can't be shown.
export function AppFailed({ retry }: { retry: Retry }) {
  return (
    <Centered>
      <Logo />
      <h1>Something went wrong</h1>
      <p className="muted" role="alert">
        {APP} hit a problem showing this page. Your messages and keys are safe on this device.
      </p>
      <div className="row">
        <button type="button" onClick={() => retry()}>
          Try again
        </button>
        <button type="button" className="primary" onClick={() => location.reload()}>
          Reload
        </button>
      </div>
    </Centered>
  );
}
