// Whether the sound of an MP3's frame is what its frame says it is. Each half
// of each channel says how many bits it takes, and its sound, read as a player
// reads it (ISO 11172-3 and 13818-3), ends with the last of them. What a coder
// has to fill up it fills with ones, after all of the frame's tones. Bytes of
// something else in its place end somewhere else.

/// The codes for pairs of tones, by the number a part names them by, and the
/// two for four tones each: at each bit, "-" and what follows a 0, then what
/// follows a 1. Told of what a code stands for is only how much comes after it:
/// one bit for each tone that isn't zero, and more for one too high for the
/// codes: 0, 1, 2 (of four up to 4) such bits; for pairs of codes with room
/// for higher ones 3 and 4 for one of 15 with another that is zero or isn't,
/// and 5 for two.
const CODES: Record<number, string> = {
  1: "---2110",
  2: "------212-212-110",
  3: "------212-2112-10",
  5: "--------2222--21-12--22-112-110",
  6: "-------212-21-22--212--211-2-10",
  7: "----------22-22-22--222--2-12-1-22---222-21----12-21-22--122--2-112-110",
  8: "-----------2222--222--212--2-22--122---222--11-22----22-112-11-222--110",
  9: "---------222-2-21--22-22--22-2-11---22-21-22---222-2-11---212-21--21-10",
  10: "-----------22-22--222--22-22---22--222-22----211-2-22--1-222---2-22---222-2-22--22-1-11-----22-21-22--12-21--22-12---22-112-110",
  11: "----------22-22--22-2-22---222-22----22-222-2-21--2-21--22-1-22-----2122--212--2-22--1-22-22-----22-11-22-22---1122--2-112--110",
  12: "----------222-22--22-22--22--222---22-22--2-11-22----22-2-11-22--2-21--22-22----22-22---112-22--22-22-----1112-22-22----1102-11",
  13: "-------------------22222-22--22-22---22-2-22-22----222-22--22-22----22-2-22--2-222--2-22--222----22-22--22-22---22--222-2-22----22--221---222--222----222-2-22-22----1-22--22-22--2-21-22----12-22--22-22---22-22-22------222-22--2-22--222----2222--11-22----22-22-22--22--222-----2-21-1-22---222-2-22---2-22-2-22--2-222---22--11-22---22-22-22-----22--121---222--22-22---22--222--2-22--22-22---22--11-22---2-222-22------222-2-21---12-22--22-22--2-11--22-11-----222-21-22---22-12--222----2-11--222--21-12--22-11--2110",
  15: "-------------22-22-2-22---22-22-2-22---22-22--22-22----22-22--22-22---22-22--22-2-21----22--22-22--22-22---22--222--22-22-----22-2-21--22-22---22-22--22-22----22-22--22-22---22-22--2-11-22------22-22-2-22---22-22-22----212-22--2-21-22----22-22--2-21-22---22-2-11-2-22------22-22--22-22---222--22-22---2-22-2-12---22-22--222----22-22--22--112---22-22--2-21-22------22-22-2-21---22-22--22-22---22-22---21-12--22-22----22-22--22--112---22-22--22--112-----2-22-22--22--112---22-22-2-21---22--112--212----22-112--110",
  16: "-----------44-44--44-44--4-44--444---44-445----444-44--3-4------2-222-2-22-2-22--22--222---2-22--222---22224----434-4-----2-22--22-22---22-22-22----22-22-2-22--22-2-22-----222-2-22--2-212---11-22--22-22-------22-22--221---22-22--222----222-1-22-2-22----22-22--2-222---22-22-2-22-----21-22--222---222-22---2-11--22-22---222--222--------222--222---2222--2-11--22-22---22--212--2-12--22-22-----222--222--21--122---2-22-22---2212----2-12--22-22--22-2-11---2-22-22-2-21------22-12--222--2-11-22--22--112--22-11--2110",
  24: "--------44-44--44-44--4-44-44----444-44--44-44----44-44--4-43---3--22-22---22-22--22-22----22-22--22-22---22-22--22-225---------22-22---1112---222-22---2-22-22--22--222----22-22--22-22---22-22--22-22-----22-22--22-22---22-22--22-22----22-22--22--112---22-22--22-22------22-22---112--112--2-22--22--111---22--222---22-22-22-----222-22--22-22---22-22--22-22------22-22--22-22---22-22--22-22----22-22--2-11-22---2-112--222----22-22--22-22---22-22---112-22-------22-2-11-2-22--22-22---2-11-22-22----1122-2-11--21-10",
  32: "------34-33--322--22-22--11-110",
  33: "----43-32--32-21---32-21--21-10",
};
const FOURS = 32;

/// The same as pairs of numbers: where to go on for a 0 and for a 1, or what is
/// told, less than none.
const trees = new Map<number, Int16Array>();
function treeOf(codes: number): Int16Array {
  const known = trees.get(codes);
  if (known) return known;
  const said = CODES[codes];
  const tree = new Int16Array(said.length);
  let [at, used] = [0, 0];
  const read = (): number => {
    const c = said[at++];
    if (c !== "-") return -1 - Number(c);
    const node = 2 * used++;
    tree[node] = read();
    tree[node + 1] = read();
    return node;
  };
  read();
  trees.set(codes, tree);
  return tree;
}

/// How many bits more a tone too high for the codes has, from the 16th on.
const MORE = [1, 2, 3, 4, 6, 8, 10, 13, 4, 5, 6, 7, 8, 9, 11, 13];
const TONES = 576;

/// Where the bands of tones start: 44.1, 48 and 32 kHz, then the halves of
/// those, and 8 kHz. 11 and 12 kHz have those of 22.
const [B44, B48, B32, B22, B24, B8] = [
  [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342, 418, TONES],
  [0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330, 384, TONES],
  [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 54, 66, 82, 102, 126, 156, 194, 240, 296, 364, 448, 550, TONES],
  [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, TONES],
  [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 114, 136, 162, 194, 232, 278, 332, 394, 464, 540, TONES],
  [0, 12, 24, 36, 48, 60, 72, 88, 108, 132, 160, 192, 232, 280, 336, 400, 476, 566, 568, 570, 572, 574, TONES],
];
const BANDS: Record<number, number[][]> = { 3: [B44, B48, B32], 2: [B22, B24, B22], 0: [B22, B22, B8] };

/// How exactly each band's loudness is told takes this many bits, by the
/// number a part names: of its lower bands and its upper ones.
const LOW = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4];
const HIGH = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3];
/// In the halves of the rates: how many bands take each of up to four numbers
/// of bits, for long and short tones.
const LATER = [
  [[6, 5, 5, 5], [9, 9, 9, 9]],
  [[6, 5, 7, 3], [9, 9, 12, 6]],
  [[11, 10, 0, 0], [18, 18, 0, 0]],
  [[7, 7, 7, 0], [12, 12, 12, 0]],
  [[6, 6, 6, 3], [12, 9, 9, 6]],
  [[8, 8, 5, 0], [15, 12, 9, 0]],
];

/// How many bits the loudness of a part's bands takes in the halves of the
/// rates; `second` for the second channel where it tells how the two differ.
function loudness(said: number, second: boolean, short: boolean): number {
  let kind: number;
  let bits: number[];
  if (second) {
    const n = said >> 1;
    if (n < 180) [kind, bits] = [3, [Math.floor(n / 36), Math.floor((n % 36) / 6), n % 6]];
    else if (n < 244) [kind, bits] = [4, [(n - 180) >> 4, ((n - 180) >> 2) & 3, (n - 180) & 3]];
    else [kind, bits] = [5, [Math.floor((n - 244) / 3), (n - 244) % 3]];
  } else if (said < 400) [kind, bits] = [0, [Math.floor((said >> 4) / 5), (said >> 4) % 5, (said >> 2) & 3, said & 3]];
  else if (said < 500) [kind, bits] = [1, [Math.floor((said - 400) / 20), ((said - 400) >> 2) % 5, said & 3]];
  else [kind, bits] = [2, [Math.floor((said - 500) / 3), (said - 500) % 3]];
  return bits.reduce((sum, n, i) => sum + n * LATER[kind][short ? 1 : 0][i], 0);
}

/// Whether the sound of the layer 3 frame at `at` fits. `sound` is what it can
/// be in, from where the frame says its own starts, or less if that isn't here;
/// `lacks` says how many bytes less. A part that starts there isn't judged, and
/// neither is one of long and short tones at once, which no coder is known to
/// make.
export function fits(b: Uint8Array, at: number, sound: Uint8Array, lacks: number): boolean {
  const version = (b[at + 1] >> 3) & 3;
  const first = version === 3;
  const channels = b[at + 3] >> 6 === 3 ? 1 : 2;
  const differ = b[at + 3] >> 6 === 1 && (b[at + 3] & 0x10) !== 0;
  const pitch = (b[at + 2] >> 2) & 3;
  const bands = BANDS[version][pitch];
  let bit = ((b[at + 1] & 1) === 0 ? at + 6 : at + 4) * 8;
  const said = (n: number) => {
    let value = 0;
    for (; n > 0; n--, bit++) value = value * 2 + ((b[bit >> 3] >> (7 - (bit & 7))) & 1);
    return value;
  };
  said(first ? (channels === 1 ? 14 : 12) : channels === 1 ? 9 : 10);
  const shared = [0, 0];
  if (first) for (let c = 0; c < channels; c++) shared[c] = said(4);

  const all = sound.length * 8;
  let end = -8 * lacks;
  for (let part = 0; part < (first ? 2 : 1) * channels; part++) {
    let pos = end;
    end += said(12);
    const pairs = said(9);
    said(8);
    const loud = said(first ? 4 : 9);
    let [short, mixed, kind] = [false, false, 3];
    const codes = [0, 0, 0];
    let [one, two] = [0, 0];
    if (said(1) === 1) {
      kind = said(2);
      short = kind === 2;
      mixed = said(1) === 1;
      codes[0] = said(5);
      codes[1] = said(5);
      said(9);
      one = short ? (bands === B8 ? 72 : 36) : bands[8];
      two = TONES;
    } else {
      for (let i = 0; i < 3; i++) codes[i] = said(5);
      const lower = said(4);
      const upper = said(3);
      one = bands[Math.min(22, lower + 1)];
      two = bands[Math.min(22, lower + upper + 2)];
    }
    said(first ? 2 : 1);
    const fours = FOURS + said(1);
    if (pos < 0 || (mixed && short)) continue;
    if (end > all || kind === 0 || pairs * 2 > TONES) return false;
    if (end === pos) {
      if (pairs > 0) return false;
      continue;
    }

    if (!first) pos += loudness(loud, differ && part % channels === 1, short);
    else if (short) pos += 18 * (LOW[loud] + HIGH[loud]);
    else {
      // The second half can have some of the first's.
      const same = part >= channels ? shared[part % channels] : 0;
      pos += (same & 8 ? 0 : 6) * LOW[loud] + (same & 4 ? 0 : 5) * LOW[loud] + (same & 2 ? 0 : 5) * HIGH[loud] + (same & 1 ? 0 : 5) * HIGH[loud];
    }
    let tone = 0;
    for (let i = 0; i < 3; i++) {
      const to = Math.min(pairs * 2, [one, two, TONES][i]);
      const by = codes[i];
      if (tone >= to) continue;
      if (by === 0) {
        tone = to;
        continue;
      }
      if (by === 4 || by === 14) return false;
      const tree = treeOf(by < 16 ? by : by < 24 ? 16 : 24);
      const more = by < 16 ? 0 : MORE[by - 16];
      for (; tone < to; tone += 2) {
        let node = 0;
        do {
          if (pos >= end) return false;
          node = tree[node + ((sound[pos >> 3] >> (7 - (pos & 7))) & 1)];
          pos++;
        } while (node > 0);
        const leaf = -1 - node;
        pos += leaf < 3 ? leaf : leaf === 3 ? 1 + more : leaf === 4 ? 2 + more : 2 + 2 * more;
      }
    }
    if (pos > end) return false;
    const tree = treeOf(fours);
    let start = pos;
    while (pos < end && tone < TONES) {
      start = pos;
      let node = 0;
      do {
        node = pos < end ? tree[node + ((sound[pos >> 3] >> (7 - (pos & 7))) & 1)] : -1;
        pos++;
      } while (node > 0);
      pos += -1 - node;
      tone += 4;
    }
    if (pos === end && tone <= TONES) continue;
    // Filled up: with ones, or with nothing. In the second of the codes for
    // four, a one alone says nothing, so the last can have been begun by them;
    // or it is one too many.
    if (pos > end && fours === FOURS) return false;
    let ones = 0;
    const from = pos > end || tone > TONES ? start : pos;
    for (let i = from; i < end; i++) ones += (sound[i >> 3] >> (7 - (i & 7))) & 1;
    if (ones !== 0 && ones !== end - from) return false;
  }
  return true;
}
