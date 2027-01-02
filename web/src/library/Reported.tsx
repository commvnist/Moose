// What a moderator sees of a reported item or version, and what they can do
// about it. All that shows is what the reported message itself says, as its
// author signed it: nothing the reporter wrote, or this page loaded.

import { Markdown } from "../MessageParts";
import { sizeText } from "../shared/bytes";
import { fileName, visible } from "../shared/clean";
import type { Report } from "../shared/protocol";

const NO_EMOJI = new Map<string, string>();
/// The files shown of one version; the rest are counted.
const SHOWN = 20;

/// The words for what a report is of: "item", "version 1.0".
export function reportedName(r: Report): string {
  const said = r.library;
  if (said && "edit" in said && said.edit.version) return r.title ? `version ${r.title}` : "version";
  if (!said || !("version" in said)) return "item";
  const { number } = said.version;
  return number > 0 ? `version ${number}` : `version ${r.title || "Unnamed"}`;
}

const CHANGED = "Changed since it was published: these are its words now.";

export function ReportedLibrary({ report }: { report: Report }) {
  const said = report.library!;
  const text = report.text && <Markdown text={report.text} emoji={NO_EMOJI} message={`report|${report.id}`} />;
  const titled = (words: string) => (
    <p className="report-title" dir="auto">
      {words}
    </p>
  );
  if ("item" in said) {
    return (
      <>
        {titled(report.title || "Unnamed")}
        <p className="muted">{said.item === "document" ? "Document" : "Releases"}</p>
        {text}
      </>
    );
  }
  const state = "version" in said ? said.version : said.edit.version;
  const standing = state && (
    <>
      {state.preRelease && <p className="muted">Pre-release</p>}
      {state.withdrawn !== null && <p dir="auto">Withdrawn{visible(state.withdrawn) ? `: ${visible(state.withdrawn)}` : ""}</p>}
    </>
  );
  if ("edit" in said) {
    return (
      <>
        {report.title && titled(state ? `Release ${report.title}` : report.title)}
        {standing}
        {text}
        <p className="muted">
          {CHANGED}
          {state && " Its files show on the item's page."}
        </p>
      </>
    );
  }
  const { version } = said;
  const more = version.files.length - SHOWN;
  return (
    <>
      {titled(version.number > 0 ? `Document, version ${version.number}` : `Release ${report.title || "Unnamed"}`)}
      {standing}
      {text}
      <ul className="library-files" aria-label="Reported files">
        {version.files.slice(0, SHOWN).map((f) => (
          <li key={f.name}>
            <span className="library-name" dir="auto">
              {fileName(f.name)}
            </span>
            <span className="muted">{sizeText(f.size)}</span>
            <span className="report-hash">
              SHA-256 <code>{f.sha256}</code>
            </span>
          </li>
        ))}
      </ul>
      {more > 0 && <p className="muted">and {more.toLocaleString("en")} more</p>}
      {version.listed && <p className="muted">Its files are listed on the item's page.</p>}
      {version.number === 0 && <p className="muted">Files added later show on the item's page.</p>}
    </>
  );
}
