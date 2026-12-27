// "Suggest a password": a few random words, for whoever has no password
// manager that does it.

import { useState } from "react";
import { fetched, needed } from "./fetched";
import { passwordProblem } from "./password";
import { CopyButton, useCopy } from "./ui/Copy";
import { Notice } from "./ui/Notice";

/// Of 1,024 words (passwords/words.ts), five are 50 random bits. Even the
/// server, which can try passwords without limit, has 2^50 of them to try,
/// each at the cost of an Argon2id hash.
const WORDS_IN_ONE = 5;

const words = fetched(() => import("./passwords/words"));

export async function suggestedPassword(names: string[]): Promise<string> {
  const { WORDS } = await needed(words());
  for (;;) {
    // A power of two, so that each word is as likely.
    const picks = crypto.getRandomValues(new Uint16Array(WORDS_IN_ONE));
    const password = Array.from(picks, (n) => WORDS[n % WORDS.length]).join(" ");
    // One may hold the person's own name.
    if (!(await passwordProblem(password, names))) return password;
  }
}

/// Fills the field above it with one, by `onSuggest`, and shows it, as that
/// field doesn't, until something else is typed there.
export function SuggestPassword({
  password,
  names,
  disabled,
  onSuggest,
}: {
  password: string;
  names: string[];
  disabled?: boolean;
  onSuggest: (password: string) => void;
}) {
  const [made, setMade] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const copying = useCopy(made ?? "", "password");
  const suggest = () =>
    void suggestedPassword(names).then(
      (next) => {
        setError(null);
        setMade(next);
        onSuggest(next);
      },
      (e: Error) => setError(e.message),
    );
  const shown = made !== null && made === password;
  return (
    <div className="stack">
      {shown && (
        <>
          <div className="copy-row">
            <input readOnly value={made} aria-label="Suggested password" onFocus={(e) => e.target.select()} />
            <CopyButton copying={copying} ariaLabel="Copy the password" />
          </div>
          {copying.failure}
          <small className="muted">Save it in your password manager or write it down before you go on.</small>
        </>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <button type="button" className="link" disabled={disabled} onClick={suggest}>
        {shown ? "Suggest another" : "Suggest a password"}
      </button>
    </div>
  );
}
