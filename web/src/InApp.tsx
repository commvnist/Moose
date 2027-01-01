// The way from an invite in a browser to the desktop and Android apps: the
// invite opened there, and the app itself for whoever has none yet. Nothing
// is asked of anyone else before a press.

import { useEffect, useState } from "react";
import { arrivedWith, cameThrough } from "./arrive";
import { behindDoor, originOf, splitDoor } from "./shared/links";
import { APP } from "./shared/name";
import { client } from "./session";
import { CopyButton, useCopy } from "./ui/Copy";

/// Where the project keeps its newest release (docs/releases.md).
const NEWEST = "https://github.com/commvnist/Moose/releases/latest";

type System = "Windows" | "Android" | "Linux";

/// The files of a release for each system, and what a person meets as they
/// install one.
const FILES: Record<System, { files: { label: string; file: string }[]; about: string }> = {
  Windows: {
    files: [{ label: "Get the app for Windows", file: "moose-windows-x64.exe" }],
    about: "Windows may say that it doesn't know who made the app: choose “More info”, then “Run anyway”.",
  },
  Android: {
    files: [{ label: "Get the app for Android", file: "moose-android.apk" }],
    about: "Open the file once it's here. Android asks whether your browser may install apps: allow it.",
  },
  Linux: {
    files: [
      { label: "Get the app for Ubuntu or Debian", file: "moose-linux-amd64.deb" },
      { label: "Get the app for other Linux", file: "moose-linux-x64.AppImage" },
    ],
    about: "Install the .deb, or allow the .AppImage to run as a program and open it.",
  },
};

/// The visitor's system where there is an app for it, else null.
export function systemOf(agent: string): System | null {
  if (/Android/.test(agent)) return "Android";
  if (/Windows NT/.test(agent)) return "Windows";
  // Chromebooks take neither file as they are.
  return /Linux/.test(agent) && !/CrOS|Tizen|Web0S|SmartTV/.test(agent) ? "Linux" : null;
}

/// The whole invite to `host`, with its door where that is private; null
/// until that is known, and where this page doesn't know the door, without
/// which the invite is of no use.
export function useWholeInvite(host: string, code: string): string | null {
  const [whole, setWhole] = useState<string | null>(null);
  useEffect(() => {
    const invite = `${originOf(host)}/invite#${code}`;
    client.request<{ link: string; needsDoor: boolean }>({ op: "linkTo", host, path: "/" }).then(({ link, needsDoor }) => {
      const door = doorTo(host, link, needsDoor);
      if (door || !needsDoor) setWhole(door ? behindDoor(invite, door) : invite);
    }, () => undefined);
  }, [host, code]);
  return whole;
}

/// The door that `linkTo` answered with or this page came through.
export const doorTo = (host: string, link: string, needsDoor: boolean): string | null =>
  arrivedWith ?? doorIn(link) ?? (needsDoor && host === location.host ? cameThrough() : null);

function doorIn(link: string): string | null {
  try {
    return splitDoor(link).door;
  } catch {
    return null;
  }
}

/// The app's own address for the link `url` (desktop/src/setup/routes.js
/// `linkFromAppLink`).
const inTheApp = (url: string) => url.replace(/^https?:/, "moose:");

/// For someone signed in only in one of the apps, where a link they tap
/// doesn't lead: the invite, to open or paste there.
export function JoinInApp({ host, code }: { host: string; code: string }) {
  const whole = useWholeInvite(host, code);
  const copying = useCopy(whole ?? "", "link");
  if (!whole) return null;
  return (
    <div className="stack">
      <p className="fine">
        Signed in only in the {APP} app? <a className="to-app" href={inTheApp(whole)}>Open the invite there</a>, or copy it and paste it there, under "Add a server"
        (the plus).
      </p>
      <CopyButton copying={copying} label="Copy the invite" />
      {copying.failure}
    </div>
  );
}

/// On an invite page: the app for the visitor's system, and this invite in
/// it once they have it.
export function OfferApp({ host, code }: { host: string; code: string }) {
  const whole = useWholeInvite(host, code);
  const [taken, setTaken] = useState(false);
  const system = systemOf(navigator.userAgent);
  if (!whole || !system) return null;
  const { files, about } = FILES[system];
  return (
    <section className="offer-app" aria-label={`The ${APP} app`}>
      <p className="fine">
        Rather use the {APP} app? Get it first, then join there. It comes from github.com, where {APP} is published.
      </p>
      {files.map(({ label, file }) => (
        <a key={file} className="to-app" href={`${NEWEST}/download/${file}`} target="_blank" rel="noopener noreferrer" onClick={() => setTaken(true)}>
          {label}
        </a>
      ))}
      <a className="to-app" href={inTheApp(whole)}>Open this invite in the app</a>
      {taken && (
        <p className="fine" role="status">
          {about} Once the app is installed, come back here and choose “Open this invite in the app”.
        </p>
      )}
    </section>
  );
}
