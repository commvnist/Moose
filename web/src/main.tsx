import { StrictMode, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { AppFailed, ErrorBoundary } from "./ErrorBoundary";
import { startOffline } from "./offline";
import "./styles.css";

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

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ErrorBoundary what="the app" fallback={(retry) => <AppFailed retry={retry} />}>
      <App />
    </ErrorBoundary>
    <UpdatePrompt />
  </StrictMode>,
);
