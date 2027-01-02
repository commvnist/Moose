// The account code: part of what the password opens, so that a server can't
// find a weak password by trying. The account's devices have it; it is typed
// where a password signs in without one of them.

import { useId, useState } from "react";
import { client } from "./session";
import { useRun } from "./settingsState";
import { CopyButton, useCopy } from "./ui/Copy";
import { Notice } from "./ui/Notice";
import { Setting } from "./ui/Setting";

/// Shows the code once asked to.
export function ShowAccountCode({ label = "Show account code" }: { label?: string }) {
  const [code, setCode] = useState<string | null>(null);
  const { busy, error, run } = useRun();
  const copying = useCopy(code ?? "", "account code");
  if (code !== null) {
    return (
      <div className="account-code-shown">
        <div className="copy-row">
          <code className="account-code" aria-label="Account code">
            {code}
          </code>
          <CopyButton copying={copying} />
        </div>
        {copying.failure}
      </div>
    );
  }
  return (
    <>
      <button type="button" disabled={busy} onClick={() => void run(async () => setCode(await client.request<string>({ op: "accountCode" })))}>
        {label}
      </button>
      {error && <Notice kind="error">{error}</Notice>}
    </>
  );
}

export function AccountCodeSetting() {
  return (
    <Setting
      name="Account code"
      about="To sign in with your password on a device that none of yours lets in, you need this too. Write it down: it changes with your password and recovery key, and when a device is removed, and the one from before stops working then."
    >
      <ShowAccountCode />
    </Setting>
  );
}

/// Where it is typed. `kept`: this device still has it, so it may be left
/// empty.
export function AccountCodeField({ value, onChange, disabled, kept }: { value: string; onChange: (code: string) => void; disabled: boolean; kept?: boolean }) {
  const hint = useId();
  return (
    <label>
      <span>Account code</span>
      <input
        aria-label="Account code"
        aria-describedby={hint}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder="XXXX-XXXX-XXXX-XXXX"
        autoComplete="off"
        autoCapitalize="characters"
        spellCheck={false}
        disabled={disabled}
      />
      <small className="muted" id={hint}>
        {kept
          ? "This device has it. Type it only if you changed your password on another one."
          : "On a device where you're signed in: Settings › Privacy and security › Account code."}
      </small>
    </label>
  );
}
