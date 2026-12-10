// @ts-check
import { linkToOpen } from "./routes.js";

const form = /** @type {HTMLFormElement} */ (document.querySelector("form"));
const input = /** @type {HTMLInputElement} */ (document.getElementById("link"));
const error = /** @type {HTMLParagraphElement} */ (document.getElementById("error"));

form.addEventListener("submit", (event) => {
  event.preventDefault();
  const url = linkToOpen(input.value);
  if (!url) {
    error.textContent = "That isn't an invite link. They look like https://chat.example/invite#…";
    error.hidden = false;
    return;
  }
  location.assign(url.href);
});
