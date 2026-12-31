// Why the phone gave nothing for a fingerprint or face, in words for the
// person. `changed`: what it sealed never opens again.

export class NoFinger extends Error {
  readonly changed: boolean;
  readonly cancelled: boolean;
  constructor(why: string | undefined) {
    super(
      why === "changed"
        ? "Your fingerprints changed. Use your PIN or password."
        : why === "locked"
          ? "Too many tries. Use your PIN or password."
          : why === "cancelled"
            ? "Nothing was changed."
            : "Your phone couldn't check your finger or face. Use your PIN or password.",
    );
    this.changed = why === "changed";
    this.cancelled = why === "cancelled";
  }
}
