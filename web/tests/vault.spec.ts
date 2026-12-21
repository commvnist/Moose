import { expect, test } from "@playwright/test";
import { VaultSync, type VaultItem } from "../src/vault";
import { watchConsole } from "./console";

watchConsole();

/// A device whose lists are names, with a vault that answers as `save` says.
function device(vault: VaultItem[], own: string[], save: (v: VaultItem) => "taken" | "conflict" | "gone") {
  const sync = new VaultSync<"blocked">({
    read: async () => vault,
    save: async (item, list, over) => {
      const said = save({ item, ciphertext: list, version: over + 1 });
      if (said === "gone") throw new TypeError("fetch failed");
      if (said === "conflict") return { current: vault[0] };
      vault[0] = { item, ciphertext: list, version: over + 1 };
      return { version: over + 1 };
    },
    open: (_item, ciphertext) => ciphertext,
    merge: (_item, a, b) => JSON.stringify([...new Set([...JSON.parse(a), ...JSON.parse(b)])].sort()),
    own: () => JSON.stringify(own),
    take: async (_item, merged) => void own.splice(0, own.length, ...JSON.parse(merged)),
  });
  return sync;
}

for (const failure of ["gone", "conflict"] as const) {
  test(`a list that couldn't be saved (${failure}) is saved at the next reading, though the vault didn't change`, async () => {
    const vault: VaultItem[] = [];
    let said: "taken" | typeof failure = "taken";
    const own = ["eve"];
    const sync = device(vault, own, () => said);
    expect(await sync.sync("blocked")).toBe(true);
    expect(sync.stale("blocked", vault)).toBe(false);
    own.push("mallory");
    said = failure;
    expect(await sync.sync("blocked")).toBe(false);
    said = "taken";
    expect(sync.stale("blocked", vault)).toBe(true);
    expect(await sync.sync("blocked", vault[0])).toBe(true);
    expect(JSON.parse(vault[0].ciphertext)).toEqual(["eve", "mallory"]);
  });
}
