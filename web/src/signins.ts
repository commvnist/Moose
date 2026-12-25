// This device's sign-in at its home. Its token lasts 30 days, however much
// it is used; a fresh signature by this device's key gets the next one, so a
// token somebody copied ends while the device in use stays signed in.

/// Kept with the account (store.ts `Saved.signIn`): when the person last
/// signed in here, and when `token` was given.
export interface SignInKept {
  token: string;
  at: number;
  renewed: number;
}

export interface SignInHands {
  /// The account here: its token and what is kept of it, and this device's
  /// key. Null while none is.
  now(): { token: string | null; kept?: SignInKept; device: string } | null;
  /// The token another tab may have kept for the same account meanwhile.
  stored(): Promise<string | null>;
  /// Takes `kept.token` in place of `was` as the account's, and keeps it; not
  /// where the account's token isn't `was` any more.
  take(was: string, kept: SignInKept): Promise<void>;
  /// This device's order signed over a challenge of the home's.
  sign(order: string, subject: string, wrapped: string, challenge: string): string;
  post(path: string, body: unknown): Promise<Response>;
  /// The person asked for their password every 90 days.
  strict(): boolean;
}

/// An order (`moose_core::account::DeviceOrder`), as a request carries it.
export interface Ordered {
  ceremony: string;
  signature: string;
}

const DAY_MS = 24 * 3600 * 1000;
const RENEW_AFTER_MS = 7 * DAY_MS;
/// A token given by then ends within 90 days of the sign-in.
const STRICT_LAST_MS = 60 * DAY_MS;
/// A renewal the home refused is asked for again after so long: the account
/// may list this device again.
const REFUSED_MS = 10 * 60 * 1000;

export class SignIns {
  /// The token that took the place of each.
  private readonly next = new Map<string, string>();
  private refused: { token: string; at: number } | null = null;
  /// The token whose last renewal the home gave no answer to.
  private unheard: string | null = null;
  private running: Promise<string | null> | null = null;
  /// To the other tabs, which hold the account too.
  private readonly channel = new BroadcastChannel("moose-sign-in");

  constructor(private readonly hands: SignInHands) {
    this.channel.onmessage = ({ data: { was, kept } }: MessageEvent<{ was: string; kept: SignInKept }>) => {
      this.next.set(was, kept.token);
      if (this.hands.now()?.token === was) void this.hands.take(was, kept);
    };
  }

  /// The token to use in place of `token`, which somebody read before.
  current(token: string): string {
    const seen = new Set([token]);
    let last = token;
    for (let next = this.next.get(last); next && !seen.has(next); next = this.next.get(last)) seen.add((last = next));
    return last;
  }

  /// This device's order `order`; null from a home up to 0.15.2, which takes
  /// none and asks for none.
  async order(order: string, subject = "", wrapped = ""): Promise<Ordered | null> {
    const response = await this.hands.post("/v1/account/challenge", {});
    if (response.status === 404 || response.status === 405) return null;
    if (!response.ok) throw new Error(`the home's challenge answered ${response.status}`);
    const { ceremony, challenge } = (await response.json()) as { ceremony: string; challenge: string };
    return { ceremony, signature: this.hands.sign(order, subject, wrapped, challenge) };
  }

  /// What is kept of the sign-in with `token`: one not seen before was made
  /// just now, or with an app up to 0.15.2, which kept nothing of it.
  private kept(token: string): SignInKept {
    const kept = this.hands.now()?.kept;
    return kept?.token === token ? kept : { token, at: Date.now(), renewed: Date.now() };
  }

  /// Notes a sign-in made since, and renews one given a week ago. Looked at
  /// as the app starts and now and then after.
  async tend(): Promise<void> {
    const now = this.hands.now();
    if (!now?.token) return;
    const kept = this.kept(now.token);
    if (kept !== now.kept) await this.hands.take(now.token, kept);
    if (Date.now() - kept.renewed > RENEW_AFTER_MS) await this.renew(now.token);
  }

  /// Tends to it each `every` ms while the app runs.
  watch(every: number): ReturnType<typeof setInterval> {
    return setInterval(() => void this.tend().catch(() => undefined), every);
  }

  /// Has the home give this device the next token in place of `token`, and
  /// answers it; null where it doesn't.
  renew(token: string): Promise<string | null> {
    this.running ??= this.renewed(token)
      .then((next) => {
        this.unheard = null;
        return next;
      })
      .catch((error: unknown) => {
        console.warn("moose: this device's sign-in wasn't renewed:", error);
        this.unheard = token;
        return null;
      })
      .finally(() => void (this.running = null));
    return this.running;
  }

  private async renewed(token: string): Promise<string | null> {
    const last = this.current(token);
    if (last !== token) return last;
    const kept = this.kept(token);
    if (this.lapsed(kept)) return null;
    if (this.refused?.token === token && Date.now() - this.refused.at < REFUSED_MS) return null;
    // One tab at a time: a renewal ends the token before it.
    return navigator.locks.request("moose-sign-in", async () => {
      const heard = this.current(token);
      if (heard !== token) return heard;
      const stored = await this.hands.stored();
      // An older one, which a tab that slept meanwhile wrote back, isn't it.
      if (stored && stored !== token && this.current(stored) !== token) {
        await this.took(token, { ...kept, token: stored });
        return stored;
      }
      const ordered = await this.order("renew");
      const now = this.hands.now();
      if (!ordered || now?.token !== token) return null;
      const response = await this.hands.post("/v1/account/session/renew", { device_key: now.device, ...ordered });
      if (response.status === 401) {
        this.refused = { token, at: Date.now() };
        return null;
      }
      if (!response.ok) throw new Error(`the home's renewal answered ${response.status}`);
      const given = (await response.json()) as { token: string };
      // Lost before it is kept, the next request here renews again.
      await this.took(token, { token: given.token, at: kept.at, renewed: Date.now() });
      return given.token;
    });
  }

  private async took(was: string, kept: SignInKept) {
    this.next.set(was, kept.token);
    this.channel.postMessage({ was, kept });
    await this.hands.take(was, kept);
  }

  /// Whether nobody knows yet if the sign-in with `token` goes on: the home
  /// couldn't be asked, or was too busy.
  unsure(token: string): boolean {
    return this.unheard === token && !this.over(token);
  }

  close() {
    this.channel.close();
  }

  /// Whether the person wants the password again before `kept` goes on.
  private lapsed(kept: SignInKept): boolean {
    return this.hands.strict() && Date.now() - kept.at > STRICT_LAST_MS;
  }

  /// Whether this device's sign-in with `token`, which the home refused, isn't
  /// renewed any more.
  over(token: string): boolean {
    return this.refused?.token === token || this.lapsed(this.kept(token));
  }
}
