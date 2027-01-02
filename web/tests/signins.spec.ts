import { expect, test } from "@playwright/test";
import { SignIns, type SignInKept } from "../src/shared/signins";
import { watchConsole } from "./console";

watchConsole();

const DAY = 24 * 3600 * 1000;

test("a sign-in is renewed by the timer once it is a week old, and not before", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 6 * DAY, renewed: Date.now() - 6 * DAY };
  const asked: string[] = [];
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    enter: async () => {
      asked.push("enter");
      return "second";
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
    expect(asked).toEqual(["enter"]);
    expect(signIns.current("first")).toBe("second");
  } finally {
    clearInterval(timer);
    signIns.close();
  }
});

test("where the password is asked for every 90 days, a sign-in counts as over once it isn't renewed any more", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 59 * DAY, renewed: Date.now() };
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    enter: async () => {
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
    now: () => ({ token: kept.token, kept }),
    stored: async () => kept.token,
    take: async (was, next) => void taken.push(`${next.token} for ${was}`),
    enter: async () => {
      kept = { ...kept, token: "bea" };
      return "ann's next";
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

test("a home that gives no answer leaves open whether the sign-in goes on; one that lets this device in no more ends it", async () => {
  let kept: SignInKept = { token: "first", at: Date.now(), renewed: Date.now() };
  let refuses = false;
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    enter: async () => {
      if (refuses) return null;
      throw new TypeError("Failed to fetch");
    },
    strict: () => false,
  });
  try {
    expect(await signIns.renew("first")).toBeNull();
    expect(signIns.unsure("first")).toBe(true);
    refuses = true;
    expect(await signIns.renew("first")).toBeNull();
    expect(signIns.unsure("first")).toBe(false);
    expect(signIns.over("first")).toBe(true);
  } finally {
    signIns.close();
  }
});

test("a home that can't renew for now is asked once each time and ends nothing; once it can, renewal goes on", async () => {
  let kept: SignInKept = { token: "first", at: Date.now() - 100 * DAY, renewed: Date.now() - 8 * DAY };
  let answers = false;
  let asked = 0;
  const signIns = new SignIns({
    now: () => ({ token: kept.token, kept }),
    stored: async () => kept.token,
    take: async (_, next) => void (kept = next),
    enter: async () => {
      asked++;
      if (!answers) throw new Error("not now");
      return "second";
    },
    strict: () => false,
  });
  try {
    for (const time of [1, 2]) {
      await signIns.tend();
      expect(asked).toBe(time * 2 - 1);
      expect(await signIns.renew("first")).toBeNull();
      expect(asked).toBe(time * 2);
      expect(kept.token).toBe("first");
      expect(signIns.over("first")).toBe(false);
      expect(signIns.unsure("first")).toBe(true);
    }
    answers = true;
    await signIns.tend();
    expect(kept.token).toBe("second");
  } finally {
    signIns.close();
  }
});
