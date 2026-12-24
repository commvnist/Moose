// System notifications: shown by the page for what arrives while it isn't
// looked at, and by the service worker (sw/sw.js) for pushes that wake it
// with the app closed. Pushes carry no content: they name only a wake
// token, which the worker maps to a place's name (design 0011). In the
// Android app, the app itself does both (phonePush.ts).

import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import { askToKeep, forgetHadAccount } from "./keep";
import { APP } from "./name";
import { phonePush, type PhoneState } from "./phonePush";
import type { Client, Notice } from "./client";
import type { NotifyState, Screen, ServerTab, WakeLevel } from "./protocol";
import { inPhoneApp } from "./system";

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

/// Opens the place a notification names.
function open(client: Client, place: string, conversation: boolean) {
  window.focus();
  void client.request(conversation ? { op: "home", conversation: place } : { op: "switch", host: place });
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
  const comes = useRef(false);
  comes.current = notify?.push?.on === true;
  useEffect(() => {
    if (!phonePush) {
      if (on && supported && permission() === "granted") void subscribe(client);
      return;
    }
    const phone = phonePush;
    // Also after another tab or device turned them off.
    if (on === false) void phone.off();
    let given: string | null = null;
    // On each return to the app, as the person may have allowed them in
    // Android's settings or installed what delivers them, and that may have
    // given another address.
    const look = async () => {
      if (document.visibilityState !== "visible") return;
      const state = await phone.state();
      phoneSaid(state);
      if (!on || state.allowed !== "yes" || (given && state.endpoint === given)) return;
      given = await subscribeOnPhone(client, false, comes.current);
      phoneSaid(await phone.state());
    };
    const looks = () => void look();
    looks();
    document.addEventListener("visibilitychange", looks);
    addEventListener("online", looks);
    const names = new BroadcastChannel("moose-push");
    names.onmessage = () => void phone.names();
    return () => {
      document.removeEventListener("visibilitychange", looks);
      removeEventListener("online", looks);
      names.close();
    };
  }, [client, on]);
}

/// Subscribes this browser to pushes with the home's key and gives the
/// home the subscription; or tells the worker why it can't.
async function subscribe(client: Client) {
  const fail = (problem: string) =>
    client.request({ op: "pushSubscription", subscription: null, problem }).catch(() => {});
  if (!("serviceWorker" in navigator) || typeof PushManager === "undefined") {
    return fail(`This browser can't receive pushes, so notifications show only while ${APP} is open.`);
  }
  const registration = await navigator.serviceWorker.getRegistration("/");
  if (!registration) {
    return fail(`This copy of ${APP} can't receive pushes, so notifications show only while it is open.`);
  }
  try {
    const key = await client.request<string>({ op: "pushKey" });
    let subscription = await registration.pushManager.getSubscription();
    if (subscription && b64(subscription.options.applicationServerKey) !== key) {
      await subscription.unsubscribe();
      subscription = null;
    }
    subscription ??= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: unb64(key) });
    const keys = subscription.toJSON().keys ?? {};
    if (!keys.p256dh || !keys.auth) throw new Error("the subscription has no keys");
    await client.request({
      op: "pushSubscription",
      subscription: { endpoint: subscription.endpoint, p256dh: keys.p256dh, auth: keys.auth },
    });
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    return fail(`The browser couldn't set up pushes (${why}), so notifications show only while ${APP} is open.`);
  }
}

/// The same in the Android app. Gives the address the home has now, or null.
/// `choosing`: the person is there to be asked which app delivers them.
/// `comes`: pushes came so far, which a home out of reach now doesn't end.
async function subscribeOnPhone(client: Client, choosing: boolean, comes: boolean): Promise<string | null> {
  const fail = (problem: string) =>
    client.request({ op: "pushSubscription", subscription: null, problem }).then(() => null, () => null);
  try {
    const got = await phonePush!.register(await client.request<string>({ op: "pushKey" }), choosing);
    if (got.error !== undefined) return fail(phoneProblem(got.error, got.by));
    const { endpoint, p256dh, auth } = got;
    await client.request({ op: "pushSubscription", subscription: { endpoint, p256dh, auth } });
    return endpoint;
  } catch (e) {
    if (comes) return null;
    return fail(`Notifications couldn't be set up for when ${APP} is closed (${e instanceof Error ? e.message : String(e)}).`);
  }
}

/// Why no push reaches the Android app while it is closed, and what to do.
function phoneProblem(error: string, by: string | null | undefined): string {
  if (error === "none") return `To be notified while ${APP} is closed, install the app ntfy, open it once, then come back here.`;
  if (error === "choose") return `To be notified while ${APP} is closed, turn this off and on again and choose the app that delivers notifications.`;
  if (error === "action") return `To be notified while ${APP} is closed, open ${by ?? "the app that delivers notifications"}, finish setting it up, then come back here.`;
  return `${by ?? "The app that delivers notifications"} didn't answer, so you aren't notified while ${APP} is closed. Open it, then come back here.`;
}

/// Deletes what the page itself keeps in this browser, once this device is
/// signed out, removed or erased: its settings, which name people and
/// places, and the push subscription. The worker deletes the rest.
export async function clearBrowser() {
  try {
    forgetHadAccount();
    localStorage.clear();
    await unsubscribe();
  } catch (error) {
    console.error("moose: not everything this browser kept was cleared:", error);
  }
}

/// Ends this browser's push subscription.
export async function unsubscribe() {
  await phonePush?.off();
  const registration = await navigator.serviceWorker?.getRegistration("/");
  await (await registration?.pushManager.getSubscription())?.unsubscribe();
}

/// The Notifications part of Settings.
export function NotificationSettings({ client }: { client: Client }) {
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen);
  const notify = screen?.notify;
  const servers: ServerTab[] = screen?.servers.filter((s) => s.member) ?? [];
  const [asked, setAsked] = useState(false);
  useSyncExternalStore(onPhone, () => phoneState);
  const blocked = supported && permission() === "denied";
  // Shown as asked at once, while the browser asks and the worker saves.
  const [wanted, setWanted] = useState<boolean | null>(null);
  useEffect(() => setWanted(null), [notify?.on]);
  async function turn(on: boolean) {
    setWanted(on);
    if (on) {
      if (!supported) return;
      const said = await askPerson();
      setAsked(true);
      if (said !== "granted") {
        // Shown as blocked, or left off when the question was dismissed.
        setWanted(null);
        return;
      }
      // Some browsers keep the data of a site that may notify.
      void askToKeep(false);
      await client.request({ op: "notify", on: true });
      if (phonePush) {
        await subscribeOnPhone(client, true, false);
        phoneSaid(await phonePush.state());
      } else await subscribe(client);
    } else {
      await unsubscribe().catch(() => {});
      await client.request({ op: "notify", on: false });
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
          {inPhoneApp ? "This phone's Android System WebView is too old to show notifications. Update it in the app store." : "This browser can't show notifications."}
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
      {notify?.on && !blocked && notify.push && !notify.push.on && <p className="fine">{notify.push.problem}</p>}
      {notify?.on && !blocked && notify.push?.on && (
        <p className="fine">
          They reach this device with {APP} closed too{phoneState?.by ? `, through ${phoneState.by}` : ""}. Pushes carry no message text: it is read here once
          opened.
        </p>
      )}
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
          checked={notify?.text !== false}
          disabled={!notify?.on}
          onChange={(e) => void client.request({ op: "notify", text: e.target.checked })}
        />
        <span>
          <strong>Show message text</strong>
          <small className="muted">Off, a notification says only who wrote and where.</small>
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
                onChange={(e) => void client.request({ op: "place", place: s.host, level: e.target.value as WakeLevel })}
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
