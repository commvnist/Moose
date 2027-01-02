// What scripts/same-apps.mjs calls the same, on small made-up apps.
import assert from "node:assert/strict";
import { test } from "node:test";
import { apk } from "./made-up-apk.mjs";
import { compare, unsigned } from "./same-apps.mjs";

const signed = (text, by, ...more) => apk(text, [[0x7109871a, Buffer.from(by)], ...more]);
const android = (one, other) => compare("moose-android.apk", one, other);

test("same_apps_takes_the_signature_off: an app signed by two keys is the same", () => {
  assert.deepEqual(unsigned(signed("hello", "a key")), { bytes: apk("hello"), others: [] });
  const { same, said } = android(signed("hello", "a key"), signed("hello", "another, longer key", [0x42726577, Buffer.alloc(9)]));
  assert.ok(same, said);
  assert.match(said, /without the signature/);
});

test("same_apps_names_what_differs", () => {
  const { same, said } = android(signed("hello", "a key"), signed("hullo", "a key"));
  assert.equal(same, false);
  assert.match(said, /^DIFFERS: [^]*\n {2}a\.txt$/);
  const plain = compare("moose-windows-x64.exe", Buffer.from("abcd"), Buffer.from("abxd"));
  assert.equal(plain.same, false);
  assert.match(plain.said, /4 and 4 bytes, other ones from byte 2 on/);
  assert.ok(compare("moose-windows-x64.exe", Buffer.from("abcd"), Buffer.from("abcd")).same);
});

test("same_apps_calls_nothing_the_same_that_it_didnt_compare", () => {
  const plain = signed("hello", "a key");
  for (const [other, why] of [
    [signed("hello", "a key", [0x504b4453, Buffer.from("sealed for somebody")]), /0x504b4453/],
    [signed("hello", "a key", [0x42726577, Buffer.from("no zeros")]), /0x42726577/],
    [apk("hello"), /no signature/],
    [plain.subarray(0, plain.length - 1), /whole zip/],
  ]) {
    const { same, said } = android(plain, other);
    assert.equal(same, false, said);
    assert.match(said, why);
    assert.match(said, /NOT COMPARED/);
  }
});
