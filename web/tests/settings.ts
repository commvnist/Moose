// The app's settings, and the account code they show, as the tests use them.

import { expect, type Locator, type Page } from "@playwright/test";

/// Opens the page's own settings at `section`. The devices, who is blocked,
/// and the ways back in are parts of one page.
export async function settingsOf(page: Page, section: string): Promise<Locator> {
  if (["Devices", "Blocked", "Recovery"].includes(section)) section = "Privacy and security";
  const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
  // On a phone they are in the panel the picture in the rail opens.
  const own = page.getByRole("button", { name: /^Your status and settings/ });
  const gear = page.getByRole("button", { name: "Settings", exact: true });
  await expect(gear.or(own)).toBeVisible({ timeout: 30_000 });
  if (await own.isVisible()) await own.click();
  await gear.click();
  await dialog.getByRole("button", { name: section, exact: true }).click();
  return dialog.getByRole("region", { name: section, exact: true });
}

/// Closes the settings that `settingsOf` opened.
export async function closeSettings(page: Page) {
  await page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: "Close" }).click();
}

/// Waits until a dialog just closed has taken its entry out of the page's
/// history: a reload in the same moment would be called off.
export async function dialogGone(page: Page) {
  await page.waitForFunction(() => !(history.state as { layers?: number } | null)?.layers);
}

/// The account code as a signed-in `page` shows it. It changes with the
/// password: take it again after that, and before the page is closed.
export async function accountCode(page: Page): Promise<string> {
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  // Settings that are open already are used, and closed all the same.
  if (await settings.isVisible()) await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
  else await settingsOf(page, "Privacy and security");
  await settings.getByRole("button", { name: "Show account code" }).click();
  const code = await settings.locator("code.account-code").innerText({ timeout: 30_000 });
  await closeSettings(page);
  await dialogGone(page);
  return code;
}

/// Types `code` where `page` signs in by password.
export async function signInCode(page: Page | Locator, code: string) {
  await page.getByLabel("Account code", { exact: true }).fill(code);
}
