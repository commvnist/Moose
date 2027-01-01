// Puts a call's frame keys into LiveKit's keyring, one after another in the
// order the engine gives them (docs/design/0014-call-keys.md). When each goes
// in, and when it is overwritten, is for the engine to say. Kept apart from
// LiveKit so it can be tested alone.

import type { KeyPut } from "./shared/protocol";

/// LiveKit's per-participant keyring: 16 slots per device.
export interface Keyring {
  put(device: string, slot: number, key: Uint8Array): Promise<void>;
}

export const SLOTS = 16;

function unb64(text: string): Uint8Array {
  const plain = text.replace(/-/g, "+").replace(/_/g, "/");
  return Uint8Array.from(atob(plain + "=".repeat((4 - (plain.length % 4)) % 4)), (c) => c.charCodeAt(0));
}

export class KeyQueue {
  /// The room is joined. LiveKit takes the slot last put, whoever's it is, for
  /// the one to send by where it had keys before it had a room.
  connected!: () => void;
  private queue = new Promise<void>((joined) => (this.connected = joined));
  private stopped = false;

  /// `failed` hears of a key that couldn't be put: nothing more is, since one it
  /// couldn't overwrite may still be held, and the call should end.
  constructor(
    private ring: Keyring,
    private failed: (error: unknown) => void,
  ) {}

  /// Resolves once all these are in the keyring.
  put(keys: KeyPut[]): Promise<void> {
    this.queue = this.queue.then(async () => {
      try {
        for (const { device, slot, key } of keys) {
          if (this.stopped) return;
          await this.ring.put(device, slot, unb64(key));
        }
      } catch (error) {
        this.stopped = true;
        this.failed(error);
      }
    });
    return this.queue;
  }

  stop() {
    this.stopped = true;
  }
}
