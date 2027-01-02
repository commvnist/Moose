// Pins the strings that may not change by accident, because something
// outlives them: signatures already made, keys derived from them, data
// under them, or another version at the other end. Changing one is a
// breaking change, made here on purpose. Part of `npm run check`.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const ID = "io.github.commvnist.moose";
const JAVA = "android/native/app/src/main/java/io/github/commvnist/moose";
const at = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));

/// What is signed, hashed, derived from or bound into a cipher: exactly
/// these, wherever they stand. Adding a use adds its line here.
const PROTOCOL = [
  // Signatures (crates/crypto/src/keys.rs).
  ..."device-certificate,identity-document,rotation-statement,recovery-change,login-challenge,community-entry,attestation,vouch,message,inbox-item,move-proof,server-card,load-card,call-ticket,call-ask,call-setup,ticket-presentation,peer-request,copy-grant,hub-request,network-list,reachability,invite-proof,member-binding,report-key,bot-card,session-proof,notice-answer,hand-over,recovery-order,device-order,recovery-account,safety-number,device-start,device-details,member-status"
    // Vaults, recovery, messages, names, tokens, reports, bots and files.
    .concat(",vault-wrap passkey,vault-wrap password,account-code,vault-wrap recovery,recovery sign,recovery seal,recovery account,member-device,member-recovery,member-salt,identity-commitment")
    .concat(",epoch-key,channel-key,envelope,key-commitment,key-mark,told-key,told-link,told-by,told-to,keyring,head,message ref,committer,names-key,names-key derive")
    .concat(",name community,name category,name channel,name topic,name role,name nickname,name ban-reason,name reason,name profile,name older-key,name status,name tag")
    .concat(",friend door,bot command,invite code key,report seal,report,send-token,token-key,attach-secret,delete-secret,delete-tag,sealed-send-id,control-send-id,allowances")
    // Getting an account back through friends (crates/identity/src/helpers.rs).
    .concat(",helper-token,helper-share,helper-answer,helper-box,helper-pass,helper-code,helper-code-mask,helper-tie,helper-set,helper-drop,helper-request")
    // Giving frame keys in a call (crates/e2ee/src/call_keys.rs).
    .concat(",call-setup\\0,call-key")
    // The web app's passkeys and device lock.
    .concat(",vault prf salt 000001,device-lock kek,device-lock auth,device-lock share,device-lock wrap,device-lock system-pin,device-lock finger,recovery-copy")
    .split(",")
    .map((use) => `moose.v1 ${use}`),
  // Linking a device (crates/identity/src/link.rs).
  ...["to the signed-in device", "to the new device", "code", "key"].map((use) => `moose link v2: ${use}`),
];

/// What is stored, or read by another server or version, by the file that
/// holds it: the text must stand there as it is.
const KEPT = {
  // Between servers, and between app and server.
  "crates/server/src/lib.rs": ["rotation/{key}", "profile/{name}", "id/{name}", "server", "load", "network"]
    .map((path) => `"/.well-known/moose/${path}"`)
    .concat(`"moose:{}:{database}:"`),
  "crates/server/src/federation/peer.rs": [`"moose-peer"`, `"moose-grant"`],
  "crates/server/src/federation/servers.rs": [`"/.well-known/moose/server"`],
  "crates/server/src/operations/config.rs": [`"moose-network:"`],
  "crates/server/src/federation/network.rs": [`"/.well-known/moose/network"`],
  "crates/bot/src/lib.rs": [`"x-moose-signature"`],
  "crates/crypto/src/keys.rs": [`"moose-verify:1:"`],
  "crates/proto/src/lib.rs": [`moose.v1`],
  "web/src/worker/placing.ts": [`/.well-known/moose/load`],
  "web/src/worker/profiles.ts": [`/.well-known/moose/profile/`],
  "web/src/worker.ts": ["server", "id/", "rotation/"]
    .map((path) => `/.well-known/moose/${path}`)
    // Between two tabs.
    .concat(`"moose-lock"`, `"moose-key-store"`, `"moose-recovery"`, `"moose-recovery-copy"`)
    // In the account's vault, which every device of it reads.
    .concat(`"device-key/"`),
  "web/src/entry/Onboarding.tsx": [`"moose-move"`, `"moose-move-ready"`],
  "web/src/Settings.tsx": [`"moose-move"`, `"moose-move-ready"`],
  // In the browser: a new name opens an empty database, or forgets a choice.
  "web/src/shared/store/connection.ts": [`"moose"`, `"moose-history"`, `"moose-search"`, `"moose-push"`],
  "web/src/shared/store/lock.ts": [`RECOVERY_COPY = "recovery-copy"`],
  "web/src/shared/store/searchIndex.ts": [`"moose-search-index"`],
  "web/src/shared/store/history.ts": [`DUE = "due"`, `NAMES = "names"`, `ANSWERS = "answers"`, `LINKED = "linked"`],
  "web/src/shared/storageNames.ts": [
    `HAD_ACCOUNT = "moose.hadAccount"`,
    `APPEARANCE = "moose.appearance"`,
    `SOUNDS = "moose.sounds"`,
    `VOICE = "moose.voice"`,
    `CALL_VOLUMES = "moose.callVolumes"`,
    `PREVIEWS = "moose.previews"`,
    `OWN_EMOJI = "moose.emoji"`,
    `EMOJI_TONE = "moose.emoji.tone"`,
    `NOTICES = "moose.notices"`,
    `NOTIFY_OFFER = "moose-notify-offer"`,
    `PASSWORD_LATER = "moose.passwordLater"`,
    `MACHINE = "moose.machine"`,
    `SETUP = "moose.setup"`,
    `DATA_SEEN = "moose.dataSeen"`,
    `ADMIN_SEEN = "moose.adminSeen"`,
  ],
  "web/src/shared/moveTries.ts": [`"moose-move-tries"`],
  "web/sw/sw.js": [`\`moose-\${RELEASE}\``, `startsWith("moose-")`, `"moose-push"`],
  "web/public/manifest.webmanifest": ['"id": "/"'],
  // The apps: another id is another app beside the first, without its data.
  "android/native/app/build.gradle": [`applicationId "${ID}"`],
  "android/capacitor.config.json": [`"appId": "${ID}"`],
  "android/native/app/src/main/AndroidManifest.xml": [`android:scheme="moose"`],
  // The servers saved in the Android app, and the links it opens.
  [`${JAVA}/Servers.java`]: [`getSharedPreferences("moose"`],
  // The page's way to the system's key store, and the key there: under
  // another alias nothing sealed before opens.
  [`${JAVA}/KeyBridge.java`]: [`"mooseKeys"`],
  [`${JAVA}/PhoneKeys.java`]: [`"moose-device-key"`],
  "desktop/src/preload.cjs": [`"mooseDesktop"`],
  [`${JAVA}/Routes.java`]: [`"moose".equalsIgnoreCase(`],
  // The desktop app's: Electron names its data folder and its keychain
  // entry after `productName` here, and Linux its package after `name`.
  "desktop/package.json": [`"name": "moose-desktop"`, `"productName": "Moose"`, `"desktopName": "moose.desktop"`],
  "desktop/electron-builder.yml": [`appId: ${ID}\n`, `executableName: Moose\n`, `schemes: [moose]`],
  "desktop/src/main.js": [`"${ID}"`, `"moose.desktop"`, `scheme: "moose-app"`],
  // A server's own: another name starts an empty database, or none.
  "deploy/compose.yaml": [
    `name: moose\n`,
    `POSTGRES_USER: moose`,
    `POSTGRES_DB: moose`,
    `\n  moosed:\n`,
    `@postgres:5432/moose`,
    `media:/var/lib/moose/media`,
  ],
};

const problems = [];
const SOURCES = /\.(rs|ts|tsx|js)$/;
const found = new Map();
const walk = (dir) => {
  for (const entry of readdirSync(at(dir), { withFileTypes: true })) {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) {
      if (!/^(target|node_modules|wasm)$/.test(entry.name) || path === "crates/wasm") walk(path);
    } else if (SOURCES.test(entry.name)) {
      // Whole strings only, of any name: a renamed one is then a stranger
      // here, as well as missing.
      for (const [, text] of readFileSync(at(path), "utf8").matchAll(/["`]([a-z]+(?:\.v1| link v2:) [^"`\n]+)["`]/gi)) {
        if (!found.has(text)) found.set(text, path);
      }
    }
  }
};
["crates", "web/src", "web/sw"].forEach(walk);
for (const text of PROTOCOL) if (!found.has(text)) problems.push(`"${text}" is signed or derived from, and is gone`);
for (const [text, path] of found) {
  if (!PROTOCOL.includes(text)) problems.push(`"${text}" (${path}) isn't in the list: a new use needs its line, and an old one its old text`);
}
for (const [path, texts] of Object.entries(KEPT)) {
  const source = readFileSync(at(path), "utf8").replace(/\r\n/g, "\n");
  for (const text of texts) if (!source.includes(text)) problems.push(`${path} no longer holds ${text.trim()}`);
}

if (problems.length) {
  console.error(`Names that must stay (why: web/scripts/kept.mjs):\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log(`${PROTOCOL.length} protocol strings and ${Object.values(KEPT).flat().length} stored and wire names as they were.`);
