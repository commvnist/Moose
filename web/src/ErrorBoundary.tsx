import { APP } from "./name";
import { Centered, Logo } from "./ui/Card";
import { Component, type ErrorInfo, type ReactNode } from "react";

/// Shows `fallback` in place of `children` once rendering them throws,
/// rather than React taking the whole page down with them; logs what
/// threw, named by `what`. A change of `reset` renders the children again.
export class ErrorBoundary extends Component<
  { what: string; fallback: (retry: () => void) => ReactNode; reset?: unknown; children: ReactNode },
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
    console.error(`comvoip: ${this.props.what} couldn't be shown:`, error, info.componentStack);
  }

  override render() {
    return this.state.failed ? this.props.fallback(() => this.setState({ failed: false })) : this.props.children;
  }
}

/// What the page shows when the app itself can't be shown.
export function AppFailed({ retry }: { retry: () => void }) {
  return (
    <Centered>
      <Logo />
      <h1>Something went wrong</h1>
      <p className="muted" role="alert">
        {APP} hit a problem showing this page. Your messages and keys are safe on this device.
      </p>
      <div className="row">
        <button type="button" onClick={retry}>
          Try again
        </button>
        <button type="button" className="primary" onClick={() => location.reload()}>
          Reload
        </button>
      </div>
    </Centered>
  );
}
