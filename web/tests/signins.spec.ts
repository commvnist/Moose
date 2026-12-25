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
    take: async (_, next) => void (kept = next),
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

test("where the password is asked for every 90 days, a sign-in counts as over once it isn't renewed any more", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 59 * DAY, renewed: Date.now() };
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept, device: "device" }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    sign: () => "signed",
    post: async () => {
      throw new Error("nothing is asked for");
    },
    strict: () => true,
  });
  try {
    expect(signIns.over("first")).toBe(false);
    kept = { ...kept, at: Date.now() - 61 * DAY };
    expect(await signIns.renew("first")).toBeNull();
    expect(signIns.over("first")).toBe(true);
  } finally {
    signIns.close();
  }
});

test("a renewal that ends after another account signed in here says whose token it is for", async () => {
  let kept: SignInKept = { token: "ann", at: Date.now(), renewed: Date.now() };
  const taken: string[] = [];
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept, device: "device" }),
    stored: async () => kept.token,
    take: async (was, next) => void taken.push(`${next.token} for ${was}`),
    sign: () => "signed",
    post: async (path) => {
      if (path.endsWith("challenge")) return Response.json({ ceremony: "c", challenge: "c" });
      kept = { ...kept, token: "bea" };
      return Response.json({ token: "ann's next" });
    },
    strict: () => false,
  });
  try {
    await signIns.renew("ann");
    expect(taken).toEqual(["ann's next for ann"]);
    expect(signIns.current("bea")).toBe("bea");
  } finally {
    signIns.close();
  }
});

test("a home too busy to renew, or out of reach, leaves open whether the sign-in goes on; one that refuses ends it", async () => {
  let kept: SignInKept = { token: "first", at: Date.now(), renewed: Date.now() };
  let answer: () => Response = () => Response.error();
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept, device: "device" }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    sign: () => "signed",
    post: async (path) => (path.endsWith("challenge") ? Response.json({ ceremony: "c", challenge: "c" }) : answer()),
    strict: () => false,
  });
  try {
    for (answer of [
      () => new Response(null, { status: 429 }),
      () => new Response(null, { status: 503 }),
      () => {
        throw new TypeError("Failed to fetch");
      },
    ]) {
      expect(await signIns.renew("first")).toBeNull();
      expect(signIns.unsure("first")).toBe(true);
    }
    answer = () => new Response(null, { status: 401 });
    expect(await signIns.renew("first")).toBeNull();
    expect(signIns.unsure("first")).toBe(false);
    expect(signIns.over("first")).toBe(true);
  } finally {
    signIns.close();
  }
});

test("a home without renewal, as one gone back to 0.15.2, is asked once each time and ends nothing; with it again, renewal goes on", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 100 * DAY, renewed: Date.now() - 8 * DAY };
  let status = 404;
  const asked: string[] = [];
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept, device: "device" }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    sign: () => "signed",
    post: async (path) => {
      asked.push(path);
      if (status !== 200) return new Response(null, { status });
      return Response.json(path.endsWith("challenge") ? { ceremony: "c", challenge: "c" } : { token: "second" });
    },
    strict: () => false,
  });
  try {
    for (status of [404, 405]) {
      asked.length = 0;
      await signIns.tend();
      expect(asked).toEqual(["/v1/account/challenge"]);
      expect(await signIns.renew("first")).toBeNull();
      expect(asked.length).toBe(2);
      expect(kept.token).toBe("first");
      expect(signIns.over("first")).toBe(false);
      expect(signIns.unsure("first")).toBe(false);
    }
    status = 200;
    await signIns.tend();
    expect(kept.token).toBe("second");
  } finally {
    signIns.close();
  }
});
