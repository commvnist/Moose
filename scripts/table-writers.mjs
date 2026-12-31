// Checks that each SQL table in the server is written by one service.
//
// A service is a top-level module of crates/server/src (`account`, `community`,
// `delivery`, ...). A file in a service's directory belongs to that service
// (`account/signin.rs` is `account`). Writes are the INSERT INTO, UPDATE,
// DELETE FROM, TRUNCATE, COPY, MERGE INTO and REPLACE INTO statements in
// production Rust string literals (inline `#[cfg(test)]` code is ignored).
//
// A table written by one service needs no entry: that service owns it. A
// table written by more than one service must be listed in SHARED below with
// its owner and each other writer's reason. Those are existing cross-cutting
// operations (copying/moving a space, operator account deletion, expiry and
// clock repair, cascading space deletion). A new table with two writers, or a
// new writer for a shared table, fails: call the owner's Rust interface, or
// add a deliberate SHARED entry explaining why the write belongs elsewhere.
//
// `{table}` placeholders are filled from arrays/computations the scanner
// cannot see statically; DYNAMIC_TABLES names the tables each helper writes.
// A new placeholder file must be added there so its writes are checked too.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../crates/server/src/", import.meta.url));

/// Tables written through a `{table}` SQL placeholder, by file. Keep in step
/// with the table arrays beside each format! call.
const DYNAMIC_TABLES = {
  // delivery/expiry.rs: contact(), times("spaces", ...), times("failover_notices", ...).
  "delivery/expiry.rs": ["spaces", "failover_notices", "peer_contact", "founding_contact"],
  // federation/failover.rs: contact_table() returns founding_contact for space 0, else peer_contact.
  "federation/failover.rs": ["peer_contact", "founding_contact"],
  // account/operator.rs: account deletion/suspension loops over these tables.
  "account/operator.rs": ["removed_devices", "announced_moves", "listed_devices", "signed_out_devices"],
  // account.rs: an account returning here clears lapses on these tables.
  "account.rs": ["removed_devices", "announced_moves"],
  // account/signin.rs: renewing a sign-in moves its notices and seen marks.
  "account/signin.rs": ["account_notices", "account_notices_seen"],
};

/// Tables written by more than one service: owner, then each other writer and
/// why it must write the table directly.
const SHARED = {
  announced_moves: {
    owner: "account",
    others: { directory: "drops moves that name an old address" },
  },
  attestations: {
    owner: "community",
    others: {
      account: "operator deletion clears keys",
      federation: "copies and failover moves carry logs",
    },
  },
  blobs: {
    owner: "media",
    others: {
      delivery: "message deletion releases files",
      federation: "copies set old messages' files aside and moves carry them",
    },
  },
  call_rooms: {
    owner: "calls",
    others: { community: "space deletion clears its calls" },
  },
  call_servers: {
    owner: "calls",
    others: { community: "space deletion clears its calls" },
  },
  claimed_key_packages: {
    owner: "delivery",
    others: {
      account: "operator deletion clears keys",
      db: "startup drops old call claims",
    },
  },
  commit_leases: {
    owner: "delivery",
    others: { community: "space and member removal cascades" },
  },
  commit_pace: {
    owner: "delivery",
    others: {
      account: "operator deletion clears pacing",
      community: "space and member removal cascades",
    },
  },
  commit_senders: {
    owner: "delivery",
    others: {
      account: "operator deletion clears senders",
      community: "space and member removal cascades",
    },
  },
  deleted_sends: {
    owner: "delivery",
    others: {
      community: "space deletion cascade",
      federation: "copies remember lost deletions and move markers with the space",
    },
  },
  doors: {
    owner: "account",
    others: { delivery: "clock repair pulls future greeting times back" },
  },
  failover_notices: {
    owner: "federation",
    others: {
      community: "a failover entry opens its notice",
      delivery: "clock repair pulls future times back",
    },
  },
  founding_contact: {
    owner: "federation",
    others: { delivery: "clock repair pulls future contact back" },
  },
  governance_log: {
    owner: "community",
    others: { federation: "copies and failover move the log" },
  },
  group_commits: {
    owner: "delivery",
    others: { federation: "copies and failover move commits" },
  },
  group_segments: {
    owner: "delivery",
    others: { community: "space deletion cascade", federation: "copies and failover move segments" },
  },
  groups: {
    owner: "delivery",
    others: { community: "space deletion cascade", federation: "copies and failover move groups" },
  },
  identities: {
    owner: "directory",
    others: { account: "account key changes store the new document, and doors record members" },
  },
  key_packages: {
    owner: "delivery",
    others: {
      account: "operator deletion clears keys",
      community: "join and removal drop stale key packages",
      db: "startup drops old call packages",
    },
  },
  keyring_answers: {
    owner: "delivery",
    others: { federation: "copies clean answers for set-aside messages" },
  },
  listed_devices: {
    owner: "directory",
    others: { account: "signing out marks a device as left, and deleting clears devices" },
  },
  member_presence: {
    owner: "community",
    others: { account: "operator deletion clears presence rows" },
  },
  member_statuses: {
    owner: "presence",
    others: {
      account: "operator deletion clears statuses",
      community: "space deletion and member removal cascade",
      federation: "copies and deletes statuses with the space",
    },
  },
  messages: {
    owner: "delivery",
    others: {
      community: "space deletion cascade",
      federation: "copies set old messages aside and move messages",
    },
  },
  peer_contact: {
    owner: "federation",
    others: { delivery: "clock repair pulls future contact back" },
  },
  push_wakes: {
    owner: "notify",
    others: { account: "operator deletion clears wakes" },
  },
  reports: {
    owner: "reports",
    others: {
      delivery: "deleting a message clears reports of it",
      federation: "copies set reported messages aside and move reports",
    },
  },
  server_settings: {
    owner: "db",
    others: {
      account: "writes its own server_alive setting",
      bus: "writes its own cross-process setting",
      community: "writes its own community setting",
      federation: "writes its own sweep setting",
    },
  },
  spaces: {
    owner: "community",
    others: {
      account: "doors record a space's door state",
      db: "startup upgrade seeds and repairs space rows",
      delivery: "clock repair pulls future space times back",
      federation: "copies, failover, moves and replicas record their state on the space",
    },
  },
  takeovers: {
    owner: "community",
    others: { federation: "copies and failover move takeovers" },
  },
  webhook_doors: {
    owner: "delivery",
    others: { account: "doors records the door a webhook post came through" },
  },
};

const RESERVED = new Set([
  "set", "skip", "locked", "of", "nowait", "only", "values", "select", "table", "where",
  "returning", "into", "from",
]);

function filesUnder(dir) {
  return readdirSync(dir, { recursive: true })
    .filter((f) => f.endsWith(".rs"))
    .map((f) => f.split("\\").join("/"))
    .sort();
}

/// Drops comments, strings, raw strings and character literals while keeping
/// the SQL string literals with their line numbers.
function rustStrings(text, file) {
  const strings = [];
  let i = 0;
  let line = 1;
  const n = text.length;
  const bump = (to) => { line += (text.slice(i, to).match(/\n/g) ?? []).length; i = to; };
  while (i < n) {
    if (text.startsWith("//", i)) {
      const nl = text.indexOf("\n", i);
      bump(nl < 0 ? n : nl);
      continue;
    }
    if (text.startsWith("/*", i)) {
      let depth = 0;
      let j = i;
      while (j < n) {
        if (text.startsWith("/*", j)) { depth++; j += 2; }
        else if (text.startsWith("*/", j)) { depth--; j += 2; if (depth === 0) break; }
        else j++;
      }
      bump(j);
      continue;
    }
    // Raw string: r"..." or r#"..."# (optionally prefixed by b or c).
    const raw = /^(?:[bc])?r(#*)"/.exec(text.slice(i, i + 32));
    if (raw) {
      const hashes = raw[1];
      const end = `"${hashes}`;
      const startLine = line;
      const start = i + raw[0].length;
      const close = text.indexOf(end, start);
      if (close < 0) throw new Error(`${file}:${line}: unterminated raw string`);
      const value = text.slice(start, close);
      line += (value.match(/\n/g) ?? []).length;
      i = close + end.length;
      strings.push({ line: startLine, value });
      continue;
    }
    // Normal string (also byte/ C string b"...").
    if (text[i] === '"' || ((text[i] === "b" || text[i] === "c") && text[i + 1] === '"')) {
      if (text[i] !== '"') i++;
      const startLine = line;
      let value = "";
      i++;
      while (i < n) {
        const c = text[i];
        if (c === "\\") {
          const next = text[i + 1];
          if (next === "\n") line++;
          value += next ?? "";
          i += 2;
          continue;
        }
        if (c === '"') { i++; break; }
        if (c === "\n") line++;
        value += c;
        i++;
      }
      strings.push({ line: startLine, value });
      continue;
    }
    // Character literal, including escapes, so a quote inside one is skipped.
    if (text[i] === "'") {
      if (text[i + 1] === "\\") {
        let j = i + 2;
        while (j < n && text[j] !== "'" && text[j] !== "\n") j++;
        if (text[j] === "'") { bump(j + 1); continue; }
      } else if (text[i + 2] === "'") {
        bump(i + 3);
        continue;
      }
      i++;
      continue;
    }
    if (text[i] === "\n") { line++; i++; continue; }
    i++;
  }
  return strings;
}

const IDENT = "(?:\"(?:[^\"]|\"\")+\"|`[^`]+`|[A-Za-z_{][\\w${}]*(?:\\s*\\.\\s*(?:\"(?:[^\"]|\"\")+\"|`[^`]+`|[A-Za-z_{][\\w${}]*))?)";
const WRITE = "INSERT\\s+INTO|UPDATE|DELETE\\s+FROM|TRUNCATE(?:\\s+TABLE)?|COPY|MERGE\\s+INTO|REPLACE\\s+INTO";
const STATEMENT = new RegExp(`^\\s*(${WRITE})\\s+(?:ONLY\\s+)?(${IDENT})`);
const IN_WITH = new RegExp(`\\b(INSERT\\s+INTO|DELETE\\s+FROM|MERGE\\s+INTO|REPLACE\\s+INTO|UPDATE)\\s+(?:ONLY\\s+)?(${IDENT})`, "g");

function tableNames(raw) {
  if (raw.includes("{")) return raw.trim();
  const parts = [];
  let current = "";
  let quote = null;
  for (let i = 0; i < raw.length; i++) {
    const c = raw[i];
    if (quote) {
      if (c === quote) quote = null;
      current += c;
    } else if (c === '"' || c === "`") {
      quote = c;
      current += c;
    } else if (c === ".") {
      parts.push(current);
      current = "";
    } else current += c;
  }
  parts.push(current);
  return parts[parts.length - 1].trim().replace(/^["`]|["`]$/g, "");
}

function writesIn(sql, file, line, add) {
  for (const statement of sql.split(";")) {
    const trimmed = statement.trim();
    if (!trimmed) continue;
    let hits = [];
    const match = STATEMENT.exec(trimmed);
    if (match) hits.push([match[1], match[2]]);
    else if (/^WITH\b/.test(trimmed)) {
      IN_WITH.lastIndex = 0;
      for (const m of trimmed.matchAll(IN_WITH)) {
        if (/^(?:DO|FOR)\s+$/i.test(trimmed.slice(Math.max(0, m.index - 8), m.index))) continue;
        hits.push([m[1], m[2]]);
      }
    }
    for (const [verb, rawTarget] of hits) {
      const target = tableNames(rawTarget);
      const lower = target.toLowerCase();
      if (RESERVED.has(lower)) continue;
      if (lower.includes("{")) {
        if (!lower.includes("{table}")) {
          throw new Error(`${file}:${line}: unknown SQL table placeholder ${rawTarget}`);
        }
        const targets = DYNAMIC_TABLES[file];
        if (!targets) {
          throw new Error(`${file}:${line}: SQL writes through {table}; add its tables to DYNAMIC_TABLES`);
        }
        for (const table of targets) add(table, verb.toUpperCase(), file, line);
      } else {
        add(target, verb.toUpperCase(), file, line);
      }
    }
  }
}

const byTable = new Map();
const addWrite = (table, verb, file, line) => {
  if (!byTable.has(table)) byTable.set(table, new Map());
  const services = byTable.get(table);
  const service = file.split("/")[0].replace(/\.rs$/, "");
  if (!services.has(service)) services.set(service, []);
  services.get(service).push({ file, line, verb });
};

for (const file of filesUnder(ROOT)) {
  let text = readFileSync(new URL(file, new URL("../crates/server/src/", import.meta.url)), "utf8");
  // Inline test modules are written last in each file; production code above them.
  const test = /(?:^|\n)#\[cfg\(test\)\]/.exec(text);
  if (test) text = text.slice(0, test.index);
  for (const { line, value } of rustStrings(text, file)) writesIn(value, file, line, addWrite);
}

const problems = [];
for (const [table, config] of Object.entries(SHARED)) {
  if (!byTable.has(table)) problems.push(`SHARED names table ${table}, but no SQL write names it`);
  else if (!byTable.get(table).has(config.owner)) {
    problems.push(`SHARED says ${table} is owned by ${config.owner}, but ${config.owner} no longer writes it`);
  }
}
for (const [table, services] of [...byTable].sort(([a], [b]) => a.localeCompare(b))) {
  if (services.size <= 1) continue;
  const entry = SHARED[table];
  if (!entry) {
    const writers = [...services].map(([service, writes]) => {
      const where = writes.slice(0, 3).map((w) => `${w.file}:${w.line} (${w.verb})`).join(", ");
      return `${service} (${where})`;
    }).join(", ");
    problems.push(`${table} is written by ${[...services.keys()].join(", ")}; assign one owner and list the justified cross-service writers in SHARED: ${writers}`);
    continue;
  }
  for (const [service, writes] of services) {
    const allowed = service === entry.owner || Object.hasOwn(entry.others ?? {}, service);
    if (allowed) continue;
    const where = writes.slice(0, 3).map((w) => `${w.file}:${w.line} (${w.verb})`).join(", ");
    const allowedNames = [entry.owner, ...Object.keys(entry.others ?? {})].join(", ");
    problems.push(`${table} has an unexpected writer ${service} (${where}); owner/allowed: ${allowedNames}`);
  }
}

if (problems.length) {
  console.error(`SQL table writers cross service boundaries:\n${problems.map((p) => `  ${p}`).join("\n")}`);
  process.exit(1);
}
const shared = [...byTable.values()].filter((services) => services.size > 1).length;
console.log(`Server SQL tables have one owning service (${byTable.size} tables, ${shared} with documented shared writers).`);
