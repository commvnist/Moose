// What a call does as its moments fall: the built app, with a stand-in for
// its worker that shows one direct conversation, and one for LiveKit whose
// connection the test drives.

import { test, expect, type Page } from "@playwright/test";
import type { CallEvent, CallPerson, Channel, Member, Screen, View } from "../src/shared/protocol";
import { watchConsole } from "./console";
import { pressedAtOnce } from "./quick";
import { FIREFOX, MOBILE } from "./engine";
import { permissionsOf } from "./fake/permissions";
import { baseScreen } from "./fake/screen";

watchConsole();

const ME = "01".repeat(32);
const ANA = "02".repeat(32);
const PLACE = "here.example/1";
const CHANNEL = 1;

const member = (id: string, name: string): Member => ({
  id, identity: id, memberKey: false, name, address: `${name.toLowerCase()}@here.example`, nickname: "", owner: false, roles: [],
  timeoutUntil: 0, online: true, joinedAt: 0, unverified: false, bot: null,
});

const channel: Channel = {
  id: CHANNEL, name: "chat", topic: "", kind: "text", forum: false, category: null, position: 1, canView: true, canSend: true,
  canMentionEveryone: false, canAttach: true, canManageMessages: false, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true,
  slowmode: 0, slowmodeExempt: true, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null,
};

const community: View["community"] = {
  name: "", root: "", namesKey: null, channels: [channel], categories: [], members: [member(ME, "Ben"), member(ANA, "Ana")], roles: [], bans: [], invited: [],
  replicasOnHomes: false, replicaServers: [], verification: "none", automod: [], verifyWait: 0, moderates: false, revealingInvites: 0, messageTimer: 0, mayChangeTimer: false, offeredTo: null,
  permissions: 0, webhooks: [],
};

const view: View = { me: ME, member: true, removed: false, reading: false, hubClears: true, serverAhead: 0, newestSent: 0, community };

// As the worker sends it; only what these screens read.
const screen: Screen = {
  ...baseScreen(),
  host: "here.example",
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  view, ready: [1], atHome: true,
  home: {
    friends: [], requests: [], asked: [], dmsAtHome: false, devices: [], address: "ben@here.example", displayName: "Ben", moved: null, notice: null,
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
    conversations: [{ key: PLACE, name: "Ana", kind: "direct", replaced: false, unread: false, count: 0, mentions: 0, call: null, muted: false, heard: true, other: null }],
    conversation: {
      key: PLACE, name: "Ana", kind: "direct", connection: "online", view, messages: {}, pending: [], uploads: [], ready: [1], waiting: [], awaits: {}, lacking: [], earlier: [], spans: {},
      notice: null, gone: false, replaced: false, joining: null, invited: [], people: {}, host: "here.example", moveTo: [],
      homes: [], keptAtHome: false, network: [], reading: null, keyChange: null, readFrom: null,
      blocked: null,
    },
  },
};

/// Answers every request, and passes on what the test has the engine say.
/// `{ hold: op }` keeps the answers to `op` back until `{ free: reply }`.
const worker = (screen: Screen, names: object) => `
  const test = new BroadcastChannel("worker");
  let held = null;
  test.onmessage = ({ data }) => {
    if (data.hold) held = { op: data.hold, ids: [] };
    else if (data.free) {
      for (const id of held.ids) postMessage({ id, reply: data.free });
      held = null;
    } else postMessage(data);
  };
  const answers = { init: { account: true }, lockState: { pin: null, passkey: null, idle: 0, remote: false }, callNames: ${JSON.stringify(names)}, invites: [], recentOf: { hour: 0, day: 0, week: 0 } };
  onmessage = ({ data: { id, request } }) => {
    test.postMessage(request);
    if (held?.op === request.op) return held.ids.push(id);
    postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
    if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
  };`;

/// LiveKit as far as call.ts uses it. `lk.hold` keeps it from connecting,
/// and while `lk.again` is set it changes the microphone only once that is
/// over, as LiveKit does while it gets its connection back. `lk.fails` ends
/// what is being published, and `lk.refuses` is set where this device may no
/// longer speak. `lk.gone` is set where there is no microphone; `lk.asking`
/// is the browser's question about one, `lk.busy` names those another app
/// has, and `lk.uses` the one captured. `lk.sink` is where sound plays, ""
/// for the system's default, and `lk.switched` what call.ts asked to change.
///
/// Where the library surprises, this does as livekit-client 2.26.3 and the
/// browsers do: a microphone's `mediaStreamTrack` is what comes out of its
/// processor; it is captured anew as it comes on once its device is gone or
/// another was chosen; a device merely preferred is passed over for the
/// default; and an output that isn't there is refused, yet stays the active
/// one where the call began with it.
const livekit = `
  const lk = (window.lk = { hold: null, asks: null, camera: null, again: null, room: null, microphone: null, asked: null, joins: 0, sessions: 0, there: [], bitrates: [], fails: null, gone: false, asking: null, uses: null, sink: "", busy: [], switched: [], refuses: false, captures: 0, publishing: 0, published: 0 });
  export const RoomEvent = new Proxy({}, { get: (_, name) => name });
  export const Track = { Source: { Microphone: "microphone", Camera: "camera", ScreenShare: "screen_share", ScreenShareAudio: "screen_share_audio" }, Kind: { Audio: "audio", Video: "video" } };
  export const DisconnectReason = { CLIENT_INITIATED: 1, 1: "CLIENT_INITIATED", SIGNAL_CLOSE: 9, 9: "SIGNAL_CLOSE" };
  export const ScreenSharePresets = {};
  export const setLogLevel = () => {};
  export class VideoPreset {}
  export class BaseKeyProvider { onSetEncryptionKey() {} }
  export const createKeyMaterialFromBuffer = async (bytes) => bytes;
  const listed = async (kind) => (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === kind).map((d) => d.deviceId);
  async function capture(deviceId) {
    lk.captures += 1;
    await lk.asking;
    const exact = deviceId?.exact;
    if (lk.gone) throw new DOMException("none", "NotFoundError");
    if (exact && !(await listed("audioinput")).includes(exact)) throw new DOMException("deviceId", "OverconstrainedError");
    if (lk.busy.includes(exact ?? "default")) throw new DOMException("busy", "NotReadableError");
    lk.uses = exact ?? "default";
    return new AudioContext().createMediaStreamDestination().stream.getAudioTracks()[0];
  }
  class Microphone {
    source = "microphone"; isMuted = false; pending = false; stops = 0;
    constructor(raw, deviceId) { this.raw = raw; this.mediaStreamID = raw.id; this.deviceId = deviceId; }
    get mediaStreamTrack() { return this.processor?.processedTrack ?? this.raw; }
    getProcessor() { return this.processor; }
    async setProcessor(processor) { await processor.init({ kind: "audio", track: this.raw }); this.processor = processor; }
    async stopProcessor() { await this.processor?.destroy(); this.processor = undefined; }
    async getSenderStats() {}
    async getDeviceId() { return lk.uses; }
    stop() { this.stops += 1; this.raw.stop(); void this.processor?.destroy(); }
    turn(muted) {
      this.isMuted = muted;
      this.raw.enabled = !muted;
      const me = lk.room?.localParticipant;
      const publication = me?.getTrackPublication("microphone");
      if (publication?.track === this) lk.room.handlers[muted ? "TrackMuted" : "TrackUnmuted"](publication, me);
    }
    async mute() { if (!this.isMuted) this.turn(true); }
    async unmute() {
      if (!this.isMuted) return;
      if (this.raw.readyState === "ended" || this.pending) await this.restart(this.deviceId, true);
      this.turn(false);
    }
    restartTrack(options) { return this.restart(options ? options.deviceId : this.deviceId); }
    async restart(deviceId, unmuting = false) {
      const { stops } = this;
      this.raw.stop();
      const raw = await capture(deviceId);
      await this.processor?.restart({ kind: "audio", track: raw });
      this.raw = raw;
      raw.enabled = unmuting || !this.isMuted;
      Object.assign(this, { deviceId, pending: false });
      if (this.stops !== stops) this.stop();
    }
    async setDeviceId(deviceId) {
      this.deviceId = deviceId;
      if (this.isMuted) this.pending = true;
      else await this.restart(deviceId);
    }
  }
  /// The microphone in use is taken out: it goes on with the default, or
  /// off where there is none.
  lk.unplug = async () => {
    const { microphone } = lk;
    microphone.raw.stop();
    if (!microphone.isMuted) await microphone.restart("default").catch(() => microphone.mute());
  };
  export async function createLocalAudioTrack(options) {
    lk.asked = options;
    return (lk.microphone = new Microphone(await capture(options.deviceId), options.deviceId));
  }
  class Person {
    trackPublications = new Map(); connectionQuality = "good"; isEncrypted = true; isCameraEnabled = false; isScreenShareEnabled = false;
    constructor(identity, name, sid = "session " + (lk.sessions += 1)) { this.identity = identity; this.name = name; this.sid = sid; }
    getTrackPublication(source) { return this.trackPublications.get(source); }
    async publishTrack(track, { source = track.source, audioPreset } = {}) { if (lk.refuses) throw new Error("insufficient permissions"); lk.publishing += 1; lk.bitrates.push(audioPreset?.maxBitrate); await lk.again; await lk.fails; lk.published += 1; this.trackPublications.set(source, { source, track, isEncrypted: true, get isMuted() { return track.isMuted; } }); }
    async unpublishTrack(track) { for (const [source, p] of this.trackPublications) if (p.track === track) this.trackPublications.delete(source); }
    async setCameraEnabled() { await lk.fails; }
    async createTracks() {
      await lk.asks;
      const canvas = document.createElement("canvas");
      canvas.getContext("2d");
      const [track] = canvas.captureStream().getVideoTracks();
      return [(lk.camera = { source: "camera", mediaStreamTrack: track, getProcessor() {}, stop() { track.stop(); } })];
    }
    async setMicrophoneEnabled(on) { await lk.again; const track = this.getTrackPublication("microphone")?.track; await (on ? track?.unmute() : track?.mute()); }
  }
  export class Room {
    handlers = {}; localParticipant = new Person("mine", "me"); remoteParticipants = new Map(); canPlaybackAudio = true;
    constructor({ audioOutput } = {}) { lk.room = this; lk.joins += 1; lk.sink = ""; this.output = audioOutput?.deviceId ?? "default"; for (const name of lk.there) this.remoteParticipants.set(name, new Person(name, name)); }
    on(event, handler) { this.handlers[event] = handler; return this; }
    async setE2EEEnabled() {}
    async connect() { await lk.hold; await this.play(this.output).catch(() => {}); }
    async disconnect() { for (const { track } of this.localParticipant.trackPublications.values()) track.stop?.(); }
    getActiveDevice(kind) { return kind === "audiooutput" ? this.output : lk.uses; }
    async play(device) {
      if (device && !(await listed("audiooutput")).includes(device)) throw new DOMException("none", "NotFoundError");
      lk.sink = device === "default" ? "" : device;
    }
    async move(device) {
      const before = this.output;
      this.output = device;
      await this.play(device).catch((e) => { this.output = before; throw e; });
    }
    async simulateScenario() { lk.woken = (lk.woken ?? 0) + 1; }
    async switchActiveDevice(kind, device, exact = true) {
      lk.switched.push([kind, device, exact]);
      if (kind === "audiooutput") await this.move(device);
      else await this.localParticipant.getTrackPublication("microphone")?.track.setDeviceId(exact ? { exact: device } : device);
    }
    /// The system's devices are others now.
    async devicesChange() {
      const there = await listed("audiooutput");
      if (there.length > 0 && !there.includes(this.output)) await this.move(there[0]);
      this.handlers.MediaDevicesChanged();
    }
    leave(identity) { this.remoteParticipants.delete(identity); this.handlers.ParticipantDisconnected({ identity }); }
    enter(identity, sid) { this.remoteParticipants.set(identity, new Person(identity, identity, sid)); this.handlers.ParticipantConnected(); }
  }`;

async function open(page: Page, shown = screen, where = PLACE, names = {}) {
  await page.clock.install();
  await page.addInitScript(() => {
    const bus = new BroadcastChannel("worker");
    const requests: unknown[] = [];
    bus.onmessage = ({ data }) => requests.push(data);
    Object.assign(window, { requests, say: (message: unknown) => bus.postMessage(message) });
  });
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) => route.fulfill({ contentType: "text/javascript", body: worker(shown, names) }));
  await page.route(/\/assets\/livekit-client[\w.-]+\.js(\?\d+)?$/, (route) => route.fulfill({ contentType: "text/javascript", body: livekit }));
  await page.goto("/");
  // Until it has said its first word, the worker hears none.
  await expect(page.locator(".app")).toBeVisible();
  const bar = page.getByRole("region", { name: "Call", exact: true });
  return {
    bar,
    tokens: 0,
    state: bar.getByRole("status"),
    mute: bar.getByRole("button", { name: "Mute" }),
    call: () => page.getByRole("button", { name: "Call", exact: true }).click(),
    engine: (event: CallEvent) => page.evaluate((message) => (window as any).say(message), { type: "call", where, event }),
    show: (set: Partial<Screen>) => page.evaluate((message) => (window as any).say(message), { type: "screen", change: { set } }),
    asked: (op: string) => page.evaluate((op) => (window as any).requests.filter((r: any) => r.op === op), op),
    /// Runs `change` on the stand-in for LiveKit.
    lk: async (change: (lk: any) => unknown) => {
      await expect.poll(() => page.evaluate("!!window.lk"), "the call library has loaded").toBe(true);
      return page.evaluate(`(${change})(lk)`);
    },
  };
}

type App = Awaited<ReturnType<typeof open>>;

/// This device's clock is fast by this much.
const FAST_MS = 90_000;

/// The server's time, in ms.
const serverNow = (app: App) => app.bar.page().evaluate((fast) => Date.now() - fast, FAST_MS);

/// The server's answer to the latest join.
const token = async (app: App) => {
  app.tokens += 1;
  await expect.poll(async () => (await app.asked("joinCall")).length).toBeGreaterThanOrEqual(app.tokens);
  const body = Buffer.from(JSON.stringify({ nbf: Math.floor((await serverNow(app)) / 1000) - 60 })).toString("base64url");
  await app.engine({ type: "callToken", channel: CHANNEL, url: "ws://none", token: `e30.${body}.`, room: "" });
};

const declines = async (app: App, agoMs: number) =>
  app.engine({ type: "callDeclined", channel: CHANNEL, mine: false, at: (await serverNow(app)) - agoMs });

/// What the engine says of the others in the room, whom it gave keys and has keys
/// of, but for what `but` says of one.
const people = (app: App, others: [device: string, identity: string | null][], but: Partial<CallPerson> = {}) =>
  app.engine({
    type: "callPeople", channel: CHANNEL, me: ME,
    people: others.map(([device, identity]) => ({ device, identity, shutOut: false, unheard: false, unhearing: false, ...but })),
  });

/// The engine gives this device its key and those of `others`.
const keys = async (app: App, ...all: [device: string, identity: string][]) => {
  await people(app, all.filter(([device]) => device !== "mine"));
  await app.engine({ type: "callKeys", channel: CHANNEL, puts: all.map(([device]) => ({ device, slot: 1, key: "AAAAAAAAAAAAAAAAAAAAAA" })) });
};

/// Whether anything the microphone hears would be sent.
const heard = (app: App) =>
  app.lk((lk) => {
    const { microphone } = lk;
    return !!microphone && !microphone.isMuted && [microphone.raw, microphone.mediaStreamTrack].every((t) => t.readyState === "live" && t.enabled);
  });

const UNFILTERED = "Firefox filters nothing on a machine without a sound device";
/// Lets the noise filter take its place, where that is chosen.
const filtered = (app: App) => expect.poll(() => app.lk((lk) => !!lk.microphone?.getProcessor()?.processedTrack), "the noise filter runs").toBe(true);

/// The devices there are, in `window.there`, and the voice settings.
const devices = (page: Page, settings: object, there: { audioinput: string[]; audiooutput: string[] }) =>
  page.addInitScript(([settings, there]) => {
    localStorage.setItem("moose.voice", JSON.stringify(settings));
    Object.assign(window, { there });
    // On the prototype: WebKit may forget what is put on `navigator.mediaDevices` itself.
    MediaDevices.prototype.enumerateDevices = async () =>
      Object.entries(there).flatMap(([kind, ids]) => ids.map((deviceId) => ({ deviceId, kind, label: deviceId, groupId: "" }) as MediaDeviceInfo));
  }, [settings, there] as const);

/// The headset is plugged in or taken out, once or several times before
/// anything can see to it.
const headset = async (app: App, ...steps: boolean[]) => {
  await app.lk(`async (lk) => {
    lk.switched = [];
    for (const isIn of ${JSON.stringify(steps)}) {
      for (const ids of Object.values(window.there)) {
        const at = ids.indexOf("headset");
        if (at >= 0) ids.splice(at, 1);
        if (isIn) ids.push("headset");
      }
      if (!isIn && lk.uses === "headset") await lk.unplug();
      await lk.room.devicesChange();
    }
  }` as never);
  await app.bar.page().clock.runFor(500);
};

/// Calls Ana, and is in the call alone.
async function ringing(app: App) {
  await app.call();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect(app.state).toHaveText("Calling…");
  await expect.poll(() => heard(app)).toBe(true);
}

/// In a call with Ana.
async function talking(app: App) {
  await ringing(app);
  await app.lk((lk) => lk.room.enter("ana"));
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");
}

test("mute and deafen hold from the press on, whatever the connection does", async ({ page }) => {
  const app = await open(page);
  const { bar, state, mute } = app;

  // Before the server has answered, then while LiveKit connects.
  for (const [name, hold] of [["Mute", false], ["Deafen", false], ["Mute", true], ["Deafen", true]] as const) {
    await app.call();
    if (hold) {
      await app.lk((lk) => { lk.hold = new Promise((go) => (lk.go = go)); });
      await token(app);
      await expect.poll(() => app.lk((lk) => lk.room !== null)).toBe(true);
    }
    await bar.getByRole("button", { name }).click();
    await expect(mute, `${name}: the microphone is off at once`).toHaveAttribute("aria-pressed", "true");
    if (hold) await app.lk((lk) => { lk.go(); lk.hold = null; });
    else await token(app);
    await keys(app, ["mine", ME]);
    await page.clock.runFor(1_000);
    await expect(mute).toHaveAttribute("aria-pressed", "true");
    expect(await heard(app), `${name}: nothing is sent once connected`).toBe(false);
    if (name === "Deafen") {
      await bar.getByRole("button", { name }).click();
      await expect.poll(() => heard(app), "undeafening puts the microphone back").toBe(true);
    }
    await bar.getByRole("button", { name: "Leave call" }).click();
    await app.lk((lk) => { lk.room = lk.microphone = null; });
  }

  // While LiveKit gets the connection back, which may still carry sound:
  // it then takes the microphone off and publishes it again.
  await talking(app);
  await app.lk((lk) => {
    const published = lk.room.localParticipant.trackPublications;
    const microphone = published.get("microphone");
    published.delete("microphone");
    lk.again = new Promise((go) => (lk.go = go)).then(() => published.set("microphone", microphone));
    lk.room.handlers.SignalReconnecting();
  });
  await expect(state).toHaveText("Reconnecting…");
  await mute.click();
  expect(await heard(app), "muted while reconnecting").toBe(false);
  await app.lk((lk) => { lk.go(); lk.again = null; lk.room.handlers.Reconnected(); });
  await page.clock.runFor(1_000);
  expect(await heard(app), "and after").toBe(false);
  await mute.click();
  await expect.poll(() => heard(app)).toBe(true);

  // LiveKit gets it back, but not the microphone.
  await app.lk((lk) => {
    lk.room.handlers.SignalReconnecting();
    lk.microphone.stop();
    lk.room.localParticipant.trackPublications.delete("microphone");
    lk.room.handlers.Reconnected();
  });
  await expect.poll(() => heard(app), "heard again after a reconnection that lost the microphone").toBe(true);

  // While the app waits to join again by itself.
  await app.lk((lk) => { lk.room.handlers.Disconnected(9); });
  await expect(state).toContainText("try 1");
  await mute.click();
  await expect(mute).toHaveAttribute("aria-pressed", "true");
  await page.clock.runFor(5_000);
  await expect.poll(async () => (await app.asked("joinCall")).length).toBe(6);
  await token(app);
  await keys(app, ["mine", ME]);
  await page.clock.runFor(1_000);
  await expect(mute).toHaveAttribute("aria-pressed", "true");
  expect(await heard(app), "still muted once joined again").toBe(false);
});

test("a microphone whose connection broke as it was published is heard once that is back, unless it was turned off meanwhile", async ({ page }) => {
  const app = await open(page);
  const { bar, mute } = app;
  /// Calls, and breaks the connection while the microphone is published.
  const broken = async () => {
    await app.lk((lk) => {
      Object.assign(lk, { room: null, microphone: null, captures: 0, publishing: 0, published: 0 });
      lk.fails = new Promise((_, no) => (lk.no = () => no(new Error("Cancelled publication by calling unpublish"))));
      lk.fails.catch(() => {});
    });
    await app.call();
    await token(app);
    await keys(app, ["mine", ME]);
    await expect.poll(() => app.lk((lk) => lk.publishing)).toBe(1);
    await app.lk((lk) => lk.room.handlers.SignalReconnecting());
  };
  const back = () => app.lk((lk) => { lk.fails = null; lk.room.handlers.Reconnected(); });
  const fail = () => app.lk((lk) => lk.no());
  const leave = () => bar.getByRole("button", { name: "Leave call" }).click();
  const counts = () => app.lk((lk) => [lk.captures, lk.published]);

  await app.call();
  await app.lk(() => true);
  await leave();
  app.tokens = 1;

  // LiveKit gives the microphone up before the connection is back, or after.
  for (const [first, then] of [[fail, back], [back, fail]]) {
    await broken();
    await first();
    await page.clock.runFor(1_000);
    await then();
    await expect.poll(() => heard(app), "heard without a press").toBe(true);
    await page.clock.runFor(1_000);
    expect(await counts(), "captured again and published once").toEqual([2, 1]);
    await expect(mute).toHaveAttribute("aria-pressed", "false");
    await expect(bar.getByRole("alert")).toHaveCount(0);
    await leave();
  }

  // Muted, deafened or no longer let speak (which LiveKit is told by the
  // server) meanwhile, or gone from the call.
  for (const off of ["Mute", "Deafen", "moderator", "Leave call"]) {
    for (const order of [[fail, back], [back, fail]]) {
      await broken();
      if (off === "moderator") await app.lk((lk) => { lk.refuses = true; });
      else await bar.getByRole("button", { name: off, exact: true }).click();
      await page.clock.runFor(100);
      for (const step of order) await step();
      await page.clock.runFor(2_000);
      expect(await heard(app), off).toBe(false);
      expect((await counts() as number[])[1], off).toBe(0);
      if (off !== "Leave call") await expect(mute, off).toHaveAttribute("aria-pressed", "true");
      await app.lk((lk) => { lk.refuses = false; });
      if (off !== "Leave call") await leave();
      await page.clock.runFor(1_000);
    }
  }

  // A microphone that is gone is said to be, and isn't asked for again.
  await broken();
  await fail();
  await app.lk((lk) => { lk.gone = true; });
  await back();
  await expect(bar.getByRole("alert")).toContainText("Your microphone isn't available");
  await expect(mute).toHaveAttribute("aria-pressed", "true");
  await page.clock.runFor(60_000);
  expect(await counts()).toEqual([2, 0]);
});

test("a camera whose connection broke as it was turned on is said to be off for that, and comes on by a press", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  await app.lk((lk) => {
    lk.fails = new Promise((_, no) => (lk.no = () => no(new Error("cancelled"))));
    lk.fails.catch(() => {});
  });
  await app.bar.getByRole("button", { name: "Camera" }).click();
  await app.lk((lk) => { lk.room.handlers.SignalReconnecting(); lk.no(); });
  await app.lk((lk) => { lk.fails = null; lk.room.handlers.Reconnected(); });
  await expect(app.bar).toContainText("The call dropped, so your camera is off.");
  await expect(app.bar.getByRole("alert")).toHaveCount(0);
  await app.bar.getByRole("button", { name: "Turn camera on" }).click();
  await expect(app.bar).not.toContainText("The call dropped");
});

test("a camera the browser gives once the call is over goes off at once, also while it is on its way to the others", async ({ page }) => {
  const app = await open(page);
  const camera = () => app.lk((lk) => lk.camera?.mediaStreamTrack.readyState ?? null);
  for (const asked of [true, false]) {
    await talking(app);
    await app.lk((lk) => { lk.camera = null; });
    await app.lk(`(lk) => { lk.${asked ? "asks" : "again"} = new Promise((go) => (lk.go = go)); }` as never);
    await app.bar.getByRole("button", { name: "Camera" }).click();
    if (!asked) await expect.poll(camera).toBe("live");
    await app.bar.getByRole("button", { name: "Leave call" }).click();
    if (asked) await app.lk((lk) => { lk.go(); lk.asks = null; });
    await expect.poll(camera, `left while ${asked ? "the browser asked" : "it was published"}`).toBe("ended");
    await app.lk((lk) => { lk.go(); lk.again = null; lk.room = lk.microphone = null; });
  }
});

test("a call through which nothing comes says so before LiveKit does, and that it is back", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const ice = (state: string) => app.lk(`(lk) => { lk.microphone.sender = { transport: { iceTransport: { state: "${state}" } } }; lk.room.state = "connected"; }` as never);
  await ice("disconnected");
  await page.clock.runFor(500);
  await expect(app.state).toHaveText("Reconnecting…");
  // Given up, before LiveKit begins anew: still nothing comes.
  await ice("failed");
  await page.clock.runFor(500);
  await expect(app.state).toHaveText("Reconnecting…");
  await ice("connected");
  await page.clock.runFor(500);
  await expect(app.state).toHaveText("Connected");
  await expect.poll(() => heard(app)).toBe(true);
});

test("a call says within seconds that not a single packet comes any more, and that they do again", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const come = (packets: string) =>
    app.lk(`(lk) => { lk.packets = ${packets}; lk.microphone.sender = { transport: { iceTransport: { state: "connected" } }, getStats: async () => new Map([["t", { type: "transport", packetsReceived: lk.packets }]]) }; lk.room.state = "connected"; }` as never);
  // A browser that doesn't count them says nothing by that.
  await come("undefined");
  await page.clock.runFor(6_000);
  await expect(app.state).toHaveText("Connected");
  await come("100");
  await page.clock.runFor(1_800);
  await come("101");
  await page.clock.runFor(1_800);
  await expect(app.state).toHaveText("Connected");
  await page.clock.runFor(1_600);
  await expect(app.state).toHaveText("Reconnecting…");
  await come("102");
  await page.clock.runFor(1_000);
  await expect(app.state).toHaveText("Connected");
});

test("a call whose connection is stuck connects again once the server answers", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  await app.lk(`(lk) => { lk.packets = 1; lk.microphone.sender = { transport: { iceTransport: { state: "connected" } }, getStats: async () => new Map([["t", { type: "transport", packetsReceived: lk.packets }]]) }; lk.room.state = "connected"; }` as never);
  const say = (message: unknown) => page.evaluate((message) => (window as any).say(message), message);
  const woken = () => app.lk((lk) => lk.woken ?? 0);
  // The network is gone altogether.
  await say({ hold: "callUnseen" });
  await page.clock.runFor(9_000);
  await expect(app.state).toHaveText("Reconnecting…");
  expect(await woken()).toBe(0);
  await say({ free: { ok: true, value: null } });
  await expect.poll(async () => { await page.clock.runFor(500); return woken(); }).toBe(1);
  // Once is enough.
  await page.clock.runFor(5_000);
  expect(await woken()).toBe(1);
  await app.lk((lk) => { lk.packets = 2; });
  await page.clock.runFor(1_000);
  await expect(app.state).toHaveText("Connected");
  // Where the server answers at once, LiveKit is given a moment to notice.
  await page.clock.runFor(4_000);
  await expect(app.state).toHaveText("Reconnecting…");
  expect(await woken()).toBe(1);
  await page.clock.runFor(2_500);
  await expect.poll(woken).toBe(2);
});

test("a connection too weak for the call is said to be, with less data as a way on where it can be had", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const words = "Your connection is weak";
  const less = app.bar.getByRole("button", { name: "Use less data" });
  const quality = (name: string) => app.lk(`(lk) => { lk.room.localParticipant.connectionQuality = "${name}"; lk.room.handlers.ConnectionQualityChanged(); }` as never);
  // For a moment only.
  await quality("poor");
  await page.clock.runFor(4_000);
  await quality("good");
  await page.clock.runFor(4_000);
  await quality("poor");
  await page.clock.runFor(4_000);
  await expect(app.bar).not.toContainText(words);
  await page.clock.runFor(4_000);
  await expect(app.bar).toContainText(`${words}, so you and the others may not hear each other well. Sending less data may help.`);
  await less.click();
  await expect.poll(() => app.lk((lk) => lk.bitrates.at(-1))).toBe(24_000);
  await page.clock.runFor(500);
  await expect(less).toHaveCount(0);
  await expect(app.bar).toContainText(words);
  await quality("good");
  await page.clock.runFor(12_000);
  await expect(app.bar).not.toContainText(words);
});

test("the microphone and speaker chosen are used whenever they are there", async ({ page }) => {
  await devices(page, { microphone: "headset", speaker: "headset" }, { audioinput: ["default"], audiooutput: ["default"] });
  const app = await open(page);
  const switched = () => app.lk((lk) => lk.switched);
  const sink = () => app.lk((lk) => lk.sink);

  // Not there as the call begins: the default does.
  await app.call();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect.poll(() => heard(app)).toBe(true);
  expect(await app.lk((lk) => [lk.captures, lk.asked.deviceId ?? null, lk.sink])).toEqual([2, null, ""]);

  await headset(app, true);
  await expect.poll(switched).toEqual([["audioinput", "headset", true], ["audiooutput", "headset", true]]);
  await expect.poll(sink, "the call isn't heard aloud").toBe("headset");
  // Something else is plugged in: what is heard isn't broken off.
  await headset(app, true);
  expect(await switched()).toEqual([]);
  // Gone: LiveKit sees to the microphone by itself.
  await headset(app, false);
  await expect.poll(switched).toEqual([["audiooutput", "", false]]);
  expect(await sink()).toBe("");
  // Gone and back before anything saw to it.
  await headset(app, true);
  await expect.poll(sink).toBe("headset");
  await headset(app, false, true);
  await expect.poll(sink, "back after a loose contact").toBe("headset");
  await expect.poll(() => app.lk((lk) => lk.uses)).toBe("headset");
  await headset(app, false);

  // Back, but another app has it: the default again, and that is said.
  await app.lk((lk) => { lk.busy = ["headset"]; });
  await headset(app, true);
  await expect.poll(switched).toContainEqual(["audioinput", "default", false]);
  await expect(app.bar).toContainText("That device isn't available.");
  await expect(app.mute).toHaveAttribute("aria-pressed", "false");
  // Nor is there a default: nobody speaks unheard.
  await app.lk((lk) => { lk.busy = ["headset", "default"]; });
  await headset(app, true);
  await expect(app.bar).toContainText("Your microphone isn't available.");
  await expect(app.mute).toHaveAttribute("aria-pressed", "true");
  await app.bar.getByRole("button", { name: "Leave call" }).click();

  // There from the start: asked for as the only one that will do.
  await app.lk((lk) => { Object.assign(lk, { busy: [], captures: 0, room: null, microphone: null }); });
  await app.call();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect.poll(() => heard(app)).toBe(true);
  expect(await app.lk((lk) => [lk.captures, lk.asked.deviceId, lk.sink])).toEqual([1, { exact: "headset" }, "headset"]);
});

test("a call goes back to the system's speaker where the browser has none by the name of default", async ({ page }) => {
  // As Firefox lists them.
  await devices(page, { speaker: "headset" }, { audioinput: ["microphone"], audiooutput: ["speakers", "headset"] });
  const app = await open(page);
  await ringing(app);
  await expect.poll(() => app.lk((lk) => lk.sink)).toBe("headset");
  await headset(app, false);
  await expect.poll(() => app.lk((lk) => lk.sink)).toBe("");
  await expect(app.bar).not.toContainText("can't choose where call sound plays");
  await headset(app, true);
  await expect.poll(() => app.lk((lk) => lk.sink)).toBe("headset");
});

test("no microphone opens once the call is over, whatever the browser says of the one chosen", async ({ page }) => {
  await devices(page, { microphone: "headset", noise: "off" }, { audioinput: ["default", "headset"], audiooutput: ["default"] });
  const app = await open(page);
  for (const inCall of [false, true]) {
    const asks = () => app.lk((lk) => { lk.asking = new Promise((go) => (lk.go = go)); });
    if (inCall) {
      await ringing(app);
      await asks();
    } else {
      await app.call();
      await asks();
      await token(app);
    }
    const before = inCall ? await app.lk((lk) => lk.captures) as number : 0;
    // Captured anew with the noise suppression now chosen.
    if (inCall) {
      await page.evaluate(() => {
        const key = "moose.voice";
        const newValue = JSON.stringify({ microphone: "headset", noise: "standard" });
        localStorage.setItem(key, newValue);
        dispatchEvent(new StorageEvent("storage", { key, newValue }));
      });
    }
    await expect.poll(() => app.lk((lk) => lk.captures)).toBe(before + 1);
    await app.bar.getByRole("button", { name: "Leave call" }).click();
    // Taken out before the browser answers.
    await app.lk((lk) => { (window as any).there.audioinput.pop(); lk.go(); lk.asking = null; });
    await page.clock.runFor(1_000);
    await page.waitForTimeout(300);
    expect(await app.lk((lk) => lk.captures), "it is not asked for another").toBe(before + 1);
    expect(await heard(app)).toBe(false);
    await app.lk((lk) => { (window as any).there.audioinput.push("headset"); Object.assign(lk, { captures: 0, room: null, microphone: null }); });
  }
});

test("push to talk is heard through strong noise suppression, and only while the key is held", async ({ page }) => {
  test.skip(FIREFOX, UNFILTERED);
  await page.addInitScript(() => localStorage.setItem("moose.voice", JSON.stringify({ mode: "ptt", talkKey: "F8", noise: "strong" })));
  const app = await open(page);
  await app.call();
  await token(app);
  await keys(app, ["mine", ME]);
  await filtered(app);
  expect(await heard(app)).toBe(false);
  for (let press = 0; press < 2; press++) {
    await page.keyboard.down("F8");
    await expect.poll(() => heard(app)).toBe(true);
    await page.keyboard.up("F8");
    await page.clock.runFor(1_000);
    await expect.poll(() => heard(app)).toBe(false);
  }
});

test("with push to talk a microphone published again after a break stays silent until the key is held", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("moose.voice", JSON.stringify({ mode: "ptt", talkKey: "F8" })));
  const app = await open(page);
  await app.call();
  await app.lk((lk) => {
    lk.fails = new Promise((_, no) => (lk.no = () => no(new Error("cancelled"))));
    lk.fails.catch(() => {});
  });
  await token(app);
  await keys(app, ["mine", ME]);
  await expect.poll(() => app.lk((lk) => lk.publishing)).toBe(1);
  // Held as it breaks, and let go before it is back.
  await page.keyboard.down("F8");
  await app.lk((lk) => { lk.room.handlers.SignalReconnecting(); lk.no(); });
  await page.keyboard.up("F8");
  await page.clock.runFor(1_000);
  await app.lk((lk) => { lk.fails = null; lk.room.handlers.Reconnected(); });
  await expect.poll(() => app.lk((lk) => lk.published)).toBe(1);
  await page.clock.runFor(1_000);
  expect(await heard(app)).toBe(false);
  await page.keyboard.down("F8");
  await expect.poll(() => heard(app)).toBe(true);
  await page.keyboard.up("F8");
  await page.clock.runFor(1_000);
  await expect.poll(() => heard(app)).toBe(false);
});

test("a voice is captured in mono, so a microphone on one side of a stereo device is heard in both ears", async ({ page }) => {
  const app = await open(page);
  await ringing(app);
  expect(await app.lk((lk) => lk.asked)).toMatchObject({ echoCancellation: true, channelCount: 1 });
});

test("with push to talk the microphone stays on as silence, and only a mute takes it off", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("moose.voice", JSON.stringify({ mode: "ptt", talkKey: "F8" }));
    // What the page tells the worker that encrypts the call's packets.
    const told: unknown[] = [];
    Object.assign(window, { told });
    const post = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (this: Worker, message: any, ...rest: any[]) {
      if (message?.kind === "hush") told.push(message);
      return (post as any).call(this, message, ...rest);
    };
  });
  const app = await open(page);
  await app.call();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect(app.state).toHaveText("Calling…");
  /// Whether the call server is told that the microphone is off, whether it
  /// hears anything, and whether silence is sent in its place.
  const microphone = () =>
    page.evaluate(() => {
      const { microphone } = (window as any).lk;
      const told = (window as any).told.filter((m: any) => m.track === microphone?.mediaStreamID);
      return { off: microphone?.isMuted, hears: microphone?.mediaStreamTrack.enabled, silence: told.at(-1)?.on };
    });
  const waiting = { off: false, hears: false, silence: true };
  await expect.poll(microphone, "before the key is first held").toEqual(waiting);
  await page.keyboard.down("F8");
  await expect.poll(microphone).toEqual({ off: false, hears: true, silence: false });
  await page.keyboard.up("F8");
  await page.clock.runFor(1_000);
  await expect.poll(microphone).toEqual(waiting);
  await app.mute.click();
  await expect.poll(microphone).toEqual({ off: true, hears: false, silence: true });
  await page.keyboard.down("F8");
  await page.clock.runFor(1_000);
  expect(await heard(app), "muted, whatever key is held").toBe(false);
  await page.keyboard.up("F8");
  await page.clock.runFor(1_000);
  await app.mute.click();
  await expect.poll(microphone).toEqual(waiting);
});

test("a caller waits for someone who answers at the last moment, and no longer for no one", async ({ page }) => {
  const app = await open(page);
  await ringing(app);
  await page.clock.runFor(70_000);
  await app.lk((lk) => lk.room.enter("ana"));
  await page.clock.runFor(20_000);
  await expect(app.state, "on their way in").toHaveText("Calling…");
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");
  await app.bar.getByRole("button", { name: "Leave call" }).click();
  expect(await app.asked("callNote"), "no missed call").toEqual([]);

  await ringing(app);
  // Meant for a call before this one.
  await declines(app, 600_000);
  await page.clock.runFor(70_000);
  await expect(app.state).toHaveText("Calling…");
  await page.clock.runFor(10_000);
  await expect(app.bar).toContainText("Ana didn't answer");
  expect(await app.asked("callNote")).toMatchObject([{ note: "missed" }]);
  await app.bar.getByRole("button", { name: "Close" }).click();

  await ringing(app);
  // Declined on one device as another answers, which takes longer to come in.
  await declines(app, 0);
  await page.clock.runFor(1_000);
  await app.lk((lk) => lk.room.enter("ana"));
  await page.clock.runFor(5_000);
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");
  await app.bar.getByRole("button", { name: "Leave call" }).click();

  // Hung up before the word that they declined: no missed call either.
  await ringing(app);
  await declines(app, 0);
  await page.clock.runFor(500);
  await app.bar.getByRole("button", { name: "Leave call" }).click();
  expect(await app.asked("callNote")).toHaveLength(1);

  await ringing(app);
  await declines(app, 0);
  await page.clock.runFor(3_000);
  await expect(app.bar).toContainText("Ana declined");
});

test("a call is answered and muted by a press however soon after another at the same place", async ({ page }) => {
  const app = await open(page);
  const call = { channel: CHANNEL, names: ["Ana"], mine: false, startedAt: await page.evaluate(() => Date.now()), canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true };
  await app.show({ home: { ...screen.home!, conversations: [{ ...screen.home!.conversations[0], call }] } });
  await app.lk(`(lk) => { lk.there = ["ana"]; }` as never);
  await pressedAtOnce(page.getByRole("button", { name: "Answer" }));
  await expect(page.getByRole("button", { name: "Answer" })).toHaveCount(0);
  await token(app);
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");
  const was = await app.mute.getAttribute("aria-pressed");
  await pressedAtOnce(app.mute);
  await expect(app.mute).toHaveAttribute("aria-pressed", was === "true" ? "false" : "true");
});

test("whoever answers a call that another of their devices declines calls no one once the caller is gone", async ({ page }) => {
  const app = await open(page);
  for (const there of [false, true]) {
    const startedAt = await page.evaluate(() => Date.now());
    const call = { channel: CHANNEL, names: ["Ana"], mine: false, startedAt, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true };
    await app.show({ home: { ...screen.home!, conversations: [{ ...screen.home!.conversations[0], call }] } });
    await page.getByRole("button", { name: "Answer" }).click();
    await app.lk(`(lk) => { lk.there = ${there ? '["ana"]' : "[]"}; }` as never);
    await app.engine({ type: "callDeclined", channel: CHANNEL, mine: true, at: await serverNow(app) });
    await token(app);
    if (!there) {
      await expect(app.bar).toContainText("It was declined on one of your devices.");
      await app.bar.getByRole("button", { name: "Close" }).click();
      await page.clock.runFor(1_000);
      continue;
    }
    // The caller waited: the answer counts.
    await keys(app, ["mine", ME], ["ana", ANA]);
    await expect(app.state).toHaveText("Connected");
  }
});

test("joining again says who is heard, and calls those who have left", async ({ page }) => {
  const app = await open(page);
  const again = app.bar.getByRole("button", { name: "Join again" });
  /// The call drops, and every try to come back fails.
  const cutOff = async () => {
    const { length } = await app.asked("joinCall");
    await app.lk((lk) => {
      lk.hold = Promise.reject(new Error("no route"));
      lk.hold.catch(() => {});
      lk.room.handlers.Disconnected(9);
    });
    for (let tries = 1; tries <= 5; tries += 1) {
      await expect(app.state).toContainText(`try ${tries} of 5`);
      await page.clock.runFor(15_000);
      await expect.poll(async () => (await app.asked("joinCall")).length).toBe(length + tries);
      await token(app);
    }
    await expect(again).toBeVisible();
    await app.lk((lk) => { lk.hold = null; });
  };
  await talking(app);

  // Ana is still in it, and the engine has yet to say who that is.
  await cutOff();
  await app.lk((lk) => { lk.there = ["ana"]; });
  await again.click();
  await token(app);
  await expect.poll(() => heard(app)).toBe(true);
  await expect(app.state).toHaveText("Connecting…");
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");

  // Ana has left meanwhile: it rings for her again.
  await cutOff();
  await app.lk((lk) => { lk.there = []; });
  await again.click();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect(app.state).toHaveText("Calling…");
  await page.clock.runFor(80_000);
  await expect(app.bar).toContainText("Ana didn't answer");
});

test("a call left while the microphone is still being asked for leaves nothing running", async ({ page }) => {
  await page.addInitScript(() => {
    const running = ((window as any).running = { readings: new Set<unknown>(), workers: 0 });
    const { Worker } = window;
    window.Worker = class extends Worker {
      private call: boolean;
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        this.call = String(url).includes("callWorker");
        if (this.call) running.workers += 1;
      }
      terminate() {
        if (this.call) running.workers -= 1;
        super.terminate();
      }
    };
  });
  const app = await open(page);
  // After the test's clock is in place, which has timers of its own.
  await page.evaluate(() => {
    const { readings } = (window as any).running;
    const { setInterval, clearInterval } = window;
    window.setInterval = ((act: () => void, ms: number) => {
      const id = setInterval(act, ms);
      if (ms === 200) readings.add(id);
      return id;
    }) as typeof window.setInterval;
    window.clearInterval = ((id: number) => (readings.delete(id), clearInterval(id))) as typeof window.clearInterval;
  });
  const running = () => page.evaluate(() => ({ readings: (window as any).running.readings.size, workers: (window as any).running.workers }));
  await ringing(app);
  await expect.poll(running).toEqual({ readings: 1, workers: 1 });
  await app.bar.getByRole("button", { name: "Leave" }).click();
  await expect.poll(running).toEqual({ readings: 0, workers: 0 });
  // The browser's question about the microphone stands open.
  await app.lk((lk) => {
    lk.again = new Promise((done) => (lk.done = done));
  });
  const captured = await app.lk((lk) => lk.captures);
  await app.call();
  await token(app);
  await expect.poll(() => app.lk((lk) => lk.captures)).toBeGreaterThan(captured as number);
  await app.bar.getByRole("button", { name: "Leave" }).click();
  await app.lk((lk) => {
    lk.done();
    lk.again = null;
  });
  await page.waitForTimeout(300);
  expect(await running()).toEqual({ readings: 0, workers: 0 });
});

test("a join the server never answers ends and says so", async ({ page }) => {
  const app = await open(page);
  await app.call();
  await expect.poll(async () => (await app.asked("joinCall")).length).toBe(1);
  await page.clock.runFor(30_000);
  await expect(app.bar).toContainText("The server didn't answer.");
  expect(await app.asked("leaveCall")).toHaveLength(1);
});

test("a tab whose release is gone loads anew as a call is joined, and not as a pointer passes the button", async ({ page }) => {
  const app = await open(page);
  const button = page.getByRole("button", { name: "Call", exact: true });
  await expect(button).toBeVisible();
  let missing = 0;
  let looked = 0;
  await page.route(/\/assets\/livekit-client[\w.-]+\.js(\?\d+)?$/, (route) => ((missing += 1), route.fulfill({ status: 404, body: "" })));
  await page.route(new URL("/", page.url()).href, (route) => ((looked += 1), route.fulfill({ contentType: "text/html", body: `<title>the next release</title><script type="module" src="/assets/index-next.js"></script>` })));
  await button.hover();
  await expect.poll(() => missing).toBeGreaterThan(0);
  await page.waitForTimeout(1_000);
  expect([looked, await page.title()]).toEqual([0, expect.not.stringContaining("next")]);
  await app.call();
  await expect(page).toHaveTitle("the next release");
});

test("whom this device can't hear, who may not hear it, and to whom its sound doesn't go is said", async ({ page }) => {
  const [BEN, CARA] = ["03".repeat(32), "04".repeat(32)];
  const named = (id: string, name: string) => ({ [id]: { name, address: `${name}@here.example`, identity: id } });
  const app = await open(page, screen, PLACE, { ...named(ANA, "Ana"), ...named(BEN, "Ben"), ...named(CARA, "Cara") });
  await talking(app);
  const others: [string, string][] = [["ana", ANA], ["ben", BEN], ["cara", CARA]];
  for (const [but, words] of [
    [{ unheard: true }, "You can't hear Ana, Ben and Cara yet."],
    [{ unhearing: true }, "Ana, Ben and Cara may not hear you yet."],
    [{ shutOut: true }, "Your sound doesn't go to Ana, Ben and Cara, who can't be in this call."],
  ] as const) {
    await app.lk((lk) => ["ben", "cara"].forEach((device) => lk.room.enter(device, device)));
    await people(app, others, but);
    await expect(app.bar.getByText(words)).toBeVisible();
    // Only of who is there.
    await app.lk((lk) => lk.room.leave("cara"));
    await expect(app.bar.getByText(words.replace("Ana, Ben and Cara", "Ana and Ben"))).toBeVisible();
    await people(app, others);
    await expect(app.bar.getByText(/hear Ana|hear you yet|doesn't go to/)).toHaveCount(0);
  }
});

test("a call can be made once its code loads, however often it didn't before", async ({ page }) => {
  const app = await open(page);
  const code = /\/assets\/livekit-client[\w.-]+\.js(\?\d+)?$/;
  await page.route(code, (route) => route.abort());
  await app.call();
  await expect(app.bar).toContainText("Calls couldn't load.");
  await app.bar.getByRole("button", { name: "Try again" }).click();
  await page.clock.runFor(1_000);
  await expect(app.bar).toContainText("Calls couldn't load.");
  await page.unroute(code);
  await page.route(code, (route) => route.fulfill({ contentType: "text/javascript", body: livekit }));
  await app.bar.getByRole("button", { name: "Try again" }).click();
  await token(app);
  await expect(app.state).toHaveText(/^Calling/);
});

test("a connection LiveKit makes anew is nobody leaving", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const rooms = async () => (await app.asked("callRoom")).map((r: any) => r.devices);
  await expect.poll(async () => (await rooms()).at(-1)).toEqual(["mine", "ana"]);
  const before = (await rooms()).length;
  // As LiveKit does: everyone out first, and only then does it say so.
  await app.lk((lk) => {
    lk.sid = lk.room.remoteParticipants.get("ana").sid;
    lk.room.leave("ana");
    lk.room.handlers.Reconnecting();
  });
  await expect(app.state).toHaveText("Reconnecting…");
  await app.lk((lk) => lk.room.enter("ana", lk.sid));
  await page.clock.runFor(1_000);
  expect((await rooms()).length).toBe(before);
  await app.lk((lk) => lk.room.handlers.Reconnected());
  await expect.poll(async () => (await rooms()).slice(before)).toEqual([["mine", "ana"]]);
  // The network may be another now, so the connection to the server is looked at.
  expect((await app.asked("callRoom")).map((r: any) => r.back)).toEqual([...Array(before).fill(false), true]);
  // Who does leave is told.
  await app.lk((lk) => lk.room.leave("ana"));
  await expect.poll(async () => (await rooms()).at(-1)).toEqual(["mine"]);
});

test("a call that is back shows as connected once its server answered too", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const say = (message: unknown) => page.evaluate((message) => (window as any).say(message), message);
  expect(await app.asked("callUnseen")).toEqual([]);
  for (const how of ["answered", "refused", "gone once more"]) {
    await app.lk((lk) => lk.room.handlers.Reconnecting());
    await expect(app.state).toHaveText("Reconnecting…");
    await say({ hold: "callRoom" });
    await app.lk((lk) => lk.room.handlers.Reconnected());
    await page.clock.runFor(1_000);
    await expect(app.state, how).toHaveText("Reconnecting…");
    await expect(app.bar).not.toContainText("Reconnected.");
    // What the person does meanwhile works.
    await expect(app.mute).toBeEnabled();
    if (how === "gone once more") {
      await app.lk((lk) => lk.room.handlers.Reconnecting());
      await say({ free: { ok: true, value: null } });
      await page.clock.runFor(1_000);
      await expect(app.state, "the answer to what is past").toHaveText("Reconnecting…");
      await app.lk((lk) => lk.room.handlers.Reconnected());
    } else await say({ free: how === "answered" ? { ok: true, value: null } : { ok: false, message: "Not connected yet. Try again in a moment." } });
    await expect(app.state, how).toHaveText("Connected");
    await expect(app.bar).toContainText("Reconnected.");
    await page.clock.runFor(6_000);
  }
  // Each time the engine is told that nobody is seen for now.
  expect((await app.asked("callUnseen")).length).toBe(4);
});

test("whoever leaves a call and is back before that shows is told of as having left", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const told = async () => (await app.asked("callRoom")).map((r: any) => [r.devices, r.back]);
  await expect.poll(async () => (await told()).at(-1)).toEqual([["mine", "ana"], false]);
  const ways: [string, boolean, (lk: any) => void][] = [
    // LiveKit's one update has both.
    ["at once", false, (lk) => { lk.room.leave("ana"); lk.room.enter("ana"); }],
    ["without a word", false, (lk) => { lk.room.remoteParticipants.get("ana").sid = "another"; lk.room.handlers.ConnectionQualityChanged(); }],
    ["while this device had no connection", true, (lk) => {
      lk.room.leave("ana");
      lk.room.handlers.Reconnecting();
      lk.room.enter("ana");
      lk.room.handlers.Reconnected();
    }],
  ];
  for (const [how, back, come] of ways) {
    const before = (await told()).length;
    await app.lk(come);
    await expect.poll(async () => (await told()).length, how).toBeGreaterThanOrEqual(before + 2);
    await app.lk((lk) => lk.room.handlers.ConnectionQualityChanged());
    await page.clock.runFor(1_000);
    const [gone, here, ...more] = (await told()).slice(before);
    expect(gone, `${how}: first without them`).toEqual([["mine"], false]);
    expect(here, `${how}: then with them`).toEqual([["mine", "ana"], back]);
    // However often LiveKit says so.
    expect(more, `${how}: and nothing told twice`).toEqual([]);
  }
});

test("who is in a call is told again when it wasn't heard", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const rooms = async () => (await app.asked("callRoom")).map((r: any) => r.devices);
  await expect.poll(async () => (await rooms()).at(-1)).toEqual(["mine", "ana"]);
  const before = (await rooms()).length;
  const say = (message: unknown) => page.evaluate((message) => (window as any).say(message), message);
  await say({ hold: "callRoom" });
  await app.lk((lk) => lk.room.leave("ana"));
  await expect.poll(async () => (await rooms()).slice(before)).toEqual([["mine"]]);
  await say({ free: { ok: false, message: "Not connected yet. Try again in a moment." } });
  // As at the end of any news of who is there.
  const again = async () => {
    await app.lk((lk) => lk.room.handlers.ParticipantConnected());
    return (await rooms()).slice(before);
  };
  await expect.poll(again).toEqual([["mine"], ["mine"]]);
  // Heard, so that was the last.
  await page.waitForTimeout(200);
  expect(await again()).toEqual([["mine"], ["mine"]]);
});

for (const noise of ["standard", "strong"]) {
  test(`whoever speaks into a microphone that is gone is told, and speaks again once it is back, with ${noise} noise suppression`, async ({ page }) => {
    test.skip(FIREFOX && noise === "strong", UNFILTERED);
    await page.addInitScript((noise) => localStorage.setItem("moose.voice", JSON.stringify({ noise })), noise);
    const app = await open(page);
    await talking(app);
    if (noise === "strong") await filtered(app);
    // Unplugged, with no other.
    await app.lk((lk) => { lk.gone = true; return lk.unplug(); });
    await expect(app.mute).toHaveAttribute("aria-pressed", "true");
    await expect(app.bar).toContainText("Your microphone isn't available.");
    // Still gone.
    await app.mute.click();
    await page.clock.runFor(1_000);
    await expect(app.mute).toHaveAttribute("aria-pressed", "true");
    await expect(app.bar).toContainText("Your microphone isn't available.");
    await app.lk((lk) => { lk.gone = false; });
    await app.mute.click();
    await expect.poll(() => heard(app)).toBe(true);
    await expect(app.bar).not.toContainText("isn't available");
    // Muted by hand is no fault.
    await app.mute.click();
    await expect.poll(() => app.lk((lk) => lk.microphone.isMuted)).toBe(true);
    await expect(app.bar).not.toContainText("isn't available");
  });
}

test("whoever is seen by a camera that is gone is told, and not when it is turned off by hand", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const camera = app.bar.getByRole("button", { name: "Camera" });
  /// LiveKit turns the camera off, its picture over either way.
  const off = () =>
    app.lk((lk) => {
      const me = lk.room.localParticipant;
      lk.camera.stop();
      me.isCameraEnabled = false;
      lk.room.handlers.TrackMuted({ source: "camera", track: lk.camera }, me);
    });
  const on = async () => {
    await app.lk((lk) => { lk.room.localParticipant.isCameraEnabled = true; });
    await camera.click();
    await expect(camera).toHaveAttribute("aria-pressed", "true");
  };
  await app.lk((lk) => {
    const me = lk.room.localParticipant;
    me.setCameraEnabled = async (on: boolean) => { me.isCameraEnabled = on; };
  });
  await on();
  await off();
  await expect(app.bar).toContainText("Your camera isn't available.");
  await expect(camera).toHaveAttribute("aria-pressed", "false");
  // On again, it is no longer said to be gone.
  await on();
  await expect(app.bar).not.toContainText("isn't available");
  await camera.click();
  await off();
  await expect(camera).toHaveAttribute("aria-pressed", "false");
  await expect(app.bar).not.toContainText("isn't available");
});

test("whoever speaks while the system has the microphone is told, until it is back", async ({ page }) => {
  const app = await open(page);
  await talking(app);
  const taken = (muted: boolean) =>
    app.lk(`(lk) => void Object.defineProperty(lk.microphone.mediaStreamTrack, "muted", { value: ${muted}, configurable: true })` as never);
  const words = "Your device has turned your microphone off, perhaps for another app.";
  // Said even where an earlier fault still stands.
  await app.lk((lk) => { lk.fails = Promise.reject(new Error("none")); lk.fails.catch(() => {}); });
  await app.bar.getByRole("button", { name: "Camera" }).click();
  await expect(app.bar).toContainText("Your camera isn't available.");
  await taken(true);
  await page.clock.runFor(2_000);
  await expect(app.bar).not.toContainText(words);
  await page.clock.runFor(5_000);
  await expect(app.bar).toContainText(words);
  await taken(false);
  await page.clock.runFor(1_000);
  await expect(app.bar).not.toContainText(words);
});

test("whoever is in a call with someone let into its channel sees who it was, and lets them hear", async ({ page }) => {
  const SAM = "03".repeat(32);
  const opened = { by: SAM, entry: 42, seen: [ANA], count: 1, everyone: false };
  const shown = (open: Channel["opened"], permissions = permissionsOf("manageRoles")): Partial<Screen> => {
    const channels: Channel[] = [{ ...channel, id: 2, name: "general" }, { ...channel, name: "Evening", kind: "voice", opened: open }];
    const role = { id: 0, name: "everyone", color: 0, permissions: 0, everyone: true, hoist: false, mentionable: false } as NonNullable<View["community"]>["roles"][number];
    const members = [...community!.members, member(SAM, "Sam")];
    return { atHome: false, view: { ...view, community: { ...community!, name: "Book club", channels, members, roles: [role], permissions } } };
  };
  const app = await open(page, { ...screen, ...shown(null), ready: [2], home: { ...screen.home!, conversation: null } }, "here.example");
  const { bar } = app;
  const lets = bar.getByRole("button", { name: "Let them hear you" });
  await page.getByRole("button", { name: "Join Evening" }).click();
  await app.lk((lk) => { lk.there = ["ana"]; });
  await token(app);
  await keys(app, ["mine", ME], ["ana", ANA]);
  await expect(app.state).toHaveText("Connected");
  await expect(lets).toHaveCount(0);
  await people(app, [["ana", ANA]], { shutOut: true });
  await app.show(shown(opened));
  await expect(bar).toContainText("Sam let people into Evening, a channel Sam can't see. Your voice doesn't go to them. Ana can see it now. Take out everyone who shouldn't see it, or let them hear you.");
  await expect(app.state).toHaveText("Connected");
  const dir = process.env.E2E_SHOTS;
  for (const [width, height, pane] of [[1280, 720, ""], [390, 844, "-phone"]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await expect(bar).toBeInViewport({ ratio: 1 });
      if (!dir) continue;
      await page.clock.runFor(1_000);
      await page.screenshot({ path: `${dir}/129-call-let-in${pane}${colorScheme === "dark" ? "-dark" : ""}.png` });
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
  await bar.getByRole("button", { name: "Who can see it…" }).click();
  await expect(page.getByRole("dialog", { name: "Evening" }).getByRole("heading", { name: "Permissions", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");

  // Who may not set it isn't told to.
  await app.show(shown(opened, 0));
  await expect(bar).toContainText("Ask whoever runs this community to check who can see the channel, or let them hear you.");
  await expect(bar.getByRole("button", { name: "Who can see it…" })).toHaveCount(0);

  expect(await app.asked("sendAnyway")).toEqual([]);
  await lets.click();
  await expect.poll(() => app.asked("sendAnyway")).toEqual([{ op: "sendAnyway", channel: CHANNEL, entry: 42 }]);
  await app.show(shown(null));
  await people(app, [["ana", ANA]]);
  await expect(lets).toHaveCount(0);
  await expect(bar).not.toContainText("doesn't go to");

  // One who is timed out and came back: not by who sees the channel.
  await app.show(shown({ ...opened, by: ANA, joined: "themselves" }, permissionsOf("manageRoles", "kickMembers")));
  await expect(bar).toContainText("Ana was timed out, left and joined again before that ended. Your voice doesn't go to them. Remove Ana, or let them hear you.");
  await expect(bar.getByRole("button", { name: "Who can see it…" })).toHaveCount(0);
  await bar.getByRole("button", { name: "Remove Ana…" }).click();
  await expect(page.getByRole("dialog", { name: /^Remove/ })).toBeVisible();
  expect(await app.asked("sendAnyway")).toHaveLength(1);
});

test("a call that reaches the server but can't get through names the network, by hand and once every try is used up", async ({ page }) => {
  const app = await open(page);
  const { bar } = app;
  const fails = (signalled: boolean) =>
    app.lk(`(lk) => { lk.hold = new Promise((_, no) => (lk.go = no)); lk.signalled = ${signalled}; }` as never);
  const goes = async () => {
    await expect.poll(() => app.lk((lk) => lk.joins)).toBe(app.tokens);
    await app.lk((lk) => { if (lk.signalled) lk.room.handlers.SignalConnected(); lk.go(new Error("no way through")); });
  };
  await app.call();
  await fails(false);
  await token(app);
  await goes();
  await expect(bar).toContainText("Check your connection");

  await bar.getByRole("button", { name: "Try again" }).click();
  await fails(true);
  await token(app);
  await goes();
  await expect(bar).toContainText("Your network seems to block calls. Try another one, such as mobile data.");
  await expect(bar).not.toContainText("Check your connection");

  // Moved to such a network in the middle of a call.
  await app.lk((lk) => { lk.hold = null; });
  await bar.getByRole("button", { name: "Try again" }).click();
  await token(app);
  await keys(app, ["mine", ME]);
  await expect(app.state).toHaveText("Calling…");
  // It says so before it is connected; what is sent goes out once it is.
  await expect.poll(() => app.lk((lk) => lk.publishing)).toBe(1);
  await app.lk((lk) => { lk.room.handlers.Disconnected(9); });
  for (let i = 1; i <= 5; i++) {
    await expect(app.state).toContainText(`try ${i}`);
    await fails(true);
    await page.clock.runFor(16_000);
    await token(app);
    await goes();
  }
  await expect(bar).toContainText("Your network seems to block calls.");
});

test("someone verified carries the mark in a call, by the key they have everywhere", async ({ page }) => {
  const known = "03".repeat(32);
  const names = { [ANA]: { name: "Ana", address: "ana@here.example", identity: known }, [ME]: { name: "Ben", address: "ben@here.example", identity: ME } };
  const app = await open(page, { ...screen, contacts: { verified: [ANA], changed: [] } }, PLACE, names);
  await talking(app);
  const there = (name: string) => page.getByRole("list", { name: "In this call" }).getByRole("listitem").filter({ hasText: name });
  const mark = there("Ana").getByTitle("Verified");
  await expect(there("Ana")).toBeVisible();
  await expect(mark, "the key they take part by isn't the one that was verified").toHaveCount(0);
  await app.show({ contacts: { verified: [known], changed: [] } });
  await expect(mark).toHaveCount(1);
  await expect(there("Ben").getByTitle("Verified")).toHaveCount(0);
  await app.show({ contacts: { verified: [], changed: [] } });
  await expect(mark, "gone with a change of their key").toHaveCount(0);
});

test.describe("under a finger", () => {
  test.use({ hasTouch: true, isMobile: MOBILE, viewport: { width: 360, height: 740 } });

  test("the middle of a small picture makes it large, and its name opens what is there for them", async ({ page }) => {
    const app = await open(page, screen, PLACE, { [ANA]: { name: "Ana Featherstone", address: "ana@here.example", identity: ANA } });
    await talking(app);
    await app.lk((lk) => {
      const canvas = document.createElement("canvas");
      canvas.getContext("2d")!.fillRect(0, 0, 300, 150);
      const track = { mediaStreamTrack: canvas.captureStream().getVideoTracks()[0] };
      lk.room.remoteParticipants.get("ana").trackPublications.set("screen_share", { track, isEncrypted: true, isMuted: false, isSubscribed: true, setEnabled() {}, setVideoDimensions() {} });
      lk.room.handlers.ParticipantConnected();
    });
    const tile = page.locator(".tiles > .tile", { hasText: "Ana" });
    await expect(tile).toBeVisible();
    expect((await tile.boundingBox())!.width).toBeCloseTo(104, 0);
    const middle = await tile.evaluate((e) => {
      const { x, y, width, height } = e.getBoundingClientRect();
      return document.elementFromPoint(x + width / 2, y + height / 2)?.className;
    });
    expect(middle).toBe("tile-cover");
    await tile.locator(".person-name").tap();
    await expect(page.locator(".person-panel")).toBeVisible();
  });
});

test("less data is sent from the start, whoever comes, and a microphone published again after a break keeps to it", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("moose.voice", JSON.stringify({ quality: "low" })));
  const app = await open(page);
  await talking(app);
  await app.lk((lk) => { lk.room.enter("bea"); });
  await page.clock.runFor(30_000);
  expect(await app.lk((lk) => lk.bitrates)).toEqual([24_000]);
  await app.bar.getByRole("button", { name: "Leave call" }).click();

  for (const backFirst of [false, true]) {
    app.tokens = (await app.asked("joinCall")).length;
    await app.call();
    await app.lk((lk) => {
      Object.assign(lk, { room: null, microphone: null, there: [], bitrates: [], publishing: 0, published: 0 });
      lk.fails = new Promise((_, no) => (lk.no = () => no(new Error("Cancelled publication by calling unpublish"))));
      lk.fails.catch(() => {});
    });
    await token(app);
    await keys(app, ["mine", ME]);
    await expect.poll(() => app.lk((lk) => lk.publishing)).toBe(1);
    await app.lk((lk) => lk.room.handlers.SignalReconnecting());
    const fail = () => app.lk((lk) => lk.no());
    const back = () => app.lk((lk) => { lk.fails = null; lk.room.handlers.Reconnected(); });
    for (const step of backFirst ? [back, fail] : [fail, back]) {
      await step();
      await page.clock.runFor(1_000);
    }
    await expect.poll(() => heard(app)).toBe(true);
    expect(await app.lk((lk) => lk.bitrates)).toEqual([24_000, 24_000]);
    await app.bar.getByRole("button", { name: "Leave call" }).click();
  }
});
