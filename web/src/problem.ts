// An error a person can read, with the server's code when it gave one.

/// An error a person can read, with the server's code when it gave one.
export class Problem extends Error {
  constructor(
    message: string,
    public code?: string,
    public status?: number,
    /// With `SPACE_MOVED`: the server and space the community moved to, the
    /// space in digits: it may be past what a number holds exactly.
    public movedTo?: { domain: string; space: string },
  ) {
    super(message);
  }

  /// Of a request refused for its rate: the seconds to wait, where said.
  wait?: number;
  /// With `KEYS_DIFFER`: the key it is said of, hex.
  identity?: string;
}
