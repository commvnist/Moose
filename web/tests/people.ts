// What people do in the browser tests that several of them need: say who they
// are as they sign up, and give others their friend link.

import type { Page } from "@playwright/test";

/// What somebody called `name` signs in as here.
export const signInName = (name: string): string => name.normalize("NFKD").toLowerCase().replace(/[^a-z0-9]+/g, "");

/// The friend link of `page`'s person, as they copy it under Friends.
export async function friendLinkOf(page: Page): Promise<string> {
  await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
  const list = page.getByRole("button", { name: "Conversations", exact: true });
  if (await list.isVisible()) await list.click();
  await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click({ timeout: 30_000 });
  await page.evaluate(() => {
    navigator.clipboard.writeText = async (text) => void ((globalThis as unknown as { copied: string }).copied = text);
  });
  await page.getByRole("region", { name: "Your friend link" }).getByRole("button", { name: "Copy" }).click({ timeout: 30_000 });
  const copied = await page.waitForFunction(() => (globalThis as unknown as { copied?: string }).copied);
  return (await copied.jsonValue())!;
}
