//! Seeds of the target `saved`.

use super::{Seeds, input};
use crate::saved::{GROUP, LOG, STATE, STORE, STORE_GONE};

pub fn saved() -> Seeds {
    vec![
        ("whole", input::<&[u8]>(&[0], &[])),
        ("before any group", input::<&[u8]>(&[2], &[])),
        ("conversation", input::<&[u8]>(&[1], &[])),
        (
            "one value",
            input(
                &[0],
                &[(STORE, [3, 0, 40, 0, 0, 1]), (STORE, [9, 0, 9, 0, 2, 0])],
            ),
        ),
        ("no groups", input(&[0], &[(STORE_GONE, [0, 0, 255])])),
        (
            "a group's keys",
            input(&[0], &[(GROUP, [0, 0, 60, 0, 0, 8])]),
        ),
        ("a shorter log", input(&[0], &[(LOG, [9, 0])])),
        ("cut short", input(&[0], &[(STATE, [0, 9, 2, 0])])),
    ]
}
