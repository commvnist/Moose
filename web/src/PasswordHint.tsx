import { useEffect, useState } from "react";
import { passwordProblem } from "./password";
import { wordsOf } from "./ui/Notice";

/// Says, under a new password as it is typed, whether it will do and if
/// not why; `names` are the account's own names, which it mustn't hold.
export function PasswordHint({ id, password, names }: { id: string; password: string; names: string[] }) {
  const key = JSON.stringify(names);
  const [hint, setHint] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    if (!password) {
      setHint(null);
      return;
    }
    let current = true;
    passwordProblem(password, names).then(
      (problem) => {
        if (current) setHint(problem ? { ok: false, text: problem } : { ok: true, text: "Strong enough: long, and not a common password." });
      },
      (e: unknown) => {
        if (current) setHint({ ok: false, text: wordsOf(e) });
      },
    );
    return () => {
      current = false;
    };
  }, [password, key]);
  return (
    <small id={id} className={hint ? (hint.ok ? "password-hint ok" : "password-hint") : "password-hint"} aria-live="polite">
      {hint?.text ?? ""}
    </small>
  );
}
