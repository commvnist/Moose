// What a moderator sees of a reported item or version, and what they can do
// about it. All that shows is what the reported message itself says, as its
// author signed it: nothing the reporter wrote, or this page loaded.

import { Markdown } from "../MessageParts";
import { sizeText } from "../shared/bytes";
import { fileName } from "../shared/clean";
import type { Report } from "../shared/protocol";

const NO_EMOJI = new Map<string, string>();
/// The files shown of one version; the rest are counted.
const SHOWN = 20;

/// The words for what a report is of: "item", "version 1.0".
export function reportedName(r: Report): string {
  if (!r.library || !("version" in r.library)) return "item";
  const { number } = r.library.version;
  return number > 0 ? `version ${number}` : `version ${r.title || "Unnamed"}`;
}

export function ReportedLibrary({ report }: { report: Report }) {
  const said = report.library!;
  const version = "version" in said ? said.version : null;
  const text = report.text && <Markdown text={report.text} emoji={NO_EMOJI} message={`report|${report.id}`} />;
  if (!version) {
    return (
      <>
        <p className="report-title" dir="auto">
          {report.title || "Unnamed"}
        </p>
        <p className="muted">{"item" in said && said.item === "document" ? "Document" : "Releases"}</p>
        {text}
        <p className="muted">As first made. Later changes show on the item's page.</p>
      </>
    );
  }
  const more = version.files.length - SHOWN;
  return (
    <>
      <p className="report-title" dir="auto">
        {version.number > 0 ? `Document, version ${version.number}` : `Release ${report.title || "Unnamed"}`}
      </p>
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
      <p className="muted">As first published. Later changes and added files show on the item's page.</p>
    </>
  );
}
