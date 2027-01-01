// Sealing and opening what is stored (store.ts).

export interface Sealed {
  iv: Uint8Array;
  data: ArrayBuffer;
}

/// Seals `value`, bound to `place` when given (what it is stored under),
/// so a sealed value moved to another place no longer opens.
export async function seal(key: CryptoKey, value: unknown, place?: unknown): Promise<Sealed> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, ...bound(place) },
    key,
    new TextEncoder().encode(JSON.stringify(value)),
  );
  return { iv, data };
}

export async function unseal<T>(key: CryptoKey, sealed: Sealed, place?: unknown): Promise<T> {
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: sealed.iv as BufferSource, ...bound(place) },
    key,
    sealed.data,
  );
  return JSON.parse(new TextDecoder().decode(plain)) as T;
}

/// Opens `sealed` with `key`, or with `old` where there is one still.
export async function openEither<T>(key: CryptoKey, old: CryptoKey | null, sealed: Sealed, place?: unknown): Promise<T> {
  return unseal<T>(key, sealed, place).catch((error: unknown) => {
    if (!old) throw error;
    return unseal<T>(old, sealed, place);
  });
}

export function bound(place: unknown): { additionalData?: BufferSource } {
  return place === undefined ? {} : { additionalData: new TextEncoder().encode(JSON.stringify(place)) };
}

export function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}
