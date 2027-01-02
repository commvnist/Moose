// A release from the first step to the last, with what builds it replaced by
// stand-ins: that it is signed by one key or by two, that each goes on from
// the one before, and that verify-release.sh takes that and nothing else.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("..", import.meta.url));
const folders = [];
after(() => folders.forEach((folder) => rmSync(folder, { recursive: true, force: true })));

/// A small repository with Moose's release scripts and an empty page of
/// releases, where `needed` of two keys have to sign.
function maker(needed) {
  const dir = mkdtempSync(join(tmpdir(), "moose-release-"));
  folders.push(dir);
  const [repo, page, bin] = ["repo", "page", "bin"].map((name) => join(dir, name));
  const env = { ...process.env, HOME: dir, PAGE: page, PATH: `${bin}:${process.env.PATH}`, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };
  for (const who of ["AUTHOR", "COMMITTER"]) Object.assign(env, { [`GIT_${who}_NAME`]: "test", [`GIT_${who}_EMAIL`]: "test@example.org" });
  const write = (name, text) => {
    const at = join(dir, name);
    mkdirSync(join(at, ".."), { recursive: true });
    writeFileSync(at, text);
    chmodSync(at, 0o755);
  };
  const git = (...args) => execFileSync("git", args, { cwd: repo, env, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
  const run = (...args) => {
    const { status, stdout, stderr } = spawnSync("sh", args, { cwd: repo, env, encoding: "utf8" });
    return { ok: status === 0, said: stdout + stderr };
  };
  for (const key of ["first", "second", "stranger"]) execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", join(dir, key)]);
  const signers = `# Needed: ${needed}\n${["first", "second"].map((key) => `releases@moose namespaces="git,moose-release" ${readFileSync(join(dir, `${key}.pub`), "utf8").trim()} test\n`).join("")}`;

  for (const name of ["release.sh", "release-lib.sh", "release-log.sh", "verify-release.sh", "same-apps.mjs"]) cpSync(join(repository, "scripts", name), join(mkdirAt(repo, "scripts"), name));
  cpSync(join(repository, "RELEASES"), join(repo, "RELEASES"));
  write("repo/deploy/release-signers", signers);
  write("repo/deploy/back-to", "# The oldest.\n1.0.0\n");
  write("repo/.gitignore", "dist\n");
  write("repo/scripts/check.sh", "");
  // BUILT is what the apps come out as, so a test can have them differ.
  write("repo/scripts/release-apps.sh", '[ "$1" != --check ] || exit 0\n[ "$1" != --to-compare ] || shift\n[ "${BUILT:-}" != fails ] || exit 1\necho "node 24" > "$2/moose-apps.tools"\nfor f in moose-linux-x64.AppImage moose-linux-amd64.deb moose-windows-x64.exe; do echo "$f of $1${BUILT:-}" > "$2/$f"; done\nnode scripts/apk.mjs "$1" "$2/moose-android.apk"\n');
  // An app signed differently each time.
  write("repo/scripts/apk.mjs", `import { apk } from ${JSON.stringify(new URL("./made-up-apk.mjs", import.meta.url).href)};\nimport { randomBytes } from "node:crypto";\nimport { writeFileSync } from "node:fs";\nwriteFileSync(process.argv[3], apk(process.argv[2], [[0x7109871a, randomBytes(40)]]));\n`);
  write("repo/scripts/release-build.sh", 'for f in moosed-linux-amd64 moose-host-linux-amd64 moose-bot-linux-amd64 moose-web.tar.gz moose-web.files moose-web.headers moose-image-linux-amd64.tar.gz moose-age.tar.gz install.sh compose.yaml Caddyfile livekit.yaml; do echo "$f of $1" > "$2/$f"; done\n');
  write("bin/docker", '#!/bin/sh\n[ "$1" != run ] || echo "moosed $(sed -n \'s/^version = "\\(.*\\)"$/\\1/p\' Cargo.toml)"\n');
  // As curl is called in release.sh. Without a page it doesn't answer.
  write("bin/curl", '#!/bin/sh\n[ -d "$PAGE" ] || exit 7\nwhile [ $# -gt 1 ]; do [ "$1" != -o ] || out="$2"; shift; done\nfile="$PAGE/${1#*/download/}"\nif [ -f "$file" ]; then cp "$file" "$out"; printf 200; else : > "$out"; printf 404; fi\n');
  mkdirSync(page);
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", join(dir, "origin")], { env });
  execFileSync("git", ["init", "-q", "-b", "main", repo], { env });
  git("remote", "add", "origin", join(dir, "origin"));

  const commit = (what) => {
    git("add", "-A");
    git("commit", "-q", "-m", what);
    git("push", "-q", "origin", "main");
  };
  const made = (version) => join(repo, "dist/release", `v${version}`);
  return {
    repo,
    page,
    git,
    run,
    made,
    env,
    commit,
    /// The commit that a release is made from.
    prepare(version, code) {
      write("repo/Cargo.toml", `version = "${version}"\n`);
      for (const name of ["desktop", "sdk/bot"]) write(`repo/${name}/package.json`, `{\n  "version": "${version}",\n}\n`);
      write("repo/deploy/install.sh", `OWN_VERSION=${version}\nSIGNERS='\n${signers}'\n`);
      write("repo/android/native/app/build.gradle", `  versionCode ${code}\n  versionName "${version}"\n`);
      write("repo/CHANGELOG.md", `## [${version}] - 2027-01-20\n`);
      commit(version);
    },
    release: (...args) => run("scripts/release.sh", ...args, join(dir, "first")),
    releaseBy: (key, ...args) => run("scripts/release.sh", ...args, join(dir, key)),
    sign(version, key, name = "SHA256SUMS.sig2") {
      cpSync(join(made(version), "SHA256SUMS"), join(dir, "SHA256SUMS"));
      rmSync(join(dir, "SHA256SUMS.sig"), { force: true });
      execFileSync("ssh-keygen", ["-Y", "sign", "-q", "-f", join(dir, key), "-n", "moose-release", join(dir, "SHA256SUMS")], { stdio: "ignore" });
      cpSync(join(dir, "SHA256SUMS.sig"), join(made(version), name));
    },
    publish: (version) => cpSync(made(version), join(page, `v${version}`), { recursive: true }),
    /// What the maintainer does once it is out.
    note(version) {
      const said = run("scripts/release-log.sh", made(version));
      assert.ok(said.ok, said.said);
      commit(`list ${version}`);
    },
  };
}
function mkdirAt(...parts) {
  const at = join(...parts);
  mkdirSync(at, { recursive: true });
  return at;
}
const isDone = ({ ok, said }) => assert.ok(ok, said);
const stops = ({ ok, said }, why) => {
  assert.equal(ok, false, said);
  assert.match(said, why);
};

test("release by one key: each one names all before it, or isn't made", () => {
  const its = maker(1);
  its.prepare("1.0.0", 1);
  isDone(its.release("v1.0.0"));
  assert.ok(!existsSync(join(its.made("1.0.0"), "SHA256SUMS.sig2")));
  assert.match(readFileSync(join(its.made("1.0.0"), "RELEASE"), "utf8"), /^log 0 [0-9a-f]{64}$/m);
  its.publish("1.0.0");

  its.prepare("1.1.0", 2);
  stops(its.release("v1.1.0"), /v1\.0\.0's own line/);
  its.note("1.0.0");
  isDone(its.run("scripts/release-log.sh", its.made("1.0.0")));
  assert.equal(readFileSync(join(its.repo, "RELEASES"), "utf8").split("\n").length, 3, "listed once");
  // Another one is published than the one in the list, or the page doesn't answer.
  writeFileSync(join(its.page, "v1.0.0/SHA256SUMS"), "another\n");
  stops(its.release("v1.1.0"), /another v1\.0\.0 than the one that was published/);
  rmSync(its.page, { recursive: true });
  stops(its.release("v1.1.0"), /didn't answer/);
  mkdirSync(its.page);
  its.publish("1.0.0");
  isDone(its.release("--urgent", "v1.1.0"));
  assert.match(readFileSync(join(its.made("1.1.0"), "RELEASE"), "utf8"), /^back-to 1\.0\.0\nlog 1 [0-9a-f]{64}\nurgent yes$/m);
  its.git("-c", "gpg.ssh.allowedSignersFile=deploy/release-signers", "tag", "-v", "v1.1.0");
  for (const version of ["1.0.0", "1.1.0"]) isDone(its.run("scripts/verify-release.sh", its.made(version)));

  // A list with a changed line in it stops the next one, whoever wrote it.
  its.note("1.1.0");
  its.prepare("1.2.0", 3);
  const list = readFileSync(join(its.repo, "RELEASES"), "utf8");
  writeFileSync(join(its.repo, "RELEASES"), list.replace("1 1.0.0 2027-01-20", "1 1.0.0 2027-01-21"));
  its.commit("another day");
  stops(its.release("v1.2.0"), /isn't a whole list/);
  writeFileSync(join(its.repo, "deploy/back-to"), "1.3.0\n");
  its.commit("to a version that isn't there yet");
  stops(its.release("v1.2.0"), /back-to has to name/);
  // And shows at a release that was made before.
  stops(its.run("scripts/verify-release.sh", its.made("1.1.0")), /RELEASES/);
});

test("release by two keys: one_signature_is_not_enough", () => {
  const its = maker(2);
  its.prepare("1.0.0", 1);
  stops(its.releaseBy("stranger", "v1.0.0"), /isn't listed/);
  stops(its.releaseBy("second", "v1.0.0"), /first key/);
  isDone(its.release("v1.0.0"));
  assert.equal(its.git("tag", "--list"), "", "no tag yet");
  const verify = () => its.run("scripts/verify-release.sh", its.made("1.0.0"));
  stops(verify(), /no SHA256SUMS\.sig2/);
  stops(its.release("--second", "v1.0.0"), /no .*SHA256SUMS\.sig2/);
  its.sign("1.0.0", "stranger");
  stops(its.release("--second", "v1.0.0"), /verif|allowed/i);
  // same_key_twice_is_one
  its.sign("1.0.0", "first");
  stops(its.release("--second", "v1.0.0"), /by one key/);
  assert.equal(its.git("tag", "--list"), "");
  its.sign("1.0.0", "second");
  isDone(its.release("--second", "v1.0.0"));
  assert.equal(its.git("tag", "--list"), "v1.0.0");
  isDone(verify());
  // The next one goes on from it as with one key.
  its.publish("1.0.0");
  its.note("1.0.0");
  its.prepare("1.1.0", 2);
  isDone(its.release("v1.1.0"));
});

test("release that hides another is found out by the list in the repository", () => {
  const its = maker(1);
  its.prepare("1.0.0", 1);
  isDone(its.release("v1.0.0"));
  its.publish("1.0.0");
  its.note("1.0.0");
  // The same version once more, with other files, as for one person alone.
  const dir = its.made("1.0.0");
  writeFileSync(join(dir, "compose.yaml"), "false\n");
  const sum = execFileSync("sha256sum", ["compose.yaml"], { cwd: dir, encoding: "utf8" });
  const sums = readFileSync(join(dir, "SHA256SUMS"), "utf8").replace(/.*  compose\.yaml\n/, sum);
  writeFileSync(join(dir, "SHA256SUMS"), sums);
  its.sign("1.0.0", "first", "SHA256SUMS.sig");
  stops(its.run("scripts/verify-release.sh", dir), /hides a release/);
  stops(its.run("scripts/release-log.sh", dir), /isn't the list/);
});

test("release rebuilt: the server and the apps, and nothing left out unsaid", () => {
  const its = maker(1);
  its.prepare("1.0.0", 1);
  isDone(its.release("v1.0.0"));
  const dir = its.made("1.0.0");
  const rebuild = (built, how = "--rebuild") => {
    const { status, stdout, stderr } = spawnSync("sh", ["scripts/verify-release.sh", how, dir], { cwd: its.repo, env: { ...its.env, BUILT: built }, encoding: "utf8" });
    return { ok: status === 0, said: stdout + stderr };
  };
  const whole = rebuild("");
  isDone(whole);
  assert.match(whole.said, /moosed-linux-amd64: rebuilt from source to the same bytes/);
  assert.match(whole.said, /moose-android\.apk: the same bytes without the signature[^]*All four apps are the same/);
  stops(rebuild(" other"), /moose-linux-amd64\.deb: DIFFERS[^]*Not all apps are the same/);
  stops(rebuild("fails"), /weren't compared/);
  const server = rebuild("fails", "--rebuild-server");
  isDone(server);
  assert.match(server.said, /apps weren't rebuilt or compared/);
  // One from before there was a list of the tools.
  for (const name of ["SHA256SUMS", "RELEASE"]) writeFileSync(join(dir, name), readFileSync(join(dir, name), "utf8").replace(/.*moose-apps\.tools\n/, ""));
  rmSync(join(dir, "moose-apps.tools"));
  const sum = execFileSync("sha256sum", ["RELEASE"], { cwd: dir, encoding: "utf8" });
  writeFileSync(join(dir, "SHA256SUMS"), readFileSync(join(dir, "SHA256SUMS"), "utf8").replace(/.*  RELEASE\n/, sum));
  its.sign("1.0.0", "first", "SHA256SUMS.sig");
  stops(rebuild(""), /apps weren't compared/);
});
