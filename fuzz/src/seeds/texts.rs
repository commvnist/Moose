use moose_crypto::keys::verification_code;

use super::Seeds;
use crate::people::people;

pub fn texts() -> Seeds {
    let [a, b] = [0, 1].map(|n: usize| people()[n].public());
    let hex: String = a.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let text = |t: &str| t.as_bytes().to_vec();
    vec![
        ("address", text(" Ada.L-1@Chat.example.org:8443")),
        ("host", text("xn--bcher-kva.example:443")),
        ("name", text("Ada Lovelace \u{e9}\u{4e2d}")),
        ("account name", text("ada.l-1")),
        ("recovery key", text(&people()[0].recovery.to_display())),
        ("safety code", text(&verification_code(&a, &b))),
        (
            "mentions",
            text(&format!("hi <@{hex}> and <@&12> @everyone, @here!")),
        ),
        ("hex", text(&hex)),
        (
            "invite",
            text("https://home.example/join#AQEBAQEBAQEBAQEBAQEBAQE"),
        ),
    ]
}
