// Asks for a way into the account, where a signed-in device alone isn't
// enough: its password, or the recovery key.

import { useState } from "react";
import type { WayIn } from "./shared/protocol";

export function useWayIn() {
  const [recovery, setRecovery] = useState(false);
  const [typed, setTyped] = useState("");
  return {
    ready: !!typed.trim(),
    typed,
    byRecovery: recovery,
    clear: () => setTyped(""),
    way: (): WayIn => (recovery ? { recovery: typed } : { password: typed }),
    fields: (busy: boolean) => (
      <div className="stack">
        <label>
          <span>{recovery ? "Recovery key" : "Your password"}</span>
          <input
            key={String(recovery)}
            type={recovery ? "text" : "password"}
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            autoComplete={recovery ? "off" : "current-password"}
            spellCheck={false}
            disabled={busy}
            autoFocus
            data-autofocus
          />
        </label>
        <p className="fine">
          Or use{" "}
          <button
            type="button"
            className="link"
            disabled={busy}
            onClick={() => {
              setTyped("");
              setRecovery(!recovery);
            }}
          >
            {recovery ? "your password" : "your recovery key"}
          </button>
          .
        </p>
      </div>
    ),
  };
}
