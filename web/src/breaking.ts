// What the person is told when this device couldn't go on with a channel's
// encryption again and again.

/// How often, and nobody's name: this device can't tell whose doing it was.
export function brokenWords(times: number): string {
  return `This device couldn't follow a channel's encryption ${times} times today. Messages there may wait until it's repaired. Mostly it's an app that needs an update, or a clock that's wrong. If it goes on, tell somebody who manages the members here.`;
}
