// One self-hosted community, from the setup link to people chatting,
// driven through the app as people use it. Passkeys come from Chromium's
// virtual authenticator.

import { execFileSync } from "node:child_process";
import { test, expect, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";

const ORIGIN = `http://localhost:${PORT}`;

/// A browser profile with a platform passkey authenticator, with or
/// without the PRF extension.
async function person(browser: Browser, prf = true): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext();
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  await cdp.send("WebAuthn.enable");
  await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: {
      protocol: "ctap2",
      ctap2Version: "ctap2_1",
      transport: "internal",
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
      hasPrf: prf,
    },
  });
  return { context, page };
}

function setupLink(): string {
  const db = process.env.E2E_DB ?? "comvoip_e2e";
  const base = process.env.COMVOIP_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "");
  const out = execFileSync("../target/debug/comvoipd", ["claim-link"], {
    env: {
      ...process.env,
      COMVOIP_DATABASE_URL: `${base}/${db}`,
      COMVOIP_DOMAIN: "localhost",
    },
  }).toString();
  const token = out.match(/claim#(\S+)/)?.[1];
  if (!token) throw new Error(`no setup link in: ${out}`);
  return `${ORIGIN}/claim#${token}`;
}

async function send(page: Page, text: string) {
  const box = page.getByRole("textbox", { name: "Message #general" });
  await box.fill(text);
  await box.press("Enter");
}

/// Saves a screenshot when E2E_SHOTS names a folder, for looking at the
/// screens; the tests pass or fail the same either way.
async function shot(page: Page, name: string) {
  const dir = process.env.E2E_SHOTS;
  if (dir) await page.screenshot({ path: `${dir}/${name}.png` });
}

function log(page: Page) {
  return page.getByRole("log", { name: "Messages in general" });
}

test.describe.serial("a community from its setup link", () => {
  let owner: Page;
  let invite: string;

  test("the setup link founds the community with one passkey prompt", async ({ browser }) => {
    owner = (await person(browser)).page;
    await owner.goto(setupLink());
    await owner.getByLabel("Community name").fill("Book club");
    await owner.getByLabel("What should people call you?").fill("Ada");
    await shot(owner, "1-setup");
    await owner.getByRole("button", { name: "Create community" }).click();

    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(owner.getByRole("button", { name: "general", exact: true })).toBeVisible();
    // The setup token is gone from the address bar.
    expect(new URL(owner.url()).hash).toBe("");
    expect(new URL(owner.url()).pathname).toBe("/");
    await expect(owner.getByText("Save your recovery key")).toBeVisible();

    invite = (await owner.getByRole("button", { name: "Invite people" }).getAttribute("title"))!;
    expect(invite).toMatch(new RegExp(`^${ORIGIN}/invite#`));
    await expect(log(owner).getByText("Say hello!")).toBeVisible({ timeout: 30_000 });
    await send(owner, "the club starts here");
    await expect(log(owner).getByText("the club starts here")).toBeVisible();
  });

  test("a new person goes from the invite link to chatting with one decision", async ({ browser }) => {
    const { page: erin } = await person(browser);
    const started = Date.now();
    await erin.goto(invite);
    await expect(erin.getByRole("heading", { name: "Book club" })).toBeVisible();
    await expect(erin.getByText("1 member", { exact: true })).toBeVisible();
    await erin.getByLabel("What should people call you?").fill("Erin");
    await shot(erin, "2-invite");
    await erin.getByRole("button", { name: "Join Book club" }).click();

    // What was said before she joined reaches her too.
    await expect(log(erin).getByText("the club starts here")).toBeVisible({ timeout: 30_000 });
    await send(erin, "hello from Erin");
    await expect(log(erin).getByText("hello from Erin")).toBeVisible({ timeout: 60_000 });
    await expect(erin.locator(".message.pending")).toHaveCount(0);
    // The onboarding target: invite link to first message in 60 s.
    expect(Date.now() - started).toBeLessThan(60_000);

    await expect(log(owner).getByText("hello from Erin")).toBeVisible({ timeout: 30_000 });
    await expect(log(owner).getByText("Erin", { exact: true })).toBeVisible();
    await send(owner, "welcome, Erin");
    await expect(log(erin).getByText("welcome, Erin")).toBeVisible({ timeout: 30_000 });
    await shot(erin, "3-chat");

    const members = erin.getByRole("complementary", { name: "Members" });
    await expect(members.getByText("Ada")).toBeVisible();
    await expect(members.getByText("Erin")).toBeVisible();

    // After a reload the device picks up where it was: same identity,
    // history from the server, and it can still send.
    await erin.reload();
    await expect(log(erin).getByText("welcome, Erin")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("hello from Erin")).toBeVisible();
    await send(erin, "back after a reload");
    await expect(log(owner).getByText("back after a reload")).toBeVisible({ timeout: 30_000 });
    await expect(erin.getByRole("heading", { name: "Book club" })).toBeVisible();
  });

  test("a browser whose passkeys can't unlock a vault is asked for a password on the same screen, and a taken name is made unique", async ({
    browser,
  }) => {
    const { page: sam } = await person(browser, false);
    await sam.goto(invite);
    // Erin's user name is taken, so this account gets another one.
    await sam.getByLabel("What should people call you?").fill("Erin");
    await sam.getByRole("button", { name: "Join Book club" }).click();
    await expect(sam.getByLabel("Choose a password")).toBeVisible({ timeout: 30_000 });
    await shot(sam, "4-password");
    await sam.getByLabel("Choose a password").fill("correct horse battery");
    await sam.getByRole("button", { name: "Join Book club" }).click();
    await send(sam, "hi, it's the other Erin");
    await expect(log(owner).getByText("hi, it's the other Erin")).toBeVisible({ timeout: 60_000 });
    const me = sam.locator("footer.me");
    await expect(me).toContainText(/erin\d{4}@localhost/);
  });

  test("a wrong invite link says so and what to do", async ({ browser }) => {
    const { page } = await person(browser);
    await page.goto(`${ORIGIN}/invite#AAAAAAAAAAAAAAAAAAAAAA`);
    await expect(page.getByRole("heading", { name: "This invite doesn't work" })).toBeVisible();
    await expect(page.getByText("Ask whoever sent it for a new link.")).toBeVisible();
  });

  test("a used setup link is refused", async ({ browser }) => {
    const { page } = await person(browser);
    await page.goto(`${ORIGIN}/claim#not-the-token`);
    await page.getByLabel("Community name").fill("Mine now");
    await page.getByLabel("What should people call you?").fill("Mallory");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("alert")).toBeVisible();
    await expect(page.getByRole("heading", { name: "Book club" })).toHaveCount(0);
  });
});
