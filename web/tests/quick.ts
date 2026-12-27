import type { Locator } from "@playwright/test";

/// Presses twice within a tenth of a second at `button`: first what stands over
/// it, in a row of a list, which goes with that press, and then `button` itself.
/// It is meant, however quick (src/ui/presses.ts drops only another row's).
export async function pressedAtOnce(button: Locator) {
  const page = button.page();
  await button.scrollIntoViewIfNeeded();
  const { x, y, width, height } = (await button.boundingBox())!;
  await button.evaluate((e, [left, top]) => {
    const over = document.createElement("li");
    over.id = "over";
    over.setAttribute("popover", "manual"); // over what is on top by itself
    over.innerHTML = "<button>Before</button>";
    over.style.cssText = `position: fixed; inset: auto; margin: 0; left: ${left - 20}px; top: ${top - 20}px; width: 40px; height: 40px`;
    (over.firstChild as HTMLElement).style.cssText = "width: 100%; height: 100%";
    over.firstChild!.addEventListener("click", () => over.remove());
    // A press outside a menu closes it.
    (e.closest("[popover], dialog") ?? document.body).append(over);
    over.showPopover();
  }, [x + width / 2, y + height / 2]);
  await page.mouse.click(x + width / 2, y + height / 2);
  await page.mouse.click(x + width / 2, y + height / 2);
}
