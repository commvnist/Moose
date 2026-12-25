// @ts-check
import { isAppOrigin, linkingAt, typedLink, typedServer } from "./routes.js";

const form = /** @type {HTMLFormElement} */ (document.querySelector("form"));
const input = /** @type {HTMLInputElement} */ (document.getElementById("link"));
const error = /** @type {HTMLParagraphElement} */ (document.getElementById("error"));

const button = /** @type {HTMLButtonElement} */ (form.querySelector("button"));

/// How long a server may take to answer.
const ANSWERS_WITHIN_MS = 15_000;

/**
 * Whether a Moose server answers at `origin`. Asked before its page opens:
 * the app would come back at each start to a name typed wrong. A server in
 * private mode doesn't say that it is one.
 * @param {string} origin
 */
async function answers(origin) {
  try {
    const card = await fetch(`${origin}/.well-known/moose/server`, {
      credentials: "omit",
      cache: "no-store",
      signal: AbortSignal.timeout(ANSWERS_WITHIN_MS),
    });
    return card.ok && card.headers.get("content-type") === "application/x-protobuf";
  } catch {
    return false;
  }
}

function say(/** @type {string} */ text) {
  error.textContent = text;
  error.hidden = false;
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (button.disabled) return;
  const link = typedLink(input.value);
  if (link) return location.assign(link.href);
  const linking = linkingAt(input.value);
  if (linking) {
    return say(
      `That link is for a device that is already signed in: open it there, or paste it there under Settings › Privacy and security › Link a device. To sign in on this one, type ${linking} here and choose "Use a signed-in device".`,
    );
  }
  const server = typedServer(input.value);
  if (server === "number") {
    return say("A server can't be opened by an IP address. Type its name, like chat.example, or paste a link from it.");
  }
  if (!server) {
    return say("That isn't a server's address or a link from one. An address looks like chat.example, and an invite like https://chat.example/invite#…");
  }
  error.hidden = true;
  button.disabled = true;
  button.textContent = "Looking for it…";
  const found = await answers(server.origin);
  button.disabled = false;
  button.textContent = "Continue";
  if (found) return location.assign(server.href);
  say(
    `No Moose server answers at ${server.host}. Check the name and your connection. If the server is private, paste its own link or an invite instead.${input.value.includes("@") ? " An e-mail address doesn't lead to a server: a Moose address ends in the name of yours." : ""}`,
  );
});

const asked = new URLSearchParams(location.search);

// What a page of the app sent the person here with (`?to=`): theirs to go on with.
input.value = asked.get("to") ?? "";

/// The app's own list of servers: the Android app's (ServersBridge.java) or
/// the desktop app's (preload.cjs).
const app = /** @type {{ mooseServers?: { forget(origin: string): void }, mooseDesktop?: { servers: { forget(origin: string): void } } }} */ (globalThis);
const kept = app.mooseServers ?? app.mooseDesktop?.servers;

// The servers this device holds an account on, when the app names them
// (`?servers=<origin>,<origin>`), each a button that opens it.
const servers = (asked.get("servers") ?? "").split(",").filter((origin) => {
  try {
    const url = new URL(origin);
    return isAppOrigin(url) && url.origin === origin;
  } catch {
    return false;
  }
});
if (servers.length) {
  const section = /** @type {HTMLElement} */ (document.getElementById("servers"));
  const list = /** @type {HTMLUListElement} */ (section.querySelector("ul"));
  const button = (/** @type {string} */ text, /** @type {() => void} */ press) => {
    const made = document.createElement("button");
    made.type = "button";
    made.textContent = text;
    made.addEventListener("click", press);
    return made;
  };
  for (const origin of servers) {
    const { host } = new URL(origin);
    const item = document.createElement("li");
    item.className = "stack";
    const open = button(`Open ${host}`, () => location.assign(`${origin}/`));
    const remove = button("Remove", () => {
      const about = document.createElement("p");
      about.className = "muted";
      about.textContent = `Take ${host} off this list? That doesn't sign you out: an account you have there stays on this device and can go on notifying you. To end that, open it and sign out first.`;
      const yes = button("Take it off", () => {
        kept?.forget(origin);
        item.remove();
        section.hidden = !list.children.length;
      });
      const no = button("Keep it", () => item.replaceChildren(open, remove));
      item.replaceChildren(about, yes, no);
    });
    remove.className = "link";
    remove.title = `Take ${host} off this list`;
    item.append(open, ...(kept ? [remove] : []));
    list.append(item);
  }
  section.hidden = false;
}
