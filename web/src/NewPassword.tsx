// The field a new password is chosen in, wherever one is.

import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { PasswordHint } from "./PasswordHint";
import { SuggestPassword } from "./SuggestPassword";

/// It is typed once and can be looked at, which finds a slip that typing it
/// twice may not. `hint`: the id of what is said of its strength.
export function NewPassword({
  label = "New password",
  hint,
  value,
  onChange,
  names,
  disabled,
  autoFocus,
  noSuggestion,
  children,
}: {
  label?: string;
  hint: string;
  value: string;
  onChange: (password: string) => void;
  names: string[];
  disabled?: boolean;
  autoFocus?: boolean;
  noSuggestion?: boolean;
  /// More to say of it, under it.
  children?: ReactNode;
}) {
  const id = useId();
  const [shown, setShown] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  // Nobody reads it once it is handed in or the person looks elsewhere, but
  // somebody beside them may, or a picture of the screen.
  if (shown && disabled) setShown(false);
  useEffect(() => {
    if (!shown) return;
    const hide = () => setShown(false);
    const unseen = () => document.visibilityState === "hidden" && hide();
    const form = field.current?.form;
    form?.addEventListener("submit", hide);
    document.addEventListener("visibilitychange", unseen);
    return () => {
      form?.removeEventListener("submit", hide);
      document.removeEventListener("visibilitychange", unseen);
    };
  }, [shown]);
  return (
    <>
      <div className="new-password">
        <label htmlFor={id}>{label}</label>
        <div className="copy-row">
          <input
            ref={field}
            id={id}
            type={shown ? "text" : "password"}
            value={value}
            onChange={(e) => onChange(e.target.value)}
            placeholder="At least 12 characters"
            autoComplete="new-password"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            aria-describedby={hint}
            disabled={disabled}
            autoFocus={autoFocus}
            data-autofocus={autoFocus || undefined}
          />
          <button type="button" aria-label={shown ? "Hide the password" : "Show the password"} aria-controls={id} disabled={disabled} onClick={() => setShown(!shown)}>
            {shown ? "Hide" : "Show"}
          </button>
        </div>
        <PasswordHint id={hint} password={value} names={names} />
        {children}
      </div>
      {!noSuggestion && <SuggestPassword password={value} names={names} disabled={disabled} onSuggest={onChange} />}
    </>
  );
}
