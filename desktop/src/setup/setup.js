// @ts-check
import { isAppOrigin, typedLink, typedServer } from "./routes.js";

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
    `No Moose server answers at ${server.host}. Check the name and your connection. If the server is private, paste its own link or an invite instead.`,
  );
});

// The servers this device holds an account on, when the app names them
// (`?servers=<origin>,<origin>`), each a button that opens it.
const servers = (new URLSearchParams(location.search).get("servers") ?? "").split(",").filter((origin) => {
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
  for (const origin of servers) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = `Open ${new URL(origin).host}`;
    button.addEventListener("click", () => location.assign(`${origin}/`));
    const item = document.createElement("li");
    item.append(button);
    list.append(item);
  }
  section.hidden = false;
}
