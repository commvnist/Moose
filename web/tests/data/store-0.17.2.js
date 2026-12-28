// The app's store as 0.17.2 had it (web/src/store.ts there, bundled by rolldown
// with what it imports), to make the profiles people have. Not to be changed.
// src/deletions.ts
function emptied(m, hidden = false) {
	return {
		id: m.id,
		channel: m.channel,
		sender: m.sender,
		sentAt: m.sentAt,
		serverTime: m.serverTime,
		text: "",
		attachments: [],
		...m.sentKey ? { sentKey: m.sentKey } : {},
		...m.ref ? { ref: m.ref } : {},
		...m.hash ? { hash: m.hash } : {},
		...m.thread ? { thread: m.thread } : {},
		...m.replies !== void 0 ? {
			replies: m.replies,
			lastReplyAt: m.lastReplyAt
		} : {},
		deleted: true,
		...hidden ? { hidden } : {},
		...m.disappearsAfter ? { disappearsAfter: m.disappearsAfter } : {},
		...m.received !== void 0 ? { received: m.received } : {}
	};
}
function disappeared(m) {
	const { disappearsAfter: _, hidden: _h, ...left } = emptied(m);
	return {
		...left,
		disappeared: true
	};
}
// src/expiry.ts
function dueAt(m) {
	if (!m.disappearsAfter) return null;
	const received = m.received ?? m.serverTime;
	return Math.min(Math.max(m.sentAt, Math.min(m.serverTime, received)), Math.max(m.serverTime, received)) + m.disappearsAfter;
}
const isDue = (m, until) => (dueAt(m) ?? 1e400) <= until;
const changes = (m) => m.edit?.target ?? m.reaction?.target;
function sweep(list, until, own = () => true) {
	const byId = new Map(list.filter((m) => changes(m) === void 0).map((m) => [m.id, m]));
	const due = new Set(list.filter((m) => isDue(m, until)).map((m) => m.id));
	const target = (m) => {
		const its = byId.get(changes(m) ?? -1);
		return its && (its.ref === void 0 || its.ref === m.targetRef) ? its : void 0;
	};
	const goes = (m) => due.has(m.id) || due.has(target(m)?.id ?? -1);
	const needed = /* @__PURE__ */ new Set();
	const went = /* @__PURE__ */ new Map();
	const fewer = /* @__PURE__ */ new Map();
	for (const m of list) {
		if (m.disappeared) continue;
		const root = byId.get(m.thread?.id ?? -1);
		const its = root && root.hash === m.thread.hash ? root : void 0;
		if (!goes(m)) {
			if (its) needed.add(its.id);
			const answered = byId.get(m.replyTo ?? -1);
			if (answered?.ref !== void 0 && answered.ref === m.targetRef) needed.add(answered.id);
		} else if (its?.replies && !m.deleted && m.serverTime <= (its.lastReplyAt ?? 0)) {
			went.set(its.id, (went.get(its.id) ?? 0) + 1);
			if (own(m.id)) fewer.set(its.id, (fewer.get(its.id) ?? 0) + 1);
		}
	}
	const gone = /* @__PURE__ */ new Set();
	const emptied = /* @__PURE__ */ new Set();
	for (const m of list) if (changes(m) !== void 0) {
		if (goes(m) && (own(m.id) || own(changes(m)))) gone.add(m.id);
	} else if (own(m.id) && (due.has(m.id) || m.disappeared)) {
		if (!needed.has(m.id) && (m.replies ?? 0) <= (went.get(m.id) ?? 0)) gone.add(m.id);
		else if (!m.disappeared) emptied.add(m.id);
	}
	return {
		gone,
		emptied,
		fewer
	};
}
function strays(list, last) {
	return list.filter((m) => m.disappearsAfter && changes(m) < last.id && m.disappearsAfter <= last.disappearsAfter);
}
// src/clean.ts
const JOINER_AFTER = /[\p{Extended_Pictographic}\p{Emoji_Modifier}\uFE0F]|(?![\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}\p{Script=Inherited}])\p{L}|[\p{Mn}\p{Mc}]/u;
const UNSEEN = /[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Default_Ignorable_Code_Point}\u2800]/u;
function visible(text) {
	for (let before = text;; before = text) {
		text = cleanedOnce(before);
		if (text === before) return text;
	}
}
function cleanedOnce(text) {
	let out = "";
	let last = "";
	for (const c of text.normalize("NFC").replace(/[\s\u2028\u2029]+/gu, " ")) {
		if (UNSEEN.test(c)) {
			if (!(c === "️" && /\p{Emoji}/u.test(last) || (c === "‍" || c === "‌") && JOINER_AFTER.test(last))) continue;
		}
		out += c;
		last = c;
	}
	return out.replace(/(\p{M}{4})\p{M}+/gu, "$1").replace(/ {2,}/g, " ").trim();
}
const LIKE = new Map(Object.entries({
	a: "аαɑ",
	b: "ьβ",
	c: "сϲ",
	d: "ԁ",
	e: "еєε",
	g: "ɡ",
	h: "һհ",
	i: "іιı1l|!ӏ",
	j: "јϳ",
	k: "кκ",
	m: "м",
	n: "пηո",
	o: "оοօσ0",
	p: "рρ",
	q: "ԛ",
	r: "гᴦ",
	s: "ѕꜱ$5",
	t: "тτ",
	u: "υսц",
	v: "ѵν",
	w: "ԝωш",
	x: "хχ",
	y: "уγүყ",
	z: "ᴢ"
}).flatMap(([as, from]) => [...from].map((c) => [c, as])));
const LIKE_CAPITAL = new Map(Object.entries({
	b: "ВΒ",
	h: "НΗ",
	m: "Μ",
	n: "Ν",
	y: "Υ",
	z: "Ζ"
}).flatMap(([as, from]) => [...from].map((c) => [c, as])));
const likeness = /* @__PURE__ */ new Map();
function looks(name) {
	let found = likeness.get(name);
	if (found === void 0) {
		const letters = [...name.normalize("NFKD")];
		const as = (small) => letters.map((c) => LIKE.get(small(c)) ?? small(c)).join("").replace(/[^\p{L}\p{N}\p{Extended_Pictographic}$|!]+/gu, "").replace(/rn/g, "m").replace(/vv/g, "w") || name;
		found = [.../* @__PURE__ */ new Set([as((c) => LIKE_CAPITAL.get(c) ?? c.toLowerCase()), as((c) => c.toLowerCase())])];
		if (likeness.size > 2e4) likeness.clear();
		likeness.set(name, found);
	}
	return found;
}
const SCRIPTS = [
	"Latin",
	"Cyrillic",
	"Greek",
	"Armenian",
	"Hebrew",
	"Arabic",
	"Thai",
	"Devanagari",
	"Georgian"
].map((s) => new RegExp(`\\p{Script=${s}}`, "u"));
const EAST = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}]/u;
function plainLabel(label) {
	if (/^[\x21-\x7e]*$/.test(label)) return true;
	if (/[^\p{L}\p{M}\p{N}-]/u.test(label)) return false;
	const letters = [...label].filter((c) => /\p{L}/u.test(c));
	const script = [...SCRIPTS, EAST].find((s) => letters.every((c) => s.test(c)));
	return !!script && !(script !== SCRIPTS[0] && looks(label).some((look) => /^[\x21-\x7e]*$/.test(look)));
}
function webLink(written) {
	let url;
	try {
		url = new URL(written);
	} catch {
		return null;
	}
	if (url.protocol !== "https:" && url.protocol !== "http:") return null;
	url.username = "";
	url.password = "";
	const [, authority, rest] = /^https?:[\\/]*([^\\/?#]*)(.*)$/isu.exec(written) ?? [
		void 0,
		"",
		""
	];
	const host = visible(authority.slice(authority.lastIndexOf("@") + 1)).toLowerCase();
	let same = false;
	try {
		same = new URL(`${url.protocol}//${host}`).host === url.host;
	} catch {}
	const shown = same && host.replace(/:\d+$/, "").split(".").every(plainLabel) ? host : url.host;
	return {
		href: url.href,
		text: `${url.protocol}//${shown}${visible(rest)}`
	};
}
// src/markdown.ts
const MAX_DEPTH = 6;
const INLINE = new RegExp([
	/(`+)([^`][\s\S]*?)\1(?!`)/u.source,
	/\*\*(?=\S)([\s\S]*?\S)\*\*/u.source,
	/__(?=\S)([\s\S]*?\S)__/u.source,
	/~~(?=\S)([\s\S]*?\S)~~/u.source,
	/\|\|(?=\S)([\s\S]*?\S)\|\|/u.source,
	/\*(?=[^\s*])([\s\S]*?[^\s*])\*/u.source,
	/(?<![\p{L}\p{N}_])_(?=[^\s_])([\s\S]*?[^\s_])_(?![\p{L}\p{N}_])/u.source,
	/(https?:\/\/[^\s<>]*[^\s<>.,:;"'!?)\]}])/u.source,
	/:([A-Za-z0-9_]{2,32}):/u.source,
	/\\([\\`*_~|:#>\-[\]()])/u.source
].join("|"), "u");
function parse(written) {
	const text = written.replace(/[\u202D\u202E]/g, "");
	if (text.length > 4e3) return [{
		t: "p",
		lines: text.split("\n").map((l) => [l])
	}];
	const lines = text.split("\n");
	const out = [];
	let paragraph = [];
	const flush = () => {
		if (paragraph.length > 0) out.push({
			t: "p",
			lines: paragraph.map((l) => inline(l, 0))
		});
		paragraph = [];
	};
	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];
		if (/^```[\w+-]{0,20}\s*$/.test(line)) {
			const end = lines.findIndex((l, j) => j > i && l.trimEnd() === "```");
			if (end > i) {
				flush();
				out.push({
					t: "pre",
					text: lines.slice(i + 1, end).join("\n")
				});
				i = end;
				continue;
			}
		}
		if (/^> ?/.test(line)) {
			flush();
			const quoted = [];
			while (i < lines.length && /^> ?/.test(lines[i])) quoted.push(lines[i++].replace(/^> ?/, ""));
			i--;
			out.push({
				t: "quote",
				lines: quoted.map((q) => inline(q, 0))
			});
			continue;
		}
		const heading = /^(#{1,3}) (.+)$/.exec(line);
		if (heading) {
			flush();
			out.push({
				t: "h",
				level: heading[1].length,
				c: inline(heading[2], 0)
			});
			continue;
		}
		const item = /^(?:[-*]|(\d{1,9})\.) (.+)$/.exec(line);
		if (item) {
			flush();
			const ordered = item[1] !== void 0;
			const same = ordered ? /^\d{1,9}\. (.+)$/ : /^[-*] (.+)$/;
			const items = [];
			while (i < lines.length && same.test(lines[i])) items.push(inline(same.exec(lines[i++])[1], 0));
			i--;
			out.push(ordered ? {
				t: "ol",
				start: Number(item[1]),
				items
			} : {
				t: "ul",
				items
			});
			continue;
		}
		paragraph.push(line);
	}
	flush();
	return out;
}
function inline(text, depth) {
	const out = [];
	let rest = text;
	while (rest) {
		const m = depth < MAX_DEPTH ? INLINE.exec(rest) : null;
		if (!m) {
			out.push(rest);
			break;
		}
		if (m.index > 0) out.push(rest.slice(0, m.index));
		const inner = (s) => inline(s, depth + 1);
		if (m[2] !== void 0) out.push({
			t: "code",
			text: m[2]
		});
		else if (m[3] !== void 0) out.push({
			t: "strong",
			c: inner(m[3])
		});
		else if (m[4] !== void 0) out.push({
			t: "u",
			c: inner(m[4])
		});
		else if (m[5] !== void 0) out.push({
			t: "s",
			c: inner(m[5])
		});
		else if (m[6] !== void 0) out.push({
			t: "spoiler",
			c: inner(m[6])
		});
		else if (m[7] !== void 0) out.push({
			t: "em",
			c: inner(m[7])
		});
		else if (m[8] !== void 0) out.push({
			t: "em",
			c: inner(m[8])
		});
		else if (m[9] !== void 0) out.push(link(m[9]));
		else if (m[10] !== void 0) out.push({
			t: "emoji",
			name: m[10]
		});
		else out.push(m[11]);
		rest = rest.slice(m.index + m[0].length);
	}
	return out;
}
function link(text) {
	const to = webLink(text);
	return to ? {
		t: "link",
		...to
	} : text;
}
function plain(text, hide = false) {
	const flat = (nodes) => nodes.map((n) => {
		if (typeof n === "string") return n;
		if (n.t === "code") return n.text;
		if (n.t === "link") return n.text;
		if (n.t === "emoji") return `:${n.name}:`;
		if (n.t === "spoiler" && hide) return "(spoiler)";
		return flat(n.c);
	}).join("");
	return parse(text).map((b) => {
		switch (b.t) {
			case "p":
			case "quote": return b.lines.map(flat).join(" ");
			case "pre": return b.text;
			case "h": return flat(b.c);
			case "ul":
			case "ol": return b.items.map(flat).join(" ");
		}
	}).join(" ").replace(/\s+/g, " ").trim();
}
// src/rich.ts
function editsMessage(edit, target) {
	return edit.edit?.target === target.id && target.ref !== void 0 && edit.targetRef === target.ref && edit.sender === target.sender && edit.id > target.id;
}
// src/search.ts
const WORD_MAX = 48;
const segmenter = new Intl.Segmenter(void 0, { granularity: "word" });
function fold(word) {
	return word.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().slice(0, WORD_MAX);
}
function segments(text) {
	return [...segmenter.segment(text)].map((s) => ({
		text: s.segment,
		word: s.isWordLike ? fold(s.segment) : null
	}));
}
function words(text) {
	const found = /* @__PURE__ */ new Set();
	for (const s of segments(text)) if (s.word) found.add(s.word);
	return [...found];
}
function terms(query) {
	return words(query.slice(0, 200));
}
function matches(terms, words) {
	const list = [...words];
	return terms.every((t) => list.some((w) => w.startsWith(t)));
}
// src/store.ts
const DB = "moose";
const STORE = "kv";
const HISTORY_DB = "moose-history";
const PUSH_DB = "moose-push";
const HISTORY_LIMIT = 2 * 1024 ** 3;
const SEARCH_DB = "moose-search";
const filedAt = (serverTime) => Math.min(serverTime, Math.floor(Date.now() / 1e3) + 300);
function socialDefaults() {
	return {
		friends: [],
		verified: [],
		blocked: [],
		places: [],
		keyNotices: [],
		conversations: [],
		spaces: {},
		asked: {},
		outbox: [],
		dmsToStart: [],
		dmsAtHome: false
	};
}
function upgrade(raw, home) {
	if ("servers" in raw) return {
		...socialDefaults(),
		...raw
	};
	return {
		...socialDefaults(),
		home,
		identity: raw.identity,
		servers: { [home]: {
			snapshot: raw.snapshot,
			intent: raw.intent,
			inviteLink: raw.inviteLink
		} },
		list: [{
			server: home,
			addedAt: 0
		}],
		vaultKey: null,
		token: null,
		recovery: raw.recovery,
		recoveryMadeAt: raw.recoveryMadeAt
	};
}
var RemoteWrong = class extends Error {
	triesLeft;
	constructor(triesLeft) {
		super("That isn't right.");
		this.triesLeft = triesLeft;
	}
};
var LockGone = class extends Error {
	constructor() {
		super("This device's data can't be opened. It was removed from your account, too many wrong PINs were tried, or your server was put back to an older backup.");
	}
};
var AuthMissing = class extends Error {};
var StaleKey = class extends Error {
	constructor() {
		super("This device's lock, keys or account changed in another tab.");
	}
};
const isFull = (error) => error instanceof DOMException && error.name === "QuotaExceededError";
var StorageClosed = class extends Error {
	gone;
	constructor(gone = false) {
		super(gone ? "What the app stored on this device was deleted." : "This device's storage was closed. Quit the app and open it again.");
		this.gone = gone;
	}
};
var StorageStuck = class extends StorageClosed {
	constructor(message = "This device's storage doesn't open. Close the app everywhere on this device, or restart the device, then open the app again. Nothing stored here was deleted.") {
		super();
		this.message = message;
	}
};
const STORAGE_FAILS = [
	"QuotaExceededError",
	"UnknownError",
	"NotReadableError",
	"InvalidStateError",
	"TransactionInactiveError"
];
const storageFailed = (error) => error instanceof StorageClosed || error instanceof DOMException && STORAGE_FAILS.includes(error.name);
const DAMAGE = [
	"UnknownError",
	"NotReadableError",
	"DataError",
	"EncodingError",
	"NotFoundError",
	"InvalidAccessError"
];
const saysDamage = (error) => error instanceof DOMException && DAMAGE.includes(error.name);
const wasAborted = (error) => error instanceof DOMException && error.name === "AbortError";
var NoRoom = class extends Error {};
var WrongUnlock = class extends Error {};
const IDLE_MINUTES = 60;
const KEK_INFO = new TextEncoder().encode("moose.v1 device-lock kek");
const AUTH_INFO = new TextEncoder().encode("moose.v1 device-lock auth");
const SHARE_PLACE = "moose.v1 device-lock share";
const AUTHS = "lock-auths@2";
const SALTED = [
	"pin",
	"passkey",
	"system-pin",
	"finger"
];
function keptFor(kept, way) {
	return !!kept && kept.salt.length === way.salt.length && kept.salt.every((b, i) => b === way.salt[i]);
}
const RECOVERY = "lock-recovery@2";
const RECOVERY_COPY = "recovery-copy";
const TRIAL = "lock-try";
const WRAP_PLACE = "moose.v1 device-lock wrap";
const REKEY_BATCH = 500;
async function kekOf(secret) {
	const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
	return crypto.subtle.deriveKey({
		name: "HKDF",
		hash: "SHA-256",
		salt: /* @__PURE__ */ new Uint8Array(0),
		info: KEK_INFO
	}, base, {
		name: "AES-GCM",
		length: 256
	}, false, ["wrapKey", "unwrapKey"]);
}
async function authOf(secret) {
	const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveBits"]);
	const bits = await crypto.subtle.deriveBits({
		name: "HKDF",
		hash: "SHA-256",
		salt: /* @__PURE__ */ new Uint8Array(0),
		info: AUTH_INFO
	}, base, 256);
	return new Uint8Array(bits);
}
async function systemPinSecret(pin, system) {
	return joined(pin, system, "moose.v1 device-lock system-pin");
}
const fingerSecret = (opened, salt) => joined(opened, salt, "moose.v1 device-lock finger");
async function joined(one, other, what) {
	const base = await crypto.subtle.importKey("raw", new Uint8Array([...one, ...other]), "HKDF", false, ["deriveBits"]);
	const info = new TextEncoder().encode(what);
	const bits = await crypto.subtle.deriveBits({
		name: "HKDF",
		hash: "SHA-256",
		salt: /* @__PURE__ */ new Uint8Array(0),
		info
	}, base, 256);
	return new Uint8Array(bits);
}
async function sha256(bytes) {
	return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
}
async function shareKey(share) {
	return crypto.subtle.importKey("raw", share, "AES-GCM", false, ["encrypt", "decrypt"]);
}
async function shareWay(way, share) {
	if (!share || way.kind === "device" || way.kind === "system") return way;
	const iv = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(12));
	const data = await crypto.subtle.encrypt({
		name: "AES-GCM",
		iv,
		...bound(SHARE_PLACE)
	}, await shareKey(share), way.wrap.data);
	return {
		...way,
		wrap: {
			iv: way.wrap.iv,
			data
		},
		shared: iv
	};
}
async function unshareWay(way, share) {
	if (way.kind === "device" || way.kind === "system" || !way.shared) return way;
	if (!share) throw new Error("The home's share is needed.");
	const data = await crypto.subtle.decrypt({
		name: "AES-GCM",
		iv: way.shared,
		...bound(SHARE_PLACE)
	}, await shareKey(share), way.wrap.data);
	const plain = {
		...way,
		wrap: {
			iv: way.wrap.iv,
			data
		}
	};
	delete plain.shared;
	return plain;
}
async function wrapUnder(kek, key) {
	const iv = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(12));
	return {
		iv,
		data: await crypto.subtle.wrapKey("raw", key, kek, {
			name: "AES-GCM",
			iv,
			...bound(WRAP_PLACE)
		})
	};
}
async function unwrapUnder(kek, wrap, extractable = false) {
	return crypto.subtle.unwrapKey("raw", wrap.data, kek, {
		name: "AES-GCM",
		iv: wrap.iv,
		...bound(WRAP_PLACE)
	}, {
		name: "AES-GCM",
		length: 256
	}, extractable, ["encrypt", "decrypt"]);
}
async function authsOf(news) {
	const auths = {};
	for (const { secret, way } of news) auths[way.kind] = await authOf(secret);
	return auths;
}
async function wrapEach(news, key) {
	const ways = [];
	for (const { secret, way } of news) ways.push({
		...way,
		wrap: await wrapUnder(await kekOf(secret), key)
	});
	return ways.sort((a, b) => (a.kind === "passkey" ? -1 : 0) - (b.kind === "passkey" ? -1 : 0));
}
function sameWays(a, b) {
	return a.length === b.length && a.every((w, i) => sameBytes(w.wrap.iv, b[i].wrap.iv));
}
function randomId() {
	const bytes = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(16));
	return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
const OPEN_AGAIN_MS = 5e3;
const OPEN_MS = 2e4;
const DELETE_MS = 1e4;
const CLOSED_WAIT_MS = 500;
var Connection = class Connection {
	name;
	now;
	over = false;
	opening = null;
	constructor(name, now) {
		this.name = name;
		this.now = now;
		this.hold(now);
	}
	static open(name, make) {
		return new Promise((resolve, reject) => {
			const opening = indexedDB.open(name, 1);
			let given = false;
			const late = setTimeout(() => {
				given = true;
				reject(new StorageStuck());
			}, OPEN_MS);
			opening.onupgradeneeded = () => make(opening.result);
			opening.onsuccess = () => {
				clearTimeout(late);
				if (given) opening.result.close();
				else resolve(new Connection(name, opening.result));
			};
			opening.onerror = () => {
				clearTimeout(late);
				reject(opening.error);
			};
		});
	}
	async begin(stores, mode, run, durability) {
		return run(this.started(this.now, stores, mode, durability) ?? this.started(await this.again(), stores, mode, durability, true));
	}
	close() {
		this.over = true;
		this.now?.close();
	}
	has(...names) {
		return names.every((name) => this.now?.objectStoreNames.contains(name));
	}
	started(db, stores, mode, durability, last = false) {
		try {
			return db && db.transaction(stores ?? [...db.objectStoreNames], mode, durability && { durability });
		} catch (error) {
			if (this.over || !(error instanceof DOMException && error.name === "InvalidStateError")) throw error;
			if (this.now === db) this.now = null;
			if (last) throw new StorageClosed();
			return null;
		}
	}
	hold(db) {
		this.now = db;
		db.onversionchange = () => this.close();
		db.onclose = () => {
			if (this.now !== db) return;
			this.now = null;
			this.lost();
		};
	}
	onClosed = () => {};
	async lost() {
		await new Promise((resolve) => setTimeout(resolve, CLOSED_WAIT_MS));
		if (this.over || this.now) return;
		await this.again().catch((error) => {
			if (!this.over) this.onClosed(error);
		});
	}
	again() {
		if (this.over) return Promise.reject(new StorageClosed());
		this.opening ??= new Promise((resolve, reject) => {
			const opening = indexedDB.open(this.name, 1);
			let gone = false;
			opening.onupgradeneeded = () => {
				gone = true;
				opening.transaction.abort();
			};
			opening.onsuccess = () => {
				if (this.over) {
					opening.result.close();
					return reject(new StorageClosed());
				}
				this.hold(opening.result);
				resolve(opening.result);
			};
			opening.onerror = () => {
				console.warn(`moose: ${this.name} doesn't open again:`, opening.error);
				reject(isFull(opening.error) ? opening.error : new StorageClosed(gone));
			};
		}).finally(() => {
			this.opening = null;
		});
		this.opening.catch(() => void 0);
		const opening = this.opening;
		return new Promise((resolve, reject) => {
			const late = setTimeout(() => reject(new StorageClosed()), OPEN_AGAIN_MS);
			opening.then(resolve, reject).finally(() => clearTimeout(late));
		});
	}
};
function dropDatabase(name) {
	return new Promise((resolve, reject) => {
		const deleting = indexedDB.deleteDatabase(name);
		const late = setTimeout(() => reject(new StorageStuck("What is stored on this device isn't deleted yet, as the app is open elsewhere. Close the app everywhere else on this device, then try again.")), DELETE_MS);
		deleting.onsuccess = () => {
			clearTimeout(late);
			resolve();
		};
		deleting.onerror = () => {
			clearTimeout(late);
			reject(deleting.error);
		};
	});
}
async function everyOne(jobs) {
	const failed = (await Promise.allSettled(jobs)).find((job) => job.status === "rejected");
	if (failed) throw failed.reason;
}
function call(db, mode, run) {
	return db.begin(STORE, mode, (tx) => new Promise((resolve, reject) => {
		const request = run(tx.objectStore(STORE));
		tx.oncomplete = () => resolve(request.result);
		tx.onabort = () => reject(tx.error ?? new StorageClosed());
	}));
}
const ACCOUNT = ["account", "account@2"];
const QUEUED = {
	account: "account-queued",
	"account@2": "account@2-queued"
};
const SIGNING_IN = ["signing-in", "signing-in@2"];
const DESK = ["desk", "desk@2"];
const ASKING = ["asking", "asking@2"];
const DRAFTS = ["drafts", "drafts@2"];
const UNKEPT = ["unkept", "unkept@2"];
const SINCE = "+";
const since = (name) => IDBKeyRange.bound(`${name}${SINCE}`, `${name}${SINCE}\uffff`);
const handedAgain = (parts) => {
	const all = parts.flatMap((part) => part.value);
	return [...all.filter((each) => "keep" in each), ...all.filter((each) => !("keep" in each))];
};
const ASIDE = "unopened";
const ASIDE_TOLD = `${ASIDE}/told`;
const EPOCH = "epoch";
const SIGN_IN = "signIn";
const SIGNED_OUT = "signedOut";
const TRACES = "traces";
const TRACES_WIPED = 2;
const FILLER = "traces/filler";
const FILLER_OWN = IDBKeyRange.bound(`${FILLER}/`, `${FILLER}/\uffff`);
const FILLER_ROUNDS = 20;
const FILLER_RECORDS = 84;
const FILLER_BYTES = 6e4;
async function deviceMark(account) {
	if (typeof account?.identity !== "string") return null;
	try {
		const { deviceSeed } = JSON.parse(account.identity);
		if (!deviceSeed) return null;
		const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`moose signed out ${deviceSeed}`)));
		return Array.from(digest.subarray(0, 16), (b) => b.toString(16).padStart(2, "0")).join("");
	} catch {
		return null;
	}
}
const FORGETTING = "forgetting";
const FORGETTING_LOCK = "moose-forgetting";
const FORGET_WAIT_MS = 5e3;
const RESCUE = "rescue";
const RESCUED = "rescued/";
const RESCUED_ALL = IDBKeyRange.bound(RESCUED, `${RESCUED}\uffff`);
const REPAIR_LOCK = "moose-history-repair";
const REPAIR_WAIT_MS = 5e3;
const RESCUE_READ_MS = 2e4;
const SHUT_AGAIN_MS = 1e3;
const ROOM_TRIED = 1e6;
const OPEN_ELSEWHERE = "Moose is open elsewhere on this device. Close it there, then try again. Nothing was deleted.";
const NO_ROOM_TO_SAVE = "There isn't enough free space on this device to save what can still be read. Free some space, then try again. Nothing was deleted.";
const DRAFTS_LOCK = "moose-drafts";
var Store = class Store {
	db;
	key;
	lock;
	epoch;
	signIn;
	turn = Promise.resolve();
	saved = null;
	constructor(db, key, lock, epoch, signIn) {
		this.db = db;
		this.key = key;
		this.lock = lock;
		this.epoch = epoch;
		this.signIn = signIn;
	}
	history = null;
	held = null;
	handed = [];
	writingHanded = null;
	handing = null;
	parts = [];
	besideWeight = 0;
	partsOverflowed = false;
	carrying = null;
	room = () => Promise.resolve(null);
	onAside = () => {};
	onPuttingBack = () => {};
	device = null;
	static async open() {
		const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
		const store = await Store.openedIn(db);
		db.onClosed = (error) => store.onClosed(error);
		return store;
	}
	static async openedIn(db) {
		const fresh = await crypto.subtle.generateKey({
			name: "AES-GCM",
			length: 256
		}, false, ["encrypt", "decrypt"]);
		const read = async (s, make) => {
			const [epoch, signIn, lock, key, accounts] = await Promise.all([
				request(s.get(EPOCH)),
				request(s.get(SIGN_IN)),
				request(s.get("lock")),
				request(s.get("key")),
				request(s.count(IDBKeyRange.bound(...ACCOUNT)))
			]);
			const made = make && signIn === void 0 && accounts > 0 ? randomId() : void 0;
			if (made) s.put(made, SIGN_IN);
			if (make && !lock && !key) s.put(fresh, "key");
			return {
				epoch,
				signIn: signIn ?? made,
				lock: lock ?? null,
				key: key ?? (make ? fresh : void 0)
			};
		};
		const { epoch, signIn, lock, key } = await inKv(db, (s) => read(s, true)).catch(async (error) => {
			const kept = await transaction(db, "readonly", (tx) => read(tx.objectStore(STORE), false));
			if (!kept.lock && !kept.key) throw error;
			return kept;
		});
		if (lock) {
			const device = lock.ways.find((w) => w.kind === "device");
			return new Store(db, device ? await unwrapUnder(device.key, device.wrap) : null, lock, epoch, signIn);
		}
		return new Store(db, key, null, epoch, signIn);
	}
	async erase() {
		await inKv(this.db, async (s) => {
			await this.checkOwn(s);
			s.clear();
		});
		await Store.erase();
	}
	static async erase() {
		await everyOne([
			History.erase(),
			dropDatabase(DB),
			forgetPushNames()
		]);
	}
	onClosed = () => {};
	neverHeld() {
		return this.signIn === void 0;
	}
	static async holds() {
		const count = (name, store, key) => new Promise((resolve, reject) => {
			const opening = indexedDB.open(name);
			opening.onupgradeneeded = () => opening.transaction.abort();
			opening.onerror = () => reject(opening.error);
			opening.onsuccess = () => {
				const db = opening.result;
				const counting = db.transaction(store).objectStore(store).count(key);
				counting.onsuccess = () => resolve(counting.result);
				counting.onerror = () => reject(counting.error);
				db.close();
			};
		});
		const all = Promise.all([count(DB, STORE, IDBKeyRange.bound("account", "account@2")), count(HISTORY_DB, MESSAGES)]);
		const late = new Promise((resolve) => setTimeout(resolve, FORGET_WAIT_MS, [0]));
		return (await Promise.race([all, late]).catch(() => [0])).every((n) => n > 0);
	}
	locked() {
		if (this.key || !this.lock) return null;
		const info = this.lock.server ? { remote: true } : {};
		if (this.lock.system) info.kept = true;
		for (const way of this.lock.ways) {
			if (way.kind === "pin") info.pin = { digits: way.digits };
			if (way.kind === "passkey") info.passkey = {
				credentialId: way.credentialId,
				salt: way.salt
			};
			if (way.kind === "system-pin") info.pin = { digits: true };
			if (way.kind === "finger") info.finger = { sealed: way.sealed };
			if (way.kind === "system") info.system = true;
			if (way.kind === "account") info.account = true;
		}
		return info;
	}
	isLockSet() {
		return this.lock !== null;
	}
	hasPin() {
		return this.typedWay() !== null;
	}
	idle() {
		return this.lock?.idle === void 0 ? 60 : this.lock.idle;
	}
	async setIdle(minutes) {
		const lock = this.lock;
		if (!lock) return;
		this.lock = await this.changeLock(lock, (stored) => ({
			...stored,
			idle: minutes
		}));
	}
	way(kind) {
		return this.lock?.ways.find((w) => w.kind === kind) ?? null;
	}
	typedWay() {
		return this.way("pin") ?? this.way("system-pin");
	}
	passkeyWay() {
		return this.way("passkey");
	}
	system() {
		return this.lock?.system ?? null;
	}
	isKept() {
		return !!this.lock?.system;
	}
	async unlock(proof, history, remote) {
		if (!this.lock) throw new Error("This device has no lock to open.");
		const opened = await this.openWith(proof, false, remote);
		if (!opened) throw new Error("This device has no such way to open.");
		const unfinished = this.isUnfinished();
		await this.finish(opened.key, history, true);
		const rekeyed = unfinished && !this.isUnfinished();
		this.key = opened.key;
		const id = this.lock.server?.id;
		const seen = id ? (await this.read([AUTHS]).catch((error) => {
			console.error("moose: the lock's kept proofs didn't open; wrong tries told again:", error);
			return null;
		}))?.seen ?? null : null;
		const before = seen && seen.id === id ? seen.failures : 0;
		await this.noteAuths({ [proof.kind]: await authOf(proof.secret) }, id ? {
			id,
			failures: opened.failures
		} : void 0).catch((error) => console.error("moose: couldn't note the lock's proof; kept as it was:", error));
		return {
			rekeyed,
			failures: Math.max(0, opened.failures - before),
			total: opened.failures
		};
	}
	async openWith(proof, extractable, remote) {
		const way = this.way(proof.kind);
		if (!way) return null;
		const wrong = way.kind === "passkey" ? "That passkey doesn't open this device's lock." : way.kind === "account" ? "That account doesn't open this device." : way.kind === "system" ? "The system's key store doesn't open this device." : way.kind === "finger" ? "Your finger or face doesn't open this device." : way.kind === "system-pin" || way.digits ? "That PIN isn't right." : "That password isn't right.";
		let share = null;
		let failures = 0;
		if (this.lock?.server && way.kind !== "system" && way.shared) {
			if (!remote) throw new Error("This lock needs its home server.");
			try {
				({share, failures} = await remote.open(this.lock.server.id, await authOf(proof.secret)));
			} catch (error) {
				if (!(error instanceof RemoteWrong)) throw error;
				const left = error.triesLeft;
				if (left === 0) throw new LockGone();
				throw new WrongUnlock(left !== null && left <= 5 ? `${wrong} ${left} ${left === 1 ? "try" : "tries"} left.` : wrong);
			}
		}
		try {
			const plain = await unshareWay(way, share);
			return {
				key: await unwrapUnder(await kekOf(proof.secret), plain.wrap, extractable),
				share,
				failures
			};
		} catch {
			throw new WrongUnlock(wrong);
		}
	}
	async noteAuths(auths, seen) {
		const kept = await this.read([AUTHS]) ?? {};
		const next = {
			...kept,
			...seen ? { seen } : {}
		};
		for (const kind of SALTED) {
			const auth = auths[kind];
			const way = this.way(kind);
			if (auth && way) next[kind] = {
				salt: Array.from(way.salt),
				auth: Array.from(auth)
			};
		}
		if (JSON.stringify(next) !== JSON.stringify(kept)) await this.write(() => AUTHS, next);
	}
	async lockWith(news, history, remote, system) {
		if (this.lock || !this.key) throw new Error("This device is already locked.");
		const took = await this.room();
		const fresh = await crypto.subtle.generateKey({
			name: "AES-GCM",
			length: 256
		}, true, ["encrypt", "decrypt"]);
		const auths = await authsOf(news);
		let ways = await wrapEach(news, fresh);
		const lock = {
			v: 1,
			generation: randomId(),
			ways,
			rekeying: this.key,
			...system ? { system } : {},
			...took === null ? {} : { took }
		};
		if (remote) {
			const share = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(32));
			const id = randomId();
			await remote.put(id, share, Object.values(auths), null);
			ways = await Promise.all(ways.map((w) => shareWay(w, share)));
			lock.ways = ways;
			lock.server = { id };
		}
		const key = await crypto.subtle.importKey("raw", await crypto.subtle.exportKey("raw", fresh), "AES-GCM", false, ["encrypt", "decrypt"]);
		await this.exclusive(async () => {
			await this.guarded(null, (s) => {
				s.delete(AUTHS);
				s.delete(RECOVERY);
				if (system) s.delete(TRIAL);
				return s.put(lock, "lock");
			}, "strict");
			this.lock = lock;
			this.key = key;
		});
		await this.noteAuths(auths);
		await this.keepKeys(news);
		await this.rekey(key, history);
	}
	async keepKeys(news) {
		for (const { secret, way } of news) if (way.kind === "account") await this.keepDeviceKey({
			item: way.item,
			secret
		});
	}
	async startKeeping(news, system, history, remote, current = null, home = null) {
		if (this.lock) await this.renewWith(news, system, history, remote, current, home);
		else await this.lockWith(news, history, remote, system);
	}
	async renewWith(news, system, history, remote, current, home) {
		if (!this.key) throw new Error("This device is locked.");
		await this.finish(this.key, history);
		const lock = this.lock;
		if (!lock.ways.some((w) => w.kind === "device")) {
			if (!current) throw new WrongUnlock("Enter your current PIN or use your passkey.");
			await this.check(current, home);
		}
		const took = await this.room();
		const fresh = await crypto.subtle.generateKey({
			name: "AES-GCM",
			length: 256
		}, true, ["encrypt", "decrypt"]);
		const key = await crypto.subtle.importKey("raw", await crypto.subtle.exportKey("raw", fresh), "AES-GCM", false, ["encrypt", "decrypt"]);
		const auths = await authsOf(news);
		let ways = await wrapEach(news, fresh);
		let server;
		if (remote) {
			const share = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(32));
			server = { id: randomId() };
			await remote.put(server.id, share, Object.values(auths), lock.server?.id ?? null);
			ways = await Promise.all(ways.map((w) => shareWay(w, share)));
		}
		await this.exclusive(async () => {
			this.lock = await this.replaceLock(lock, (stored, s) => {
				const next = {
					...stored,
					generation: randomId(),
					ways,
					system,
					renewing: this.key
				};
				if (server) next.server = server;
				else delete next.server;
				if (took === null) delete next.took;
				else next.took = took;
				if (stored.server) next.stale = [...stored.stale ?? [], stored.server.id];
				for (const name of [
					AUTHS,
					RECOVERY,
					TRIAL
				]) s.delete(name);
				return next;
			});
			this.key = key;
		});
		await this.noteAuths(auths);
		await this.keepKeys(news);
		await this.renew(key, history);
		if (home) await this.dropStale(home);
	}
	async deviceKey() {
		const kept = await this.read([RECOVERY]);
		return kept && {
			item: kept.item,
			secret: new Uint8Array(kept.secret)
		};
	}
	async keepDeviceKey(key) {
		await this.write(() => RECOVERY, {
			item: key.item,
			secret: Array.from(key.secret)
		});
	}
	async recoveryCopies() {
		return await call(this.db, "readonly", (s) => s.get(RECOVERY_COPY)) ?? null;
	}
	async keepRecoveryCopies(copies) {
		await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => copies ? s.put(copies, RECOVERY_COPY) : s.delete(RECOVERY_COPY)));
	}
	async trial() {
		return await call(this.db, "readonly", (s) => s.get(TRIAL)) ?? null;
	}
	async setTrial(trial) {
		await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => trial ? s.put(trial, TRIAL) : s.delete(TRIAL)));
	}
	async changeSystem(change) {
		if (!this.lock?.system) return;
		this.lock = await this.changeLock(this.lock, (stored) => stored.system ? {
			...stored,
			system: change(stored.system)
		} : stored);
	}
	async check(proof, remote) {
		if (!await this.openWith(proof, false, remote)) throw new WrongUnlock("This device isn't locked that way.");
	}
	asksProof() {
		return !this.way("system") && (this.typedWay() !== null || this.passkeyWay() !== null);
	}
	asIs() {
		const kinds = this.lock?.ways.flatMap((w) => w.kind === "device" ? [] : [w.kind]) ?? [];
		return Object.fromEntries(kinds.map((kind) => [kind, "keep"]));
	}
	isRemote() {
		return !!this.lock?.server;
	}
	hasStale() {
		return (this.lock?.stale?.length ?? 0) > 0;
	}
	async relock(current, next, history, remote, home, system) {
		if (!this.lock) {
			const news = [next.passkey, next.pin].filter((n) => !!n && n !== "keep");
			if (news.length > 0) await this.lockWith(news, history, remote);
			return;
		}
		await this.finish(this.key, history);
		const lock = this.lock;
		let key;
		let oldShare = null;
		const device = lock.ways.find((w) => w.kind === "device");
		if (!device) {
			if (!current) throw new WrongUnlock("Enter your current PIN or use your passkey.");
			const opened = await this.openWith(current, true, home);
			if (!opened) throw new WrongUnlock("This device isn't locked that way.");
			key = opened.key;
			oldShare = opened.share;
		} else key = await unwrapUnder(device.key, device.wrap, true);
		const kept = await this.read([AUTHS]);
		const fingers = !next.system && !!(next.pin || next["system-pin"]) ? next.finger === void 0 && this.way("finger") ? "keep" : next.finger : null;
		const changes = {
			...next,
			finger: fingers
		};
		const auths = {};
		if (current) auths[current.kind] = await authOf(current.secret);
		let ways = [];
		for (const kind of [
			"passkey",
			"finger",
			"system",
			"system-pin",
			"pin",
			"account"
		]) {
			const set = changes[kind];
			if (set === "keep") {
				const way = this.way(kind);
				if (!way) throw new Error(`No ${kind} to keep.`);
				ways.push(await unshareWay(way, oldShare));
				if (auths[kind]) continue;
				if (way.kind === "account") {
					const own = await this.deviceKey();
					if (own?.item === way.item) auths.account = await authOf(own.secret);
				} else if (way.kind !== "system") {
					const known = kept?.[way.kind];
					if (keptFor(known, way)) auths[kind] = new Uint8Array(known.auth);
				}
			} else if (set) {
				ways.push(...await wrapEach([set], key));
				auths[kind] = await authOf(set.secret);
			}
		}
		let server;
		if (ways.length === 0) {
			const device = await crypto.subtle.generateKey({
				name: "AES-GCM",
				length: 256
			}, false, ["wrapKey", "unwrapKey"]);
			ways.push({
				kind: "device",
				key: device,
				wrap: await wrapUnder(device, key)
			});
		} else if (remote) {
			const needed = ways.map((w) => w.kind);
			if (needed.some((kind) => !auths[kind])) throw new AuthMissing("Unlock once in each of your ways, then try again.");
			const share = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(32));
			const id = randomId();
			await remote.put(id, share, needed.map((kind) => auths[kind]), lock.server?.id ?? null);
			ways = await Promise.all(ways.map((w) => shareWay(w, share)));
			server = { id };
		}
		const off = ways[0].kind === "device";
		this.lock = await this.changeLock(lock, (stored, s) => {
			const changed = {
				...stored,
				ways
			};
			if (server) changed.server = server;
			else delete changed.server;
			if (stored.server) changed.stale = [...stored.stale ?? [], stored.server.id];
			if (system) changed.system = system;
			if (off || system === null) delete changed.system;
			if (!ways.some((w) => w.kind === "account")) s.delete(RECOVERY);
			return changed;
		});
		await this.noteAuths(auths);
		await this.keepKeys(Object.values(next).filter((n) => !!n && n !== "keep"));
		if (home) await this.dropStale(home);
	}
	async dropStale(home) {
		for (const id of this.lock?.stale ?? []) {
			try {
				await home.remove(id);
			} catch (error) {
				console.error("moose: couldn't delete an old device-lock share at the home; kept to try again:", error);
				continue;
			}
			const lock = this.lock;
			this.lock = await this.changeLock(lock, (stored) => {
				const changed = {
					...stored,
					stale: (stored.stale ?? []).filter((s) => s !== id)
				};
				if (changed.stale.length === 0) delete changed.stale;
				return changed;
			});
		}
	}
	changeLock(lock, change) {
		return this.exclusive(() => this.replaceLock(lock, change));
	}
	async replaceLock(lock, change) {
		let changed = null;
		let moved = false;
		await this.guarded(lock.generation, (s) => {
			const read = s.get("lock");
			read.onsuccess = () => {
				const stored = read.result;
				if (!sameWays(stored.ways, lock.ways)) {
					moved = true;
					s.transaction.abort();
					return;
				}
				changed = change(stored, s);
				s.put(changed, "lock");
			};
			return read;
		}, "strict").catch((error) => {
			throw moved ? new StaleKey() : error;
		});
		return changed;
	}
	isUnfinished() {
		return !!(this.lock?.rekeying || this.lock?.renewing);
	}
	took() {
		return this.lock?.took;
	}
	async finish(key, history, opening = false) {
		if (this.lock?.rekeying) await this.rekey(key, history, opening);
		if (this.lock?.renewing) await this.renew(key, history, opening);
	}
	async renew(key, history, opening = false) {
		const lock = this.lock;
		const old = lock.renewing;
		for (const [, name] of [
			ACCOUNT,
			SIGNING_IN,
			ASKING,
			DESK,
			DRAFTS
		]) await this.exclusive(() => this.sealAgain(name, key, old));
		if (!await this.adopted(key, old, history, opening)) return;
		this.lock = await this.changeLock(lock, (stored, s) => {
			s.put({
				left: TRACES_WIPED,
				generation: stored.generation
			}, TRACES);
			const done = { ...stored };
			delete done.renewing;
			delete done.took;
			return done;
		});
	}
	async adopted(key, old, history, opening) {
		const { generation, took } = this.lock;
		try {
			if (took !== void 0) await this.room(took);
			const drops = took === void 0;
			if (history instanceof History) await history.adopt(key, generation, old, drops);
			else if (history) {
				await this.finishRepair(key);
				await History.adoptAll(key, generation, this.signIn, old, drops);
			}
			return true;
		} catch (error) {
			if (!opening || error instanceof StaleKey) throw error;
			console.warn("moose: kept messages wait to be sealed again:", error);
			return false;
		}
	}
	async sealAgain(name, key, old) {
		const isAccount = name === ACCOUNT[1];
		const beside = QUEUED[ACCOUNT[1]];
		const [sealed, queued, unkept] = await this.peek([
			name,
			beside,
			UNKEPT[1]
		]);
		if (!sealed || await unseal(key, sealed).then(() => true, () => false)) return;
		const value = await unseal(old, sealed).catch((error) => {
			if (isAccount) throw error;
			console.error(`moose: ${name} didn't open while re-keying; set aside:`, error);
		});
		const again = value === void 0 ? null : await seal(key, value);
		let texts = null;
		let waiting = null;
		const lost = [];
		let size = 0;
		if (isAccount && again) {
			const either = (at, record) => record && openEither(key, old, record).catch(() => void lost.push([at, record]));
			const kept = await either(beside, queued);
			if (kept && kept.after === mark(sealed)) texts = await seal(key, {
				...kept,
				after: mark(again)
			});
			const rest = await either(UNKEPT[1], unkept);
			const parts = await this.handedParts(UNKEPT[1], key, old);
			const moving = [...rest && unkept.of === mark(sealed) ? rest : [], ...handedAgain(parts.filter((part) => part.of === mark(sealed)))];
			if (moving.length > 0) waiting = {
				...await seal(key, moving),
				of: mark(again)
			};
			size = moving.reduce((sum, each) => sum + weight(each), 0);
		}
		let done = false;
		await this.guarded(this.lock.generation, (s) => {
			const now = s.get(name);
			now.onsuccess = () => {
				if (!now.result || mark(now.result) !== mark(sealed)) return;
				done = true;
				if (again) s.put(again, name);
				else {
					s.put(sealed, aside(name, sealed));
					s.delete(name);
				}
				if (!isAccount) return;
				for (const [at, record] of lost) s.put(record, aside(at, record));
				if (texts) s.put(texts, beside);
				else s.delete(beside);
				if (waiting) s.put(waiting, UNKEPT[1]);
				else s.delete(UNKEPT[1]);
				s.delete(since(UNKEPT[1]));
			};
			return now;
		}, "strict");
		if (!done || !isAccount || !again) return;
		if (this.saved === mark(sealed)) this.saved = mark(again);
		if (this.carrying === mark(sealed)) this.carrying = waiting && mark(again);
		this.parts = [];
		this.besideWeight = size;
	}
	async rekey(key, history, opening = false) {
		const lock = this.lock;
		const old = lock.rekeying;
		const queued = await call(this.db, "readonly", (s) => s.get(QUEUED.account));
		const beside = queued && await unseal(old, queued).catch(() => null);
		const unkept = await call(this.db, "readonly", (s) => s.get(UNKEPT[0]));
		const rest = unkept && await unseal(old, unkept).catch(() => null);
		const parts = await this.handedParts(UNKEPT[0], old);
		for (const [before, after] of [
			ACCOUNT,
			SIGNING_IN,
			ASKING,
			DESK,
			DRAFTS
		]) {
			const sealed = await call(this.db, "readonly", (s) => s.get(before));
			if (sealed) {
				const value = await unseal(old, sealed).catch(async (error) => {
					const newer = await call(this.db, "readonly", (s) => s.get(after));
					if (before === "account" && !newer) throw error;
					console.error(`moose: ${before} didn't open while re-keying; set aside:`, error);
				});
				const again = value === void 0 ? null : await seal(key, value);
				const texts = again && before === "account" && beside?.after === mark(sealed) ? await seal(key, {
					...beside,
					after: mark(again)
				}) : null;
				const moving = [...rest && unkept?.of === mark(sealed) ? rest : [], ...handedAgain(parts.filter((part) => part.of === mark(sealed)))];
				const waiting = again && before === "account" && moving.length > 0 ? {
					...await seal(key, moving),
					of: mark(again)
				} : null;
				await this.guarded(lock.generation, (s) => {
					const now = s.get(before);
					const kept = s.get(after);
					kept.onsuccess = () => {
						if (!now.result || mark(now.result) !== mark(sealed)) return;
						if (!again) s.put(sealed, aside(before, sealed));
						else if (kept.result === void 0) {
							s.put(again, after);
							if (texts) s.put(texts, QUEUED["account@2"]);
							if (waiting) s.put(waiting, UNKEPT[1]);
						}
						s.delete(before);
						if (before !== "account") return;
						if (queued && beside === null) s.put(queued, aside(QUEUED.account, queued));
						s.delete(QUEUED.account);
						if (unkept && rest === null) s.put(unkept, aside(UNKEPT[0], unkept));
						s.delete(UNKEPT[0]);
						s.delete(since(UNKEPT[0]));
					};
					return kept;
				}, "strict");
			}
		}
		if (!await this.adopted(key, old, history, opening)) return;
		this.lock = await this.changeLock(lock, (stored) => {
			const done = { ...stored };
			delete done.rekeying;
			delete done.took;
			return done;
		});
		await this.exclusive(() => this.guarded(lock.generation, (s) => {
			s.put({
				left: TRACES_WIPED,
				generation: lock.generation
			}, TRACES);
			return s.delete("key");
		}));
	}
	async hasTraces() {
		return await this.traces() > 0;
	}
	async traces() {
		if (!this.lock || this.isUnfinished()) return 0;
		const kept = await call(this.db, "readonly", (s) => s.get(TRACES));
		return kept?.generation === this.lock.generation ? kept.left : TRACES_WIPED;
	}
	async dropFiller() {
		await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(FILLER_OWN)));
	}
	async wipeTraces() {
		const left = await this.traces();
		if (left <= 0) return;
		const { generation } = this.lock;
		const write = (run) => this.exclusive(() => this.guarded(generation, run));
		try {
			for (let round = 0; round < FILLER_ROUNDS; round += 1) {
				const filler = Array.from({ length: FILLER_RECORDS }, () => crypto.getRandomValues(new Uint8Array(FILLER_BYTES)));
				await write((s) => filler.map((bytes, i) => s.put(bytes, `${FILLER}/${round}/${i}`)).at(-1));
			}
		} finally {
			await write((s) => s.delete(FILLER_OWN));
		}
		await write((s) => s.put({
			left: left - 1,
			generation
		}, TRACES));
	}
	async load() {
		const account = await this.read(ACCOUNT);
		const device = await deviceMark(account);
		const out = device && await call(this.db, "readonly", (s) => s.get(SIGNED_OUT));
		if (out && out.includes(device)) {
			console.error("moose: the account kept here is one that was signed out: it is deleted");
			await this.dropAccount(device).catch((error) => console.warn("moose: it couldn't be deleted:", error));
			return null;
		}
		this.device = device;
		return account;
	}
	dropAccount(device) {
		return this.exclusive(async () => {
			const name = this.account();
			const [sealed] = await this.peek([name]);
			if (!sealed || await deviceMark(await unseal(this.key, sealed).catch(() => null)) !== device) return;
			await this.guarded(this.lock?.generation ?? null, (s) => {
				const now = s.get(name);
				now.onsuccess = () => {
					if (!now.result || mark(now.result) !== mark(sealed)) return;
					const unkept = UNKEPT[ACCOUNT.indexOf(name)];
					for (const each of [
						name,
						QUEUED[name],
						unkept
					]) s.delete(each);
					s.delete(since(unkept));
				};
				return now;
			});
		});
	}
	async loadQueued() {
		const beside = await this.take([QUEUED.account, QUEUED["account@2"]]);
		if (!beside) return [];
		const saved = await this.exclusive(() => this.peek([this.account()]));
		return saved[0] && beside.value.after === mark(saved[0]) ? beside.value.texts : [];
	}
	async save(saved, texts, by, anew = false) {
		await this.history?.room();
		await this.beside(by, async (written) => {
			const name = this.account();
			const at = ACCOUNT.indexOf(name);
			const unkept = (this.held ?? this.history)?.unwritten() ?? [];
			const [sealed, rest, device] = await Promise.all([
				seal(this.key, saved),
				seal(this.key, unkept),
				deviceMark(saved)
			]);
			this.device = device;
			const queued = texts.length > 0 ? await seal(this.key, {
				after: mark(sealed),
				texts
			}) : null;
			const epoch = anew ? randomId() : this.epoch;
			const signIn = this.signIn ?? randomId();
			await this.guarded(this.lock?.generation ?? null, (s) => {
				if (anew) s.put(epoch, EPOCH);
				if (!this.signIn) s.put(signIn, SIGN_IN);
				if (queued) s.put(queued, QUEUED[name]);
				else s.delete(QUEUED[name]);
				s.put({
					...rest,
					of: mark(sealed)
				}, UNKEPT[at]);
				for (const name of UNKEPT) s.delete(since(name));
				this.besideWeight = unkept.reduce((sum, each) => sum + weight(each), 0);
				this.parts = [];
				this.partsOverflowed = false;
				written(s);
				return s.put(sealed, name);
			}, "strict");
			this.epoch = epoch;
			this.signIn = signIn;
			this.saved = mark(sealed);
			this.carrying = unkept.length > 0 ? this.saved : null;
			if (this.carrying && this.history?.unwritten().length === 0) this.history.follow();
		});
	}
	async carry() {
		await this.exclusive(async () => {
			const of = this.carrying;
			if (!of) return;
			const at = ACCOUNT.indexOf(this.account());
			const unkept = (this.held ?? this.history)?.unwritten() ?? [];
			const rest = await seal(this.key, unkept);
			await this.guarded(this.lock?.generation ?? null, (s) => this.nowSaved(s, (now) => {
				if (now !== of) return;
				s.put({
					...rest,
					of
				}, UNKEPT[at]);
				for (const name of UNKEPT) s.delete(since(name));
				this.besideWeight = unkept.reduce((sum, each) => sum + weight(each), 0);
				this.parts = [];
				this.partsOverflowed = false;
			}), lasting(rest));
			if (unkept.length === 0) this.carrying = null;
		});
	}
	nowSaved(s, then) {
		const name = this.account();
		const beside = s.get(UNKEPT[ACCOUNT.indexOf(name)]);
		beside.onsuccess = () => {
			if (this.saved !== null && beside.result?.of === this.saved) return then(this.saved);
			const account = s.get(name);
			account.onsuccess = () => then(account.result ? mark(account.result) : null);
		};
		return beside;
	}
	hand(all) {
		this.handed.push(...all);
		if (this.writingHanded) return;
		this.writingHanded = Promise.resolve().then(() => this.exclusive(async () => {
			this.writingHanded = null;
			const parts = this.handed.splice(0);
			if (parts.length === 0 || !this.key) return;
			const beside = `${this.account() === ACCOUNT[0] ? UNKEPT[0] : UNKEPT[1]}${SINCE}`;
			const sealed = await seal(this.key, parts);
			await this.guarded(this.lock?.generation ?? null, (s) => this.nowSaved(s, (of) => {
				if (of === null) return;
				const last = s.openKeyCursor(since(beside.slice(0, -1)), "prev");
				last.onsuccess = () => {
					const name = `${beside}${String(last.result ? Number(String(last.result.key).slice(beside.length)) + 1 : 0).padStart(12, "0")}`;
					s.put({
						...sealed,
						of
					}, name);
					this.carrying ??= of;
					this.parts.push({
						name,
						weight: parts.reduce((sum, each) => sum + weight(each), 0)
					});
					let size = this.parts.reduce((sum, part) => sum + part.weight, this.besideWeight);
					let gone = 0;
					while (size > UNWRITTEN_MAX && this.parts.length > 1) {
						const oldest = this.parts.shift();
						s.delete(oldest.name);
						size -= oldest.weight;
						gone += 1;
					}
					if (gone > 0 && !this.partsOverflowed) {
						this.partsOverflowed = true;
						console.error(`moose: messages received wait beside the account past ${UNWRITTEN_MAX} characters with no save of it; the oldest ${gone} parts went, and more go until it is saved`);
					}
				};
			}));
		}).catch((error) => {
			if (!(error instanceof StaleKey)) console.error("moose: messages just received weren't written beside the account:", error);
		}));
		const writing = this.writingHanded;
		this.handing = writing;
		writing.then(() => {
			if (this.handing === writing) this.handing = null;
		});
	}
	onDisk() {
		return this.handing;
	}
	saveQueued(texts, by) {
		return this.beside(by, async (put) => {
			const name = this.account();
			const after = this.saved;
			if (after === null) return false;
			const queued = await seal(this.key, {
				after,
				texts
			});
			let written = false;
			await this.guarded(this.lock?.generation ?? null, (s) => {
				return this.nowSaved(s, (now) => {
					if (now !== after) return;
					written = true;
					s.put(queued, QUEUED[name]);
					put(s);
				});
			}, put.lasting ?? lasting(queued));
			return written;
		});
	}
	account() {
		return this.lock ? ACCOUNT[1] : ACCOUNT[0];
	}
	beside(by, job) {
		if (!by) return this.exclusive(() => job(() => void 0));
		return this.changing(by.of, by.changes, (written) => this.exclusive(async () => {
			const at = this.lock ? 1 : 0;
			const sealed = written && await seal(this.key, written);
			const put = (s) => {
				if (sealed) s.put(sealed, DRAFTS[at]);
				else for (const name of DRAFTS) s.delete(name);
			};
			return job(Object.assign(put, { lasting: lasting(sealed || null) }));
		}));
	}
	async forget() {
		const next = randomId();
		await inKv(this.db, async (s) => {
			await this.checkOwn(s);
			for (const name of [
				...ACCOUNT,
				...Object.values(QUEUED),
				...SIGNING_IN,
				...ASKING,
				...DESK,
				...DRAFTS,
				...UNKEPT,
				"lock",
				AUTHS,
				RECOVERY,
				RECOVERY_COPY,
				TRIAL,
				TRACES
			]) s.delete(name);
			for (const name of UNKEPT) s.delete(since(name));
			s.delete(FILLER_OWN);
			s.delete(RESCUE);
			s.delete(RESCUED_ALL);
			s.delete(IDBKeyRange.bound(`${ASIDE}/`, `${ASIDE}/\uffff`));
			if (this.device) {
				const out = await request(s.get(SIGNED_OUT)) ?? [];
				s.put([...out.filter((each) => each !== this.device), this.device].slice(-16), SIGNED_OUT);
			}
			s.put(next, SIGN_IN);
			s.put(true, FORGETTING);
		});
		this.signIn = next;
		this.device = null;
		this.lock = null;
		this.history?.end();
		this.history = null;
		this.held = null;
		this.carrying = null;
		await this.finishForgetting().catch((error) => {
			console.error("moose: the messages kept aren't deleted yet; the next start goes on with it:", error);
		});
		await forgetPushNames().catch((error) => {
			console.error("moose: the names push notifications show weren't deleted:", error);
		});
	}
	finishForgetting() {
		return navigator.locks.request(FORGETTING_LOCK, () => this.eraseForgotten());
	}
	async eraseForgotten() {
		if (!await call(this.db, "readonly", (s) => s.get(FORGETTING))) return;
		await inTime(History.erase());
		await this.forgotten();
	}
	forgotten() {
		return this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(FORGETTING)));
	}
	async begin() {
		const signIn = randomId();
		await this.exclusive(async () => {
			await this.guarded(this.lock?.generation ?? null, (s) => {
				s.put(signIn, SIGN_IN);
				return s.put(true, FORGETTING);
			});
			this.signIn = signIn;
		});
	}
	newHistory(open) {
		return navigator.locks.request(FORGETTING_LOCK, () => this.emptied(open));
	}
	async emptied(open) {
		await this.begin();
		try {
			if (!this.history) throw new Error("The kept messages aren't open.");
			await inTime(this.history.clear(this.signIn));
			await this.forgotten();
			return this.history;
		} catch (error) {
			if (error instanceof StaleKey) throw error;
			console.error("moose: couldn't empty the kept messages; deleting them whole:", error);
		}
		this.history?.end();
		this.history = null;
		try {
			await this.eraseForgotten();
			return await inTime(open());
		} catch (error) {
			if (error instanceof StaleKey) throw error;
			console.error("moose: couldn't delete the kept messages; going on without any:", error);
			return null;
		}
	}
	async untold() {
		const kept = (names) => Promise.all(names.map((name) => call(this.db, "readonly", (s) => s.getAllKeys(IDBKeyRange.bound(`${ASIDE}/${name}/`, `${ASIDE}/${name}/\uffff`)))));
		const told = await call(this.db, "readonly", (s) => s.get(ASIDE_TOLD)) ?? [];
		return (await kept([...DRAFTS, ...Object.values(QUEUED)])).flat().map(String).filter((name) => !told.includes(name));
	}
	async tell(names) {
		await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => {
			const told = s.get(ASIDE_TOLD);
			told.onsuccess = () => s.put([...told.result ?? [], ...names], ASIDE_TOLD);
			return told;
		}));
	}
	async loadSigningIn() {
		return this.read(SIGNING_IN);
	}
	async saveSigningIn(value) {
		await this.put(SIGNING_IN, value);
	}
	async loadAsking() {
		return this.read(ASKING);
	}
	async saveAsking(value) {
		await this.put(ASKING, value);
	}
	async put(names, value) {
		const name = () => this.lock ? names[1] : names[0];
		if (value === null) await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name())));
		else await this.write(name, value);
	}
	async loadDesk() {
		return this.read(DESK);
	}
	changeDesk(change) {
		return this.exclusive(async () => {
			const { value } = await this.opened(DESK);
			const sealed = await seal(this.key, change(value?.value ?? null));
			await this.guarded(this.lock?.generation ?? null, (s) => s.put(sealed, this.lock ? DESK[1] : DESK[0]));
		});
	}
	async written(of) {
		const kept = (await this.take(DRAFTS))?.value;
		if (kept?.of !== of) return {
			drafts: {},
			unsent: {},
			gone: {},
			waits: {}
		};
		return {
			drafts: kept.drafts ?? {},
			unsent: kept.unsent ?? {},
			gone: kept.gone ?? {},
			waits: kept.waits ?? {}
		};
	}
	async changeWritten(of, changes) {
		await this.changing(of, changes, (written) => written ? this.write(() => DRAFTS[this.lock ? 1 : 0], written) : this.eraseDrafts());
	}
	changeUnsent(of, act) {
		return navigator.locks.request(DRAFTS_LOCK, async () => {
			const kept = (await this.take(DRAFTS))?.value;
			if (kept && kept.of !== of) return null;
			const { drafts = {}, unsent = {}, gone = {}, waits = {} } = kept ?? {};
			const answer = act(unsent, drafts, gone, waits);
			if ([
				drafts,
				unsent,
				gone,
				waits
			].some((by) => Object.keys(by).length > 0)) await this.write(() => DRAFTS[this.lock ? 1 : 0], {
				of,
				drafts,
				unsent,
				gone,
				waits
			});
			else await this.eraseDrafts();
			return answer;
		});
	}
	changing(of, changes, put) {
		return navigator.locks.request(DRAFTS_LOCK, async () => {
			const { drafts, unsent, gone, waits } = await this.written(of);
			const change = (kept, by = {}) => {
				for (const [key, value] of Object.entries(by)) if (value) kept[key] = value;
				else delete kept[key];
				return Object.keys(kept).length;
			};
			return put(change(drafts, changes.drafts) + change(unsent, changes.unsent) + change(gone, changes.gone) + change(waits, changes.waits) > 0 ? {
				of,
				drafts,
				unsent,
				gone,
				waits
			} : null);
		});
	}
	async eraseDrafts() {
		await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => {
			s.delete(DRAFTS[0]);
			return s.delete(DRAFTS[1]);
		}));
	}
	async openHistory(onStale, failing = () => {}, limit = HISTORY_LIMIT) {
		const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
		await this.finishRepair(this.key);
		const own = () => this.exclusive(() => this.peek([]));
		if (older) await own();
		const history = await shared(() => History.open(this.key, this.lock?.generation ?? null, this.signIn, onStale, limit, true, older));
		try {
			await own();
			await history.claim();
		} catch (error) {
			history.close();
			throw error;
		}
		history.failing = failing;
		history.carry = () => this.carry();
		history.handed = (all) => this.hand(all);
		this.history = history;
		history.hand(await this.unkept(), true);
		return history;
	}
	async hold(left) {
		this.held = new Held(left ? await this.unkept() : [], (all) => this.hand(all));
		return this.held;
	}
	holdInstead() {
		this.held = new Held(this.history?.unwritten() ?? [], (all) => this.hand(all));
		this.history?.close();
		this.history = null;
		return this.held;
	}
	async damage(error) {
		if (!saysDamage(error) || !await this.hasRoom()) return null;
		return History.damageIn();
	}
	async hasRoom() {
		const filler = new Uint8Array(ROOM_TRIED);
		for (let at = 0; at < filler.length; at += 65536) crypto.getRandomValues(filler.subarray(at, at + 65536));
		const name = `${FILLER}/room`;
		try {
			await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(filler, name)));
			await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name)));
			return true;
		} catch (error) {
			if (error instanceof StaleKey) throw error;
			return false;
		}
	}
	repairHistory(others) {
		const alone = async () => {
			if (await others()) throw new Error(OPEN_ELSEWHERE);
		};
		return navigator.locks.request(FORGETTING_LOCK, () => navigator.locks.request(REPAIR_LOCK, async () => {
			await alone();
			const begun = await this.rescue();
			const anew = !begun || begun.step === "reading" || begun.step === "back";
			const cut = begun?.cut && begun.signIn === this.signIn ? { cut: true } : {};
			if (anew) {
				await this.dropRescued();
				const damage = await History.damageIn();
				if (!damage) return null;
				if (!await this.hasRoom()) throw new Error(NO_ROOM_TO_SAVE);
				const saved = await this.saveReadable(damage, cut).catch(async (error) => {
					await this.dropRescued().catch(() => void 0);
					throw isFull(error) ? /* @__PURE__ */ new Error(NO_ROOM_TO_SAVE) : error;
				});
				await alone();
				await this.rescueStep({
					step: "read",
					signIn: this.signIn,
					saved,
					...cut
				});
				await History.erase();
			}
			return this.putBack(this.key, anew);
		}));
	}
	async finishRepair(key) {
		const rescue = await this.rescue();
		if (!rescue) return;
		if (rescue.step === "back" && rescue.signIn === this.signIn) {
			this.unlooked = true;
			return;
		}
		await navigator.locks.request(REPAIR_LOCK, { signal: AbortSignal.timeout(REPAIR_WAIT_MS) }, () => this.putBack(key));
	}
	unlooked = false;
	async lookedAt() {
		this.unlooked = false;
		await this.dropRescued();
	}
	rescue() {
		return call(this.db, "readonly", (s) => s.get(RESCUE));
	}
	rescueStep(step) {
		return this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(step, RESCUE), "strict"));
	}
	dropRescued() {
		return this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => {
			s.delete(RESCUED_ALL);
			return s.delete(RESCUE);
		}));
	}
	rescuedParts() {
		return call(this.db, "readonly", (s) => s.getAllKeys(RESCUED_ALL));
	}
	async saveReadable(damage, cut) {
		await this.rescueStep({
			step: "reading",
			signIn: this.signIn,
			saved: 0,
			...cut
		});
		if (damage === "shut") return 0;
		const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
		let parts = 0;
		let rows = 0;
		const write = async (part) => {
			const name = `${RESCUED}${String(parts).padStart(9, "0")}`;
			await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(part, name), "strict"));
			parts += 1;
		};
		await History.readable(async (found) => {
			await write({ rows: found });
			rows += found.length;
		}, (files) => write({ files }).then(() => true, (error) => {
			if (!isFull(error)) throw error;
			return false;
		}));
		let [back, saved] = [0, 0];
		for (const name of await this.rescuedParts()) {
			const part = await call(this.db, "readonly", (s) => s.get(name));
			if (!("rows" in part)) continue;
			back += part.rows.length;
			saved += (await openRows(this.key, part.rows, older)).length;
		}
		if (back !== rows) throw new Error("What was saved of your messages didn't read back. Nothing was deleted. Try again.");
		return saved;
	}
	async putBack(key, erased = false) {
		const rescue = await this.rescue();
		if (!rescue) return 0;
		if (rescue.step === "reading" || rescue.signIn !== this.signIn) {
			await this.dropRescued();
			return 0;
		}
		if (rescue.step === "back") return rescue.saved;
		const cut = !erased || rescue.cut ? { cut: true } : {};
		if (rescue.step === "read") {
			if (!erased && await History.damageIn()) await History.erase();
			await this.rescueStep({
				...rescue,
				...cut,
				step: "deleted"
			});
		}
		const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
		const history = await History.open(key, this.lock?.generation ?? null, this.signIn, () => void 0, HISTORY_LIMIT, false, older);
		try {
			await history.claim();
			const parts = await this.rescuedParts();
			for (const [done, name] of parts.entries()) {
				this.onPuttingBack(done / parts.length);
				await history.putBack(await call(this.db, "readonly", (s) => s.get(name)));
				await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name)));
			}
		} finally {
			history.close();
		}
		if (cut.cut) {
			await this.rescueStep({
				...rescue,
				...cut,
				step: "back"
			});
			this.unlooked = true;
		} else await this.dropRescued();
		return rescue.saved;
	}
	async unkept() {
		const unkept = await this.take(UNKEPT);
		const name = this.account() === ACCOUNT[0] ? UNKEPT[0] : UNKEPT[1];
		const parts = await this.handedParts(name, this.key);
		const [account] = await this.exclusive(() => this.peek([this.account()]));
		if (!account) return [];
		const of = mark(account);
		const beside = unkept && unkept.sealed.of === of ? unkept.value : [];
		const after = parts.filter((part) => part.of === of);
		this.besideWeight = beside.reduce((sum, each) => sum + weight(each), 0);
		this.parts = after.map((part) => ({
			name: part.name,
			weight: part.value.reduce((sum, each) => sum + weight(each), 0)
		}));
		const all = [...beside, ...handedAgain(after)];
		if (all.length > 0) this.carrying = of;
		return all;
	}
	async handedParts(name, key, old = null) {
		const [names, kept] = await this.db.begin(STORE, "readonly", (tx) => new Promise((resolve, reject) => {
			const names = tx.objectStore(STORE).getAllKeys(since(name));
			const kept = tx.objectStore(STORE).getAll(since(name));
			tx.oncomplete = () => resolve([names.result, kept.result]);
			tx.onabort = () => reject(tx.error ?? new StorageClosed());
		}));
		const parts = [];
		for (const [i, sealed] of kept.entries()) try {
			parts.push({
				name: names[i],
				of: sealed.of,
				value: await openEither(key, old, sealed)
			});
		} catch (error) {
			console.error("moose: messages handed to the history don't open:", error);
		}
		return parts;
	}
	async read(names) {
		const { value, failed } = await this.exclusive(() => this.opened(names));
		const lost = failed.find((f) => f.newest);
		if (lost) throw lost.error;
		return value?.value ?? null;
	}
	take(names) {
		return this.exclusive(async () => {
			const { value, failed } = await this.opened(names);
			if (failed.length > 0) {
				await this.guarded(this.lock?.generation ?? null, (s) => {
					for (const { name, sealed, error } of failed) {
						console.error(`moose: ${name} didn't open; set aside:`, error);
						s.put(sealed, aside(name, sealed));
						const now = s.get(name);
						now.onsuccess = () => {
							if (now.result && mark(now.result) === mark(sealed)) s.delete(name);
						};
					}
					return s.count();
				}, lasting(...failed.map((f) => f.sealed)));
				this.onAside();
			}
			return value;
		});
	}
	async opened(names) {
		if (!this.key) throw new Error("This device is locked.");
		const [first, second] = names;
		const places = [[(this.lock && second) ?? first, this.key]];
		if (this.lock && second) places.push([first, this.lock.rekeying]);
		const old = this.lock?.renewing ?? null;
		const kept = await this.peek(places.map(([name]) => name));
		let value = null;
		const failed = [];
		for (const [i, [name, key]] of places.entries()) {
			const sealed = kept[i];
			if (!sealed) continue;
			try {
				if (!key) throw new Error("The key it was sealed under is gone.");
				const opened = await openEither(key, old, sealed);
				value ??= {
					value: opened,
					sealed
				};
			} catch (error) {
				failed.push({
					name,
					sealed,
					error,
					newest: !value && failed.length === 0
				});
			}
		}
		return {
			value,
			failed
		};
	}
	peek(names) {
		const generation = this.lock?.generation ?? null;
		return this.db.begin(STORE, "readonly", (tx) => new Promise((resolve, reject) => {
			const store = tx.objectStore(STORE);
			const lock = store.get("lock");
			const [epoch, signIn] = [store.get(EPOCH), store.get(SIGN_IN)];
			const kept = names.map((name) => store.get(name));
			tx.oncomplete = () => {
				if (!((lock.result?.generation ?? null) === generation && epoch.result === this.epoch && signIn.result === this.signIn)) reject(new StaleKey());
				else resolve(kept.map((k) => k.result));
			};
			tx.onabort = () => reject(tx.error ?? new StorageClosed());
		}));
	}
	write(name, value) {
		return this.exclusive(async () => {
			const sealed = await seal(this.key, value);
			await this.guarded(this.lock?.generation ?? null, (s) => s.put(sealed, name()), lasting(sealed));
		});
	}
	exclusive(job) {
		const done = this.turn.then(job);
		this.turn = done.catch(() => void 0);
		return done;
	}
	async checkOwn(s) {
		const [epoch, signIn] = await Promise.all([request(s.get(EPOCH)), request(s.get(SIGN_IN))]);
		if (epoch !== this.epoch || signIn !== this.signIn) throw new StaleKey();
	}
	guarded(generation, run, durability) {
		return this.db.begin(STORE, "readwrite", (tx) => new Promise((resolve, reject) => {
			const store = tx.objectStore(STORE);
			let stale = false;
			const [epoch, signIn] = [store.get(EPOCH), store.get(SIGN_IN)];
			const lock = store.get("lock");
			lock.onsuccess = () => {
				const own = epoch.result === this.epoch && signIn.result === this.signIn;
				if ((lock.result?.generation ?? null) !== generation || !own) {
					stale = true;
					tx.abort();
				} else run(store);
			};
			tx.oncomplete = () => resolve();
			tx.onabort = () => reject(stale ? new StaleKey() : tx.error ?? new StorageClosed());
		}), durability);
	}
};
function mark(sealed) {
	return sealed.iv.join();
}
function changePushNames(change) {
	return new Promise((resolve, reject) => {
		const open = indexedDB.open(PUSH_DB, 1);
		open.onupgradeneeded = () => open.result.createObjectStore("names", { keyPath: "id" });
		open.onerror = () => reject(open.error);
		open.onsuccess = () => {
			const db = open.result;
			const tx = db.transaction("names", "readwrite");
			change(tx.objectStore("names"));
			tx.oncomplete = () => {
				db.close();
				const channel = new BroadcastChannel(PUSH_DB);
				channel.postMessage("changed");
				channel.close();
				resolve();
			};
			tx.onabort = () => (db.close(), reject(tx.error));
		};
	});
}
async function forgetPushNames() {
	await changePushNames((names) => names.clear());
	await new Promise((resolve, reject) => {
		const deleting = indexedDB.deleteDatabase(PUSH_DB);
		deleting.onsuccess = deleting.onblocked = () => resolve();
		deleting.onerror = () => reject(deleting.error);
	});
}
function shared(open) {
	return navigator.locks.request(REPAIR_LOCK, {
		mode: "shared",
		signal: AbortSignal.timeout(REPAIR_WAIT_MS)
	}, open);
}
function inTime(promise, ms = FORGET_WAIT_MS) {
	return new Promise((resolve, reject) => {
		const timer = setTimeout(() => reject(/* @__PURE__ */ new Error("It takes too long.")), ms);
		promise.then(resolve, reject).finally(() => clearTimeout(timer));
	});
}
function aside(name, sealed) {
	return `${ASIDE}/${name}/${mark(sealed)}`;
}
async function seal(key, value, place) {
	const iv = crypto.getRandomValues(/* @__PURE__ */ new Uint8Array(12));
	return {
		iv,
		data: await crypto.subtle.encrypt({
			name: "AES-GCM",
			iv,
			...bound(place)
		}, key, new TextEncoder().encode(JSON.stringify(value)))
	};
}
async function unseal(key, sealed, place) {
	const plain = await crypto.subtle.decrypt({
		name: "AES-GCM",
		iv: sealed.iv,
		...bound(place)
	}, key, sealed.data);
	return JSON.parse(new TextDecoder().decode(plain));
}
async function openEither(key, old, sealed, place) {
	return unseal(key, sealed, place).catch((error) => {
		if (!old) throw error;
		return unseal(old, sealed, place);
	});
}
function bound(place) {
	return place === void 0 ? {} : { additionalData: new TextEncoder().encode(JSON.stringify(place)) };
}
function edits(edit, target) {
	return !target.edit && !target.reaction && !target.deleted && editsMessage(edit, target) && (target.shown?.by ?? 0) <= edit.id;
}
const removes = (each) => "drop" in each ? each.drop : each.empty;
const UNWRITTEN_MAX = 4e6;
const ROOM_WAIT_MS = 1e4;
const FAILING = 3;
const weight = (each) => ("keep" in each ? JSON.stringify(each.keep).length : 0) + 200;
const KEEP_AGAIN_MS = [2e3, 6e4];
var Held = class {
	handed;
	all = [];
	size = 0;
	constructor(left, handed = () => {}) {
		this.handed = handed;
		for (const each of left) this.place(each);
	}
	keep(place, message) {
		this.add({
			place,
			keep: message
		});
	}
	drop(place, channel, id) {
		this.dropping({
			place,
			channel,
			drop: id,
			answers: false
		});
	}
	dropAnswered(place, channel, id) {
		this.dropping({
			place,
			channel,
			drop: id,
			answers: true
		});
	}
	forget(where) {
		this.keepOnly((each) => each.place.where !== where);
	}
	empty(place, channel, id, sender, ref, hidden, done) {
		const here = (each) => "keep" in each && each.place.where === place.where && each.place.root === place.root && each.keep.channel === channel;
		const its = this.all.find((each) => here(each) && each.keep.id === id && each.keep.sender === sender && each.keep.ref === ref);
		const naming = (m) => (m.edit?.target ?? m.reaction?.target) === id && m.targetRef === ref;
		if (its) this.all = this.all.map((each) => each === its ? {
			place: its.place,
			keep: emptied(its.keep, hidden)
		} : each);
		this.keepOnly((each) => !here(each) || !naming(each.keep));
		this.add({
			place,
			channel,
			empty: id,
			sender,
			ref,
			hidden
		});
		done(its !== void 0);
	}
	unwritten() {
		return this.all;
	}
	dropping(d) {
		const here = (each) => "keep" in each && each.place.where === d.place.where && each.place.root === d.place.root && each.keep.channel === d.channel;
		const ref = this.all.find((each) => here(each) && each.keep.id === d.drop)?.keep.ref;
		const naming = (m) => d.answers && (m.edit?.target === d.drop || m.reaction?.target === d.drop) && (ref === void 0 || m.targetRef === ref);
		this.keepOnly((each) => !here(each) || each.keep.id !== d.drop && !naming(each.keep));
		this.add(d);
	}
	keepOnly(wanted) {
		this.all = this.all.filter(wanted);
		this.size = this.all.reduce((sum, each) => sum + weight(each), 0);
	}
	add(each) {
		this.place(each);
		this.handed([each]);
	}
	place(each) {
		this.all.push(each);
		this.size += weight(each);
		let gone = 0;
		while (this.size > UNWRITTEN_MAX) {
			this.size -= weight(this.all.shift());
			gone += 1;
		}
		if (gone > 0) console.error(`moose: ${gone} received messages had no room to wait for a history; the oldest went`);
	}
};
const MESSAGES = "messages";
const META = "meta";
const BYTES = "bytes";
const GENERATION = "generation";
const DROPPED = "dropped";
const DUE = "due";
const NAMES = "names";
const ANSWERS = "answers";
const LINKED = "linked";
const TIMED = "timed";
const TIMED_SINCE = Date.UTC(2026, 11, 1) / 1e3;
const TIMED_MOST = 500;
const NOTED = "noted";
const FILE = "file";
const FILES = "files";
const FILES_LIMIT = 1e8;
const FILES_MOST = 1e3;
const FILE_SHOWN_MS = 36e5;
const SWEPT = 100;
const LOOKED = 250;
const SWEEP_TRIES = 3;
function inKv(db, body) {
	return transaction(db, "readwrite", (tx) => body(tx.objectStore(STORE)));
}
function sameBytes(a, b) {
	return a.length === b.length && a.every((x, i) => x === b[i]);
}
function request(r) {
	return new Promise((resolve, reject) => {
		r.onsuccess = () => resolve(r.result);
		r.onerror = () => reject(r.error);
	});
}
function transaction(db, mode, body, durability) {
	return db.begin(null, mode, (tx) => new Promise((resolve, reject) => {
		let result;
		body(tx).then((value) => result = value, (error) => {
			try {
				tx.abort();
			} catch {}
			reject(error);
		});
		tx.oncomplete = () => resolve(result);
		tx.onabort = () => reject(tx.error ?? new StorageClosed());
	}), durability);
}
const lasting = (...records) => records.some((r) => r && r.data.byteLength > OWN_FILE) ? "strict" : void 0;
const OWN_FILE = 32768;
var History = class History {
	db;
	key;
	generation;
	signIn;
	onStale;
	limit;
	index;
	older;
	work = Promise.resolve();
	keeping = null;
	removing = null;
	unkept = /* @__PURE__ */ new Map();
	unindexed = /* @__PURE__ */ new Set();
	searching = /* @__PURE__ */ new Set();
	moved = [];
	failed = [];
	failures = 0;
	again = null;
	ended = false;
	broke = () => {};
	emptying = /* @__PURE__ */ new WeakMap();
	failing = () => {};
	carry = () => Promise.resolve();
	handed = () => {};
	over = () => 0;
	linked = () => {};
	linking = /* @__PURE__ */ new Map();
	linkAgain = /* @__PURE__ */ new Set();
	live = true;
	constructor(db, key, generation, signIn, onStale, limit, index, older) {
		this.db = db;
		this.key = key;
		this.generation = generation;
		this.signIn = signIn;
		this.onStale = onStale;
		this.limit = limit;
		this.index = index;
		this.older = older;
	}
	static async open(key, generation, signIn, onStale, limit = HISTORY_LIMIT, catchUp = true, older = null) {
		const db = await openMessages();
		if (older && generation) await transaction(db, "readwrite", async (tx) => {
			tx.objectStore(META).put(generation, GENERATION);
		});
		const index = new SearchIndex(await openSearch().catch((error) => {
			db.close();
			throw error;
		}), db, key, generation, signIn, older);
		if (catchUp) index.catchUp();
		return new History(db, key, generation, signIn, onStale, limit, index, older);
	}
	static async erase() {
		await everyOne([HISTORY_DB, SEARCH_DB].map(dropDatabase));
	}
	async search(places, query, limit, shows, own = () => []) {
		const over = new Map(places.map((p) => [p, this.over(p)]));
		const handed = new Set(this.unindexed);
		this.searching.add(handed);
		let found;
		try {
			found = await this.index.search(over, query, limit, shows);
		} finally {
			this.searching.delete(handed);
		}
		const waiting = own();
		const fresh = this.handedMatching(handed, over, terms(query), shows);
		const indexed = new Set(found.hits.map((h) => `${h.where}:${h.channel}:${h.id}`));
		const kept = [...fresh.filter((h) => !indexed.has(`${h.where}:${h.channel}:${h.id}`)), ...found.hits];
		kept.sort((a, b) => b.serverTime - a.serverTime || b.id - a.id);
		const hits = [...waiting, ...kept];
		return {
			...found,
			hits: hits.slice(0, limit),
			capped: found.capped || hits.length > limit
		};
	}
	handedMatching(handed, over, wanted, shows) {
		if (wanted.length === 0 || handed.size === 0) return [];
		const places = [...over.keys()];
		const latest = /* @__PURE__ */ new Map();
		for (const each of handed) {
			const place = places.find((p) => p.where === each.place.where && p.root === each.place.root);
			if (!place) continue;
			const channel = "keep" in each ? each.keep.channel : each.channel;
			if (!place.channels.includes(channel)) continue;
			const id = "keep" in each ? each.keep.id : "drop" in each ? each.drop : each.empty;
			latest.set(`${place.where}:${channel}:${id}`, {
				place,
				keep: "keep" in each ? each.keep : null
			});
		}
		return [...latest.values()].flatMap(({ place, keep }) => {
			if (!keep || isDue(keep, over.get(place)) || !matches(wanted, messageWords(keep))) return [];
			const hit = hitOf(place.where, keep);
			return shows(hit, keep) ? [hit] : [];
		});
	}
	async oldest(places) {
		const firsts = await transaction(this.db, "readonly", (tx) => Promise.all(places.flatMap(({ where, root, channels }) => channels.map((channel) => request(tx.objectStore(MESSAGES).openCursor(IDBKeyRange.bound([
			where,
			root,
			channel
		], [
			where,
			root,
			channel,
			[]
		]))).then((at) => (at?.value)?.t ?? 1e400)))));
		const time = Math.min(...firsts, 1e400);
		return time === 1e400 ? null : time;
	}
	adopt(key, generation, previous, drops) {
		return this.run("seal kept messages again", async () => {
			this.key = key;
			this.generation = generation;
			this.older = previous;
			await this.index.join(key, generation, previous);
			await transaction(this.db, "readwrite", async (tx) => {
				await this.checkSignIn(tx);
				tx.objectStore(META).put(generation, GENERATION);
			});
			await this.resealAll(previous, drops);
			this.older = null;
			await this.index.reset(key, generation);
			if (this.live) this.index.catchUp();
		});
	}
	static async adoptAll(key, generation, signIn, previous, drops) {
		const history = await History.open(key, null, signIn, () => void 0, HISTORY_LIMIT, false);
		history.live = false;
		try {
			await history.claim();
			await history.adopt(key, generation, previous, drops);
		} finally {
			history.close();
		}
	}
	close() {
		this.end();
		this.db.close();
		this.index.close();
	}
	idle() {
		return inTime(this.work).catch(() => void 0);
	}
	static async damageIn() {
		let db;
		try {
			db = await openMessages().catch(async (error) => {
				if (!saysDamage(error)) throw error;
				await new Promise((resolve) => setTimeout(resolve, SHUT_AGAIN_MS));
				return openMessages();
			});
		} catch (error) {
			if (!saysDamage(error)) throw error;
			return "shut";
		}
		try {
			if (!db.has(MESSAGES, META)) return "shut";
			if (!(await readOut(db, MESSAGES, null, RESCUE_ROWS, async () => true) && await readOut(db, META, null, RESCUE_NOTES, async () => true))) return "torn";
			await transaction(db, "readwrite", async (tx) => {
				const row = {
					k: [
						"",
						"",
						0,
						0
					],
					t: 0,
					n: 0,
					iv: /* @__PURE__ */ new Uint8Array(12),
					data: new ArrayBuffer(ROW_TRIED)
				};
				await request(tx.objectStore(MESSAGES).put(row));
				await request(tx.objectStore(MESSAGES).delete(row.k));
			});
			return null;
		} catch (error) {
			if (!saysDamage(error)) throw error;
			return "torn";
		} finally {
			db.close();
		}
	}
	static async readable(rows, files) {
		const db = await openMessages();
		try {
			await readOut(db, MESSAGES, null, RESCUE_ROWS, async (found) => {
				const sound = found.map(([, row]) => row).filter((row) => Array.isArray(row?.k) && row.k.length === 4 && row.data && row.iv);
				if (sound.length > 0) await rows(sound.map((row) => ({
					...row,
					n: Number.isFinite(row.n) ? row.n : row.data.byteLength + 64
				})));
				return true;
			});
			let some = [];
			let size = 0;
			let full = false;
			const give = async () => {
				const part = some;
				[some, size] = [[], 0];
				full = part.length > 0 && !await files(part);
				return !full;
			};
			await readOut(db, META, IDBKeyRange.bound([FILES], [FILES, []]), RESCUE_NOTES, async (found) => {
				for (const [key, of] of found) {
					const [, where, root, channel, id, index] = key;
					const sealed = await soon(readAll(db, META, IDBKeyRange.only([
						FILE,
						where,
						root,
						channel,
						id,
						index
					]))).catch((error) => {
						if (!saysDamage(error)) throw error;
						return [];
					});
					if (!sealed[0]) continue;
					some.push({
						key: [
							where,
							root,
							channel,
							id
						],
						index,
						of,
						sealed: sealed[0]
					});
					size += sealed[0].byteLength;
					if (size > RESCUE_BYTES && !await give()) return false;
				}
				return true;
			});
			if (!full) await give();
		} finally {
			db.close();
		}
	}
	putBack(part) {
		return this.run("put back messages", () => transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
			if ("files" in part) {
				for (const { key, index, of, sealed } of part.files) {
					const row = await request(store.get(key));
					if (!row || !sameBytes(row.iv, of.iv)) continue;
					meta.put(sealed, [
						FILE,
						...key,
						index
					]);
					meta.put(of, [
						FILES,
						...key,
						index
					]);
				}
				return;
			}
			let bytes = await bytesIn(meta);
			for (const row of part.rows) {
				if (await request(store.getKey(row.k))) continue;
				store.put(row);
				bytes += row.n;
				await note(store, meta, row, []);
			}
			countBytes(meta, bytes);
		}, "strict"));
	}
	places() {
		return this.run("look where messages are of", () => transaction(this.db, "readonly", async (tx) => {
			const found = [];
			for (;;) {
				const after = found.length > 0 ? IDBKeyRange.lowerBound([found[found.length - 1], []], true) : void 0;
				const next = await request(tx.objectStore(MESSAGES).openKeyCursor(after));
				if (!next) return found;
				found.push(next.key[0]);
			}
		}));
	}
	judged(place, judge) {
		return this.run("look for deleted messages", async () => {
			const found = [];
			let after = [place.where, place.root];
			for (;;) {
				const rows = await readAll(this.db, MESSAGES, IDBKeyRange.bound(after, [
					place.where,
					place.root,
					[]
				], true), REKEY_BATCH);
				const opened = new Map((await openKeyed(this.key, rows, this.older)).map(({ k, message }) => [JSON.stringify(k), message]));
				for (const { k } of rows) {
					const m = opened.get(JSON.stringify(k)) ?? null;
					const is = judge(k[2], k[3], m);
					if (is !== null) found.push({
						channel: k[2],
						id: k[3],
						m,
						is
					});
				}
				if (rows.length < REKEY_BATCH) return found;
				after = rows[rows.length - 1].k;
			}
		});
	}
	async resealAll(previous, drops) {
		let after = null;
		for (;;) {
			const rows = [];
			await transaction(this.db, "readonly", async (tx) => {
				const range = after ? IDBKeyRange.lowerBound(after, true) : void 0;
				let cursor = await request(tx.objectStore(MESSAGES).openCursor(range));
				while (cursor && rows.length < REKEY_BATCH) {
					rows.push(cursor.value);
					cursor.continue();
					cursor = await request(cursor.request);
				}
			});
			if (rows.length === 0) return;
			const redone = [];
			for (const row of rows) {
				if (await unseal(this.key, row, row.k).then(() => true, () => false)) continue;
				try {
					const message = await unseal(previous, row, row.k);
					redone.push({
						was: row.iv,
						row: {
							...row,
							...await seal(this.key, message, row.k)
						}
					});
				} catch {}
			}
			const put = () => transaction(this.db, "readwrite", async (tx) => {
				await this.checkGeneration(tx);
				const store = tx.objectStore(MESSAGES);
				for (const { was, row } of redone) {
					const now = await request(store.get(row.k));
					if (now && sameBytes(now.iv, was)) store.put(row);
				}
			}, "strict");
			for (;;) try {
				await put();
				break;
			} catch (error) {
				if (!isFull(error)) throw error;
				if (await this.dropFiles()) continue;
				if (!drops || !await this.mayDrop()) throw error;
				await this.dropOldestTenth();
			}
			after = rows[rows.length - 1].k;
		}
	}
	mayDrop() {
		return transaction(this.db, "readwrite", async (tx) => {
			const meta = tx.objectStore(META);
			if (await request(meta.get(DROPPED)) === this.generation) return false;
			meta.put(this.generation, DROPPED);
			return true;
		});
	}
	claim() {
		return transaction(this.db, "readwrite", async (tx) => {
			const meta = tx.objectStore(META);
			const [kept, signIn] = await Promise.all([request(meta.get(GENERATION)), request(meta.get(SIGN_IN))]);
			if (kept === void 0 && this.generation !== null) meta.put(this.generation, GENERATION);
			const [bytes, was] = await Promise.all([request(meta.get(BYTES)), request(meta.get(NOTED))]);
			if (bytes !== was) meta.delete(IDBKeyRange.bound([TIMED], [TIMED, []]));
			if (signIn !== this.signIn && this.signIn !== void 0) meta.put(this.signIn, SIGN_IN);
		});
	}
	async checkGeneration(tx) {
		await this.checkSignIn(tx);
		if ((await request(tx.objectStore(META).get(GENERATION)) ?? null) !== this.generation) throw new StaleKey();
	}
	async checkSignIn(tx) {
		if (await request(tx.objectStore(META).get(SIGN_IN)) !== this.signIn) throw new StaleKey();
	}
	keep(place, message) {
		this.hand([{
			place,
			keep: message
		}]);
	}
	unwritten() {
		const all = [...this.unkept.keys()];
		if (this.failures < FAILING) return all;
		let left = UNWRITTEN_MAX;
		const first = all.findLastIndex((each) => (left -= this.unkept.get(each)) < 0);
		return all.slice(first + 1);
	}
	async room() {
		const until = Date.now() + ROOM_WAIT_MS;
		const size = () => [...this.unkept.values()].reduce((sum, n) => sum + n, 0);
		while (this.failures === 0 && Date.now() < until && size() > UNWRITTEN_MAX) await new Promise((resolve) => {
			this.moved.push(resolve);
			setTimeout(resolve, until - Date.now());
		});
	}
	hand(all, kept = false) {
		for (const each of all) {
			this.unkept.set(each, weight(each));
			this.unindexed.add(each);
			for (const handed of this.searching) handed.add(each);
			this.queue(each);
		}
		if (!kept && all.length > 0) this.handed(all);
	}
	end() {
		this.ended = true;
		if (this.again) clearTimeout(this.again);
	}
	queue(each) {
		if (this.failed.length > 0) this.failed.push(each);
		else if ("keep" in each) {
			const again = this.removing?.some((r) => removes(r) === each.keep.id && r.channel === each.keep.channel && r.place.where === each.place.where);
			if (this.keeping && !again) {
				this.keeping.push(each);
				return;
			}
			const all = [each];
			[this.keeping, this.removing] = [all, null];
			const take = () => {
				if (this.keeping === all) this.keeping = null;
				return all;
			};
			this.write("keep messages", take, (all) => this.keepNow(all));
		} else if (this.removing) this.removing.push(each);
		else {
			const all = [each];
			this.removing = all;
			const take = () => {
				if (this.removing === all) this.removing = null;
				return all;
			};
			this.write("remove deleted messages", take, (all) => this.removeNow(all));
		}
	}
	write(what, take, act) {
		this.run(what, async () => {
			const all = take();
			if (this.failed.length > 0) {
				this.waitBehind(all);
				return;
			}
			let rest;
			try {
				rest = await act(all);
			} catch (error) {
				if (!(error instanceof StaleKey)) this.tryAgain(all);
				throw error;
			}
			for (const each of all) this.unkept.delete(each);
			for (const resolve of this.moved.splice(0)) resolve();
			if (this.failures > 0) {
				this.failures = 0;
				this.failing(false);
			}
			if (this.unkept.size === 0) this.follow();
			try {
				await rest();
			} finally {
				for (const each of all) this.unindexed.delete(each);
			}
		}).catch(() => void 0);
	}
	waitBehind(all) {
		const failed = /* @__PURE__ */ new Set([...this.failed, ...all]);
		this.failed = [...this.unkept.keys()].filter((each) => failed.has(each));
	}
	tryAgain(all) {
		this.waitBehind(all);
		if (this.ended || this.failed.length === 0) return;
		const [first, most] = KEEP_AGAIN_MS;
		if (this.again) clearTimeout(this.again);
		this.again = setTimeout(() => this.tryNow(), Math.min(first * 2 ** this.failures, most));
		this.failures += 1;
		for (const resolve of this.moved.splice(0)) resolve();
		if (this.failures === FAILING) this.failing(true);
	}
	tryNow() {
		if (this.again) clearTimeout(this.again);
		this.again = null;
		if (this.ended) return;
		for (const each of this.failed.splice(0)) this.queue(each);
	}
	async follow() {
		await this.carry().catch((error) => {
			console.error("moose: what was saved with the account didn't follow what is kept:", error);
		});
	}
	async keepNow(all) {
		const batch = all.map(({ place, keep: message }) => ({
			row: {
				k: [
					place.where,
					place.root,
					message.channel,
					message.id
				],
				t: filedAt(message.serverTime)
			},
			message
		}));
		for (const each of batch) {
			const { k } = each.row;
			if (!each.message.disappearsAfter) continue;
			const [was] = await openRows(this.key, await readAll(this.db, MESSAGES, IDBKeyRange.only(k)), this.older);
			if (was?.received === void 0 || was.sender !== each.message.sender || was.ref !== each.message.ref) continue;
			each.message = {
				...each.message,
				received: Math.min(was.received, each.message.received ?? 1e400)
			};
		}
		for (const { row, message } of [...batch]) {
			if (!message.edit) continue;
			const k = [
				row.k[0],
				row.k[1],
				row.k[2],
				message.edit.target
			];
			const same = batch.find((b) => b.row.k[2] === k[2] && b.row.k[3] === k[3] && b.row.k[0] === k[0] && b.row.k[1] === k[1]);
			const stored = await readAll(this.db, MESSAGES, IDBKeyRange.only(k));
			const target = same?.message ?? (await openRows(this.key, stored, this.older))[0];
			if (!target || !edits(message, target)) continue;
			const shown = {
				text: message.text,
				by: message.id
			};
			if (same) same.message = {
				...same.message,
				shown
			};
			else batch.push({
				row: {
					k,
					t: filedAt(target.serverTime)
				},
				message: {
					...target,
					shown
				}
			});
		}
		const rows = await Promise.all(batch.map(async ({ row, message }) => {
			const sealed = await seal(this.key, message, row.k);
			return {
				...row,
				...sealed,
				n: sealed.data.byteLength + 64,
				...noted(message),
				links: linksOf(message),
				bare: !message.attachments?.length
			};
		}));
		const { replaced, dropped } = await this.put(rows);
		return async () => {
			await this.index.added(batch.map(({ row, message }) => ({
				k: row.k,
				message,
				replaced: replaced.has(JSON.stringify(row.k))
			})));
			await this.index.removed(dropped);
		};
	}
	drop(place, channel, id) {
		this.hand([{
			place,
			channel,
			drop: id,
			answers: false
		}]);
	}
	dropAnswered(place, channel, id) {
		this.hand([{
			place,
			channel,
			drop: id,
			answers: true
		}]);
	}
	empty(place, channel, id, sender, ref, hidden, done) {
		const each = {
			place,
			channel,
			empty: id,
			sender,
			ref,
			hidden
		};
		this.emptying.set(each, done);
		this.hand([each]);
	}
	async removeNow(all) {
		await this.follow();
		const channels = /* @__PURE__ */ new Map();
		for (const each of all) {
			const name = channelName(each.place, each.channel);
			const its = channels.get(name);
			if (its) its.push(each);
			else channels.set(name, [each]);
		}
		const gone = [];
		const left = [];
		const told = [];
		for (const its of channels.values()) {
			const [{ place, channel }] = its;
			const at = (id) => [
				place.where,
				place.root,
				channel,
				id
			];
			const kept = await this.found(place, channel, [...new Set(its.map(removes))]);
			const going = /* @__PURE__ */ new Set();
			const emptying = /* @__PURE__ */ new Set();
			const naming = /* @__PURE__ */ new Map();
			for (const each of its) {
				const id = removes(each);
				const m = kept.get(id);
				if ("drop" in each) {
					if (each.answers) naming.set(id, m?.ref ?? naming.get(id));
					going.add(id);
					kept.delete(id);
					continue;
				}
				const is = m?.sender === each.sender && m.ref === each.ref;
				told.push(() => this.emptying.get(each)?.(is));
				if (!is || m.deleted && (m.hidden ?? false) === each.hidden) continue;
				naming.set(id, each.ref);
				emptying.add(id);
				kept.set(id, emptied(m, each.hidden));
			}
			let after = naming.size > 0 ? at([...naming.keys()].reduce((least, id) => Math.min(least, id))) : null;
			while (after) {
				const rows = await readAll(this.db, MESSAGES, IDBKeyRange.bound(after, at(1e400), true), REKEY_BATCH);
				for (const m of await this.open(rows)) {
					const target = m.edit?.target ?? m.reaction?.target;
					if (target === void 0 || !naming.has(target)) continue;
					const ref = naming.get(target);
					if (ref === void 0 || m.targetRef === ref) going.add(m.id);
				}
				after = rows.length < REKEY_BATCH ? null : rows[rows.length - 1].k;
			}
			for (const id of going) gone.push(at(id));
			for (const id of emptying) if (!going.has(id)) left.push({
				k: at(id),
				message: kept.get(id)
			});
		}
		const rows = await Promise.all(left.map(async ({ k, message }) => {
			const sealed = await seal(this.key, message, k);
			return {
				k,
				t: filedAt(message.serverTime),
				...sealed,
				n: sealed.data.byteLength + 64,
				...noted(message),
				bare: true
			};
		}));
		const { dropped } = rows.length + gone.length > 0 ? await this.put(rows, gone) : { dropped: [] };
		return async () => {
			for (const tell of told) tell();
			await this.index.added(left.map((each) => ({
				...each,
				replaced: true
			})));
			await this.index.removed([...gone, ...dropped]);
		};
	}
	async found(place, channel, ids) {
		const found = /* @__PURE__ */ new Map();
		for (let i = 0; i < ids.length; i += REKEY_BATCH) {
			const rows = await transaction(this.db, "readonly", (tx) => Promise.all(ids.slice(i, i + REKEY_BATCH).map((id) => request(tx.objectStore(MESSAGES).get([
				place.where,
				place.root,
				channel,
				id
			])))));
			for (const m of await this.open(rows.filter((row) => row !== void 0))) found.set(m.id, m);
		}
		return found;
	}
	async expire(places, went) {
		const until = new Map(places.map((p) => [JSON.stringify([p.where, p.root]), p.until]));
		const most = Math.max(0, ...until.values());
		const due = await this.run("look for messages that are due", async () => {
			await this.follow();
			return transaction(this.db, "readonly", (tx) => dueKeys(tx, most));
		});
		const channels = /* @__PURE__ */ new Map();
		for (const key of due) {
			const [, at, where, root, channel] = key;
			const upTo = until.get(JSON.stringify([where, root]));
			if (upTo === void 0 || at > upTo) continue;
			const name = JSON.stringify([
				where,
				root,
				channel
			]);
			const of = channels.get(name) ?? {
				place: {
					where,
					root
				},
				channel,
				until: upTo,
				due: []
			};
			of.due.push(key);
			channels.set(name, of);
		}
		for (const { place, channel, until, due } of channels.values()) {
			await this.link(place, channel);
			const part = async (keys, strays) => {
				for (let tries = 1;; tries += 1) {
					const { expired, newest, again } = await this.run("delete messages that are due", () => this.expireIn(place, channel, until, keys, strays));
					if (expired.gone.length + expired.left.length > 0) went(expired);
					if (!again || tries === SWEEP_TRIES) return newest;
				}
			};
			let last = null;
			for (let i = 0; i < due.length; i += SWEPT) {
				const newest = await part(due.slice(i, i + SWEPT), []);
				if (newest && newest.id > (last?.id ?? -1)) last = newest;
			}
			const newest = last;
			const rest = newest ? await this.run("look for edits of messages that went", () => this.straysOf(place, channel, newest)) : [];
			for (let i = 0; i < rest.length; i += SWEPT) await part([], rest.slice(i, i + SWEPT));
		}
	}
	async expireIn(place, channel, until, due, others) {
		const at = (id) => [
			place.where,
			place.root,
			channel,
			id
		];
		const key = ([kind, named, by], id) => [
			kind,
			place.where,
			place.root,
			channel,
			named,
			by ?? id
		];
		const was = /* @__PURE__ */ new Map();
		const get = async (ids) => {
			const found = (await transaction(this.db, "readonly", (tx) => Promise.all([...ids].map((id) => request(tx.objectStore(MESSAGES).get(at(id))))))).filter((r) => r !== void 0);
			for (const row of found) was.set(row.k[3], row);
			return this.open(found);
		};
		const ids = new Set(due.map((key) => key[5]));
		const over = (await get(ids)).filter((m) => isDue(m, until));
		const named = await get(new Set(over.flatMap(linksOf).map(([, id]) => id).filter((id) => !ids.has(id))));
		const own = new Set([...over, ...named.filter((m) => m.disappeared)].map((m) => m.id));
		const naming = /* @__PURE__ */ new Map();
		await transaction(this.db, "readonly", (tx) => Promise.all([...own].map(async (id) => naming.set(id, new Set((await linksTo(tx, at(id))).map((l) => l[5]))))));
		const list = [...over, ...named];
		const have = new Set(list.map((m) => m.id));
		list.push(...await get(new Set([...naming.values()].flatMap((s) => [...s]).filter((id) => id !== 0 && !have.has(id)))));
		const { gone, emptied: places, fewer } = sweep(list, until, (id) => own.has(id));
		const more = await get(others);
		for (const m of more) gone.add(m.id);
		const byId = new Map([...list, ...more].map((m) => [m.id, m]));
		const stay = await Promise.all([.../* @__PURE__ */ new Set([...places, ...fewer.keys()])].filter((id) => !gone.has(id)).map(async (id) => {
			const m = byId.get(id);
			const counted = m.replies ? {
				...m,
				replies: Math.max(0, m.replies - (fewer.get(id) ?? 0))
			} : m;
			const message = places.has(id) ? disappeared(counted) : counted;
			const sealed = await seal(this.key, message, at(id));
			return {
				id,
				message,
				row: {
					k: at(id),
					t: filedAt(m.serverTime),
					...sealed,
					n: sealed.data.byteLength + 64,
					...noted(message)
				}
			};
		}));
		const expired = {
			...place,
			channel,
			gone: [],
			left: []
		};
		const moved = /* @__PURE__ */ new Set();
		await transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
			let bytes = await bytesIn(meta);
			const still = async (id) => {
				const row = await request(store.get(at(id)));
				if (!row) return void 0;
				const links = gone.has(id) && naming.has(id) ? await linksTo(tx, at(id)) : [];
				if (sameBytes(row.iv, was.get(id).iv) && links.every((l) => naming.get(id).has(l[5]))) return row;
				moved.add(id);
			};
			for (const id of gone) {
				const row = await still(id);
				if (!row) continue;
				bytes -= row.n;
				store.delete(row.k);
				if (row.due !== void 0) meta.delete([
					DUE,
					row.due,
					...row.k
				]);
				for (const link of linksOf(byId.get(id))) meta.delete(key(link, id));
				for (const kind of [
					NAMES,
					ANSWERS,
					FILE,
					FILES
				]) meta.delete(linkRange(kind, row.k));
				expired.gone.push(id);
			}
			for (const { id, message, row } of stay) {
				const old = await still(id);
				if (!old) continue;
				bytes += row.n - old.n;
				store.put(row);
				if (!message.replies) meta.delete(key([
					ANSWERS,
					id,
					0
				], id));
				if (places.has(id)) for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, row.k));
				if (places.has(id)) expired.left.push(message);
			}
			for (const key of due) if ((await request(store.get(at(key[5]))))?.due !== key[1] && !moved.has(key[5])) meta.delete(key);
			countBytes(meta, bytes);
		});
		await this.index.removed([...expired.gone, ...expired.left.map((m) => m.id)].map(at));
		return {
			expired,
			newest: over.reduce((last, m) => changes(m) === void 0 && m.id > (last?.id ?? -1) ? m : last, null),
			again: moved.size > 0
		};
	}
	async straysOf(place, channel, last) {
		const at = [
			place.where,
			place.root,
			channel,
			last.id
		];
		const rows = await transaction(this.db, "readonly", async (tx) => {
			const store = tx.objectStore(MESSAGES);
			const links = await request(tx.objectStore(META).getAllKeys(IDBKeyRange.bound([NAMES, ...at.slice(0, 3)], [NAMES, ...at])));
			const named = [...new Set(links.map((l) => l[4]))];
			const there = await Promise.all(named.map((id) => request(store.getKey([
				place.where,
				place.root,
				channel,
				id
			]))));
			const missing = new Set(named.filter((_, i) => !there[i]));
			return Promise.all(links.filter((l) => missing.has(l[4])).map((l) => request(store.get([
				place.where,
				place.root,
				channel,
				l[5]
			]))));
		});
		return strays(await this.open(rows.filter((r) => r !== void 0)), last).map((m) => m.id);
	}
	link(place, channel, from = null) {
		const name = channelName(place, channel);
		const under = this.linking.get(name);
		if (under) return under;
		const linking = (async () => {
			let after = from ?? await this.run("look for replies", () => this.unlinked(place, channel));
			while (after !== null && !this.ended) {
				const from = after;
				after = await this.run("look for replies", () => this.linkPart(place, channel, from));
			}
		})().finally(() => this.linking.delete(name));
		this.linking.set(name, linking);
		return linking;
	}
	unlinked(place, channel) {
		this.linkAgain.delete(channelName(place, channel));
		return transaction(this.db, "readonly", async (tx) => {
			const meta = tx.objectStore(META);
			const [bytes, was, linked] = await Promise.all([
				BYTES,
				NOTED,
				[
					LINKED,
					place.where,
					place.root,
					channel
				]
			].map((k) => request(meta.get(k))));
			if (linked && bytes === was) return null;
			const ids = (await dueKeys(tx, 1e400)).filter((k) => k[2] === place.where && k[3] === place.root && k[4] === channel).map((k) => k[5]);
			return ids.length > 0 ? ids.reduce((least, id) => Math.min(least, id)) - 1 : null;
		});
	}
	async linkPart(place, channel, from) {
		const at = (id) => [
			place.where,
			place.root,
			channel,
			id
		];
		const rows = await readAll(this.db, MESSAGES, IDBKeyRange.bound(at(from), at(1e400), true), LOOKED);
		const messages = await this.open(rows);
		const iv = new Map(rows.map((row) => [row.k[3], row.iv]));
		const more = rows.length === LOOKED;
		const again = !more && this.linkAgain.has(channelName(place, channel));
		await transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
			for (const m of messages) {
				const row = await request(store.get(at(m.id)));
				if (!row || !sameBytes(row.iv, iv.get(m.id))) continue;
				const say = noted(m);
				if (row.due !== say.due || row.left !== say.left) store.put({
					...row,
					...say
				});
				await note(store, meta, {
					...row,
					...say
				}, linksOf(m));
			}
			if (more || again) return;
			countBytes(meta, await bytesIn(meta));
			meta.put(true, [
				LINKED,
				place.where,
				place.root,
				channel
			]);
		});
		return more ? rows[rows.length - 1].k[3] : again ? this.unlinked(place, channel) : null;
	}
	keepsOver(place, from, to) {
		return this.run("look for messages that are over", () => transaction(this.db, "readonly", async (tx) => (await dueKeys(tx, to)).some((k) => k[1] > from && k[2] === place.where && k[3] === place.root)));
	}
	async linkOver(place, channel) {
		const until = this.over(place);
		const due = await transaction(this.db, "readonly", (tx) => dueKeys(tx, until));
		const channels = new Set(due.filter((k) => k[2] === place.where && k[3] === place.root && (channel === void 0 || k[4] === channel)).map((k) => k[4]));
		let looked = false;
		try {
			for (const of of channels) {
				if (this.linking.has(channelName(place, of))) continue;
				let after = await this.unlinked(place, of);
				if (after !== null && !looked) {
					looked = true;
					after = await this.linkPart(place, of, after);
				}
				if (after === null) continue;
				this.link(place, of, after).then(() => this.ended || this.linked(place, of), () => void 0);
			}
		} catch (error) {
			if (error instanceof StaleKey) throw error;
			console.error("moose: couldn't look for replies kept on this device:", error);
		}
	}
	async hidden(tx, place, channel) {
		const found = /* @__PURE__ */ new Map();
		const naming = async (kind, of) => {
			const from = [
				kind,
				place.where,
				place.root,
				of
			];
			return request(tx.objectStore(META).getAllKeys(IDBKeyRange.bound(from, [...from, []])));
		};
		for (const [, , where, root, of, id] of await dueKeys(tx, this.over(place))) {
			if (where !== place.where || root !== place.root || channel !== void 0 && of !== channel) continue;
			const hidden = found.get(of) ?? {
				gone: /* @__PURE__ */ new Set(),
				places: /* @__PURE__ */ new Set()
			};
			hidden.gone.add(id);
			found.set(of, hidden);
		}
		for (const [of, { gone, places }] of found) {
			const changing = (await naming(NAMES, of)).filter((l) => gone.has(l[4])).map((l) => l[5]);
			const links = await naming(ANSWERS, of);
			const store = tx.objectStore(MESSAGES);
			const wanted = links.filter((l) => gone.has(l[4]) && !gone.has(l[5]));
			const there = await Promise.all(wanted.map((l) => l[5] === 0 || request(store.getKey([
				place.where,
				place.root,
				of,
				l[5]
			]))));
			wanted.forEach((l, i) => there[i] && places.add(l[4]));
			for (const id of places) gone.delete(id);
			for (const id of changing) gone.add(id);
		}
		return found;
	}
	async within(tx, range, count, last, hidden) {
		const store = tx.objectStore(MESSAGES);
		const keys = (await request(store.getAllKeys(range))).filter((k) => !hidden.gone.has(k[3]));
		const taken = last ? keys.slice(-count) : keys.slice(0, count);
		return {
			rows: await Promise.all(taken.map((k) => request(store.get(k)))),
			more: keys.length > count
		};
	}
	async last(tx, range, count) {
		const store = tx.objectStore(MESSAGES);
		let before = await request(store.openKeyCursor(range, "prev"));
		if (before) {
			before.advance(count);
			before = await request(before.request);
		}
		return {
			rows: await request(store.getAll(before ? IDBKeyRange.bound(before.key, range.upper, true, range.upperOpen) : range)),
			more: before !== null
		};
	}
	async shown(rows, hidden) {
		return (await this.open(rows)).map((m) => hidden.get(m.channel)?.places.has(m.id) ? disappeared(m) : m);
	}
	forget(where) {
		[this.keeping, this.removing] = [null, null];
		for (const each of this.unkept.keys()) if (each.place.where === where) this.unkept.delete(each);
		for (const all of [this.unindexed, ...this.searching]) for (const each of all) if (each.place.where === where) all.delete(each);
		this.failed = this.failed.filter((each) => this.unkept.has(each));
		this.run("forget messages", async () => {
			await this.follow();
			await this.remove(IDBKeyRange.bound([where], [where, []]));
			await transaction(this.db, "readwrite", async (tx) => {
				await this.checkGeneration(tx);
				const meta = tx.objectStore(META);
				const due = await request(meta.getAllKeys(IDBKeyRange.bound([DUE], [DUE, []])));
				for (const key of due) if (key[2] === where) meta.delete(key);
				for (const kind of [
					NAMES,
					ANSWERS,
					LINKED,
					TIMED
				]) meta.delete(IDBKeyRange.bound([kind, where], [
					kind,
					where,
					[]
				]));
			});
			await this.index.forget(where);
		}).catch(() => void 0);
	}
	clear(signIn) {
		[this.keeping, this.removing] = [null, null];
		this.unkept.clear();
		for (const all of [this.unindexed, ...this.searching]) all.clear();
		this.failed = [];
		return this.run("forget every message", async () => {
			await this.follow();
			await transaction(this.db, "readwrite", async (tx) => {
				const meta = tx.objectStore(META);
				tx.objectStore(MESSAGES).clear();
				countBytes(meta, 0);
				for (const kind of [
					DUE,
					NAMES,
					ANSWERS,
					LINKED,
					TIMED,
					FILE,
					FILES
				]) meta.delete(IDBKeyRange.bound([kind], [kind, []]));
				meta.put(signIn, SIGN_IN);
				if (this.generation === null) meta.delete(GENERATION);
				else meta.put(this.generation, GENERATION);
			}, "strict");
			this.signIn = signIn;
			await this.index.clear(signIn);
		});
	}
	newest(place, count) {
		return this.run("read messages", async () => {
			const range = IDBKeyRange.bound([place.where, place.root], [
				place.where,
				place.root,
				[]
			]);
			await this.linkOver(place);
			const { pages, hidden } = await transaction(this.db, "readonly", async (tx) => {
				const hidden = await this.hidden(tx, place);
				const reading = [];
				let cursor = await request(tx.objectStore(MESSAGES).openKeyCursor(range, "prev"));
				while (cursor) {
					const channel = cursor.key[2];
					const from = [
						place.where,
						place.root,
						channel
					];
					const its = hidden.get(channel);
					const all = IDBKeyRange.bound(from, [...from, 1e400]);
					const page = (its ? this.within(tx, all, count, true, its) : this.last(tx, all, count)).then((read) => ({
						channel,
						...read
					}));
					page.catch(() => void 0);
					reading.push(page);
					cursor.continue([...from, -1e400]);
					cursor = await request(cursor.request);
				}
				return {
					pages: await Promise.all(reading),
					hidden
				};
			});
			const rows = pages.flatMap((p) => p.rows);
			const earlier = pages.filter((p) => p.more).map((p) => p.channel);
			return {
				messages: await this.shown(rows, hidden),
				earlier
			};
		});
	}
	earlier(place, channel, before, count) {
		return this.run("read messages", async () => {
			const range = IDBKeyRange.bound([
				place.where,
				place.root,
				channel
			], [
				place.where,
				place.root,
				channel,
				before
			], false, true);
			await this.linkOver(place, channel);
			const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
				const hidden = await this.hidden(tx, place, channel);
				const its = hidden.get(channel);
				if (its) return {
					...await this.within(tx, range, count, true, its),
					hidden
				};
				return {
					...await this.last(tx, range, count),
					hidden
				};
			});
			return {
				messages: await this.shown(rows, hidden),
				more
			};
		});
	}
	between(place, channel, from, before, count) {
		return this.run("read messages", async () => {
			const range = IDBKeyRange.bound([
				place.where,
				place.root,
				channel,
				from
			], [
				place.where,
				place.root,
				channel,
				before
			], false, true);
			const { messages, more } = await this.first(place, channel, range, count);
			return more ? null : messages;
		});
	}
	later(place, channel, after, before, count) {
		return this.run("read messages", async () => {
			if (after + 1 >= before) return {
				messages: [],
				more: false
			};
			const range = IDBKeyRange.bound([
				place.where,
				place.root,
				channel,
				after
			], [
				place.where,
				place.root,
				channel,
				before
			], true, true);
			return this.first(place, channel, range, count);
		});
	}
	async first(place, channel, range, count) {
		await this.linkOver(place, channel);
		const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
			const hidden = await this.hidden(tx, place, channel);
			const its = hidden.get(channel);
			if (its) return {
				...await this.within(tx, range, count, false, its),
				hidden
			};
			const rows = await request(tx.objectStore(MESSAGES).getAll(range, count + 1));
			return {
				rows: rows.slice(0, count),
				more: rows.length > count,
				hidden
			};
		});
		return {
			messages: await this.shown(rows, hidden),
			more
		};
	}
	some(place, channel, ids) {
		return this.run("read messages", async () => {
			const rows = [];
			await this.linkOver(place, channel);
			const hidden = await transaction(this.db, "readonly", async (tx) => {
				const hidden = await this.hidden(tx, place, channel);
				const store = tx.objectStore(MESSAGES);
				const asked = ids.filter((id) => !hidden.get(channel)?.gone.has(id)).map((id) => request(store.get([
					place.where,
					place.root,
					channel,
					id
				])));
				for (const row of await Promise.all(asked)) if (row) rows.push(row);
				return hidden;
			});
			return this.shown(rows, hidden);
		});
	}
	count(place, channel, before, after = -1e400) {
		return this.run("count messages", async () => {
			if (after >= before) return 0;
			const range = IDBKeyRange.bound([
				place.where,
				place.root,
				channel,
				after
			], [
				place.where,
				place.root,
				channel,
				before
			], true, true);
			let count = 0;
			await this.linkOver(place, channel);
			await transaction(this.db, "readonly", async (tx) => {
				const its = (await this.hidden(tx, place, channel)).get(channel);
				const store = tx.objectStore(MESSAGES);
				count = its ? (await request(store.getAllKeys(range))).filter((k) => !its.gone.has(k[3])).length : await request(store.count(range));
			});
			return count;
		});
	}
	idAt(place, channel, rank) {
		return this.run("find a message", async () => {
			const range = IDBKeyRange.bound([
				place.where,
				place.root,
				channel
			], [
				place.where,
				place.root,
				channel,
				1e400
			]);
			let id = null;
			await this.linkOver(place, channel);
			await transaction(this.db, "readonly", async (tx) => {
				const its = (await this.hidden(tx, place, channel)).get(channel);
				if (its) {
					id = (await request(tx.objectStore(MESSAGES).getAllKeys(range))).filter((k) => !its.gone.has(k[3]))[rank]?.[3] ?? null;
					return;
				}
				let cursor = await request(tx.objectStore(MESSAGES).openKeyCursor(range));
				if (cursor && rank > 0) {
					cursor.advance(rank);
					cursor = await request(cursor.request);
				}
				id = cursor ? cursor.primaryKey[3] : null;
			});
			return id;
		});
	}
	run(what, job) {
		const done = this.work.then(job);
		this.work = done.catch((error) => {
			if (error instanceof StaleKey) this.onStale();
			else {
				console.error(`moose: couldn't ${what} kept on this device:`, error);
				this.broke(error);
			}
		});
		return done;
	}
	async open(rows) {
		return (await openRows(this.key, rows, this.older)).sort((a, b) => a.id - b.id);
	}
	async put(rows, gone = [], retried = false) {
		const replaced = /* @__PURE__ */ new Set();
		const dropped = [];
		try {
			await transaction(this.db, "readwrite", async (tx) => {
				await this.checkGeneration(tx);
				const store = tx.objectStore(MESSAGES);
				const meta = tx.objectStore(META);
				let bytes = await bytesIn(meta);
				for (const k of gone) {
					for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, k));
					const old = await request(store.get(k));
					if (!old) continue;
					bytes -= old.n;
					store.delete(k);
				}
				for (const { links = [], bare, ...row } of rows) {
					const old = await request(store.get(row.k));
					if (old && bare) for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, row.k));
					if (old) replaced.add(JSON.stringify(row.k));
					bytes += row.n - (old?.n ?? 0);
					store.put(row);
					if (old?.due !== void 0 && old.due !== row.due) meta.delete([
						DUE,
						old.due,
						...row.k
					]);
					if (old && !old.left && old.due === void 0 && row.due !== void 0) {
						meta.delete([LINKED, ...row.k.slice(0, 3)]);
						this.linkAgain.add(channelName({
							where: row.k[0],
							root: row.k[1]
						}, row.k[2]));
					}
					await note(store, meta, row, links);
				}
				bytes = await this.dropOldest(store, bytes, this.limit, dropped);
				countBytes(meta, bytes);
			}, "strict");
			return {
				replaced,
				dropped
			};
		} catch (error) {
			if (retried || !isFull(error)) throw error;
			if (await this.dropFiles()) return this.put(rows, gone);
			if (this.failures > 0) throw error;
			const freed = await this.dropOldestTenth();
			const again = await this.put(rows, gone, true);
			return {
				replaced: again.replaced,
				dropped: [...freed, ...again.dropped]
			};
		}
	}
	async dropOldestTenth() {
		const dropped = [];
		await transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const meta = tx.objectStore(META);
			const bytes = await bytesIn(meta);
			countBytes(meta, await this.dropOldest(tx.objectStore(MESSAGES), bytes, Math.floor(bytes * .9), dropped));
		});
		return dropped;
	}
	async dropOldest(store, bytes, limit, dropped) {
		if (bytes <= limit) return bytes;
		let cursor = await request(store.index("t").openCursor());
		while (cursor && bytes > limit) {
			const row = cursor.value;
			bytes -= row.n;
			dropped.push(row.k);
			for (const kind of [FILE, FILES]) store.transaction.objectStore(META).delete(linkRange(kind, row.k));
			cursor.delete();
			cursor.continue();
			cursor = await request(cursor.request);
		}
		return bytes;
	}
	async remove(range) {
		const files = (kind) => IDBKeyRange.bound([kind, ...range.lower], [
			kind,
			...range.upper,
			[]
		]);
		if ((await transaction(this.db, "readonly", (tx) => Promise.all([
			tx.objectStore(MESSAGES).getKey(range),
			tx.objectStore(META).getKey(files(FILES)),
			tx.objectStore(META).getKey(files(FILE))
		].map((r) => request(r))))).every((key) => key === void 0)) return;
		await transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const meta = tx.objectStore(META);
			let bytes = await bytesIn(meta);
			let cursor = await request(tx.objectStore(MESSAGES).openCursor(range));
			while (cursor) {
				bytes -= cursor.value.n;
				cursor.delete();
				cursor.continue();
				cursor = await request(cursor.request);
			}
			countBytes(meta, bytes);
			for (const kind of [FILE, FILES]) meta.delete(files(kind));
		}, "strict");
	}
	async hasTimed(place) {
		return (await this.run("look for messages that disappear", () => transaction(this.db, "readonly", (tx) => dueKeys(tx, 1e400)))).some((k) => k[2] === place.where && k[3] === place.root);
	}
	untimed(place, channel) {
		const from = [
			place.where,
			place.root,
			channel
		];
		return this.run("look for messages kept without their time", async () => {
			const rows = await transaction(this.db, "readonly", async (tx) => {
				const rows = [];
				if (await request(tx.objectStore(META).get([TIMED, ...from]))) return rows;
				let cursor = await request(tx.objectStore(MESSAGES).openCursor(IDBKeyRange.bound(from, [...from, []]), "prev"));
				while (cursor && rows.length < TIMED_MOST) {
					const row = cursor.value;
					if (row.t < TIMED_SINCE) break;
					if (row.due === void 0 && !row.left) rows.push(row);
					cursor.continue();
					cursor = await request(cursor.request);
				}
				return rows;
			});
			return (await this.open(rows)).filter((m) => m.received === void 0 && !m.deleted && !m.disappeared).map((m) => m.id).sort((a, b) => b - a);
		});
	}
	asked(place, channel) {
		return this.run("note what was asked for", () => transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			tx.objectStore(META).put(true, [
				TIMED,
				place.where,
				place.root,
				channel
			]);
		}));
	}
	keepFile(place, channel, id, index, blob, sealed) {
		const k = [
			place.where,
			place.root,
			channel,
			id
		];
		return this.run("keep a picture", async () => {
			if (sealed.length > 25e6) return;
			const row = await this.rowWith(k, index, blob);
			if (!row) return;
			await transaction(this.db, "readwrite", async (tx) => {
				await this.checkGeneration(tx);
				const now = await request(tx.objectStore(MESSAGES).get(k));
				if (!now || !sameBytes(now.iv, row.iv)) return;
				const meta = tx.objectStore(META);
				const its = [...k, index];
				meta.put(sealed, [FILE, ...its]);
				meta.put({
					at: Date.now(),
					n: sealed.length,
					blob,
					iv: row.iv
				}, [FILES, ...its]);
				const all = await filesIn(meta);
				let [bytes, count] = [all.reduce((sum, { of }) => sum + of.n, 0), all.length];
				for (const { key, of } of all.sort((a, b) => a.of.at - b.of.at)) {
					if (bytes <= 1e8 && count <= FILES_MOST) break;
					for (const kind of [FILE, FILES]) meta.delete([kind, ...key.slice(1)]);
					bytes -= of.n;
					count -= 1;
				}
			});
		});
	}
	file(place, channel, id, index, blob) {
		const its = [
			place.where,
			place.root,
			channel,
			id,
			index
		];
		return this.run("read a picture", async () => {
			const [of, sealed] = await transaction(this.db, "readonly", (tx) => {
				const meta = tx.objectStore(META);
				return Promise.all([request(meta.get([FILES, ...its])), request(meta.get([FILE, ...its]))]);
			});
			if (!of || !sealed || of.blob !== blob) return null;
			if (Date.now() - of.at > FILE_SHOWN_MS) await transaction(this.db, "readwrite", async (tx) => {
				const meta = tx.objectStore(META);
				if (await request(meta.getKey([FILES, ...its]))) meta.put({
					...of,
					at: Date.now()
				}, [FILES, ...its]);
			});
			return sealed;
		});
	}
	tidyFiles() {
		return this.run("look for pictures whose message is gone", async () => {
			for (const { key, of } of await transaction(this.db, "readonly", (tx) => filesIn(tx.objectStore(META)))) {
				const [, where, root, channel, id, index] = key;
				const k = [
					where,
					root,
					channel,
					id
				];
				const row = (await readAll(this.db, MESSAGES, IDBKeyRange.only(k)))[0];
				if (row && sameBytes(row.iv, of.iv)) continue;
				const still = row && await this.rowWith(k, index, of.blob);
				await transaction(this.db, "readwrite", async (tx) => {
					await this.checkGeneration(tx);
					const meta = tx.objectStore(META);
					if (still) meta.put({
						...of,
						iv: still.iv
					}, key);
					else for (const kind of [FILE, FILES]) meta.delete([kind, ...key.slice(1)]);
				});
			}
		});
	}
	async rowWith(k, index, blob) {
		const [row] = await readAll(this.db, MESSAGES, IDBKeyRange.only(k));
		const [message] = row ? await this.open([row]) : [];
		return message && !message.deleted && !message.disappeared && message.attachments?.[index]?.blob === blob ? row : null;
	}
	dropFiles() {
		return transaction(this.db, "readwrite", async (tx) => {
			await this.checkGeneration(tx);
			const meta = tx.objectStore(META);
			const any = await request(meta.count(IDBKeyRange.bound([FILES], [FILES, []]))) > 0;
			if (any) for (const kind of [FILE, FILES]) meta.delete(IDBKeyRange.bound([kind], [kind, []]));
			return any;
		});
	}
	makeRoom() {
		return this.run("delete pictures", () => this.dropFiles());
	}
};
async function filesIn(meta) {
	const range = IDBKeyRange.bound([FILES], [FILES, []]);
	const [keys, all] = await Promise.all([request(meta.getAllKeys(range)), request(meta.getAll(range))]);
	return keys.map((key, i) => ({
		key,
		of: all[i]
	}));
}
const channelName = (place, channel) => JSON.stringify([
	place.where,
	place.root,
	channel
]);
const noted = (message) => {
	const due = dueAt(message);
	return {
		...due === null ? {} : { due },
		...message.disappeared ? { left: true } : {}
	};
};
const linksOf = (m) => {
	const changed = changes(m);
	if (changed !== void 0) return [[NAMES, changed]];
	const links = [m.thread?.id, m.replyTo].filter((id) => id !== void 0).map((id) => [ANSWERS, id]);
	return m.replies && (m.disappearsAfter || m.disappeared) ? [...links, [
		ANSWERS,
		m.id,
		0
	]] : links;
};
async function note(store, meta, row, links) {
	const [where, root, channel, own] = row.k;
	if (row.due !== void 0) meta.put(true, [
		DUE,
		row.due,
		...row.k
	]);
	for (const [kind, id, by] of links) {
		const named = row.due === void 0 && by === void 0 ? await request(store.get([
			where,
			root,
			channel,
			id
		])) : void 0;
		if (row.due !== void 0 || by !== void 0 || named?.due !== void 0 || kind === ANSWERS && (!named || !!named.left)) meta.put(true, [
			kind,
			where,
			root,
			channel,
			id,
			by ?? own
		]);
	}
}
const dueKeys = (tx, until) => request(tx.objectStore(META).getAllKeys(IDBKeyRange.bound([DUE], [
	DUE,
	until,
	[]
])));
const linkRange = (kind, k) => IDBKeyRange.bound([kind, ...k], [
	kind,
	...k,
	[]
]);
const linksTo = async (tx, k) => (await Promise.all([NAMES, ANSWERS].map((kind) => request(tx.objectStore(META).getAllKeys(linkRange(kind, k)))))).flat();
async function bytesIn(meta) {
	const [bytes, was] = await Promise.all([BYTES, NOTED].map((k) => request(meta.get(k))));
	if (bytes !== was) meta.delete(IDBKeyRange.bound([LINKED], [LINKED, []]));
	return bytes ?? 0;
}
function countBytes(meta, bytes) {
	for (const k of [BYTES, NOTED]) meta.put(Math.max(0, bytes), k);
}
async function openRows(key, rows, older) {
	return (await openKeyed(key, rows, older)).map((r) => r.message);
}
async function openKeyed(key, rows, older) {
	const messages = (await Promise.all(rows.map((row) => openEither(key, older, row, row.k).then((message) => ({
		k: row.k,
		message
	}), () => null)))).filter((m) => m !== null);
	if (messages.length < rows.length) console.warn(`moose: ${rows.length - messages.length} kept messages didn't open and aren't shown`);
	return messages;
}
function openMessages() {
	return Connection.open(HISTORY_DB, (db) => {
		db.createObjectStore(MESSAGES, { keyPath: "k" }).createIndex("t", "t");
		db.createObjectStore(META);
	});
}
const RESCUE_ROWS = 200;
const RESCUE_BYTES = 4e6;
const RESCUE_NOTES = 20;
const ROW_TRIED = 4e3;
const soon = (promise) => inTime(promise, RESCUE_READ_MS);
async function readOut(db, store, range, count, take) {
	const ask = (run) => soon(transaction(db, "readonly", (tx) => request(run(tx.objectStore(store)))));
	const orNull = (asked) => asked.catch((error) => {
		if (!saysDamage(error)) throw error;
		return null;
	});
	let whole = true;
	const values = async (keys) => {
		const all = await orNull(ask((s) => s.getAll(IDBKeyRange.bound(keys[0], keys[keys.length - 1]))));
		if (all?.length === keys.length) return keys.map((key, i) => [key, all[i]]);
		const found = [];
		for (const key of keys) {
			const value = await orNull(ask((s) => s.get(key)));
			if (value === null || value === void 0) whole = false;
			else found.push([key, value]);
		}
		return found;
	};
	const past = (key) => range ? IDBKeyRange.bound(key, range.upper, true, range.upperOpen) : IDBKeyRange.lowerBound(key, true);
	let last = null;
	for (;;) {
		const from = last === null ? range : past(last);
		const keys = await orNull(ask((s) => s.getAllKeys(from, count)));
		if (keys === null) break;
		if (keys.length === 0) return whole;
		if (!await take(await values(keys))) return whole;
		last = keys[keys.length - 1];
	}
	const had = /* @__PURE__ */ new Set();
	const walk = async (of, within, direction) => {
		const keys = [];
		await orNull(transaction(db, "readonly", async (tx) => {
			let cursor = await soon(request(of(tx.objectStore(store)).openKeyCursor(within, direction)));
			while (cursor) {
				const key = cursor.primaryKey;
				const name = JSON.stringify(key);
				if ((last === null || indexedDB.cmp(key, last) > 0) && !had.has(name)) {
					had.add(name);
					keys.push(key);
				}
				cursor.continue();
				cursor = await soon(request(cursor.request));
			}
		}));
		let found = [];
		for (const key of keys) {
			const value = await orNull(ask((s) => s.get(key)));
			if (value === null || value === void 0) continue;
			found.push([key, value]);
			if (found.length < count) continue;
			if (!await take(found)) return false;
			found = [];
		}
		return found.length === 0 || take(found);
	};
	const rest = last === null ? range : past(last);
	for (const direction of ["next", "prev"]) if (!await walk((s) => s, rest, direction)) return false;
	if (store === MESSAGES) for (const direction of ["next", "prev"]) await walk((s) => s.index("t"), null, direction);
	return false;
}
async function readAll(db, store, range, count) {
	return transaction(db, "readonly", (tx) => request(tx.objectStore(store).getAll(range, count)));
}
const CHUNKS = "chunks";
const STATE = "state";
const PROGRESS = "progress";
const SEEN = "seen";
const CHUNK = 256;
const CATCH_UP_BATCH = 500;
const SEARCH_LOCK = "moose-search-index";
function messageWords(m) {
	if (m.edit || m.reaction) return [];
	return [...new Set([shownText(m), ...m.attachments.map((a) => a.name)].flatMap(words))];
}
function hitOf(where, m) {
	return {
		where,
		channel: m.channel,
		id: m.id,
		sender: m.sender,
		serverTime: m.serverTime,
		text: shownText(m),
		title: m.title ?? "",
		files: m.attachments.map((a) => a.name),
		...m.webhook != null ? { webhook: m.webhook } : {}
	};
}
function shownText(m) {
	return plain(m.shown?.text ?? m.text);
}
async function openSearch() {
	const open = () => Connection.open(SEARCH_DB, (db) => {
		db.createObjectStore(CHUNKS, { keyPath: "k" });
		db.createObjectStore(STATE);
	});
	try {
		return await open();
	} catch (error) {
		console.warn("moose: the search index doesn't open and is made anew:", error);
		await dropDatabase(SEARCH_DB);
		return open();
	}
}
var SearchIndex = class {
	db;
	history;
	key;
	generation;
	signIn;
	older;
	constructor(db, history, key, generation, signIn, older) {
		this.db = db;
		this.history = history;
		this.key = key;
		this.generation = generation;
		this.signIn = signIn;
		this.older = older;
	}
	added(items) {
		return this.change("index messages", async (progress) => {
			await this.insert(items.filter((i) => covers(progress, i.k)), progress, null);
		});
	}
	removed(keys) {
		if (keys.length === 0) return Promise.resolve();
		return this.change("unindex messages", async (progress) => {
			const ops = {
				put: [],
				drop: []
			};
			const done = /* @__PURE__ */ new Set();
			const channels = /* @__PURE__ */ new Map();
			for (const k of keys.filter((k) => covers(progress, k))) {
				const channel = JSON.stringify(k.slice(0, 3));
				const chunks = channels.get(channel) ?? await this.chunkKeys(k);
				channels.set(channel, chunks);
				const at = chunks.findLastIndex((c) => c[3] <= k[3]);
				if (at < 0 || done.has(JSON.stringify(chunks[at]))) continue;
				done.add(JSON.stringify(chunks[at]));
				await this.rebuild(chunks[at], chunks[at][3], chunks[at + 1]?.[3] ?? null, progress, ops, [chunks[at]]);
			}
			await this.apply(ops, null);
		});
	}
	forget(where) {
		return this.change("forget indexed messages", (_) => this.apply({
			put: [],
			drop: [IDBKeyRange.bound([where], [where, []])]
		}, null));
	}
	clear(signIn) {
		this.signIn = signIn;
		return this.change("forget indexed messages", (_) => this.apply({
			put: [],
			drop: [IDBKeyRange.lowerBound([])]
		}, null));
	}
	join(key, generation, older) {
		return navigator.locks.request(SEARCH_LOCK, async () => {
			this.key = key;
			this.generation = generation;
			this.older = older;
		});
	}
	reset(key, generation) {
		return navigator.locks.request(SEARCH_LOCK, async () => {
			this.key = key;
			this.generation = generation;
			this.older = null;
			await transaction(this.db, "readwrite", async (tx) => {
				tx.objectStore(CHUNKS).clear();
				tx.objectStore(STATE).clear();
			});
		});
	}
	close() {
		this.db.close();
	}
	catchUp(starting = true) {
		navigator.locks.request(SEARCH_LOCK, async () => {
			if (await this.stale()) return true;
			let progress = await this.progress();
			if (progress && starting && await this.seen() !== await this.bytes()) progress = void 0;
			if (!progress) {
				progress = {
					after: null,
					done: false
				};
				await this.apply({
					put: [],
					drop: [IDBKeyRange.lowerBound([])]
				}, progress);
				await this.see();
			}
			if (progress.done) return true;
			const from = progress.after ? IDBKeyRange.lowerBound(progress.after, true) : IDBKeyRange.lowerBound([]);
			const rows = await readAll(this.history, MESSAGES, from, CATCH_UP_BATCH);
			const next = {
				after: rows.length > 0 ? rows[rows.length - 1].k : progress.after,
				done: rows.length < CATCH_UP_BATCH
			};
			const keyed = (await openKeyed(this.key, rows, this.older)).map((r) => ({
				...r,
				replaced: false
			}));
			await this.insert(keyed, next, next);
			if (next.done) await this.see();
			return next.done;
		}).then((done) => {
			if (!done) setTimeout(() => this.catchUp(false), 0);
		}, (error) => console.error("moose: couldn't index the messages kept on this device:", error));
	}
	async search(places, query, limit, shows) {
		const wanted = terms(query);
		const partial = !(await this.progress())?.done;
		if (wanted.length === 0) return {
			hits: [],
			capped: false,
			partial
		};
		const candidates = [];
		for (const [place, over] of places) {
			const rows = await readAll(this.db, CHUNKS, IDBKeyRange.bound([place.where, place.root], [
				place.where,
				place.root,
				[]
			]));
			const chunks = await Promise.all(rows.map((row) => openEither(this.key, this.older, row, chunkPlace(row.k)).catch(() => null)));
			chunks.forEach((chunk, i) => {
				const k = rows[i].k;
				if (!chunk || !place.channels.includes(k[2]) || !matches(wanted, chunk.words)) return;
				const after = rows[i + 1]?.k;
				candidates.push({
					k,
					next: after && after[2] === k[2] ? after[3] : null,
					last: chunk.last,
					over
				});
			});
			if (chunks.includes(null)) console.warn("moose: some of the search index didn't open; searching without it");
		}
		candidates.sort((a, b) => b.last - a.last);
		const hits = [];
		for (const c of candidates) {
			if (hits.length >= limit && c.last < hits[limit - 1].serverTime) break;
			const [where, root, channel, start] = c.k;
			const range = IDBKeyRange.bound([
				where,
				root,
				channel,
				start
			], [
				where,
				root,
				channel,
				c.next ?? 1e400
			], false, c.next !== null);
			for (const m of await openRows(this.key, await readAll(this.history, MESSAGES, range), this.older)) {
				if (isDue(m, c.over) || !matches(wanted, messageWords(m))) continue;
				const hit = hitOf(where, m);
				if (shows(hit, m)) hits.push(hit);
			}
			hits.sort((a, b) => b.serverTime - a.serverTime || b.id - a.id);
		}
		return {
			hits: hits.slice(0, limit),
			capped: hits.length >= limit,
			partial
		};
	}
	change(what, job) {
		return navigator.locks.request(SEARCH_LOCK, async () => {
			if (await this.stale()) return;
			const progress = await this.progress();
			if (!progress) return;
			await job(progress);
			await this.see();
		}).catch(async (error) => {
			console.error(`moose: couldn't ${what} for search; the index is made again at the next start:`, error);
			await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).delete(PROGRESS)).catch(() => {});
		});
	}
	async stale() {
		const [kept, signIn] = await transaction(this.history, "readonly", (tx) => {
			const meta = tx.objectStore(META);
			return Promise.all([request(meta.get(GENERATION)), request(meta.get(SIGN_IN))]);
		});
		return kept !== void 0 && kept !== this.generation || signIn !== void 0 && signIn !== this.signIn;
	}
	async bytes() {
		return await transaction(this.history, "readonly", (tx) => request(tx.objectStore(META).get(BYTES))) ?? 0;
	}
	seen() {
		return transaction(this.db, "readonly", (tx) => request(tx.objectStore(STATE).get(SEEN)));
	}
	async see() {
		const bytes = await this.bytes();
		await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).put(bytes, SEEN));
	}
	progress() {
		return transaction(this.db, "readonly", (tx) => request(tx.objectStore(STATE).get(PROGRESS)));
	}
	chunkKeys(k) {
		const [where, root, channel] = k;
		return transaction(this.db, "readonly", (tx) => request(tx.objectStore(CHUNKS).getAllKeys(IDBKeyRange.bound([
			where,
			root,
			channel
		], [
			where,
			root,
			channel,
			[]
		]))));
	}
	async insert(items, progress, store) {
		const ops = {
			put: [],
			drop: []
		};
		const channels = /* @__PURE__ */ new Map();
		for (const item of items) {
			const channel = JSON.stringify(item.k.slice(0, 3));
			channels.set(channel, [...channels.get(channel) ?? [], item]);
		}
		for (const group of channels.values()) {
			group.sort((a, b) => a.k[3] - b.k[3]);
			const chunks = await this.chunkKeys(group[0].k);
			if (chunks.length === 0) {
				for (let i = 0; i < group.length; i += CHUNK) {
					const piece = group.slice(i, i + CHUNK);
					ops.put.push([piece[0].k, chunkOf(piece.map((p) => p.message))]);
				}
				continue;
			}
			const into = /* @__PURE__ */ new Map();
			for (const item of group) {
				const at = Math.max(0, chunks.findLastIndex((c) => c[3] <= item.k[3]));
				into.set(at, [...into.get(at) ?? [], item]);
			}
			for (const [at, added] of into) {
				const k = chunks[at];
				const next = chunks[at + 1]?.[3] ?? null;
				const lowest = Math.min(k[3], added[0].k[3]);
				const row = (await readAll(this.db, CHUNKS, IDBKeyRange.only(k)))[0];
				const old = row ? await openEither(this.key, this.older, row, chunkPlace(k)).catch(() => null) : null;
				if (!old || added.some((a) => a.replaced) || old.count + added.length > 2 * CHUNK) {
					await this.rebuild(k, lowest, next, progress, ops, [k]);
					continue;
				}
				const merged = chunkOf(added.map((a) => a.message));
				const chunk = {
					words: [.../* @__PURE__ */ new Set([...old.words, ...merged.words])],
					count: old.count + merged.count,
					last: Math.max(old.last, merged.last)
				};
				if (lowest !== k[3]) ops.drop.push(IDBKeyRange.only(k));
				ops.put.push([[
					k[0],
					k[1],
					k[2],
					lowest
				], chunk]);
			}
		}
		await this.apply(ops, store);
	}
	async rebuild(k, from, to, progress, ops, old) {
		const [where, root, channel] = k;
		const range = IDBKeyRange.bound([
			where,
			root,
			channel,
			from
		], [
			where,
			root,
			channel,
			to ?? 1e400
		], false, to !== null);
		const rows = (await readAll(this.history, MESSAGES, range)).filter((r) => covers(progress, r.k));
		const messages = (await openRows(this.key, rows, this.older)).sort((a, b) => a.id - b.id);
		for (const c of old) ops.drop.push(IDBKeyRange.only(c));
		for (let i = 0; i < messages.length; i += CHUNK) {
			const piece = messages.slice(i, i + CHUNK);
			ops.put.push([[
				where,
				root,
				channel,
				i === 0 ? from : piece[0].id
			], chunkOf(piece)]);
		}
	}
	async apply(ops, progress) {
		const sealed = await Promise.all(ops.put.map(async ([k, chunk]) => ({
			k,
			...await seal(this.key, chunk, chunkPlace(k))
		})));
		await transaction(this.db, "readwrite", async (tx) => {
			const chunks = tx.objectStore(CHUNKS);
			for (const range of ops.drop) chunks.delete(range);
			for (const row of sealed) chunks.put(row);
			if (progress) tx.objectStore(STATE).put(progress, PROGRESS);
		});
	}
};
function chunkPlace(k) {
	return ["search", ...k];
}
function chunkOf(messages) {
	return {
		words: [...new Set(messages.flatMap(messageWords))],
		count: messages.length,
		last: Math.max(...messages.map((m) => m.serverTime))
	};
}
function covers(progress, k) {
	return progress.done || progress.after !== null && indexedDB.cmp(k, progress.after) <= 0;
}
export { AuthMissing, FILES_LIMIT, HISTORY_LIMIT, Held, History, IDLE_MINUTES, LockGone, NoRoom, RemoteWrong, StaleKey, StorageClosed, Store, WrongUnlock, changePushNames, edits, fingerSecret, isFull, sameBytes, sha256, socialDefaults, storageFailed, systemPinSecret, upgrade, wasAborted };
