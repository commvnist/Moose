import { expect, test } from "@playwright/test";
import { SignIns, type SignInKept } from "../src/signins";
import { watchConsole } from "./console";

watchConsole();

const DAY = 24 * 3600 * 1000;

test("a sign-in is renewed by the timer once it is a week old, and not before", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 6 * DAY, renewed: Date.now() - 6 * DAY };
  const asked: string[] = [];
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept, device: "device" }),
    stored: async () => kept.token,
    take: async (next) => void (kept = next),
    sign: () => "signed",
    post: async (path) => {
      asked.push(path);
      return Response.json(path.endsWith("challenge") ? { ceremony: "c", challenge: "c" } : { token: "second" });
    },
    strict: () => false,
  });
  const timer = signIns.watch(20);
  try {
    await new Promise((done) => setTimeout(done, 150));
    expect(asked).toEqual([]);
    kept = { ...kept, renewed: Date.now() - 8 * DAY };
    await expect.poll(() => kept.token).toBe("second");
    await new Promise((done) => setTimeout(done, 150));
    expect(asked).toEqual(["/v1/account/challenge", "/v1/account/session/renew"]);
    expect(signIns.current("first")).toBe("second");
  } finally {
    clearInterval(timer);
    signIns.close();
  }
});
