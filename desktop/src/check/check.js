// @ts-check
// The website check's page: takes a server's name and says what came of it
// (webcheck.js `Result`). Everything is set as text.

export {};

/** @typedef {import("../webcheck.js").Result & { host: string } | { kind: "address" }} Outcome */

const bridge = /** @type {{ servers(): Promise<string[]>, run(address: string): Promise<Outcome> }} */ (/** @type {any} */ (window).check);

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));
const form = /** @type {HTMLFormElement} */ (document.querySelector("form"));
const button = /** @type {HTMLButtonElement} */ (form.querySelector("button"));
const input = /** @type {HTMLInputElement} */ ($("server"));
const result = $("result");
/// How many files are named before the rest are only counted.
const NAMED = 5;

function element(/** @type {string} */ name, /** @type {(string | Node)[]} */ ...content) {
  const made = document.createElement(name);
  made.append(...content);
  return made;
}

/// The verdict with its mark, which says what the colour says.
function verdict(/** @type {"good" | "bad" | "open"} */ kind, /** @type {string} */ title, /** @type {string} */ words) {
  const mark = element("span", { good: "✓", bad: "✗", open: "–" }[kind]);
  mark.setAttribute("aria-hidden", "true");
  const box = element("div", mark, element("div", element("strong", title), element("p", words)));
  box.className = `verdict ${kind}`;
  return box;
}

function muted(/** @type {string} */ words) {
  const p = element("p", words);
  p.className = "muted";
  return p;
}

function listOf(/** @type {string} */ title, /** @type {string[]} */ paths) {
  const list = element("ul", ...paths.slice(0, NAMED).map((path) => element("li", path)));
  const more = paths.length - NAMED;
  return [element("p", title), list, ...(more > 0 ? [element("p", `And ${more} more.`)] : [])];
}

/// "2027-01-20" as people write it.
function day(/** @type {string} */ date) {
  const at = new Date(`${date}T00:00:00Z`);
  return Number.isNaN(at.getTime()) ? "" : ` on ${at.toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" })}`;
}

const LIMIT = muted(
  "This shows what the server sent to this computer, now. A server can recognise this check and answer it differently, or send something else to someone else. Only the desktop and Android apps don't depend on that.",
);

/** @returns {Node[]} */
function told(/** @type {Outcome} */ found) {
  switch (found.kind) {
    case "address": {
      const wrong = element("p", "That isn't a server's address. It looks like chat.example.org.");
      wrong.className = "notice error";
      return [wrong];
    }
    case "match":
      return [
        verdict(
          "good",
          "The website is the released one",
          `${found.host} sent this computer exactly the code of Moose ${found.version}, released${day(found.date)} and signed by the project.`,
        ),
        ...(found.newest !== found.version ? [element("p", `It isn't the newest: ${found.newest} is out.`)] : []),
        LIMIT,
      ];
    case "changed": {
      return [
        verdict(
          "bad",
          "The website was changed",
          `${found.host} sent code that isn't Moose ${found.version}'s. Until its owner explains it, don't type your password or recovery key on that website. This app isn't affected: it runs its own code.`,
        ),
        ...listOf("What differs, by its address on the server:", found.what),
        muted("A service that stands between the server and its visitors and rewrites pages, such as Cloudflare, can cause this too."),
        LIMIT,
      ];
    }
    case "unknown":
      return [
        verdict(
          "open",
          "This can't be told",
          `${found.host} doesn't run a release this app can compare. It may be older than 0.10.0, its owner may have built it themselves, or somebody changed it. Only its owner can say which.`,
        ),
        LIMIT,
      ];
    case "error":
      return [
        verdict(
          "open",
          "The server sent an error page",
          `${found.host} answered with an error of its own instead of the website. It does that while it starts. If it still does in a few minutes, ask its owner: such a page can run code too, and this app can't tell what it does.`,
        ),
        ...listOf("Where, by its address on the server:", found.what),
        LIMIT,
      ];
    case "unchecked":
      return [
        verdict(
          "open",
          "The website couldn't be checked",
          {
            server: `${found.host} didn't answer everything it was asked. Check the address, and try again in a while. If this stays so, ask its owner: a server can cause it on purpose, so that it isn't checked.`,
            closed: `${found.host} sent a blank page. If it is a private server, type or paste its whole link, which looks like https://${found.host}/3f…/`,
            releases: "The project's releases on github.com couldn't be read. Check your connection, and try again.",
            signature: "What github.com offers as the project's release isn't signed as this app expects. Get the newest version of this app, and try again.",
          }[found.why],
        ),
        LIMIT,
      ];
  }
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (button.disabled) return;
  button.disabled = true;
  button.textContent = "Checking…";
  result.replaceChildren(muted("Asking the server for each of its files. This can take a few minutes on a slow connection."));
  try {
    result.replaceChildren(...told(await bridge.run(input.value)));
  } catch {
    result.replaceChildren(verdict("open", "The website couldn't be checked", "Something went wrong in this app. Try again."));
  }
  button.disabled = false;
  button.textContent = "Check";
});

const servers = await bridge.servers();
$("servers").append(
  ...servers.map((host) => {
    const option = document.createElement("option");
    option.value = host;
    return option;
  }),
);
if (servers.length && !input.value) {
  input.value = servers[0];
  input.select();
}
