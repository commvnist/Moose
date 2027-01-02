//! What a person is told, and the number the program ends with.

use crate::{log, machine::Machine};

/// What the program ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Done = 0,
    /// Not done, and the server is as it was before.
    NotDone = 1,
    /// The words typed mean nothing.
    WrongUse = 2,
    /// Half done: the run each minute goes on with it.
    HalfDone = 3,
}

/// How the server is after something went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    AsBefore,
    /// A change is open, and the run each minute goes on with it.
    HalfDone,
    Stopped,
    /// An install that wasn't done: nothing of it is left that runs.
    Nothing,
}

/// An error as a person gets it: what is wrong, how the server is now, and what
/// to type.
#[derive(Clone, Debug)]
pub struct Trouble {
    pub wrong: String,
    pub server: Stands,
    pub to_do: Option<String>,
}

impl Trouble {
    pub fn new(wrong: impl Into<String>, server: Stands) -> Trouble {
        Trouble {
            wrong: wrong.into(),
            server,
            to_do: None,
        }
    }
    pub fn as_before(wrong: impl Into<String>) -> Trouble {
        Trouble::new(wrong, Stands::AsBefore)
    }
    /// With what to type, or what else to do about it.
    pub fn to_do(mut self, what: impl Into<String>) -> Trouble {
        self.to_do = Some(what.into());
        self
    }
    pub fn exit(&self) -> Exit {
        match self.server {
            Stands::HalfDone => Exit::HalfDone,
            Stands::AsBefore | Stands::Stopped | Stands::Nothing => Exit::NotDone,
        }
    }
}

/// Speaks to whoever typed the command. Everything goes through [`clean`].
pub struct Talk<'m> {
    machine: &'m Machine,
    /// Where the data itself goes to stdout, every word goes to stderr.
    aside: bool,
}

impl<'m> Talk<'m> {
    pub fn new(machine: &'m Machine) -> Talk<'m> {
        Talk {
            machine,
            aside: false,
        }
    }
    /// For a command whose stdout is its data, such as `export -`.
    pub fn aside(machine: &'m Machine) -> Talk<'m> {
        Talk {
            machine,
            aside: true,
        }
    }
    /// One line for a step that may take longer than a second, before it, and
    /// the result of the command at its end.
    pub fn say(&self, text: &str) {
        self.machine.terminal.say(&clean(text), self.aside);
    }
    /// What is wrong, always to stderr.
    pub fn wrong(&self, text: &str) {
        self.machine.terminal.say(&clean(text), true);
    }
    /// Tells the trouble, notes it in the log, and gives the number to end with.
    pub fn trouble(&self, trouble: &Trouble) -> Exit {
        log::note(self.machine, &trouble.wrong);
        let end = if trouble.wrong.ends_with(['.', '!', '?']) {
            ""
        } else {
            "."
        };
        self.wrong(&format!("{}{end}", trouble.wrong));
        self.wrong(match trouble.server {
            Stands::AsBefore => "The server is as it was before.",
            Stands::HalfDone => {
                "The change is half done. It goes on by itself within some minutes."
            }
            Stands::Stopped => "The server is stopped.",
            Stands::Nothing => "No server is installed here.",
        });
        if let Some(to_do) = &trouble.to_do {
            self.wrong(to_do);
        }
        trouble.exit()
    }
}

/// Text from outside without what could command a terminal: colours and other
/// control sequences go whole, and so do marks that turn the direction of text.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next_if(|next| matches!(next, '[' | ']')) {
                // ESC [ ... until a letter
                Some('[') => {
                    while chars
                        .next()
                        .is_some_and(|c| !('\u{40}'..='\u{7e}').contains(&c))
                    {}
                }
                // ESC ] ... until a bell, or ESC and what follows it
                Some(_) => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next().is_some()) {
                            break;
                        }
                    }
                }
                None => {}
            },
            '\n' | '\t' => out.push(c),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::made_up::MadeUp;

    #[test]
    fn nothing_that_commands_a_terminal_comes_through() {
        assert_eq!(clean("a\x1b[1;31mb\x1b[0mc\td\n"), "abc\td\n");
        assert_eq!(clean("a\x1b]0;title\x07b\x1b]8;;http://x\x1b\\c"), "abc");
        assert_eq!(clean("a\rb\x08\u{9b}31m\u{202e}c\x1b"), "ab31mc");
        assert_eq!(clean("é漢👩"), "é漢👩");
    }

    #[test]
    fn a_trouble_says_what_is_wrong_how_the_server_is_and_what_to_do() {
        let world = MadeUp::new();
        let machine = world.machine();
        let trouble = Trouble::new("Docker doesn't run", Stands::HalfDone)
            .to_do("sudo systemctl start docker");
        assert_eq!(Talk::new(&machine).trouble(&trouble), Exit::HalfDone);
        world.with(|w| {
            assert_eq!(w.terminal.said[0], "Docker doesn't run.");
            assert!(w.terminal.said[1].contains("half done"));
            assert_eq!(w.terminal.said[2], "sudo systemctl start docker");
            assert!(w.terminal.out.is_empty());
        });
    }
}
