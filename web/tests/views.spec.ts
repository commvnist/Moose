import { expect, test } from "@playwright/test";
import { Views } from "../src/views";

function watched(slowmode = 0) {
  const clock = { now: 1_000_000 };
  const made = { count: 0 };
  const session = { pending: false };
  const views = new Views(
    () => ({ community: { channels: [{ slowmode: 0 }, { slowmode }] }, number: ++made.count }),
    (s: { pending?: boolean }) => s.pending === true,
    () => clock.now,
  );
  const first = views.after(session, null);
  /// What is shown once `events` came.
  const shows = (...events: string[]) => {
    views.gave(session, events.map((type) => ({ type })), false);
    return views.after(session, first);
  };
  return { clock, made, session, views, first, shows };
}

test("a hundred messages don't make the member list again", () => {
  const { made, first, shows } = watched();
  for (let i = 0; i < 100; i++) expect(shows("message")).toBe(first);
  expect(made.count).toBe(1);
});

for (const [why, change] of [
  ["something in the community changes beside a message", (w) => w.shows("message", "changed")],
  ["something changed and nothing was shown for it then", (w) => (w.views.gave(w.session, [{ type: "changed" }], false), w.shows("message"))],
  ["a name came, or the person asked for something, with no event", (w) => (w.views.gave(w.session, [], true), w.shows("message"))],
  ["it is old, as timeouts end with time", (w) => ((w.clock.now += 30_000), w.shows("message"))],
  ["the session is another one", (w) => w.views.after({}, w.first)],
  ["the session changed and hasn't given what it has yet", (w) => ((w.session.pending = true), w.views.after(w.session, w.first))],
] as [string, (w: ReturnType<typeof watched>) => unknown][]) {
  test(`a view is made again when ${why}`, () => {
    const w = watched();
    expect(change(w)).not.toBe(w.first);
    expect(w.made.count).toBe(2);
  });
}

test("a view is made again for each message where a channel is in slow mode", () => {
  const { made, shows } = watched(10);
  shows("message");
  expect(made.count).toBe(2);
});
