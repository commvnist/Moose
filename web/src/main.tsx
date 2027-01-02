import { StrictMode, useEffect, useState } from "react";
import "./appearance";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { AppFailed, ErrorBoundary } from "./ErrorBoundary";
import { sweepCopies } from "./log/save";
import { Grave } from "./Grave";
import { finishOffline, startOffline } from "./offline";
import { client } from "./session";
import { Questions } from "./ui/ask";
import { Sayings } from "./ui/Notice";
import { watchComposing } from "./ui/composing";
import { watchFocus } from "./ui/focus";
import { watchPresses } from "./ui/presses";
import { watchWriting } from "./ui/writing";
import "./styles.css";
import "./log/log.css";
import "./library/library.css";
import "./ui/ui.css";

/// Offers a reload once a new release has taken over this tab's page.
function UpdatePrompt() {
  const [ready, setReady] = useState(false);
  useEffect(() => startOffline(() => setReady(true)), []);
  if (!ready) return null;
  return (
    <div className="update-prompt" role="status">
      <span>A new version is ready.</span>
      <button className="primary" onClick={() => location.reload()}>
        Reload
      </button>
    </div>
  );
}

finishOffline(client);
// What a download left behind when its tab was closed.
void sweepCopies();
watchComposing();
watchWriting();
watchFocus();
watchPresses();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ErrorBoundary what="the app" fallback={(retry) => <AppFailed retry={retry} />}>
      <App />
    </ErrorBoundary>
    <ErrorBoundary what="a question" fallback={() => null}>
      <Questions />
      <Grave />
    </ErrorBoundary>
    <ErrorBoundary what="what was said" fallback={() => null}>
      <Sayings />
    </ErrorBoundary>
    <UpdatePrompt />
  </StrictMode>,
);
