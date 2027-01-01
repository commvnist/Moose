// The URLs of webhooks made on this page. The server keeps only their
// secrets' hashes, so here alone they can be copied: until the person says
// that they have one, or the page is closed.

import { useEffect, useLayoutEffect, useState, useSyncExternalStore } from "react";
import type { Client } from "../client";
import { act } from "../community";
import { originOf } from "../shared/links";
import type { Action, Screen, Webhook } from "../shared/protocol";

interface Made {
  host: string;
  hash: string;
  token: string;
  /// Copied from where it was made: it needs no notice besides.
  copied: boolean;
}

let made: readonly Made[] = [];
/// The list of webhooks is open and shows them.
let listed = false;
const listeners = new Set<() => void>();
const put = (next: readonly Made[]) => {
  made = next;
  for (const listener of listeners) listener();
};
const hear = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export interface WebhookLink {
  webhook: Webhook;
  url: string;
  copied: boolean;
  /// The person has copied it.
  copy(): void;
  /// The person is done with it: it is shown no more.
  done(): void;
}

/// While the list of webhooks stands, it alone shows their URLs.
export function useLists() {
  useLayoutEffect(() => {
    listed = true;
    for (const listener of listeners) listener();
    return () => {
      listed = false;
      for (const listener of listeners) listener();
    };
  }, []);
}
export const useListed = () => useSyncExternalStore(hear, () => listed);

/// 32 random bytes, base64url: the secret in a webhook's URL.
function newToken(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function tokenHash(token: string): Promise<string> {
  const bytes = Uint8Array.from(atob(token.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return btoa(String.fromCharCode(...hash)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/// Gives the webhooks of the community shown their secrets, and has the URLs
/// of those made here.
export function useWebhookLinks(client: Client, screen: Screen) {
  const all = useSyncExternalStore(hear, () => made);
  const { host } = screen;
  const here = all.filter((m) => m.host === host);
  // The server's address, with the door while that is private; asked for once
  // there is a URL to show.
  const [base, setBase] = useState<{ host: string; link: string } | null>(null);
  const wanted = here.length > 0;
  useEffect(() => {
    if (!wanted) return;
    let current = true;
    const take = (link: string) => current && setBase({ host, link });
    client.request<{ link: string }>({ op: "linkTo", host: host.split("!")[0], path: "/" }).then(({ link }) => take(link), () => take(`${originOf(host)}/`));
    return () => void (current = false);
  }, [client, host, wanted]);
  const links: WebhookLink[] = (screen.view?.community?.webhooks ?? []).flatMap((webhook) => {
    const its = here.find((m) => m.hash === webhook.tokenHash);
    if (!its || base?.host !== host) return [];
    return [
      {
        webhook,
        url: `${base.link}v1/hooks/${webhook.id}/${its.token}`,
        copied: its.copied,
        copy: () => put(made.map((m) => (m.hash === its.hash ? { ...m, copied: true } : m))),
        done: () => put(made.filter((m) => m.hash !== its.hash)),
      },
    ];
  });
  /// `told` learns the token's hash before the action goes. Whether it was
  /// taken.
  const issue = async (action: (token: string) => Action, told?: (hash: string) => void): Promise<boolean> => {
    const token = newToken();
    const hash = await tokenHash(token);
    put([...made, { host, hash, token, copied: false }]);
    told?.(hash);
    return act(client, action(token));
  };
  return { links, issue };
}
