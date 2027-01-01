//! How long to wait, as people read it.

/// When something can be tried again, `seconds` from now, as the end of
/// "Try again …": never sooner than it can, so a longer wait is rounded up.
pub fn after(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..5 => return "in a moment".into(),
        5..60 => return format!("in {seconds} seconds"),
        60..7200 => (seconds.div_ceil(60), "minute"),
        _ => (seconds.div_ceil(3600), "hour"),
    };
    let s = if count == 1 { "" } else { "s" };
    format!("in about {count} {unit}{s}")
}

#[cfg(test)]
mod tests {
    use super::after;

    #[test]
    fn a_wait_reads_as_people_say_it_and_is_never_too_short() {
        for (seconds, said) in [
            (4, "in a moment"),
            (5, "in 5 seconds"),
            (59, "in 59 seconds"),
            (60, "in about 1 minute"),
            (61, "in about 2 minutes"),
            (7199, "in about 120 minutes"),
            (7201, "in about 3 hours"),
        ] {
            assert_eq!(after(seconds), said);
        }
    }
}
