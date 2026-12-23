//! Statuses as the web app gives and reads them.

use moose_client::{Source, Status, Wish};
use moose_proto::v1::member_status::State;
use serde_json::{Value, json};

fn state_name(state: State) -> &'static str {
    match state {
        State::Online => "online",
        State::Away => "away",
        State::DoNotDisturb => "dnd",
    }
}

/// `status` for the screen.
pub(crate) fn shown(status: &Status) -> Value {
    json!({
        "state": state_name(status.state),
        "stateUntil": status.state_until,
        "emoji": status.emoji,
        "text": status.text,
        "textUntil": status.text_until,
        "ownText": status.own_text,
    })
}

/// Where the app says a wish comes from.
pub(crate) fn source(text: &str) -> Option<Source> {
    match text {
        "chosen" => Some(Source::Chosen),
        "read" => Some(Source::Read),
        "kept" => Some(Source::Kept),
        _ => None,
    }
}

/// The wish `text` holds; `None` where it isn't one, or holds more than a
/// status may.
pub(crate) fn wish(text: &str) -> Option<Wish> {
    let v: Value = serde_json::from_str(text).ok()?;
    let flag = |of: &Value, name: &str| of.get(name).and_then(Value::as_bool).unwrap_or(false);
    let status = match v.get("status")? {
        Value::Null => None,
        s => {
            // A page's numbers may come as floats.
            let time = |name: &str| match s.get(name) {
                None | Some(Value::Null) => Some(0),
                Some(n) => n.as_u64().or_else(|| n.as_f64().map(|n| n as u64)),
            };
            let words = |name: &str| s.get(name).and_then(Value::as_str).unwrap_or_default();
            let states = [State::Online, State::Away, State::DoNotDisturb];
            let state = s.get("state")?.as_str()?;
            let status = Status {
                changed_at: time("changedAt")?,
                state: states.into_iter().find(|&s| state_name(s) == state)?,
                state_until: time("stateUntil")?,
                emoji: words("emoji").to_owned(),
                text: words("text").to_owned(),
                text_until: time("textUntil")?,
                own_text: flag(s, "ownText"),
                raised: 0,
            };
            Some(status).filter(Status::fits)
        }
    };
    if status.is_none() && !v["status"].is_null() {
        return None;
    }
    Some(Wish {
        status,
        hidden: flag(&v, "hidden"),
        automatic: flag(&v, "automatic"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_is_read_as_the_page_writes_it() {
        let text = r#"{"status":{"changedAt":1766000000000.0,"state":"dnd","stateUntil":1766003600,"emoji":"🌴","text":"On holiday","ownText":true},"hidden":true}"#;
        let read = wish(text).unwrap();
        let status = read.status.unwrap();
        assert_eq!(
            (status.changed_at, status.state),
            (1_766_000_000_000, State::DoNotDisturb)
        );
        assert_eq!((status.state_until, status.text_until), (1_766_003_600, 0));
        assert_eq!(
            (status.text.as_str(), status.own_text),
            ("On holiday", true)
        );
        assert_eq!((read.hidden, read.automatic), (true, false));
        assert_eq!(shown(&status)["state"], "dnd");
        assert_eq!(
            wish(r#"{"status":null,"hidden":false}"#),
            Some(Wish::default())
        );
        let long = json!({"status": {"state": "online", "text": "t".repeat(301)}});
        for refused in [
            "",
            "{}",
            r#"{"status":{"state":"busy"}}"#,
            &long.to_string(),
        ] {
            assert_eq!(wish(refused), None, "{refused}");
        }
    }
}
