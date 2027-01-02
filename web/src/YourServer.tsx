// "Your server" in the settings, for its owner alone: how its machine stands
// (hostLines.ts), and the two things the app can ask of it.

import { useEffect, type ReactNode } from "react";
import { backupAsked, hostLines, updateAsked, type HostLine } from "./hostLines";
import { Setting } from "./ui/Setting";
import type { HostState } from "./shared/protocol";
import { client } from "./session";
import { useRun } from "./settingsState";
import { CopyButton, useCopy } from "./ui/Copy";
import { Notice, quietly } from "./ui/Notice";

const AGAIN_MS = 30_000;

export function YourServer({ state }: { state: HostState }) {
  const { busy, error, run } = useRun();
  useEffect(() => {
    const look = () => quietly(client.request({ op: "hostState" }));
    look();
    const timer = setInterval(look, AGAIN_MS);
    return () => clearInterval(timer);
  }, []);
  const wish = (wish: "backup" | "update") => void run(() => client.request({ op: "hostState", wish }));
  // Nothing hears the wish for an update where nothing runs at night.
  const mayUpdate = state.hears && (state.nightly === true || !!state.updateAt) && !!state.offer && !state.held;
  return (
    <>
      <p className="muted">What your server's machine says of itself. To change something, type its command there.</p>
      {error && <Notice kind="error">{error}</Notice>}
      {hostLines(state).map((line) => {
        const asked = line.id === "backup" ? backupAsked(state) : line.id === "version" && mayUpdate ? updateAsked(state) : null;
        return (
          <Line key={line.id} line={line} asked={asked}>
            {line.id === "backup" && state.hears && !asked && (
              <button type="button" disabled={busy} onClick={() => wish("backup")}>
                Back up now
              </button>
            )}
            {line.id === "version" && mayUpdate && !asked && (
              <button type="button" disabled={busy} onClick={() => wish("update")}>
                Install tonight
              </button>
            )}
          </Line>
        );
      })}
    </>
  );
}

function Line({ line, asked, children }: { line: HostLine; asked: string | null; children: ReactNode }) {
  const copying = useCopy(line.command, "command");
  return (
    <div className="host-line">
      <Setting name={line.name} mark={line.wrong && <> <span className="badge">needs you</span></>} about={asked ? `${line.text} ${asked}` : line.text}>
        {children}
      </Setting>
      <div className="host-command">
        <code>{line.command}</code>
        <CopyButton copying={copying} ariaLabel={`Copy: ${line.command}`} />
        <small className="muted">{line.does}</small>
      </div>
      {copying.failure}
    </div>
  );
}
