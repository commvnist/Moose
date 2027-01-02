// Checks that each SQL table in the server is written by one owning service.
//
// A service is a top-level module of crates/server/src (`account`, `community`,
// `delivery`, ...). A file in a service's directory belongs to that service
// (`account/signin.rs` is `account`). SQL under crates/server/migrations is
// the historical `migrations` writer and is pinned separately in
// HISTORICAL_SQL, so a new migration that writes another table must be
// deliberate too.
//
// Writes are INSERT INTO, UPDATE, DELETE FROM, TRUNCATE, COPY, MERGE INTO and
// REPLACE INTO statements in production Rust string literals (inline
// `#[cfg(test)]` code is ignored) and in `.sql` files (comments stripped).
// SQL keywords and unquoted table names are matched case-insensitively.
//
// OWNERS pins the owning service of every table, so a table with one writer
// cannot quietly move to another service when its writer file moves. A table
// written by more than one service must be listed in SHARED with its owner
// and each other writer's reason. A new table with two writers, a new writer
// for a shared table, or an owner change fails: call the owner's Rust
// interface, or add a deliberate SHARED/OWNERS entry explaining why the write
// belongs elsewhere. Shared entries are also checked for stale writers.
//
// `{table}` placeholders are filled from arrays/computations the scanner
// cannot see statically; DYNAMIC_TABLES names the tables each helper writes.
// A new placeholder file must be added there so its writes are checked too.
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../crates/server/src/", import.meta.url));
const SERVER = fileURLToPath(new URL("../crates/server/", import.meta.url));
const MIGRATIONS = fileURLToPath(new URL("../crates/server/migrations/", import.meta.url));

/// Tables written through a `{table}` SQL placeholder, by file. Keep in step
/// with the table arrays beside each format! call.
const DYNAMIC_TABLES = {
  // federation/failover.rs: contact_table() returns founding_contact for space 0, else peer_contact.
  "federation/failover.rs": ["peer_contact", "founding_contact"],
  // account/operator.rs: account deletion/suspension loops over these tables.
  "account/operator.rs": ["removed_devices", "announced_moves"],
  // account.rs: an account returning here clears lapses on these tables.
  "account.rs": ["removed_devices", "announced_moves"],
  // account/signin.rs: renewing a sign-in moves its notices and seen marks.
  "account/signin.rs": ["account_notices", "account_notices_seen"],
};

/// Every SQL table and the one service that owns its writes.
const OWNERS = {
  allowances: "operations",
  sent_sums: "media",
  free_tokens: "delivery",
  slow_turns: "delivery",
  read_passes: "media",
  account_admissions: "account",
  account_member_keys: "account",
  account_notices: "account",
  account_notices_seen: "account",
  account_sessions: "account",
  account_settings: "directory",
  account_wraps: "account",
  announced_moves: "account",
  attestations: "community",
  ban_prefixes: "community",
  blobs: "media",
  call_commits: "migrations",
  call_rooms: "calls",
  ceremonies: "account",
  claimed_key_packages: "delivery",
  closed_identities: "account",
  closed_names: "account",
  commit_leases: "delivery",
  commit_pace: "delivery",
  commit_senders: "delivery",
  deleted_sends: "delivery",
  device_locks: "account",
  doors: "account",
  file_sets: "media",
  failover_notices: "federation",
  founding_contact: "federation",
  founding_superseded: "federation",
  governance_log: "community",
  group_commits: "delivery",
  group_segments: "delivery",
  groups: "delivery",
  home_accounts: "account",
  host_asks: "operations",
  host_troubles: "operations",
  identities: "directory",
  identity_rotations: "account",
  inbox_contacts: "directory",
  inbox_items: "directory",
  key_packages: "delivery",
  keyring_answers: "delivery",
  link_messages: "account",
  link_relays: "account",
  listed_devices: "directory",
  media_usage: "media",
  member_presence: "community",
  member_statuses: "presence",
  messages: "delivery",
  move_refusals: "federation",
  moves_allowed: "account",
  network_lists: "federation",
  password_requests: "account",
  peer_contact: "federation",
  peers: "federation",
  profiles: "directory",
  push_subscriptions: "notify",
  push_tokens: "notify",
  push_vapid: "notify",
  push_waiting: "notify",
  push_wakes: "notify",
  reach_reports: "federation",
  removed_devices: "account",
  report_copies: "reports",
  report_keys: "reports",
  reports: "reports",
  senders_forgotten: "delivery",
  server_alive: "account",
  server_key: "federation",
  server_settings: "db",
  sign_in_places: "account",
  signed_out_devices: "account",
  space_replicas: "community",
  spaces: "community",
  spent_tokens: "delivery",
  tokens_ended: "delivery",
  takeovers: "community",
  token_key: "delivery",
  vault_pieces: "account",
  vault_versions: "account",
};

/// Tables written by more than one production service: owner, then each other
/// writer and why it must write the table directly.
const SHARED = {
  account_sessions: {
    owner: "account",
    others: { db: "a restored database gives up sign-ins that ended since its backup" },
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
  claimed_key_packages: {
    owner: "delivery",
    others: {
      account: "operator deletion clears keys",
      db: "startup drops old call claims",
    },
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
      federation: "copies remember lost deletions and move markers with the space",
    },
  },
  failover_notices: {
    owner: "federation",
    others: { community: "a failover entry opens its notice" },
  },
  file_sets: {
    owner: "media",
    others: { delivery: "a deleted space or channel takes its unfinished sets" },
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
    others: { federation: "copies and failover move segments" },
  },
  groups: {
    owner: "delivery",
    others: { federation: "copies and failover move groups" },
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
      federation: "copies set old messages aside and move messages",
    },
  },
  password_requests: {
    owner: "account",
    others: { db: "a restored database gives up the requests that were open" },
  },
  push_wakes: {
    owner: "notify",
    others: { account: "operator deletion clears wakes" },
  },
  reports: {
    owner: "reports",
    others: {
      federation: "copies set reported messages aside and move reports",
    },
  },
  server_settings: {
    owner: "db",
    others: {
      community: "writes its own community setting",
    },
  },
  spaces: {
    owner: "community",
    others: {
      db: "startup upgrade seeds and repairs space rows",
      federation: "copies, failover, moves and replicas record their state on the space",
    },
  },
  tokens_ended: {
    owner: "delivery",
    others: { db: "a restored database goes past the number of the one in use" },
  },
  vault_versions: {
    owner: "account",
    others: { db: "a restored database goes past every version that devices saw" },
  },
};

/// Tables historical `.sql` migrations write (service `migrations`). A new
/// migration writing a table not listed here fails until it is added with the
/// reason; a listed table no migration writes any more is stale.
const HISTORICAL_SQL = new Set([
  "account_sessions",
  "call_commits",
  "claimed_key_packages",
  "failover_notices",
  "group_segments",
  "home_accounts",
  "inbox_items",
  "key_packages",
  "media_usage",
  // Lets go of the senders that were kept for a while only.
  "messages",
  "senders_forgotten",
  "sign_in_places",
  "tokens_ended",
]);

const RESERVED = new Set([
  "set", "skip", "locked", "of", "nowait", "only", "values", "select", "table", "where",
  "returning", "into", "from", "cascade", "action",
]);

function filesUnder(dir, filter, base = "") {
  const entries = readdirSync(dir, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const rel = base ? `${base}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...filesUnder(`${dir}/${entry.name}`, filter, rel));
    else if (filter(entry.name)) files.push(rel.split("\\").join("/"));
  }
  return files;
}

/// Blanks Rust comments, strings and character literals with spaces while
/// keeping newlines and positions, so only structure and braces remain.
function maskRust(text) {
  const blank = (s) => s.replace(/[^\n]/g, " ");
  let out = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    if (text.startsWith("//", i)) {
      const nl = text.indexOf("\n", i);
      const end = nl < 0 ? n : nl;
      out += blank(text.slice(i, end));
      i = end;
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
      out += blank(text.slice(i, j));
      i = j;
      continue;
    }
    const raw = /^(?:[bc])?r(#*)"/.exec(text.slice(i, i + 32));
    if (raw) {
      const endMark = `"${raw[1]}`;
      const start = i + raw[0].length;
      const close = text.indexOf(endMark, start);
      const stop = close < 0 ? n : close + endMark.length;
      out += blank(text.slice(i, stop));
      i = stop;
      continue;
    }
    if (text[i] === '"' || ((text[i] === "b" || text[i] === "c") && text[i + 1] === '"')) {
      let j = i + (text[i] === '"' ? 1 : 2);
      while (j < n) {
        if (text[j] === "\\") { j += 2; continue; }
        if (text[j] === '"') { j++; break; }
        j++;
      }
      out += blank(text.slice(i, Math.min(j, n)));
      i = Math.min(j, n);
      continue;
    }
    if (text[i] === "'") {
      let j = -1;
      if (text[i + 1] === "\\") {
        j = i + 2;
        while (j < n && text[j] !== "'" && text[j] !== "\n") j++;
        if (text[j] === "'") j++;
        else j = -1;
      } else if (text[i + 2] === "'") {
        j = i + 3;
      }
      if (j > 0) {
        out += blank(text.slice(i, j));
        i = j;
        continue;
      }
      // A lifetime: kept, so that positions in the mask stay those in the text.
    }
    out += text[i];
    i++;
  }
  return out;
}

/// Removes only `#[cfg(test)] mod ...` items from production Rust, never
/// truncating at an earlier `#[cfg(test)]` item that is not a module. Keeps
/// newlines so SQL line numbers stay right.
export function stripTestModules(text) {
  const masked = maskRust(text);
  const chars = text.split("");
  const marker = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*[{;]/g;
  for (;;) {
    const match = marker.exec(masked);
    if (!match) break;
    const start = match.index;
    let end;
    if (masked[match.index + match[0].length - 1] === ";") {
      end = match.index + match[0].length;
    } else {
      const open = match.index + match[0].length - 1;
      let depth = 0;
      let j = open;
      for (; j < masked.length; j++) {
        if (masked[j] === "{") depth++;
        else if (masked[j] === "}" && --depth === 0) { j++; break; }
      }
      end = Math.min(j, masked.length);
    }
    for (let i = start; i < end; i++) if (chars[i] !== "\n") chars[i] = " ";
    marker.lastIndex = end;
  }
  return chars.join("");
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

/// Strips SQL comments and keeps line breaks so prose isn't read as a write.
function stripSqlComments(sql) {
  return sql
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "))
    .replace(/--[^\n]*/g, "");
}

const IDENT = "(?:\"(?:[^\"]|\"\")+\"|`[^`]+`|[A-Za-z_{][\\w${}]*(?:\\s*\\.\\s*(?:\"(?:[^\"]|\"\")+\"|`[^`]+`|[A-Za-z_{][\\w${}]*))?)";
const WRITE = "INSERT\\s+INTO|UPDATE|DELETE\\s+FROM|TRUNCATE(?:\\s+TABLE)?|COPY|MERGE\\s+INTO|REPLACE\\s+INTO";
const STATEMENT = new RegExp(`^\\s*(${WRITE})\\s+(?:ONLY\\s+)?(${IDENT})`, "i");
const IN_WITH = new RegExp(`\\b(${WRITE})\\s+(?:ONLY\\s+)?(${IDENT})`, "gi");

function tableNames(raw) {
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
  return parts[parts.length - 1].trim().replace(/^["`]|["`]$/g, "").toLowerCase();
}

/// Whether the text after a matched verb and table looks like that SQL
/// statement rather than a sentence such as "Update the app and try again".
function sqlShape(verb, rest) {
  const v = verb.replace(/\s+/g, " ").toUpperCase();
  if (v === "UPDATE") return /\bSET\b/i.test(rest);
  if (v === "DELETE FROM" || v === "TRUNCATE" || v === "TRUNCATE TABLE") {
    return /^\s*(?:WHERE\b|USING\b|RETURNING\b|CASCADE\b|RESTART\b|CONTINUE\b|IDENTITY\b|;|$)/i.test(rest);
  }
  if (v === "INSERT INTO" || v === "REPLACE INTO" || v === "MERGE INTO") {
    return /^\s*(?:\(|VALUES\b|SELECT\b|DEFAULT\b|OVERRIDING\b|WITH\b|;|$)/i.test(rest);
  }
  return true;
}

function writesIn(sql, file, line, add, dynamicTables = DYNAMIC_TABLES, usedDynamic = null) {
  const clean = stripSqlComments(sql);
  for (const statement of clean.split(";")) {
    const trimmed = statement.trim();
    if (!trimmed) continue;
    let hits = [];
    const match = STATEMENT.exec(trimmed);
    if (match) {
      if (sqlShape(match[1], trimmed.slice(match[0].length))) hits.push([match[1], match[2]]);
    } else if (/^WITH\b/i.test(trimmed)) {
      IN_WITH.lastIndex = 0;
      for (const m of trimmed.matchAll(IN_WITH)) {
        const before = trimmed.slice(0, m.index);
        // ON UPDATE CASCADE and DO UPDATE SET belong to another statement.
        if (/(?:^|\W)(?:ON|DO|FOR)\s+$/i.test(before)) continue;
        if (!sqlShape(m[1], trimmed.slice(m.index + m[0].length))) continue;
        hits.push([m[1], m[2]]);
      }
    }
    for (const [verb, rawTarget] of hits) {
      const target = tableNames(rawTarget);
      if (RESERVED.has(target)) continue;
      if (target.includes("{")) {
        if (!target.includes("{table}")) {
          throw new Error(`${file}:${line}: unknown SQL table placeholder ${rawTarget}`);
        }
        const targets = dynamicTables[file];
        if (!targets) {
          throw new Error(`${file}:${line}: SQL writes through {table}; add its tables to DYNAMIC_TABLES`);
        }
        usedDynamic?.add(file);
        for (const table of targets) add(table.toLowerCase(), verb.toUpperCase(), file, line);
      } else {
        add(target, verb.toUpperCase(), file, line);
      }
    }
  }
}

function readRustFiles() {
  return filesUnder(ROOT, (name) => name.endsWith(".rs")).map((file) => ({
    file,
    text: readFileSync(new URL(file, new URL("../crates/server/src/", import.meta.url)), "utf8"),
  }));
}

function readSqlFiles() {
  return filesUnder(MIGRATIONS, (name) => name.endsWith(".sql")).map((file) => ({
    file: `migrations/${file}`,
    text: readFileSync(new URL(file, new URL("../crates/server/migrations/", import.meta.url)), "utf8"),
  }));
}

/// Checks table ownership and shared writers for `rustFiles`/`sqlFiles`, or
/// the repository when they are not supplied (the hook tests use fixtures).
export function checkTableWriters(options = {}) {
  const owners = options.owners ?? OWNERS;
  const shared = options.shared ?? SHARED;
  const dynamicTables = options.dynamicTables ?? DYNAMIC_TABLES;
  const historicalSql = options.historicalSql ?? HISTORICAL_SQL;
  const rustFiles = options.rustFiles ?? readRustFiles();
  const sqlFiles = options.sqlFiles ?? readSqlFiles();

  const byTable = new Map();
  const usedDynamic = new Set();
  const addWrite = (table, verb, file, line) => {
    if (!byTable.has(table)) byTable.set(table, new Map());
    const services = byTable.get(table);
    const service = file.startsWith("migrations/")
      ? "migrations"
      : file.split("/")[0].replace(/\.rs$/, "").replace(/\.sql$/, "");
    if (!services.has(service)) services.set(service, []);
    services.get(service).push({ file, line, verb });
  };

  for (const { file, text } of rustFiles) {
    const production = stripTestModules(text);
    for (const { line, value } of rustStrings(production, file)) {
      writesIn(value, file, line, addWrite, dynamicTables, usedDynamic);
    }
  }
  for (const { file, text } of sqlFiles) {
    writesIn(text, file, 1, addWrite, dynamicTables, usedDynamic);
  }

  if (options.printOwners) {
    const printed = {};
    for (const [table, services] of [...byTable].sort(([a], [b]) => a.localeCompare(b))) {
      const production = [...services.keys()].filter((s) => s !== "migrations");
      printed[table] = production.length === 1 ? production[0] : (shared[table]?.owner ?? "?");
    }
    console.log(JSON.stringify(printed, null, 2));
    return { problems: [], byTable };
  }

  const problems = [];
  for (const [table, services] of [...byTable].sort(([a], [b]) => a.localeCompare(b))) {
    const expected = owners[table];
    if (!expected) {
      problems.push(`${table} is not in OWNERS; assign its owning service: written by ${[...services.keys()].join(", ")}`);
      continue;
    }
    if (expected === "migrations") {
      if (!services.has("migrations")) problems.push(`OWNERS says ${table} is owned by migrations, but no .sql file writes it`);
      if ([...services.keys()].some((s) => s !== "migrations")) {
        problems.push(`${table} is owned by migrations but also written by ${[...services.keys()].filter((s) => s !== "migrations").join(", ")}`);
      }
      continue;
    }
    if (!services.has(expected)) {
      const who = [...services.keys()].join(", ");
      problems.push(`${table} is owned by ${expected}, but only ${who} writes it (a table may not move to another service unnoticed)`);
      continue;
    }
    const entry = shared[table];
    const others = new Set(Object.keys(entry?.others ?? {}));
    for (const [service, writes] of services) {
      if (service === "migrations") {
        if (!historicalSql.has(table)) {
          problems.push(`migrations writes ${table} (${writes[0].file}:${writes[0].line}), which is not in HISTORICAL_SQL`);
        }
        continue;
      }
      if (service === expected) continue;
      if (!entry) {
        problems.push(`${table} is written by ${service} as well as owner ${expected}; list it in SHARED with its reason`);
      } else if (!others.has(service)) {
        const where = writes.slice(0, 3).map((w) => `${w.file}:${w.line} (${w.verb})`).join(", ");
        problems.push(`${table} has an unexpected writer ${service} (${where}); owner/allowed: ${expected}, ${[...others].join(", ")}`);
      }
    }
    if (entry) {
      if (entry.owner !== expected) problems.push(`SHARED says ${table} is owned by ${entry.owner}, but OWNERS says ${expected}`);
      for (const service of others) {
        if (!services.has(service)) problems.push(`SHARED lists ${service} as a writer of ${table}, but it no longer writes it (stale entry)`);
      }
      if ([...services.keys()].filter((s) => s !== "migrations").length <= 1) {
        problems.push(`SHARED lists ${table}, but only ${expected} still writes it (stale entry)`);
      }
    }
  }
  for (const table of Object.keys(owners)) {
    if (!byTable.has(table)) problems.push(`OWNERS names table ${table}, but no SQL write names it (stale entry)`);
  }
  for (const table of Object.keys(shared)) {
    if (!owners[table]) problems.push(`SHARED names table ${table}, but OWNERS does not`);
  }
  for (const table of historicalSql) {
    if (!byTable.get(table)?.has("migrations")) problems.push(`HISTORICAL_SQL names ${table}, but no migration writes it (stale entry)`);
  }
  for (const file of Object.keys(dynamicTables)) {
    if (!usedDynamic.has(file)) {
      problems.push(`DYNAMIC_TABLES names ${file}, but it has no SQL write through {table} (stale entry)`);
    }
  }
  return { problems, byTable };
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const printOwners = process.argv.includes("--print-owners");
  const { problems, byTable } = checkTableWriters({ printOwners });
  if (printOwners) process.exit(0);
  if (problems.length) {
    console.error(`SQL table writers cross service boundaries:\n${problems.map((p) => `  ${p}`).join("\n")}`);
    process.exit(1);
  }
  const sharedCount = [...byTable.values()].filter((services) =>
    [...services.keys()].filter((s) => s !== "migrations").length > 1).length;
  console.log(`Server SQL tables have one owning service (${byTable.size} tables, ${sharedCount} with documented shared writers, ${HISTORICAL_SQL.size} with historical migration writes).`);
}
