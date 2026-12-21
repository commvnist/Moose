// What a form or dialog ends with: "Cancel" at the left, the main button
// at the right, as wide as each other whatever their words.

import type { ReactNode } from "react";

/// A button's words, and those it has while it works. Both hold their
/// room, so the button doesn't change its width under the pointer.
export function Words({ children, busy }: { children: ReactNode; busy: string | false | null | undefined }) {
  return (
    <span className="words">
      <span className={busy ? "unseen" : undefined}>{children}</span>
      {busy && <span>{busy}</span>}
    </span>
  );
}

export function FormEnd({
  action,
  busy,
  disabled,
  danger,
  quiet,
  form,
  onAction,
  onCancel,
  cancel = "Cancel",
  stops,
}: {
  /// The main button, named for what it does: "Create channel", "Save".
  action: string;
  /// The same while it is being done ("Saving…"), which holds both buttons,
  /// "Cancel" only where it can't stop it.
  busy?: string | false | null;
  disabled?: boolean;
  /// What it does can't be taken back.
  danger?: boolean;
  /// Something above it is the screen's main button.
  quiet?: boolean;
  /// The form it ends, by id, when it stands outside of it.
  form?: string;
  /// Left out, the button sends the form it ends.
  onAction?: () => void;
  onCancel?: () => void;
  cancel?: string;
  /// Cancelling stops what is being done, so it can be pressed meanwhile.
  stops?: boolean;
}) {
  return (
    <div className="actions">
      {onCancel && (
        <button type="button" onClick={onCancel} disabled={!!busy && !stops}>
          {cancel}
        </button>
      )}
      <button
        type={onAction ? "button" : "submit"}
        form={form}
        className={quiet ? undefined : danger ? "primary danger" : "primary"}
        disabled={disabled || !!busy}
        onClick={onAction}
      >
        <Words busy={busy}>{action}</Words>
      </button>
    </div>
  );
}
