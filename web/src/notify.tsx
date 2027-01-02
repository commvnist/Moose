// System notifications: shown by the page for what arrives while it isn't
// looked at, and by the service worker (sw/sw.js) for pushes that wake it
// with the app closed. Pushes carry no content: they name only a wake
// token, which the worker maps to a place's name (design 0011). In the
// Android app, the app itself does both (phonePush.ts).

import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { askToKeep, forgetHadAccount, forgetsUnvisited } from "./keep";
import { clearPage } from "./shared/leaving";
import { localSettings } from "./localSettings";
import { forgetMoveTries } from "./shared/moveTries";
import { APP } from "./shared/name";
import { useNotice } from "./notices";
import type { PhoneState, PhoneSubscription, PushWay } from "./phonePush";
import type { Client, Notice } from "./client";
import type { NotifyState, PushTaken, Screen, ServerTab, WakeLevel } from "./shared/protocol";
import { NOTIFY_OFFER } from "./shared/storageNames";
import { platform } from "./platform";
import { orSay, quietly, say } from "./ui/Notice";

const phonePush = platform.push;

function b64(bytes: ArrayBuffer | Uint8Array | null): string {
  if (!bytes) return "";
  return btoa(String.fromCharCode(...new Uint8Array(bytes)))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

function unb64(text: string): Uint8Array<ArrayBuffer> {
  const plain = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(plain, (c) => c.charCodeAt(0));
}

const supported = typeof Notification !== "undefined" || !!phonePush;

/// What Android lets the app do, as it said last; null until then.
let phoneState: PhoneState | null = null;
const phoneListeners = new Set<() => void>();

function phoneSaid(state: PhoneState) {
  phoneState = state;
  for (const listener of phoneListeners) listener();
}

/// The phone's registration for pushes that is under way, if any: one at a
/// time, as another one beside it can keep it from ever working.
let registering: Promise<unknown> = Promise.resolve();
/// How long after a registration that failed the page tries another by itself.
const RETRY_MS = 60_000;
/// And after one that worked, should there be another address already: twice
/// as long each time, as an app that gives another one to each would go on.
const SOON_MS = 2_000;
const SOON_MOST_MS = 60 * 60_000;

/// How often pushes were ended: one that is still being set up then isn't
/// wanted any more.
let ended = 0;
/// Until when the page doesn't register again by itself, as it just did: long
/// where that failed.
let quietUntil = 0;
/// How long that is after the next one that works.
let soon = SOON_MS;
/// Whether the home couldn't take the address just now.
let homeBusy = false;
/// The address the account's home took from this page. One from before may be
/// from before the app that delivers pushes was installed anew.
let given: { client: Client; endpoint: string } | null = null;

const onPhone = (changed: () => void) => {
  phoneListeners.add(changed);
  return () => void phoneListeners.delete(changed);
};

/// Whether notifications may show, in the browser's words.
function permission(): NotificationPermission {
  if (!phonePush) return Notification.permission;
  return !phoneState || phoneState.allowed === "ask" ? "default" : phoneState.allowed === "yes" ? "granted" : "denied";
}

/// Asks the person, where they may still be asked.
async function askPerson(): Promise<NotificationPermission> {
  if (!phonePush) return Notification.requestPermission();
  phoneSaid(await phonePush.allow());
  return permission();
}

/// Whether they were turned on since the app was opened: Android's question
/// about the battery then waits until it is opened again.
let turnedOn = false;
const DAY_MS = 24 * 60 * 60_000;

/// Whether the app's own line may be cut while the phone sleeps.
const late = (state: PhoneState | null) => !!state?.own && !state.awake;

const stayAwake = async () => phoneSaid(await phonePush!.battery());

/// Opens the place a notification names.
function open(client: Client, place: string, conversation: boolean) {
  window.focus();
  orSay(client.request(conversation ? { op: "home", conversation: place } : { op: "switch", host: place }));
}

/// The place a notification clicked while the app was closed names
/// (sw/sw.js `openApp`): read once from the address the app opened at,
/// and taken out of it so a reload doesn't open it again. `since` is when
/// the app first showed a screen, after unlocking on a locked device.
let openedFor: { place: string; conversation: boolean; since: number | null } | null = (() => {
  if (typeof location === "undefined" || location.pathname !== "/") return null;
  const named = placeNamed(location.search);
  if (named) history.replaceState(history.state, "", "/");
  return named;
})();

function placeNamed(query: string): typeof openedFor {
  const params = new URLSearchParams(query);
  const place = params.get("open");
  return place ? { place, conversation: params.get("c") === "1", since: null } : null;
}

/// How long after the app first shows a screen the place a notification
/// named is still opened, once the app has loaded it: the time an unlock
/// takes doesn't count.
const OPENED_FOR_MS = 15_000;

/// Opens the place the app was opened for by a notification, once the
/// screen lists it. Anyone can link to the app with a place named, so
/// only a community or conversation of this account's own is opened.
export function useOpenedFor(client: Client, screen: Screen | null) {
  // Tapped while the page runs, the Android app's notifications name the
  // place the same way (MainActivity.java).
  const [tap, again] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (!phonePush) return;
    const tapped = (event: Event) => {
      openedFor = placeNamed(String((event as CustomEvent).detail)) ?? openedFor;
      again();
    };
    addEventListener("mooseopen", tapped);
    return () => removeEventListener("mooseopen", tapped);
  }, []);
  useEffect(() => {
    if (!openedFor || !screen) return;
    openedFor.since ??= Date.now();
    if (Date.now() - openedFor.since > OPENED_FOR_MS) {
      openedFor = null;
      return;
    }
    const { place, conversation } = openedFor;
    const ours = conversation
      ? screen.home?.conversations.some((t) => t.key === place)
      : screen.servers.some((s) => s.host === place && s.member);
    if (!ours) return;
    openedFor = null;
    open(client, place, conversation);
  }, [client, screen, tap]);
}

/// Shows the worker's notices while the page isn't looked at, opens the
/// place a clicked push names, and renews this device's push
/// subscription at its home once a page load, while notifications are on.
export function useNotifications(client: Client, notify: NotifyState | null | undefined) {
  useEffect(() => {
    const shownHere = new Map<string, { message: number; close: () => void }>();
    const stop = client.onNotice((n: Notice) => {
      if (n.type === "unnotify") {
        const last = shownHere.get(n.place);
        if (last?.message === n.message) last.close();
        return;
      }
      if (!supported || permission() !== "granted") return;
      if (document.visibilityState === "visible" && document.hasFocus()) return;
      if (phonePush) {
        const { place, conversation, title, body } = n;
        phonePush.show({ place, conversation, title, body });
        shownHere.set(place, { message: n.message, close: () => phonePush?.close(place) });
        return;
      }
      const look = { body: n.body, tag: n.tag, icon: "/icon-192.png" };
      let shown: Notification;
      try {
        shown = new Notification(n.title, look);
      } catch {
        // Android's browsers let only the service worker show one, which
        // also takes the click (sw/sw.js, notificationclick).
        const shows = navigator.serviceWorker?.getRegistration("/");
        const data = { place: n.place, conversation: n.conversation };
        void shows?.then((r) => r?.showNotification(n.title, { ...look, data })).catch((e: unknown) => console.warn("moose: a notification wasn't shown:", e));
        const close = () => void shows?.then((r) => r?.getNotifications({ tag: n.tag })).then((all) => all?.forEach((each) => each.close()));
        shownHere.set(n.place, { message: n.message, close });
        return;
      }
      shownHere.set(n.place, { message: n.message, close: () => shown.close() });
      shown.onclick = () => {
        shown.close();
        open(client, n.place, n.conversation);
      };
    });
    const opened = (event: MessageEvent) => {
      const data = event.data as { type?: string; place?: string; conversation?: boolean } | null;
      if (data?.type === "open" && data.place) open(client, data.place, data.conversation === true);
    };
    navigator.serviceWorker?.addEventListener("message", opened);
    return () => {
      stop();
      navigator.serviceWorker?.removeEventListener("message", opened);
    };
  }, [client]);
  // Undefined while the account isn't known, or is locked.
  const on = notify?.on;
  const phoneNow = useSyncExternalStore(onPhone, () => phoneState);
  useNotice(
    on &&
      notify?.push?.on &&
      !turnedOn &&
      phoneNow?.allowed === "yes" &&
      late(phoneNow) && {
        id: "battery",
        level: "ask",
        name: "Messages may come late",
        text: `Android cuts ${APP} off while your phone sleeps, so messages may come late. Let it stay connected?`,
        actions: [{ label: "Stay connected", run: stayAwake }],
        later: (times) => (times === 0 ? 7 : 90) * DAY_MS,
      },
  );
  const comes = useRef(false);
  comes.current = notify?.push?.on === true;
  useEffect(() => {
    if (!phonePush) {
      let again: ReturnType<typeof setTimeout> | undefined;
      let over = false;
      const go = async () => {
        if ((await subscribe(client, comes.current)) || over) return;
        again = setTimeout(() => quietly(go()), RETRY_MS);
      };
      if (on && supported && permission() === "granted") quietly(go());
      return () => {
        over = true;
        clearTimeout(again);
      };
    }
    const phone = phonePush;
    // Also after another tab or device turned them off.
    if (on === false) void phoneOff().catch((e: unknown) => console.warn("moose: pushes not ended:", e));
    let later: ReturnType<typeof setTimeout> | undefined;
    // On each return to the app, as the person may have allowed them in
    // Android's settings or installed what delivers them, and that may have
    // given another address.
    let gone = false;
    const look = async (back: boolean) => {
      clearTimeout(later);
      if (document.visibilityState !== "visible") return;
      phoneSaid(await phone.state());
      await registering;
      const state = await phone.state();
      phoneSaid(state);
      if (gone || !on || state.allowed !== "yes") return;
      if (given?.client === client && state.endpoint === given.endpoint) {
        soon = SOON_MS;
        return;
      }
      // What fails may bring about the next look, without end.
      const wait = quietUntil - Date.now();
      if (!back && wait > 0) {
        later = setTimeout(looks, wait);
        return;
      }
      await subscribeOnPhone(client, false, comes.current);
      phoneSaid(await phone.state());
      if (homeBusy && !gone) later = setTimeout(looks, RETRY_MS);
    };
    // One after the other: a second one finds what the first one did.
    let looking: Promise<void> = Promise.resolve();
    const looksFor = (back: boolean) => {
      looking = looking.then(() => look(back)).catch((e: unknown) => console.warn("moose: notifications not looked at:", e));
    };
    const looks = () => looksFor(false);
    const isBack = () => looksFor(true);
    looks();
    // The app that delivers them gave another address, or is back.
    addEventListener("moosepush", looks);
    document.addEventListener("visibilitychange", isBack);
    addEventListener("online", looks);
    const names = new BroadcastChannel("moose-push");
    names.onmessage = () => void phone.names();
    return () => {
      gone = true;
      clearTimeout(later);
      removeEventListener("moosepush", looks);
      document.removeEventListener("visibilitychange", isBack);
      removeEventListener("online", looks);
      names.close();
    };
  }, [client, on]);
}

/// Subscribes this browser to pushes with the home's key and gives the
/// home the subscription; or tells the worker why it can't. `comes`: pushes
/// came so far, which a home out of reach now doesn't end. False where the
/// home couldn't be asked or didn't take it, so that it is worth another
/// try: the name of the push service may be one it can't find just now.
async function subscribe(client: Client, comes: boolean): Promise<boolean> {
  const fail = async (problem: string) => {
    await client.request({ op: "pushSubscription", subscription: null, problem }).catch(() => {});
    return true;
  };
  if (!("serviceWorker" in navigator) || typeof PushManager === "undefined") {
    return fail(`This browser can't receive pushes, so notifications show only while ${APP} is open.`);
  }
  const registration = await navigator.serviceWorker.getRegistration("/");
  if (!registration) {
    return fail(`This copy of ${APP} can't receive pushes, so notifications show only while it is open.`);
  }
  try {
    const key = await client.request<string | null>({ op: "pushKey" });
    if (key === null) {
      if (!comes) await fail(`Your server couldn't set up pushes just now, so notifications show only while ${APP} is open. ${APP} tries again.`);
      return false;
    }
    let subscription = await registration.pushManager.getSubscription();
    if (subscription && b64(subscription.options.applicationServerKey) !== key) {
      await subscription.unsubscribe();
      subscription = null;
    }
    subscription ??= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: unb64(key) });
    const keys = subscription.toJSON().keys ?? {};
    if (!keys.p256dh || !keys.auth) throw new Error("the subscription has no keys");
    const took = await client.request<PushTaken>({
      op: "pushSubscription",
      subscription: { endpoint: subscription.endpoint, p256dh: keys.p256dh, auth: keys.auth },
    });
    return took === "yes";
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    return fail(`The browser couldn't set up pushes (${why}), so notifications show only while ${APP} is open.`);
  }
}

const HOME_BUSY = `Your server couldn't take this device's push address just now. ${APP} tries again.`;

/// The same in the Android app.
/// `choosing`: the person is there to be asked which app delivers them.
/// `comes`: pushes came so far, which a home out of reach now doesn't end.
/// `way`: how they are to come, where the person chose that now. `anew`: it
/// begins again with a new address.
async function subscribeOnPhone(client: Client, choosing: boolean, comes: boolean, way: PushWay = "", anew = false) {
  given = null;
  homeBusy = false;
  quietUntil = Date.now() + RETRY_MS;
  const now = ended;
  const fail = async (problem: string) => {
    if (now === ended) await client.request({ op: "pushSubscription", subscription: null, problem }).catch(() => {});
  };
  try {
    const key = await client.request<string | null>({ op: "pushKey" });
    if (now !== ended) return;
    if (key === null) {
      homeBusy = true;
      if (!comes) await fail(HOME_BUSY);
      return;
    }
    const got = await phonePush!.register(key, choosing, way).catch((): PhoneSubscription => ({ error: "failed" }));
    if (now !== ended) return;
    // The address stays, and it says when it is back.
    if (got.error === "wait" && comes) return;
    if (got.error !== undefined) return await fail(phoneProblem(got.error, got.by));
    const { endpoint, p256dh, auth, by } = got;
    const took = await client.request<PushTaken>({ op: "pushSubscription", subscription: { endpoint, p256dh, auth }, by });
    if (now !== ended) return;
    homeBusy = took === "later";
    // Someone else's account has this phone's line: with another token it is its own again.
    if (took === "again" && !anew) {
      await phonePush!.off();
      if (now === ended) await subscribeOnPhone(client, choosing, comes, "own", true);
      return;
    }
    if (took !== "yes") return;
    await phonePush!.taken(endpoint);
    if (now !== ended) return;
    given = { client, endpoint };
    quietUntil = Date.now() + soon;
    soon = Math.min(soon * 2, SOON_MOST_MS);
  } catch (e) {
    if (now !== ended) return;
    homeBusy = comes;
    if (comes) return;
    await fail(`Notifications couldn't be set up for when ${APP} is closed (${e instanceof Error ? e.message : String(e)}).`);
  }
}

/// Why no push reaches the Android app while it is closed, and what to do.
function phoneProblem(error: string, by: string | null | undefined): string {
  if (error === "none") return `To be notified while ${APP} is closed, install the app ntfy, open it once, then come back here.`;
  if (error === "choose") return `To be notified while ${APP} is closed, turn this off and on again and choose the app that delivers notifications.`;
  if (error === "action") return `To be notified while ${APP} is closed, open ${by ?? "the app that delivers notifications"}, finish setting it up, then come back here.`;
  if (error === "wait") return `${by ?? "The app that delivers notifications"} can't reach its server just now. Open ${APP} again once it can.`;
  if (error === "insecure") return `${by ?? "The app that delivers notifications"} uses a server without HTTPS, and ${APP} can't send to one. Choose one with https:// there, then come back here.`;
  return `${by ?? "The app that delivers notifications"} didn't answer, so you aren't notified while ${APP} is closed. Open it, then come back here.`;
}

const CLEAR_MS = 3_000;

/// Deletes what the page itself keeps in this browser, once this device is
/// signed out, removed or erased: its settings, which name people and
/// places, and the push subscription. The worker deletes the rest; its note of
/// that stays (`clearPage`).
export async function clearBrowser() {
  try {
    forgetHadAccount();
    clearPage();
    await forgetMoveTries();
    // The person waits for it, and it may hang.
    await Promise.race([unsubscribe(), new Promise((_, late) => setTimeout(() => late(new Error("It takes too long.")), CLEAR_MS))]);
  } catch (error) {
    console.error("moose: not everything this browser kept was cleared:", error);
  }
}

function phoneOff() {
  ended++;
  given = null;
  homeBusy = false;
  quietUntil = 0;
  soon = SOON_MS;
  return phonePush?.off() ?? Promise.resolve();
}

/// At a start without an account: pushes set up for an earlier one end.
export function noPushes() {
  phoneOff().catch((e: unknown) => console.warn("moose: pushes not ended:", e));
}

/// Ends this browser's push subscription.
export async function unsubscribe() {
  await phoneOff();
  const registration = await navigator.serviceWorker?.getRegistration("/");
  await (await registration?.pushManager.getSubscription())?.unsubscribe();
}

/// What the Android app's own connection costs.
const OWN_COSTS =
  "Android shows a notification for it, which you can hide. It uses some battery, and your server sees this phone's network address all day, and so roughly where it is.";

/// How notifications reach this phone, and a choice where there is one: over
/// the app's own connection, or through another app. Null outside the Android
/// app and while they are off.
export function NotifyWay({ client }: { client: Client }) {
  const on = useSyncExternalStore(client.subscribeScreen, client.screen)?.notify?.on;
  const state = useSyncExternalStore(onPhone, () => phoneState);
  const [busy, setBusy] = useState(false);
  if (!on || state?.allowed !== "yes") return null;
  async function choose(way: PushWay) {
    setBusy(true);
    const turning = subscribeOnPhone(client, true, false, way);
    registering = turning.catch(() => {});
    await turning.catch(() => {});
    try {
      phoneSaid(await phonePush!.state());
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      {(state.others || !state.own) && (
        <label className="setting">
          <span>How notifications reach this phone</span>
          <select value={state.own ? "own" : "other"} disabled={busy} onChange={(e) => orSay(choose(e.target.value as PushWay))}>
            <option value="own">{APP}'s own connection</option>
            <option value="other">Another app, like ntfy</option>
          </select>
        </label>
      )}
      {state.own && <p className="fine">{OWN_COSTS}</p>}
      {late(state) && (
        <p className="fine">
          Messages may come late while your phone sleeps.{" "}
          <button type="button" className="link" onClick={() => orSay(stayAwake())}>
            Let {APP} stay connected
          </button>
        </p>
      )}
    </>
  );
}

/// Asks the person, then turns notifications on for this device. What they
/// answered.
async function turnOn(client: Client): Promise<NotificationPermission> {
  const said = await askPerson();
  if (said !== "granted") return said;
  // Some browsers keep the data of a site that may notify.
  void askToKeep(false);
  const now = ended;
  const turned = async () => {
    turnedOn = true;
    await client.request({ op: "notify", on: true });
    if (now === ended) await (phonePush ? subscribeOnPhone(client, true, false) : subscribe(client, false));
  };
  const turning = turned();
  registering = turning.catch(() => {});
  await turning;
  if (phonePush) phoneSaid(await phonePush.state());
  return said;
}

/// Whether the offer below was answered, or the setting used without it.
const offer = localSettings(NOTIFY_OFFER, (saved) => ({ over: (saved as { over?: unknown } | null)?.over === true }));

/// Offers notifications once, when there is a first conversation to hear
/// from. Only a press turns them on, and any answer ends the offer.
export function NotificationOffer({ client, screen }: { client: Client; screen: Screen }) {
  const { over } = offer.use();
  useSyncExternalStore(onPhone, () => phoneState);
  const talks = (screen.home?.conversations.length ?? 0) > 0 || screen.servers.some((s) => s.member);
  // The browser is asked last: it takes longer than all of the rest, at every
  // change to the screen.
  useNotice(
    !over &&
      talks &&
      supported &&
      screen.notify?.on === false &&
      permission() !== "denied" && {
        id: "notifications",
        level: "tip",
        name: "Notifications",
        text: `Get notified when someone writes to you? ${WHO_LEARNS}`,
        actions: [
          {
            label: "Turn on",
            run: async () => {
              // First, as the browser's own question needs the press.
              const turning = turnOn(client);
              offer.set({ over: true });
              await turning;
            },
          },
          { label: "No thanks", run: () => offer.set({ over: true }) },
        ],
      },
  );
  return null;
}

/// What it costs, where a company passes the pushes on, or the app itself
/// stays connected.
const WHO_LEARNS = phonePush
  ? `They come over ${APP}'s own connection to your server. ${OWN_COSTS}`
  : "The company behind your browser then sees when this device is woken, but not what was written or by whom.";

/// The Notifications part of Settings.
export function NotificationSettings({ client }: { client: Client }) {
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen);
  const notify = screen?.notify;
  const hidden = screen?.strict.hidePush === true;
  const servers: ServerTab[] = screen?.servers.filter((s) => s.member) ?? [];
  const [asked, setAsked] = useState(false);
  useSyncExternalStore(onPhone, () => phoneState);
  // Taken back in Android's settings, Android says it may ask again.
  const blocked = supported && (permission() === "denied" || (notify?.on === true && phoneState?.allowed === "ask"));
  // Shown as asked at once, while the browser asks and the worker saves.
  const [wanted, setWanted] = useState<boolean | null>(null);
  useEffect(() => setWanted(null), [notify?.on]);
  async function turn(on: boolean) {
    setWanted(on);
    offer.set({ over: true });
    try {
      if (on) {
        if (!supported) return;
        await turnOn(client);
        setAsked(true);
      } else {
        await unsubscribe().catch(() => {});
        await client.request({ op: "notify", on: false });
      }
    } catch (e) {
      say(e instanceof Error ? e.message : String(e));
    } finally {
      // As it is now: also blocked, left off when the question was
      // dismissed, or not changed after all.
      setWanted(null);
    }
  }
  // Says why the settings below can't be changed; a block says so itself.
  const hint = !notify?.on && !blocked && supported;
  return (
    <>
      <label className="toggle">
        <input
          type="checkbox"
          checked={(wanted ?? notify?.on === true) && !blocked}
          disabled={!supported || blocked}
          onChange={(e) => void turn(e.target.checked)}
        />
        <span>
          <strong>Show notifications</strong>
          <small className="muted">
            For direct messages and groups, and for what you choose below in your servers.
          </small>
        </span>
      </label>
      {!supported && (
        <p className="fine">
          {platform.inPhoneApp
            ? "This phone's Android System WebView is too old to show notifications. Update it in the app store."
            : forgetsUnvisited
              ? `This page can't show notifications. On an iPhone or iPad, ${APP} on your Home Screen can.`
              : "This browser can't show notifications."}
        </p>
      )}
      {asked && !blocked && supported && permission() === "default" && (
        <p className="fine">{phonePush ? "Android" : "The browser"} didn't say yes. Turn this on again to be asked once more.</p>
      )}
      {blocked && phonePush && (
        <p className="fine">
          Android doesn't let {APP} show notifications.{" "}
          <button type="button" className="link" onClick={() => phonePush?.settings()}>
            Open Android's settings
          </button>
        </p>
      )}
      {blocked && !phonePush && (
        <p className="fine">The browser blocks notifications for this site. Allow them in its site settings, then come back here.</p>
      )}
      {notify?.on && !blocked && notify.push && !notify.push.on && (
        <p className="fine">
          {notify.push.problem}
          {phonePush && notify.push.problem === phoneProblem("none", null) && (
            <>
              {" "}
              <a href="https://docs.ntfy.sh/subscribe/phone/" target="_blank" rel="noopener noreferrer">
                Get ntfy
              </a>
            </>
          )}
        </p>
      )}
      {notify?.on && !blocked && notify.push?.on && phoneState?.waits && (
        <p className="fine">
          {phoneState.endpoint ? `${phoneState.by} can't reach its server just now. Notifications come once it can.` : phoneProblem("wait", phoneState.by)}
        </p>
      )}
      {notify?.on && !blocked && notify.push?.on && !phoneState?.waits && phonePush && homeBusy && (
        <p className="fine">{HOME_BUSY}</p>
      )}
      {notify?.on && !blocked && notify.push?.on && !phoneState?.waits && (!phonePush || given) && (
        <p className="fine">
          They reach this device with {APP} closed too{phoneState?.by && !phoneState.own ? `, through ${phoneState.by}` : ""}. Pushes carry no message text: it is read here once
          opened.
        </p>
      )}
      {!blocked && <NotifyWay client={client} />}
      <p className="fine">
        To notify you while the app is closed, this server is told which channels and threads you chose. Outside libraries it isn't
        told which threads you write in: to hear of replies there with the app closed, turn that on in the thread's own notifications.
      </p>
      {notify?.on && notify.push?.on && notify.refused.length > 0 && (
        <p className="fine">No pushes come from {notify.refused.join(", ")}: the server refused this device's push setting.</p>
      )}
      {hint && (
        <p className="fine" id="notify-off">
          Turn on Show notifications to change the settings below.
        </p>
      )}
      <label className="toggle">
        <input
          type="checkbox"
          checked={notify?.text !== false && !hidden}
          disabled={!notify?.on || hidden}
          onChange={(e) => orSay(client.request({ op: "notify", text: e.target.checked }))}
        />
        <span>
          <strong>Show message text</strong>
          <small className="muted">
            Off, a notification says only who wrote and where, as it always does for a message that disappears.
            {hidden && " “Hide text and sender in notifications” sets this: not even that shows."}
          </small>
        </span>
      </label>
      {servers.length > 0 && (
        <fieldset className="stack" disabled={!notify?.on} aria-describedby={hint ? "notify-off" : undefined}>
          <legend>Servers</legend>
          {servers.map((s) => (
            <label key={s.host} className="setting">
              <span>{s.name ?? s.host}</span>
              <select
                value={screen?.places[s.host]?.level ?? notify?.levels[s.host] ?? "mentions"}
                onChange={(e) => orSay(client.request({ op: "place", place: s.host, level: e.target.value as WakeLevel }))}
              >
                <option value="all">All messages</option>
                <option value="mentions">Only mentions</option>
                <option value="none">Nothing</option>
              </select>
            </label>
          ))}
        </fieldset>
      )}
    </>
  );
}
