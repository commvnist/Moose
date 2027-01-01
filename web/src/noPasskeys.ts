import { useEffect, useState } from "react";
import { passkeysLikely } from "./passkey";
import { platform } from "./platform";

/// Whether this is an app that can't use the account's passkeys here.
export function useNoPasskeys(): boolean {
  const [none, setNone] = useState(platform.inApp && !platform.passkey);
  useEffect(() => {
    if (platform.passkey) void passkeysLikely().then((likely) => setNone(!likely));
  }, []);
  return none;
}
