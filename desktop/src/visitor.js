// @ts-check
// How Chrome asks a server for the web app: the headers of each request, in
// their order, and its priority. The website check (webcheck.js) sends these,
// so that a server which changes the app for its visitors changes it here
// too. tests/check.spec.ts compares them with a page Chromium itself loads.

/** @typedef {{ headers: [string, string][], priority: "highest" | "medium" | "low" | "idle", incremental: boolean }} Asked */

/// The addresses the app answers with its page (entry/route.tsx `route()`). A server
/// could change it at one of them alone.
export const PAGES = ["/", "/invite", "/claim", "/join", "/link", "/move", "/friend"];

/// The brands Chrome of a version names, one of them made up so that sites
/// don't rely on the list (Chromium's user_agent_utils.cc).
export function brands(/** @type {number} */ version, chrome = true) {
  const signs = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
  const madeUp = `"Not${signs[version % 11]}A${signs[(version + 1) % 11]}Brand";v="${["8", "99", "24"][version % 3]}"`;
  const real = [`"Chromium";v="${version}"`, ...(chrome ? [`"Google Chrome";v="${version}"`] : [])];
  const orders = chrome ? ["012", "021", "102", "120", "201", "210"] : ["01", "10"];
  /** @type {string[]} */
  const list = [];
  [madeUp, ...real].forEach((brand, i) => (list[Number(orders[version % orders.length][i])] = brand));
  return list.join(", ");
}

/**
 * The request for `path` of the server at `origin`: a visit for the app's
 * pages, for the rest as the page asks for a file of its kind.
 * @param {string} origin
 * @param {string} path
 * @param {{ platform: string, chrome: string, packed: import("./webcheck.js").Packed }} as `chrome`: the version of Chrome or Chromium
 * @returns {Asked}
 */
export function visit(origin, path, { platform, chrome, packed }) {
  const version = Number(chrome.split(".")[0]);
  const [name, system] =
    { win32: ["Windows", "Windows NT 10.0; Win64; x64"], darwin: ["macOS", "Macintosh; Intel Mac OS X 10_15_7"] }[platform] ?? ["Linux", "X11; Linux x86_64"];
  /** @type {[string, string]} */
  const agent = ["User-Agent", `Mozilla/5.0 (${system}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${version}.0.0.0 Safari/537.36`];
  const list = brands(version);
  const fetched = (/** @type {string} */ site, /** @type {string} */ mode, /** @type {string} */ dest) =>
    /** @type {[string, string][]} */ ([
      ["Sec-Fetch-Site", site],
      ["Sec-Fetch-Mode", mode],
      ...(mode === "navigate" ? [["Sec-Fetch-User", "?1"]] : []),
      ["Sec-Fetch-Dest", dest],
    ]);
  /** @type {[string, string][]} */
  const last = [
    ["Accept-Encoding", packed === "gzip" ? "gzip" : packed ? "gzip, deflate, br, zstd" : "identity"],
    ["Accept-Language", "en-US,en;q=0.9"],
  ];
  if (PAGES.includes(path)) {
    const accept =
      "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
    return {
      headers: [
        ["sec-ch-ua", list],
        ["sec-ch-ua-mobile", "?0"],
        ["sec-ch-ua-platform", `"${name}"`],
        ["Upgrade-Insecure-Requests", "1"],
        agent,
        ["Accept", accept],
        ...fetched("none", "navigate", "document"),
        ...last,
      ],
      priority: "highest",
      incremental: true,
    };
  }
  const worker = path === "/sw.js" ? "serviceworker" : /[wW]orker-[^/]*\.js$/.test(path) ? "worker" : null;
  if (worker) {
    return {
      headers: [
        ...(worker === "serviceworker" ? [/** @type {[string, string]} */ (["Cache-Control", "max-age=0"])] : []),
        ["Accept", "*/*"],
        ...(worker === "serviceworker" ? [/** @type {[string, string]} */ (["Service-Worker", "script"])] : []),
        ...fetched("same-origin", "same-origin", worker),
        agent,
        ...last,
      ],
      priority: "idle",
      incremental: true,
    };
  }
  /** @type {Record<string, [mode: string, dest: string, accept: string, priority: Asked["priority"], incremental: boolean]>} */
  const kinds = {
    js: ["cors", "script", "*/*", "medium", false],
    css: ["no-cors", "style", "text/css,*/*;q=0.1", "highest", false],
    woff2: ["cors", "font", "*/*", "highest", false],
    webmanifest: ["cors", "manifest", "*/*", "low", false],
    png: ["no-cors", "image", "image/jxl,image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8", "low", true],
  };
  const [mode, dest, accept, priority, incremental] = kinds[path.endsWith(".svg") ? "png" : (path.split(".").pop() ?? "")] ?? ["cors", "empty", "*/*", "medium", true];
  return {
    headers: [
      ...(dest === "script" || dest === "font" ? [/** @type {[string, string]} */ (["Origin", origin])] : []),
      ["sec-ch-ua-platform", `"${name}"`],
      agent,
      ["sec-ch-ua", list],
      ["sec-ch-ua-mobile", "?0"],
      ["Accept", accept],
      ...fetched("same-origin", mode, dest),
      ...last,
    ],
    priority,
    incremental,
  };
}
