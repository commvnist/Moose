/// Slow mode's choices; the log takes up to 6 hours.
export const SLOWMODES: [string, number][] = [
  ["Off", 0],
  ["5 seconds", 5],
  ["10 seconds", 10],
  ["30 seconds", 30],
  ["1 minute", 60],
  ["5 minutes", 300],
  ["15 minutes", 900],
  ["1 hour", 3600],
  ["6 hours", 21600],
];

const counted = (count: number, unit: string) => `${count} ${unit}${count === 1 ? "" : "s"}`;

/// A slow mode's interval, or what is left of it, in words: never shorter than
/// it is.
export function slowmodeText(seconds: number): string {
  const listed = SLOWMODES.find(([, s]) => s === seconds);
  if (listed) return listed[0];
  if (seconds < 120) return counted(seconds, "second");
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return counted(minutes, "minute");
  const rest = minutes % 60;
  return counted(Math.floor(minutes / 60), "hour") + (rest ? ` ${counted(rest, "minute")}` : "");
}
