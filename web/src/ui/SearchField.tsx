// Finding one row among hundreds, over a list or a menu that holds them.

import { useId, type ReactNode } from "react";

/// `text` as it is compared with what somebody searches for.
export const searchable = (text: string) => text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();

export function SearchField({
  label,
  value,
  onChange,
  disabled,
  children,
}: {
  label: string;
  value: string;
  onChange: (query: string) => void;
  disabled?: boolean;
  /// How many there are, or were found: read out with the field, and as it changes.
  children: ReactNode;
}) {
  const told = useId();
  return (
    <div className="stack">
      <label>
        <span>{label}</span>
        <input
          type="search"
          value={value}
          disabled={disabled}
          aria-describedby={told}
          onChange={(e) => onChange(e.target.value)}
          // It finds: it sends nothing.
          onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
        />
      </label>
      <small id={told} className="muted" role="status">
        {children}
      </small>
    </div>
  );
}
