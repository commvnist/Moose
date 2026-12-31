// How many of the friends who can give an account back must agree
// (helpers.ts), for the page too, which doesn't load that.

export const majorityOf = (friends: number) => Math.floor(friends / 2) + 1;

/// The server that a majority of these addresses are at, if there is one:
/// whoever runs it may be able to act for them all.
export function sharedHome(addresses: string[]): string | null {
  const homes = addresses.map((address) => address.slice(address.lastIndexOf("@") + 1));
  return homes.find((home) => homes.filter((other) => other === home).length >= majorityOf(homes.length)) ?? null;
}
