//! Changes an input the way its format is built. A changed byte in a nested
//! message mostly breaks a length around it, and the reader stops there; here
//! one field of a message at any depth changes, and the lengths follow.

use crate::records::{Records, push};

/// How an input is built.
#[derive(Clone, Copy)]
pub enum Shape {
    /// Bytes or text, which libFuzzer changes alone.
    Plain,
    /// So many bytes, then [`Records`] that each hold a message.
    Records(usize),
}

/// For `fuzz_mutator!`: changes the first `size` bytes of `data` and gives the
/// new size. `bytes` is libFuzzer's own way, which half the changes take.
pub fn mutate(
    shape: Shape,
    data: &mut [u8],
    size: usize,
    max_size: usize,
    seed: u32,
    bytes: fn(&mut [u8], usize, usize) -> usize,
) -> usize {
    let mut dice = Dice(u64::from(seed) << 1 | 1);
    let Shape::Records(head) = shape else {
        return bytes(data, size, max_size);
    };
    if dice.below(2) == 0 {
        return bytes(data, size, max_size);
    }
    let change = |message: &[u8], dice: &mut Dice| {
        let mut out = message.to_vec();
        change_message(&mut out, dice, bytes, 0);
        out
    };
    let input = &data[..size];
    let (head, rest) = input.split_at(head.min(size));
    let mut records: Vec<(u8, Vec<u8>)> = Records(rest).map(|(tag, b)| (tag, b.to_vec())).collect();
    if !records.is_empty() {
        let at = dice.below(records.len());
        match dice.below(12) {
            0 => drop(records.remove(at)),
            1 => records.insert(at, records[at].clone()),
            2 => {
                let to = dice.below(records.len());
                records.swap(at, to);
            }
            3 => records[at].0 = dice.next() as u8,
            _ => records[at].1 = change(&records[at].1, &mut dice),
        }
    }
    let mut changed = head.to_vec();
    for (tag, bytes) in &records {
        let longest = bytes.len().min(usize::from(u16::MAX));
        push(&mut changed, *tag, &bytes[..longest]);
    }
    if changed.is_empty() || changed.len() > max_size {
        return bytes(data, size, max_size);
    }
    data[..changed.len()].copy_from_slice(&changed);
    changed.len()
}

/// xorshift64.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 8
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One field as it stands on the wire.
#[derive(Clone)]
enum Value {
    Number(u64),
    Bytes(Vec<u8>),
    /// A fixed 4 or 8 bytes.
    Fixed(Vec<u8>),
}

fn number(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

fn put_number(out: &mut Vec<u8>, mut value: u64) {
    while value > 127 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

/// The fields of `input`, unless it isn't a message.
fn fields(mut input: &[u8]) -> Option<Vec<(u64, Value)>> {
    let mut out = vec![];
    while !input.is_empty() {
        let key = number(&mut input)?;
        let mut take = |n: usize| {
            let (bytes, rest) = input.split_at_checked(n)?;
            input = rest;
            Some(bytes.to_vec())
        };
        let value = match key & 7 {
            1 => Value::Fixed(take(8)?),
            5 => Value::Fixed(take(4)?),
            0 => Value::Number(number(&mut input)?),
            2 => {
                let length = usize::try_from(number(&mut input)?).ok()?;
                let (bytes, rest) = input.split_at_checked(length)?;
                input = rest;
                Value::Bytes(bytes.to_vec())
            }
            _ => return None,
        };
        (key >> 3 != 0).then_some(())?;
        out.push((key >> 3, value));
    }
    Some(out)
}

fn put_fields(fields: &[(u64, Value)]) -> Vec<u8> {
    let mut out = vec![];
    for (field, value) in fields {
        match value {
            Value::Number(n) => {
                put_number(&mut out, field << 3);
                put_number(&mut out, *n);
            }
            Value::Bytes(b) => {
                put_number(&mut out, field << 3 | 2);
                put_number(&mut out, b.len() as u64);
                out.extend_from_slice(b);
            }
            Value::Fixed(b) => {
                put_number(&mut out, field << 3 | if b.len() == 8 { 1 } else { 5 });
                out.extend_from_slice(b);
            }
        }
    }
    out
}

/// How many values a field holds, at any depth: 8 at most, so that a large
/// one doesn't take all the changes.
fn weight(value: &Value, depth: usize) -> usize {
    let Value::Bytes(b) = value else { return 1 };
    let inner = fields(b).filter(|_| depth < 8).unwrap_or_default();
    let all: usize = inner.iter().map(|(_, v)| weight(v, depth + 1)).sum();
    all.clamp(1, 8)
}

/// One of `all`, the more likely the more it holds.
fn pick(all: &[(u64, Value)], dice: &mut Dice, depth: usize) -> usize {
    let weights: Vec<usize> = all.iter().map(|(_, v)| weight(v, depth)).collect();
    let mut at = dice.below(weights.iter().sum());
    weights
        .iter()
        .position(|w| {
            let here = at < *w;
            at = at.saturating_sub(*w);
            here
        })
        .expect("it is below their sum")
}

fn change_message(
    message: &mut Vec<u8>,
    dice: &mut Dice,
    bytes: fn(&mut [u8], usize, usize) -> usize,
    depth: usize,
) {
    let Some(mut all) = fields(message).filter(|f| !f.is_empty() && depth < 8) else {
        change_bytes(message, dice, bytes);
        return;
    };
    let at = pick(&all, dice, depth);
    match dice.below(16) {
        0 => drop(all.remove(at)),
        1 => all.insert(at, all[at].clone()),
        2 => all[at].0 = 1 + dice.below(100) as u64,
        3 => {
            // A field the message may have, with a value that means something.
            let value = Value::Number(dice.below(40) as u64);
            all.push((1 + dice.below(40) as u64, value));
        }
        _ => match &mut all[at].1 {
            Value::Number(n) => {
                *n = match dice.below(6) {
                    0 => 0,
                    1 => n.wrapping_add(1),
                    2 => n.wrapping_sub(1),
                    3 => *n ^ 1 << dice.below(64),
                    4 => u64::MAX >> dice.below(64),
                    _ => dice.below(128) as u64,
                }
            }
            Value::Bytes(b) => change_message(b, dice, bytes, depth + 1),
            Value::Fixed(b) => {
                let at = dice.below(b.len());
                b[at] = dice.next() as u8;
            }
        },
    }
    *message = put_fields(&all);
}

fn change_bytes(value: &mut Vec<u8>, dice: &mut Dice, bytes: fn(&mut [u8], usize, usize) -> usize) {
    if dice.below(4) == 0 {
        // Past the longest it may be.
        let whole = value.repeat(2 + dice.below(40));
        *value = whole[..whole.len().min(8192)].to_vec();
        return;
    }
    let size = value.len();
    // Keys and hashes keep their length more often than not.
    let room = if dice.below(2) == 0 { 0 } else { 64 };
    value.resize((size + room).max(1), 0);
    let longest = value.len();
    let size = bytes(value, size, longest);
    value.truncate(size);
}
