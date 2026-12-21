// Pins the strings that carry the product's first name for good. The name
// people read may change; these may not, because something outlives them:
// signatures already made, keys derived from them, data under them, or an
// older version at the other end. Part of `npm run check`.
//
// The old name is put together here from two halves, so a search-and-replace
// over the repository changes the sources and leaves this list as it is.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const N = ["com", "voip"].join("");
const M = ["Com", "VOIP"].join("");
const ID = `io.github.commvnist.${N}`;
const JAVA = `android/native/app/src/main/java/io/github/commvnist/${N}`;
const at = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));

/// What is signed, hashed, derived from or bound into a cipher: exactly
/// these, wherever they stand. Adding a use adds its line here.
const PROTOCOL = [
  // Signatures (crates/core/src/keys.rs).
  ..."device-certificate,identity-document,rotation-statement,recovery-change,login-challenge,community-entry,attestation,vouch,message,inbox-item,move-proof,server-card,load-card,call-ticket,ticket-presentation,peer-request,copy-grant,hub-request,network-list,reachability,invite-proof,member-binding,report-key,bot-card,safety-number"
    // Vaults, recovery, messages, names, tokens, reports, bots and files.
    .concat(",vault-wrap passkey,vault-wrap password,vault-wrap recovery,recovery sign,recovery seal,member-device,member-recovery")
    .concat(",epoch-key,channel-key,envelope,key-commitment,keyring,head,message ref,committer,names-key,names-key derive")
    .concat(",name community,name category,name channel,name topic,name role,name nickname,name ban-reason,name reason,name profile")
    .concat(",bot command,invite code key,report seal,report,send-token,token-key,attach-secret,delete-secret,delete-tag,sealed-send-id")
    // The web app's passkeys and device lock.
    .concat(",vault prf salt 000001,device-lock kek,device-lock auth,device-lock share,device-lock wrap")
    .split(",")
    .map((use) => `moose.v1 ${use}`),
  // Linking a device (crates/core/src/link.rs).
  ...["to the signed-in device", "to the new device", "code"].map((use) => `moose link v1: ${use}`),
];

/// What is stored, or read by another server or version, by the file that
/// holds it: the text must stand there as it is.
const KEPT = {
  // Between servers, and between app and server.
  "crates/server/src/lib.rs": ["rotation/{key}", "profile/{name}", "id/{name}", "server", "load", "network"]
    .map((path) => `"/.well-known/moose/${path}"`)
    .concat(`"moose:{}:{database}:"`),
  "crates/server/src/peer.rs": [`"moose-peer"`, `"moose-grant"`],
  "crates/server/src/servers.rs": [`"/.well-known/moose/server"`],
  "crates/server/src/network.rs": [`"moose-network:"`, `"/.well-known/moose/network"`],
  "crates/bot/src/lib.rs": [`"x-moose-signature"`],
  "crates/core/src/keys.rs": [`"moose-verify:1:"`],
  "crates/proto/src/lib.rs": [`moose.v1`],
  "web/src/worker.ts": ["server", "load", "id/", "profile/", "rotation/"]
    .map((path) => `/.well-known/moose/${path}`)
    // Between two tabs, and the notifications' names.
    .concat(`"moose-lock"`, `"moose-push"`),
  "web/src/App.tsx": [`"moose-move"`, `"moose-move-ready"`],
  "web/src/Settings.tsx": [`"moose-move"`, `"moose-move-ready"`],
  // In the browser: a new name opens an empty database, or forgets a choice.
  "web/src/store.ts": [`"moose"`, `"moose-history"`, `"moose-search"`, `"moose-push"`, `"moose-search-index"`],
  "web/src/voice.ts": [`"moose.voice"`],
  "web/src/sounds.ts": [`"moose.sounds"`],
  "web/src/emoji.ts": [`"moose.emoji"`],
  "web/src/previews.ts": [`"moose.previews"`],
  "web/src/callVolume.ts": [`"moose.callVolumes"`],
  "web/src/appearance.ts": [`"moose.appearance"`],
  "web/src/Setup.tsx": [`"moose.setup"`],
  "web/sw/sw.js": [`\`moose-\${RELEASE}\``, `startsWith("moose-")`, `"moose-push"`],
  "web/public/manifest.webmanifest": ['"id": "/"'],
  // The apps: another id is another app beside the first, without its data.
  "android/native/app/build.gradle": [`applicationId "${ID}"`],
  "android/capacitor.config.json": [`"appId": "${ID}"`],
  "android/native/app/src/main/AndroidManifest.xml": [`android:scheme="moose"`],
  // The servers saved in the Android app, and the links it opens.
  [`${JAVA}/Servers.java`]: [`getSharedPreferences("moose"`],
  [`${JAVA}/Routes.java`]: [`"moose".equalsIgnoreCase(`],
  // The desktop app's: Electron names its data folder and its keychain
  // entry after `productName` here, and Linux its package after `name`.
  "desktop/package.json": [`"name": "${N}-desktop"`, `"productName": "${M}"`, `"desktopName": "${N}.desktop"`],
  "desktop/electron-builder.yml": [`appId: ${ID}\n`, `executableName: ${M}\n`, `schemes: [moose]`],
  "desktop/src/main.js": [`"${ID}"`, `"electron.app.${M}"`, `"${N}.desktop"`, `scheme: "moose-app"`],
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
      for (const [, text] of readFileSync(at(path), "utf8").matchAll(/["`]([a-z]+(?:\.v1| link v1:) [^"`\n]+)["`]/gi)) {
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
