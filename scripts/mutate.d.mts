type Next = (below: number) => number;
export function numbers(seed: number): Next;
export function mutated(next: Next, texts: readonly string[], most: number): string;
export function fuzz(check: (next: Next) => void): void;
export function quickest(run: (attempt: number) => void, most: number): number;
