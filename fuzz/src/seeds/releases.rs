use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::Seeds;
use crate::releases::{LIST, NOTICE, SIGNATURE, SUMS};

pub fn releases() -> Seeds {
    let text = std::str::from_utf8(SIGNATURE).expect("a signature is text");
    let inside: String = text.lines().filter(|line| !line.starts_with('-')).collect();
    vec![
        ("signature", SIGNATURE.to_vec()),
        (
            "signature data",
            STANDARD.decode(inside).expect("a signature is base64"),
        ),
        ("sums", SUMS.to_vec()),
        ("notice", NOTICE.to_vec()),
        ("list", LIST.to_vec()),
    ]
}
