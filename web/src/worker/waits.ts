// Waiting for something no longer than it may take.

/// `promise`'s value, or `otherwise` if it hasn't settled within `ms`.
export function within<T, U = null>(promise: Promise<T>, ms: number, otherwise: U = null as U): Promise<T | U> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<U>((done) => (timer = setTimeout(() => done(otherwise), ms)));
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}
