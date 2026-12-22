// @ts-check
// Whether a newer version of the app is out. Only a version number is
// taken from the answer, and the app opens only RELEASES, so no server and
// no release can send a person to an address or a file of its choosing. The
// Android app's native side has a Java twin
// (android/native/.../Updates.java; change both).

/// The page of the newest release. GitHub answers it by naming that
/// release's own page, …/releases/tag/v<version>.
export const RELEASES = "https://github.com/commvnist/Moose/releases/latest";

const TAG = /^https:\/\/github\.com\/commvnist\/Moose\/releases\/tag\/v([0-9.]+)$/;

/// The three numbers of `version`, or null where it isn't one.
const numbers = (/** @type {string} */ version) => /^(\d{1,6})\.(\d{1,6})\.(\d{1,6})$/.exec(version)?.slice(1).map(Number);

/** Whether `version` is a version, and newer than `current`.
 * @param {string} version
 * @param {string} current
 */
export function isNewer(version, current) {
  const its = numbers(version);
  const own = numbers(current);
  if (!its || !own) return false;
  const at = its.findIndex((n, i) => n !== own[i]);
  return at >= 0 && its[at] > own[at];
}

/**
 * The version `location` (where RELEASES leads) names, if it is newer than
 * `current`, else null.
 * @param {string} location
 * @param {string} current
 */
export function newerVersion(location, current) {
  const version = TAG.exec(location)?.[1];
  return version && isNewer(version, current) ? version : null;
}
