//! What went wrong, in a form that the caller can decide by and a person can
//! read. It never holds a secret.

use std::{fmt, io};

pub type Done<T = ()> = Result<T, Fault>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Somebody asked the program to stop (Ctrl-C, a closed terminal, TERM).
    Stopped,
    /// The disk is full.
    Full,
    /// What was asked for isn't there.
    Gone,
    /// What was to be made is there already.
    There,
    /// Longer than it may be.
    TooBig,
    /// Docker, the database or the other machine doesn't answer.
    Away,
    /// It took longer than it may.
    Slow,
    /// The connection broke off. What came until then is good.
    Cut,
    /// It answered, and says no: a wrong key or certificate.
    Refused,
    /// What was read isn't whole, or was changed.
    Damaged,
    /// Anything else; the text says what.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: Kind,
    /// One or a few lines for a person.
    pub what: String,
}

impl Fault {
    pub fn new(kind: Kind, what: impl Into<String>) -> Fault {
        Fault {
            kind,
            what: what.into(),
        }
    }
    pub fn failed(what: impl Into<String>) -> Fault {
        Fault::new(Kind::Failed, what)
    }
    pub fn damaged(what: impl Into<String>) -> Fault {
        Fault::new(Kind::Damaged, what)
    }
    pub fn stopped() -> Fault {
        Fault::new(Kind::Stopped, "It was asked to stop")
    }
    pub fn is(&self, kind: Kind) -> bool {
        self.kind == kind
    }
    /// The same fault, with what was being done before it.
    pub fn during(self, doing: &str) -> Fault {
        Fault {
            what: format!("{doing}: {}", self.what),
            kind: self.kind,
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

impl std::error::Error for Fault {}

/// A fault passes through `std::io::Write` and comes out as it went in.
impl From<Fault> for io::Error {
    fn from(fault: Fault) -> io::Error {
        io::Error::other(fault)
    }
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Fault {
        if let Some(fault) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Fault>())
        {
            return fault.clone();
        }
        let kind = match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Kind::Full,
            io::ErrorKind::NotFound => Kind::Gone,
            io::ErrorKind::AlreadyExists => Kind::There,
            _ => Kind::Failed,
        };
        Fault::new(kind, error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_comes_through_a_writer_as_it_went_in() {
        let fault = Fault::new(Kind::TooBig, "more than 5 bytes");
        assert_eq!(Fault::from(io::Error::from(fault.clone())), fault);
        assert!(Fault::from(io::Error::from(io::ErrorKind::StorageFull)).is(Kind::Full));
    }
}
