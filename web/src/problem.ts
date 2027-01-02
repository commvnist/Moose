// An error a person can read, with the server's code when it gave one.

/// An error a person can read, with the server's code when it gave one.
export class Problem extends Error {
  constructor(
    message: string,
    public code?: string,
    public status?: number,
  ) {
    super(message);
  }

  /// Of a request refused for its rate: the seconds to wait, where said.
  wait?: number;
  /// With `OTHER_ACCOUNT`: the account it is said of, hex.
  identity?: string;
}
