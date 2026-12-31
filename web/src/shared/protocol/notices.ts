// What the page and worker say about notices: notification levels by place,
// the badge, and this device's push subscription. The notices service owns
// these.

/// What notifies a device about a server's messages.
export type WakeLevel = "all" | "mentions" | "none";

/// A place's own choice: `muted` as `PlaceEntry.until`, null while it isn't.
export interface PlaceChoice {
  level: WakeLevel | null;
  muted: number | null;
}

/// Whether the home took this device's push address; `later`: it couldn't
/// just now, and may still have an earlier one; `again`: it is another
/// account's, so the phone needs a new one.
export type PushTaken = "yes" | "no" | "later" | "again";

/// This device's notification settings.
export interface NotifyState {
  on: boolean;
  /// Notifications show the message's text.
  text: boolean;
  /// By server host, the level where nothing is chosen in a channel; a
  /// server not listed is "mentions".
  levels: Record<string, WakeLevel>;
  /// Pushes reach this device with the app closed, or why they don't
  /// (null while unasked).
  push: { on: true } | { on: false; problem: string } | null;
  /// Servers and conversations whose server refused this device's
  /// wake: they send no pushes.
  refused: string[];
}

/// The notices service's requests: notification settings, place levels and
/// this device's push subscription.
export type NoticesRequest =
  /// Changes this device's notification settings.
  | { op: "notify"; on?: boolean; text?: boolean }
  /// Sets what `place` (levels.ts) notifies of, on all the account's
  /// devices: what is given changes. `until` as `PlaceEntry.until`.
  | { op: "place"; place: string; level?: WakeLevel | null; until?: number | null }
  /// The home's key for push subscriptions, base64url; null where it
  /// couldn't give it just now.
  | { op: "pushKey" }
  /// The browser's push subscription, made with `pushKey`, or why there
  /// is none. `by`: what the push service is called. Answers a PushTaken.
  | { op: "pushSubscription"; subscription: { endpoint: string; p256dh: string; auth: string } | null; problem?: string; by?: string };
