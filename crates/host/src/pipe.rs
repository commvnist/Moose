//! What flows from one program into the next. Whoever has data pushes it into a
//! writer; whatever takes data is an [`Out`]. So a backup is
//!
//! ```text
//! databases.dump  ->  Tally  ->  programs.encrypt  ->  Tally  ->  files.create
//! ```
//!
//! and nothing in between is ever whole in memory or readable on the disk.

use crate::fault::{Done, Fault, Kind};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};
use zeroize::Zeroizing;

/// Takes data until `finish`, which alone says that all of it arrived: in a
/// file, that it is on the disk; in a program, that it ended well. Dropped
/// before that, it is broken off, and a file stays as it is then.
pub trait Out: Write + Send {
    fn finish(self: Box<Self>) -> Done;
}

/// Where something is pushed that needs no end of its own.
pub type Sink<'a> = &'a mut (dyn Write + Send);

/// How much went by, and its SHA-256 in small letters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sum {
    pub bytes: u64,
    pub sha256: String,
}

impl Sum {
    pub fn of(data: &[u8]) -> Sum {
        let tally = Tally::default();
        tally.count(data);
        tally.sum()
    }
}

/// Counts and sums what goes by. A copy of it counts the same.
#[derive(Clone, Default)]
pub struct Tally(Arc<Mutex<(Sha256, u64)>>);

impl Tally {
    /// What goes into the result goes into `out`, counted.
    pub fn before(&self, out: Box<dyn Out>) -> Box<dyn Out> {
        Box::new(Counted {
            tally: self.clone(),
            to: out,
        })
    }
    /// The same for a writer that somebody else ends.
    pub fn over<'a>(&self, to: Sink<'a>) -> impl Write + Send + use<'a> {
        Counted {
            tally: self.clone(),
            to,
        }
    }
    /// Of all that went by until now.
    pub fn sum(&self) -> Sum {
        let inside = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Sum {
            bytes: inside.1,
            sha256: hex(&inside.0.clone().finalize()),
        }
    }
    fn count(&self, data: &[u8]) {
        let mut inside = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        inside.0.update(data);
        inside.1 += data.len() as u64;
    }
}

struct Counted<W> {
    tally: Tally,
    to: W,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let took = self.to.write(data)?;
        self.tally.count(&data[..took]);
        Ok(took)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

impl Out for Counted<Box<dyn Out>> {
    fn finish(self: Box<Self>) -> Done {
        self.to.finish()
    }
}

/// Takes everything and keeps nothing: to read something through.
pub struct Nowhere;

impl Write for Nowhere {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Nowhere {
    fn finish(self: Box<Self>) -> Done {
        Ok(())
    }
}

/// Keeps what it is given, up to a limit, and wipes it from memory after.
#[derive(Clone)]
pub struct Bucket {
    inside: Arc<Mutex<Zeroizing<Vec<u8>>>>,
    most: usize,
}

impl Bucket {
    pub fn new(most: usize) -> Bucket {
        // Its whole room at once: a vector that grows leaves copies behind.
        Bucket {
            inside: Arc::new(Mutex::new(Zeroizing::new(Vec::with_capacity(most)))),
            most,
        }
    }
    pub fn out(&self) -> Box<dyn Out> {
        Box::new(self.clone())
    }
    /// What is in it, which is empty after.
    pub fn take(&self) -> Zeroizing<Vec<u8>> {
        std::mem::take(&mut *self.inside.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Write for Bucket {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut inside = self.inside.lock().unwrap_or_else(PoisonError::into_inner);
        if data.len() > self.most.saturating_sub(inside.len()) {
            return Err(too_big(self.most as u64).into());
        }
        inside.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Bucket {
    fn finish(self: Box<Self>) -> Done {
        Ok(())
    }
}

pub fn too_big(most: u64) -> Fault {
    Fault::new(
        Kind::TooBig,
        format!("It is longer than the {most} bytes it may have"),
    )
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tally_sums_and_a_bucket_has_a_limit() {
        let (tally, bucket) = (Tally::default(), Bucket::new(5));
        let mut out = tally.before(bucket.out());
        out.write_all(b"ab").unwrap();
        out.write_all(b"c").unwrap();
        out.finish().unwrap();
        assert_eq!(tally.sum().bytes, 3);
        assert_eq!(
            tally.sum().sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(tally.sum(), Sum::of(b"abc"));
        assert_eq!(&bucket.take()[..], b"abc");
        let mut small = Bucket::new(2);
        assert!(Fault::from(small.write_all(b"abc").unwrap_err()).is(Kind::TooBig));
    }
}
