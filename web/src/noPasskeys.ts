import { useEffect, useState } from "react";
import { passkeysLikely } from "./passkey";
import { phonePasskey } from "./phonePasskey";
import { inApp } from "./system";

/// Whether this is an app that can't use the account's passkeys here.
export function useNoPasskeys(): boolean {
  const [none, setNone] = useState(inApp && !phonePasskey);
  useEffect(() => {
    if (phonePasskey) void passkeysLikely().then((likely) => setNone(!likely));
  }, []);
  return none;
}
