//! The time the test and its servers live in: the machine's, moved on by as
//! much as the story skips. Weeks pass in minutes, and every part of the
//! process agrees on when it is: the standard library asks for the time by
//! the function defined here in the C library's place.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

const REALTIME: i32 = 0;
const MONOTONIC: i32 = 1;
const SECOND: i64 = 1_000_000_000;

/// How far each clock runs ahead of the machine's, in nanoseconds.
static CALENDAR: AtomicI64 = AtomicI64::new(0);
static TIMERS: AtomicI64 = AtomicI64::new(0);

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanos: i64,
}

unsafe extern "C" {
    fn syscall(number: i64, ...) -> i64;
}

#[cfg(target_arch = "x86_64")]
const CLOCK_GETTIME: i64 = 228;
#[cfg(target_arch = "aarch64")]
const CLOCK_GETTIME: i64 = 113;

fn machine(clock: i32, into: *mut Timespec) -> i32 {
    // SAFETY: the kernel writes one timespec where the caller has room for it.
    unsafe { syscall(CLOCK_GETTIME, i64::from(clock), into) as i32 }
}

/// Defined here, the program's own calls come here rather than to libc.
#[unsafe(no_mangle)]
extern "C" fn clock_gettime(clock: i32, into: *mut Timespec) -> i32 {
    let answer = machine(clock, into);
    let ahead = match clock {
        REALTIME => CALENDAR.load(Ordering::Relaxed),
        MONOTONIC => TIMERS.load(Ordering::Relaxed),
        _ => 0,
    };
    if answer == 0 && ahead != 0 {
        // SAFETY: the call above filled it in.
        let time = unsafe { &mut *into };
        let nanos = time.nanos + ahead % SECOND;
        time.seconds += ahead / SECOND + nanos / SECOND;
        time.nanos = nanos % SECOND;
    }
    answer
}

/// The machine's own time since it started, which no story moves.
pub fn real() -> Duration {
    let mut time = Timespec {
        seconds: 0,
        nanos: 0,
    };
    machine(MONOTONIC, &mut time);
    Duration::new(time.seconds as u64, time.nanos as u32)
}

/// How far the calendar runs ahead of the machine's.
pub fn ahead() -> Duration {
    Duration::from_nanos(CALENDAR.load(Ordering::SeqCst) as u64)
}

/// `by` goes by, for everything at once.
pub fn pass(by: Duration) {
    let nanos = by.as_nanos() as i64;
    TIMERS.fetch_add(nanos, Ordering::SeqCst);
    CALENDAR.fetch_add(nanos, Ordering::SeqCst);
}

/// The calendar moves on by `by` while the machine sleeps, timers standing
/// still.
pub fn sleep_through(by: Duration) {
    CALENDAR.fetch_add(by.as_nanos() as i64, Ordering::SeqCst);
}

/// The present, Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
