// Pins the fields of the shared ClientState snapshot.
//
// ClientState is the saved state shared by every client engine module. New
// module state belongs in the module that owns it, saved in its own message
// (or field of the module's private state), not added to this large shared
// object. A new top-level field therefore fails here until the author either
// keeps the state in its owning module or deliberately updates PINNED below
// for a compatible saved-state change and explains why it belongs here.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const PROTO = fileURLToPath(new URL("../crates/proto/proto/moose/v1/client.proto", import.meta.url));

/// Every field of ClientState: number, label, type and name. Keep sorted by
/// field number; changing a type, number, name or label is also a saved-state
/// compatibility change and must be deliberate.
const PINNED = [
  [1, "singular bytes identity_seed"],
  [2, "singular bytes device_seed"],
  [3, "singular Signed document"],
  [4, "singular Signed certificate"],
  [5, "repeated Signed log"],
  [6, "repeated StoreEntry store"],
  [7, "repeated ChannelGroup groups"],
  [8, "singular bytes pinned_root"],
  [9, "singular uint64 space"],
  [10, "singular uint64 replay_from"],
  [11, "repeated SavedGroup saved_groups"],
  [12, "singular bool shared_groups"],
  [13, "singular uint64 names_at"],
  [14, "repeated GroupNames names"],
  [15, "repeated KeptMeasurements measurements"],
  [16, "repeated SentText sent"],
  [30, "repeated bytes names_keys"],
  [31, "repeated bytes member_profiles"],
  [60, "repeated HeardDeletions deletions"],
  [61, "singular bool deletions_kept"],
  [62, "singular bool deletions_whole"],
  [63, "repeated bytes names_key_told"],
  [64, "singular uint64 judges_from"],
  [65, "repeated OpenedAnyway opened_anyway"],
  [66, "singular bool introduced"],
  [67, "singular NamesKeyTelling names_key_telling"],
  [68, "singular uint64 judged_to"],
  [70, "repeated EmptyRows empty_rows"],
  [71, "repeated StatusSeen statuses_seen"],
  [72, "repeated UnansweredChange unanswered"],
  [73, "singular uint64 names_lacked_since_ms"],
  [74, "singular uint64 judged_first"],
  [80, "repeated uint64 changes_landed"],
  [81, "repeated bytes names_keys_from"],
  [90, "repeated OpenedBody opened"],
  [320, "repeated AwayAnswer away_answers"],
  [321, "repeated GroupLeft groups_left"],
  [322, "repeated GroupNoted groups_noted"],
  [323, "repeated ChannelStay channel_stays"],
  [330, "singular Unsettled unsettled"],
  [331, "repeated DeletedByAuthor deleted_lately"],
  [332, "repeated SentBefore sent_before"],
  [333, "singular uint64 times_read_anew"],
  [334, "optional uint64 stay_since"],
  [340, "repeated BehindKey behind_keys"],
  [341, "repeated LastSent last_sent"],
];

function stripComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
}

function clientStateFields(proto) {
  const clean = stripComments(proto);
  const start = /\bmessage\s+ClientState\s*\{/.exec(clean);
  if (!start) throw new Error("client.proto has no message ClientState");
  let depth = 1;
  let i = start.index + start[0].length;
  const bodyStart = i;
  for (; i < clean.length && depth > 0; i++) {
    if (clean[i] === "{") depth++;
    else if (clean[i] === "}") depth--;
  }
  if (depth !== 0) throw new Error("client.proto: unterminated ClientState message");
  const body = clean.slice(bodyStart, i - 1);
  const fields = [];
  const field = /^\s*(optional|repeated)?\s*([A-Za-z_][\w.]*)\s+([A-Za-z_]\w*)\s*=\s*(\d+)\s*;/gm;
  for (const match of body.matchAll(field)) {
    const label = match[1] ?? "singular";
    fields.push({ number: Number(match[4]), signature: `${label} ${match[2]} ${match[3]}` });
  }
  const numbers = new Set();
  const names = new Set();
  for (const f of fields) {
    if (numbers.has(f.number)) throw new Error(`client.proto: duplicate ClientState field number ${f.number}`);
    if (names.has(f.signature.split(" ").at(-1))) throw new Error(`client.proto: duplicate ClientState field name in "${f.signature}"`);
    numbers.add(f.number);
    names.add(f.signature.split(" ").at(-1));
  }
  return fields.sort((a, b) => a.number - b.number);
}

const actual = clientStateFields(readFileSync(PROTO, "utf8"));
const actualByNumber = new Map(actual.map((f) => [f.number, f]));
const pinnedByNumber = new Map(PINNED.map(([number, signature]) => [number, signature]));
const changes = [];
for (const f of actual) {
  const pinned = pinnedByNumber.get(f.number);
  if (pinned === undefined) changes.push(`  added field ${f.number}: ${f.signature}`);
  else if (pinned !== f.signature) changes.push(`  changed field ${f.number}: ${pinned} -> ${f.signature}`);
}
for (const [number, signature] of PINNED) {
  if (!actualByNumber.has(number)) changes.push(`  removed field ${number}: ${signature}`);
}
if (changes.length) {
  console.error(`ClientState changed from its pinned shared snapshot:\n${changes.join("\n")}`);
  console.error("Keep new state in the module that owns it (and its own saved message), not in this large shared object.");
  console.error("If this compatible saved-state addition is truly required, update PINNED in scripts/client-state.mjs deliberately.");
  process.exit(1);
}
console.log(`ClientState matches the pinned shared snapshot (${actual.length} fields).`);
