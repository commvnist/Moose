// @ts-check
import { isAppOrigin, linkToOpen } from "./routes.js";

const form = /** @type {HTMLFormElement} */ (document.querySelector("form"));
const input = /** @type {HTMLInputElement} */ (document.getElementById("link"));
const error = /** @type {HTMLParagraphElement} */ (document.getElementById("error"));

form.addEventListener("submit", (event) => {
  event.preventDefault();
  const url = linkToOpen(input.value);
  if (!url) {
    error.textContent = "That isn't an invite or setup link. An invite looks like https://chat.example/invite#…";
    error.hidden = false;
    return;
  }
  location.assign(url.href);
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
    button.className = "secondary";
    button.textContent = `Open ${new URL(origin).host}`;
    button.addEventListener("click", () => location.assign(`${origin}/`));
    const item = document.createElement("li");
    item.append(button);
    list.append(item);
  }
  section.hidden = false;
}
