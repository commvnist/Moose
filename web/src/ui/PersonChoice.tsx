// Choosing one person of maybe thousands: a menu of them all where that is
// short, else of those a search finds, as a browser takes seconds to make a
// menu of thousands and nobody finds anyone in it.

import { useDeferredValue, useMemo, useRef, useState, type ReactNode } from "react";
import { searchable, SearchField } from "./SearchField";

export interface Person {
  id: string;
  /// As the menu says them; searched in.
  name: string;
}

/// People a menu holds at most.
const MENU = 200;

/// By name, as people read names; one for all, since making one takes long.
const names = new Intl.Collator();

/// `people` by name: the same list for as long as they and their names are.
function useSorted(people: Person[]): Person[] {
  const last = useRef<{ given: Person[]; sorted: Person[] }>({ given: [], sorted: [] });
  return useMemo(() => {
    const { given } = last.current;
    if (given.length !== people.length || people.some((p, i) => p.id !== given[i].id || p.name !== given[i].name))
      last.current = { given: people, sorted: people.toSorted((a, b) => names.compare(a.name, b.name)) };
    return last.current.sorted;
  }, [people]);
}

export function PersonChoice({
  label,
  people,
  value,
  onChange,
  none,
  disabled,
  children,
}: {
  label: string;
  people: Person[];
  /// The id of the one chosen, or of what `children` offers.
  value: string;
  onChange: (id: string) => void;
  /// The choice of nobody.
  none: ReactNode;
  disabled?: boolean;
  /// What else there is to choose, before the people.
  children?: ReactNode;
}) {
  const sorted = useSorted(people);
  const [query, setQuery] = useState("");
  const asked = searchable(useDeferredValue(query).trim());
  const many = sorted.length > MENU;
  const searched = useMemo(() => (many ? sorted.map((p) => searchable(p.name)) : []), [many, sorted]);
  const found = useMemo(() => (many && asked ? sorted.filter((_, i) => searched[i].includes(asked)) : sorted), [many, asked, sorted, searched]);
  const chosen = found.length > MENU || found !== sorted ? sorted.find((p) => p.id === value) : undefined;
  const offered = found.slice(0, MENU);
  if (chosen && !offered.includes(chosen)) offered.unshift(chosen);
  const options = offered.map((p) => (
    <option key={p.id} value={p.id}>
      {p.name}
    </option>
  ));
  return (
    <>
      {many && (
        <SearchField label="Search for someone" value={query} onChange={setQuery} disabled={disabled}>
          {asked
            ? found.length > MENU
              ? `${found.length} people found. The first ${MENU} are below.`
              : found.length === 0
                ? "Nobody found."
                : `${found.length === 1 ? "1 person" : `${found.length} people`} found, to choose below.`
            : `The first ${MENU} of ${sorted.length} people are below.`}
        </SearchField>
      )}
      <label>
        <span>{label}</span>
        <select value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled}>
          {none}
          {children}
          {children && options.length > 0 ? <optgroup label="Members">{options}</optgroup> : options}
        </select>
      </label>
    </>
  );
}
