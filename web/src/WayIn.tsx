// Asks for a way into the account, where a signed-in device alone isn't
// enough: its password, a passkey, or the recovery key.

import { useEffect, useState } from "react";
import { Cancelled, passkeysLikely, usePasskey } from "./passkey";
import type { WayIn } from "./shared/protocol";
import { client } from "./session";
import { phonePasskey } from "./phonePasskey";
import { inApp } from "./system";

/// Whether the account's passkey can be used here.
export function usePasskeysHere(): boolean {
  const [here, setHere] = useState(false);
  useEffect(() => {
    void passkeysLikely().then((likely) => setHere(likely && (!inApp || !!phonePasskey)));
  }, []);
  return here;
}

/// Asks the browser for a passkey of the account, over a challenge of its home's.
export async function askPasskey() {
  const { ceremony, options } = await client.request<{ ceremony: string; options: Parameters<typeof usePasskey>[0] }>({ op: "passkeyAsk" });
  try {
    return { passkey: await usePasskey(options), ceremony };
  } catch (e) {
    if (e instanceof Cancelled) throw new Error("The passkey prompt was closed. Try again.");
    throw e;
  }
}

type Kind = "password" | "passkey" | "recovery";

export function useWayIn(noPassword: boolean) {
  const passkeys = usePasskeysHere();
  const [chosen, setKind] = useState<Kind | null>(null);
  const [typed, setTyped] = useState("");
  const kind = chosen ?? (!noPassword ? "password" : passkeys ? "passkey" : "recovery");
  const ways: [Kind, string][] = [
    ...(noPassword ? [] : [["password", "your password"] as [Kind, string]]),
    ...(passkeys ? [["passkey", "your passkey"] as [Kind, string]] : []),
    ["recovery", "your recovery key"],
  ];
  const others = ways.filter(([k]) => k !== kind);
  return {
    ready: kind === "passkey" || !!typed.trim(),
    /// Asks the browser for the passkey, where that is the one.
    async show(): Promise<WayIn> {
      if (kind === "password") return { password: typed };
      if (kind === "recovery") return { recovery: typed };
      return askPasskey();
    },
    fields: (busy: boolean) => (
      <div className="stack">
        {kind === "passkey" ? (
          <p>You're asked for your passkey next.</p>
        ) : (
          <label>
            <span>{kind === "password" ? "Your password" : "Recovery key"}</span>
            <input
              key={kind}
              type={kind === "password" ? "password" : "text"}
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              autoComplete={kind === "password" ? "current-password" : "off"}
              spellCheck={false}
              disabled={busy}
              autoFocus
              data-autofocus
            />
          </label>
        )}
        {others.length > 0 ? (
          <p className="fine">
            Or use{" "}
            {others.map(([k, name], i) => (
              <span key={k}>
                {i > 0 && " or "}
                <button
                  type="button"
                  className="link"
                  disabled={busy}
                  onClick={() => {
                    setTyped("");
                    setKind(k);
                  }}
                >
                  {name}
                </button>
              </span>
            ))}
            .
          </p>
        ) : (
          <p className="fine">Don't have it? Set a password first, under Settings › Privacy and security.</p>
        )}
      </div>
    ),
  };
}
