// Signing in with a passkey in the Android app, on the built app: its worker,
// the phone's side (PasskeyBridge.java) and the server are stood in for.

import { test, expect, type Page } from "@playwright/test";
import { watchConsole } from "./console";

watchConsole();

const b64 = (bytes: number[]) => Buffer.from(bytes).toString("base64url");
const PRF = b64(Array.from({ length: 32 }, (_, i) => i));
const used = {
  id: "AQID", rawId: "AQID", type: "public-key",
  response: { authenticatorData: "AA", clientDataJSON: "AA", signature: "AA", userHandle: "AA" },
  clientExtensionResults: { prf: { results: { first: PRF } } },
};

async function open(page: Page, { says = {} as object, links = 200, type = "application/json" }) {
  await page.addInitScript((says) => {
    const calls: { call: string; options: Record<string, any> }[] = [];
    const bridge = {
      onmessage: null as ((event: { data: string }) => void) | null,
      postMessage(text: string) {
        const [id, call, value] = text.split(" ");
        if (value) calls.push({ call, options: JSON.parse(atob(value)) });
        const answer = call === "state" ? { can: true } : says;
        setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id, ...answer }) }));
      },
    };
    // The key store's bridge is how the page knows the app.
    Object.assign(globalThis, { moosePasskey: bridge, calls, mooseKeys: { postMessage() {}, onmessage: null } });
  }, says);
  await page.route("**/.well-known/assetlinks.json", (route) => {
    expect(route.request().headers().cookie).toBeUndefined();
    return route.fulfill({ status: links, contentType: type, body: "[]" });
  });
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          let value = null;
          if (request.op === "init") value = { account: false };
          if (request.op === "signInPasskeyStart") value = { publicKey: { challenge: "AAAA", rpId: "elsewhere.example", allowCredentials: [], userVerification: "required" } };
          postMessage({ id, reply: { ok: true, value } });
        };`,
    }),
  );
  await page.goto("/");
}

test("a passkey signs in with what the phone gave for this server", async ({ page }) => {
  await open(page, { says: { result: JSON.stringify(used) } });
  await expect(page.getByRole("button", { name: "Use your passkey in the browser" })).toHaveCount(0);
  await page.getByRole("button", { name: "Sign in with a passkey instead" }).click();
  await page.getByRole("button", { name: "Sign in with your passkey" }).click();
  const calls = () => page.evaluate(() => (globalThis as unknown as { calls: { call: string; options: Record<string, any> }[] }).calls);
  await expect.poll(async () => (await calls()).length).toBe(1);
  const [{ call, options }] = await calls();
  // Always this page's own server, whatever the server says.
  expect({ call, rpId: options.rpId, first: Buffer.from(options.extensions.prf.eval.first, "base64url").toString() }).toEqual({
    call: "use", rpId: "localhost", first: "moose.v1 vault prf salt 000001",
  });
  const asked = () => page.workers()[0].evaluate(() => (self as unknown as { asked: any[] }).asked);
  await expect.poll(async () => JSON.stringify(await asked())).toContain(PRF);
});

test("dismissed, that is said; without a passkey there, the password is named", async ({ page }) => {
  await open(page, { says: { error: "none" } });
  await expect(page.getByRole("button", { name: "Use your passkey in the browser" })).toHaveCount(0);
  await page.getByRole("button", { name: "Sign in with a passkey instead" }).click();
  await page.getByRole("button", { name: "Sign in with your passkey" }).click();
  await expect(page.getByText("Your phone has no passkey for this server.", { exact: false })).toBeVisible();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/phone-passkey-none.png` });
});

// A server of 0.15.2 answers what it doesn't know with the app's page.
for (const answer of [{ links: 404 }, { type: "text/html" }]) test(`where the server doesn't name the app (${Object.values(answer)}), no passkey is offered`, async ({ page }) => {
  await open(page, answer);
  await expect(page.getByRole("button", { name: /^sign in/i }).first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Use your passkey in the browser" })).toBeVisible();
  await expect(page.getByRole("button", { name: /with (a|your) passkey/i })).toHaveCount(0);
});
