// @ts-check
// The screen picker: the person picks a screen or window to share in the
// call, or cancels. See main.js `pickScreen`.

/** @typedef {{ id: string, name: string, kind: "screen" | "window", thumbnail: string }} Source */

export {};

const bridge = /** @type {{ sources(): Promise<{ sources: Source[], sound: boolean }>, choose(id: string | null, sound: boolean): Promise<void> }} */ (
  /** @type {any} */ (window).picker
);

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));
const share = /** @type {HTMLButtonElement} */ ($("share"));
const sound = /** @type {HTMLInputElement} */ ($("sound"));
/** @type {string | null} */
let chosen = null;

const choose = (/** @type {string | null} */ id) => void bridge.choose(id, sound.checked);

$("cancel").addEventListener("click", () => choose(null));
share.addEventListener("click", () => choose(chosen));
addEventListener("keydown", (e) => {
  if (e.key === "Escape") choose(null);
});

const { sources, sound: canShareSound } = await bridge.sources();
$("sound-choice").hidden = !canShareSound;
$("status").textContent = sources.length ? "Pick what to share." : "There's nothing this app may share. Your system may need to allow screen recording.";
for (const kind of /** @type {const} */ (["screen", "window"])) {
  const list = $(`${kind}s`);
  const mine = sources.filter((s) => s.kind === kind);
  /** @type {HTMLElement} */ (list.parentElement).hidden = mine.length === 0;
  for (const source of mine) {
    const item = document.createElement("li");
    const button = document.createElement("button");
    button.type = "button";
    button.setAttribute("aria-pressed", "false");
    const image = document.createElement("img");
    image.src = source.thumbnail;
    image.alt = "";
    const name = document.createElement("span");
    name.textContent = source.name;
    button.append(image, name);
    button.addEventListener("click", () => {
      for (const other of document.querySelectorAll(".sources button")) other.setAttribute("aria-pressed", "false");
      button.setAttribute("aria-pressed", "true");
      chosen = source.id;
      share.disabled = false;
    });
    button.addEventListener("dblclick", () => choose(source.id));
    item.append(button);
    list.append(item);
  }
}
