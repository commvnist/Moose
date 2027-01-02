import type { Page } from "@playwright/test";
import type { DesktopBridge } from "../src/desktop";

/// Has `page` find the desktop app around it: what `own` gives of its bridge,
/// which runs in the page, and for the rest one whose system tells nothing.
export function inDesktopApp(page: Pick<Page, "addInitScript">, own: () => Partial<DesktopBridge>): Promise<unknown> {
  const rest = (): DesktopBridge => {
    const none = async () => ({ error: "none" as const });
    return {
      setMuteKey: async () => true,
      onMuteKey: () => () => {},
      preview: async () => null,
      setBadge: async () => true,
      keyStore: none,
      sealKey: none,
      openKey: none,
      freeSpace: none,
      mend: none,
      systemIdle: async () => null,
      restartable: () => {},
      servers: { signedIn: () => {}, signedOut: () => {}, called: () => {}, list: () => () => {}, open: () => {}, show: () => {} },
    };
  };
  return page.addInitScript(`globalThis.mooseDesktop = { ...(${rest})(), ...(${own})() };`);
}
