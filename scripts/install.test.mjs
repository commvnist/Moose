// deploy/install.sh: it starts moose-host only out of a release that Moose's
// keys signed, whole and no older than itself. With stand-ins for the machine,
// and a made-up key in the place of Moose's.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";

const script = readFileSync(new URL("../deploy/install.sh", import.meta.url), "utf8");
const dir = mkdtempSync(join(tmpdir(), "moose-install-"));
after(() => rmSync(dir, { recursive: true, force: true }));
const [bin, page, work] = ["bin", "page", "var"].map((name) => {
  mkdirSync(join(dir, name));
  return join(dir, name);
});
const program = (name, text) => {
  writeFileSync(join(bin, name), `#!/bin/sh\n${text}\n`);
  chmodSync(join(bin, name), 0o755);
};
program("id", 'echo "${WHO:-0}"');
program("uname", '[ "$1" = -s ] && echo Linux || echo "${ARCH:-x86_64}"');
program("docker", '[ "$1" = compose ] || echo "${DOCKER:-29.1.0}"');
// As curl is called in install.sh.
program("curl", 'while [ $# -gt 1 ]; do [ "$1" != -o ] || out="$2"; shift; done\necho "$1" >> "$PAGE/../asked"\n[ -f "$PAGE/${1##*/}" ] && cp "$PAGE/${1##*/}" "$out"');
for (const key of ["moose", "second", "stranger"]) execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", join(dir, key)]);

const replaced = (text, from, to) => {
  assert.ok(text.includes(from), from);
  return text.replaceAll(from, to);
};
const signer = (key) => `releases@moose namespaces="git,moose-release" ${readFileSync(join(dir, `${key}.pub`), "utf8").trim()} test`;
/// install.sh with these keys, and folders of this test's.
function its(...keys) {
  let text = replaced(script, "/run/systemd/system", bin);
  text = replaced(text, "/var/lib/moose-install", join(work, "moose-install"));
  text = text.replace(/^# Needed: 1$/m, `# Needed: ${keys.length}`).replace(/^releases@moose .*$/m, keys.map(signer).join("\n"));
  return text.replace(/^OWN_VERSION=.*$/m, "OWN_VERSION=1.10.0");
}

const sum = (data) => createHash("sha256").update(data).digest("hex");
/// A release on the page, signed by these.
function publish(version, ...keys) {
  rmSync(page, { recursive: true });
  mkdirSync(page);
  const files = { RELEASE: `Moose v${version}\n`, "moose-host-linux-amd64": '#!/bin/sh\nprintf "%s|" "$@"\ncat\nexit 3\n' };
  for (const [name, text] of Object.entries(files)) writeFileSync(join(page, name), text);
  const sums = Object.entries(files).map(([name, text]) => `${sum(text)}  ${name}\n`).join("");
  writeFileSync(join(page, "SHA256SUMS"), sums);
  keys.forEach((key, i) => {
    writeFileSync(join(dir, "SHA256SUMS"), sums);
    rmSync(join(dir, "SHA256SUMS.sig"), { force: true });
    execFileSync("ssh-keygen", ["-Y", "sign", "-q", "-f", join(dir, key), "-n", "moose-release", join(dir, "SHA256SUMS")], { stdio: "ignore" });
    writeFileSync(join(page, `SHA256SUMS.sig${i ? i + 1 : ""}`), readFileSync(join(dir, "SHA256SUMS.sig")));
  });
}
function run(text, words = ["chat.example.org"], env = {}, input = "") {
  const at = join(dir, "install.sh");
  writeFileSync(at, text);
  const { status, stdout, stderr } = spawnSync("sh", [at, ...words], { env: { PATH: `${bin}:${process.env.PATH}`, PAGE: page, ...env }, encoding: "utf8", input });
  assert.deepEqual(readdirSync(work), [], "nothing is left");
  return { status, stdout, stderr };
}
const stops = (said, why) => {
  assert.equal(said.status, 1, said.stderr);
  assert.match(said.stderr, why);
  assert.equal(said.stdout, "", "nothing of it ran");
};

test("install.sh: a signed release's moose-host runs, with the words and what comes by stdin", () => {
  publish("1.10.0", "moose");
  const ran = run(its("moose"), ["chat.example.org", "MOOSE_TLS=internal"], {}, "stdin");
  assert.deepEqual([ran.status, ran.stdout], [3, "install|chat.example.org|MOOSE_TLS=internal|stdin"], ran.stderr);
  assert.match(readFileSync(join(dir, "asked"), "utf8"), /^https:\/\/github\.com\/commvnist\/Moose\/releases\/latest\/download\/SHA256SUMS$/m);
  // From a folder, which moose-host is told of too.
  assert.equal(run(its("moose"), ["import", "-"], { MOOSE_SOURCE: page }, "x").stdout, `import|-|MOOSE_SOURCE=${page}|x`);
  // What its owner built is signed by nobody.
  publish("1.10.0");
  assert.equal(run(its("moose"), ["a.example.org"], { MOOSE_SOURCE: `built:${page}` }).stdout, `install|a.example.org|MOOSE_SOURCE=built:${page}|`);
  stops(run(its("moose"), ["a.example.org"], { MOOSE_SOURCE: page }), /no SHA256SUMS\.sig/);
});

test("install.sh: nothing runs of a release that isn't signed, whole or new enough", () => {
  publish("1.10.0", "stranger");
  stops(run(its("moose")), /isn't signed by Moose's release key/);
  publish("1.10.0");
  stops(run(its("moose")), /couldn't get SHA256SUMS\.sig/);
  publish("1.9.9", "moose");
  stops(run(its("moose")), /this is the release 1\.9\.9, and the script is of 1\.10\.0/);
  for (const name of ["moose-host-linux-amd64", "RELEASE"]) {
    publish("1.11.0", "moose");
    const whole = readFileSync(join(page, name));
    writeFileSync(join(page, name), whole.subarray(0, whole.length - 2));
    stops(run(its("moose")), new RegExp(`${name} isn't the one that was signed`));
  }
  publish("1.11.0", "moose");
  writeFileSync(join(page, "SHA256SUMS"), readFileSync(join(page, "SHA256SUMS"), "utf8").replace(/^./, "x"));
  stops(run(its("moose")), /isn't signed/);
});

test("install.sh: where two keys have to sign, one of them twice is not enough", () => {
  const both = its("moose", "second");
  publish("1.10.0", "moose", "second");
  assert.equal(run(both).status, 3);
  publish("1.10.0", "moose", "moose");
  stops(run(both), /by one key/);
  publish("1.10.0", "moose");
  stops(run(both), /SHA256SUMS\.sig2/);
});

test("install.sh: a script that was cut off on its way does nothing", () => {
  publish("1.10.0", "moose");
  const text = its("moose");
  rmSync(join(dir, "asked"), { force: true });
  const lines = text.trimEnd().split("\n");
  for (let n = 1; n < lines.length; n += 1) {
    const { stdout } = run(`${lines.slice(0, n).join("\n")}\n`);
    assert.equal(stdout, "", `after line ${n}`);
  }
  assert.ok(!existsSync(join(dir, "asked")), "nothing was fetched");
});

test("install.sh: a machine that can't run a server is told why, before anything is fetched", () => {
  publish("1.10.0", "moose");
  rmSync(join(dir, "asked"), { force: true });
  const text = its("moose");
  stops(run(text, undefined, { WHO: "1000" }), /needs root/);
  stops(run(text, undefined, { ARCH: "aarch64" }), /64-bit PC/);
  stops(run(text, undefined, { DOCKER: "24.0.7" }), /needs 25 or newer/);
  stops(run(text, ["chat"]), /no name of a server/);
  stops(run(text, ["--key-file", "x"]), /name comes first/);
  assert.equal(run(text, []).status, 2);
  assert.ok(!existsSync(join(dir, "asked")));
});

test("install.sh has the keys of deploy/release-signers, and stays short", () => {
  const keys = (text) => text.split("\n").filter((line) => /^(releases@moose |# Needed: )/.test(line));
  assert.deepEqual(keys(script), keys(readFileSync(new URL("../deploy/release-signers", import.meta.url), "utf8")));
  assert.ok(script.split("\n").length <= 300);
});
