// Going on with what this device has, where the newest copy of some of the
// account's saved lists is gone.

import type { HomeScreen } from "../shared/protocol";
import { client } from "../session";
import { ask } from "./ask";

export async function useListsHere({ items, names }: NonNullable<HomeScreen["lacking"]>) {
  const yes = await ask({
    title: "Use what this device has?",
    about: `Do this only if none of your other devices has the newest copy of: ${names}. Changes this device doesn't have are gone, unless a device that has them turns up later: it adds them again.${
      items.includes("profile") ? " Save your profile once more afterwards." : ""
    }`,
    act: "Use what this device has",
  });
  if (yes) await client.request({ op: "useListsHere", items });
}
