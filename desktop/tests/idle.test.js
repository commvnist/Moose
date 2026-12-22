// How long the computer wasn't used: a wrong answer shows someone as away
// who is working, or as online for good.

import { test } from "node:test";
import assert from "node:assert/strict";
import { idleClock } from "../src/idle.js";

function computer(/** @type {{ wayland?: boolean }} */ on = {}) {
  const its = { idle: 0, state: "active", at: 1_000_000 };
  const clock = idleClock({ getSystemIdleTime: () => its.idle, getSystemIdleState: () => its.state }, { now: () => its.at, ...on });
  return { its, clock };
}

test("nothing is told until the system has counted, and then 0 is told too", () => {
  const { its, clock } = computer();
  assert.equal(clock.seconds(), null);
  assert.equal(clock.seconds(), null);
  its.idle = 7;
  assert.equal(clock.seconds(), 7);
  its.idle = 0;
  assert.equal(clock.seconds(), 0);
});

test("on Wayland the count is never told, but a locked screen is", () => {
  const { its, clock } = computer({ wayland: true });
  its.idle = 700;
  assert.equal(clock.seconds(), null);
  its.idle = 0;
  its.state = "locked";
  assert.equal(clock.seconds(), 0);
  its.at += 600_000;
  assert.equal(clock.seconds(), 600);
  its.state = "active";
  assert.equal(clock.seconds(), null);
});

test("a locked screen counts as unused from before the lock, whatever is typed at it", () => {
  const { its, clock } = computer();
  its.idle = 20;
  its.state = "locked";
  assert.equal(clock.seconds(), 20);
  // Someone passes by and moves the mouse.
  its.idle = 0;
  its.at += 60_000;
  assert.equal(clock.seconds(), 80);
  its.state = "active";
  its.idle = 1;
  assert.equal(clock.seconds(), 1);
  // Told by the system before the page asks.
  clock.locked();
  its.at += 30_000;
  its.idle = 2;
  its.state = "locked";
  assert.equal(clock.seconds(), 31);
  clock.unlocked();
  its.state = "active";
  assert.equal(clock.seconds(), 2);
});
