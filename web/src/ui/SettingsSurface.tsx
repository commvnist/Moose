// The one frame for settings: your own, a community's, a channel's. It
// keeps its size and place whatever it shows: a list of sections at the
// left, the chosen one at the right. On a phone it fills the screen, the
// list first, then a section with an arrow back.

import {
  Activity,
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Part } from "../ErrorBoundary";
import { ChevronRightIcon } from "../icons/index";
import { ask } from "./ask";
import { useBack } from "./back";
import { Dialog } from "./Dialog";
import { FormEnd } from "./FormEnd";

export interface Section {
  id: string;
  /// One or two words, as the list shows them.
  name: string;
  body: ReactNode;
}

const phone = matchMedia("(max-width: 37.5em)");
const usePhone = () =>
  useSyncExternalStore(
    (changed) => {
      phone.addEventListener("change", changed);
      return () => phone.removeEventListener("change", changed);
    },
    () => phone.matches,
  );

const Frame = createContext<{ shown: boolean; foot: HTMLElement | null; changed: (changed: boolean) => void } | null>(null);

/// A section once shown is kept as it was left, with what was typed in it
/// and how far it was scrolled, until the settings close.
export function SettingsSurface({
  title,
  sections,
  start,
  onClose,
}: {
  title: string;
  sections: Section[];
  /// The section to open at.
  start?: string | null;
  onClose: () => void;
}) {
  const narrow = usePhone();
  const only = sections.length === 1;
  const [chosen, setChosen] = useState<string | null>(start ?? null);
  const picked = sections.find((s) => s.id === chosen) ?? (only || !narrow ? sections[0] : null);
  const at = picked?.id ?? null;
  const [seen, setSeen] = useState<string[]>([]);
  if (at !== null && !seen.includes(at)) setSeen([...seen, at]);

  const [foot, setFoot] = useState<HTMLElement | null>(null);
  const unsaved = useRef(new Set<string>());
  const mark = useCallback((id: string, changed: boolean) => {
    if (changed) unsaved.current.add(id);
    else unsaved.current.delete(id);
  }, []);
  const close = async () => {
    const names = sections.filter((s) => unsaved.current.has(s.id)).map((s) => s.name);
    const go =
      names.length === 0 ||
      (await ask({
        title: "Close without saving?",
        about: `What you changed under ${names.join(" and ")} is lost.`,
        act: "Close",
      }));
    if (go) onClose();
  };

  // On a phone one takes the place of the other, so focus goes along.
  const frame = useRef<HTMLDivElement>(null);
  const was = useRef(at);
  const inside = narrow && !only && at !== null;
  const back = () => setChosen(null);
  useBack(inside, back);
  useEffect(() => {
    const from = was.current;
    was.current = at;
    if (!narrow || from === at) return;
    const to = at === null ? `[data-section="${from}"]` : "section:not([hidden]) > h3";
    for (const el of frame.current!.querySelectorAll<HTMLElement>(to)) if (el.offsetParent) el.focus();
  }, [at, narrow]);

  return (
    <Dialog title={title} onClose={() => void close()} onBack={inside ? back : undefined} start="dialog" surface>
      <div className="settings-surface" ref={frame}>
        {!only && !inside && (
          <nav aria-label={title}>
            <ul>
              {sections.map((s) => (
                <li key={s.id}>
                  <button
                    type="button"
                    className={s.id === at ? "surface-item active" : "surface-item"}
                    data-section={s.id}
                    aria-current={s.id === at ? "page" : undefined}
                    onClick={() => setChosen(s.id)}
                  >
                    {s.name}
                    {narrow && <ChevronRightIcon size={16} />}
                  </button>
                </li>
              ))}
            </ul>
          </nav>
        )}
        <div className="surface-pane" hidden={at === null}>
          {sections
            .filter((s) => s.id === at || seen.includes(s.id))
            .map((s) => (
              <Activity key={s.id} mode={s.id === at ? "visible" : "hidden"}>
                <SectionPane section={s} shown={s.id === at} foot={foot} mark={mark} />
              </Activity>
            ))}
          <div className="surface-foot" ref={setFoot} />
        </div>
      </div>
    </Dialog>
  );
}

function SectionPane({
  section,
  shown,
  foot,
  mark,
}: {
  section: Section;
  shown: boolean;
  foot: HTMLElement | null;
  mark: (id: string, changed: boolean) => void;
}) {
  const title = useId();
  const { id } = section;
  const changed = useCallback((yes: boolean) => mark(id, yes), [id, mark]);
  return (
    <section className="surface-section" aria-labelledby={title}>
      <h3 id={title} tabIndex={-1}>
        {section.name}
      </h3>
      <Frame value={{ shown, foot, changed }}>
        <div className="stack">
          <Part what={`the page ${section.name}`} reset={section.id}>
            {section.body}
          </Part>
        </div>
      </Frame>
    </section>
  );
}

/// "Undo changes" and "Save" for the form `form` of a settings section, at
/// the frame's foot once something in it changed, so nothing in the
/// section moves. One to a section.
export function SectionEnd({
  form,
  changed,
  busy,
  disabled,
  onUndo,
}: {
  form: string;
  changed: boolean;
  busy?: boolean;
  disabled?: boolean;
  onUndo: () => void;
}) {
  const frame = useContext(Frame);
  const tell = frame?.changed;
  useEffect(() => tell?.(changed), [tell, changed]);
  // Read where the page is to start anew (client.ts): what is saved isn't lost.
  useEffect(() => void document.getElementById(form)?.toggleAttribute("data-kept", !changed), [form, changed]);
  const on = changed && !!frame?.shown;
  // Its buttons gone, focus goes to the section they were for.
  useEffect(() => {
    if (!on) return;
    return () => {
      if (document.activeElement && document.activeElement !== document.body) return;
      document.getElementById(form)?.closest("section")?.querySelector<HTMLElement>("h3")?.focus({ preventScroll: true });
    };
  }, [on, form]);
  if (!on || !frame?.foot) return null;
  return createPortal(
    <FormEnd action="Save" form={form} busy={busy && "Saving…"} disabled={disabled} cancel="Undo changes" onCancel={onUndo} />,
    frame.foot,
  );
}
