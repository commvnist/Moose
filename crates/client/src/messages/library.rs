//! What a library's messages say: its items, their versions and the files
//! added to them. Another app wrote them, so each is read within bounds, and
//! one written here is checked before it is queued.

use std::collections::BTreeSet;

use moose_proto::Message as _;
use moose_proto::v1 as pb;

/// The most files of one release an app holds or shows, whatever a server
/// lets through.
pub const MAX_FILES: usize = 1_000;
/// The longest list that travels in the message itself, encoded; a longer one
/// is a sealed file of the release.
pub const MAX_INLINE_LIST: usize = 32 * 1024;
/// The longest list there is.
pub const MAX_LIST: usize = 1 << 20;
/// The most characters of why a version was withdrawn.
pub const MAX_REASON: usize = 300;
/// The longest name of a file, in characters, and type, in bytes.
const MAX_NAME: usize = 255;
const MAX_TYPE: usize = 127;
/// The largest number a JSON reader takes whole: no file is near it.
const MAX_SIZE: u64 = (1 << 53) - 1;

/// What an edit, or the version itself, says of a version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub pre_release: bool,
    /// Why it was withdrawn, empty for no reason given; `None` while it
    /// isn't.
    pub withdrawn: Option<String>,
}

/// The files a version or an addition names: here, or in a list of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    /// Each with an attachment, a hash of 32 bytes and a name of its own.
    pub files: Vec<pb::LibraryFile>,
    /// The sealed file that lists them instead.
    pub list: Option<pb::Attachment>,
    /// It names a list that can't be one.
    pub unopened: bool,
}

/// What a library's message says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Library {
    /// A top-level message: releases or a document.
    Item(pb::LibraryKind),
    /// A message in an item's thread that publishes a version.
    Version {
        /// A document's version, from 1; 0 for a release.
        number: u32,
        /// The ref of the version it was made from.
        made_from: Option<[u8; 16]>,
        state: State,
        files: Files,
    },
    /// Files added later to the version with this number and ref.
    Addition {
        version: u64,
        version_ref: [u8; 16],
        files: Files,
    },
    /// What an edit says of a version.
    Edit(State),
}

/// What a report shows a moderator of a library's message, as its author
/// signed it: nothing that fetches or opens a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportedNote {
    Item(pb::LibraryKind),
    Version {
        /// The root of its item's thread.
        item: u64,
        /// A document's version, from 1; 0 for a release.
        number: u32,
        files: Vec<ReportedFile>,
        /// Its files are listed in a file of their own, which the report
        /// doesn't open.
        listed: bool,
        /// Set in a version sent again that was withdrawn by then.
        state: State,
    },
    /// An edit of one of them, which says its words now and names no files:
    /// what it says of a version, or `None` for an item.
    Edit(Option<State>),
}

/// A file as a report names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedFile {
    pub name: String,
    pub size: u64,
    pub sha256: Vec<u8>,
}

/// What a report shows of `t`: an item or a version where it may stand,
/// read within the same bounds as on the library's pages.
pub(crate) fn reported(t: &pb::Text) -> Option<ReportedNote> {
    match of_text(t).filter(|said| said.stands(t.thread != 0))? {
        Library::Item(kind) => Some(ReportedNote::Item(kind)),
        Library::Version {
            number,
            files,
            state,
            ..
        } => Some(ReportedNote::Version {
            item: t.thread,
            state,
            number,
            listed: files.list.is_some() || files.unopened,
            files: files
                .files
                .into_iter()
                .filter_map(|f| {
                    let a = f.file?;
                    Some(ReportedFile {
                        name: a.name,
                        size: a.size,
                        sha256: f.sha256,
                    })
                })
                .collect(),
        }),
        _ => None,
    }
}

/// What a report shows of the edit `e`; `None` for a deletion, or one that
/// names no message.
pub(crate) fn reported_edit(e: &pb::Edit) -> Option<ReportedNote> {
    if e.deleted || e.target == 0 || e.target_ref.len() != 16 {
        return None;
    }
    let of_version = e.library.as_ref();
    Some(ReportedNote::Edit(
        of_version.map(|l| state(l.pre_release, l.withdrawn, &l.reason)),
    ))
}

impl Library {
    /// Whether it may stand where it was sent: an item at the top, versions
    /// and additions in its thread.
    pub(crate) fn stands(&self, threaded: bool) -> bool {
        match self {
            Self::Item(_) => !threaded,
            Self::Version { .. } | Self::Addition { .. } => threaded,
            Self::Edit(_) => true,
        }
    }
}

/// What the library fields of `t` say; `None` where it has none, or more than
/// the one it may.
pub fn of_text(t: &pb::Text) -> Option<Library> {
    match (&t.library_item, &t.library_version, &t.library_addition) {
        (Some(item), None, None) => {
            let kind = pb::LibraryKind::try_from(item.kind).ok()?;
            (kind != pb::LibraryKind::Unspecified).then_some(Library::Item(kind))
        }
        (None, Some(v), None) => Some(Library::Version {
            number: v.number,
            made_from: v.made_from.as_slice().try_into().ok(),
            state: state(v.pre_release, v.withdrawn, &v.reason),
            files: files(v.files.as_ref()),
        }),
        (None, None, Some(a)) => Some(Library::Addition {
            version: Some(a.version).filter(|&v| v != 0)?,
            version_ref: a.version_ref.as_slice().try_into().ok()?,
            files: files(a.files.as_ref()),
        }),
        _ => None,
    }
}

/// What an edit says of a version.
pub fn of_edit(e: &pb::LibraryEdit) -> Library {
    Library::Edit(state(e.pre_release, e.withdrawn, &e.reason))
}

fn state(pre_release: bool, withdrawn: bool, reason: &str) -> State {
    State {
        pre_release,
        withdrawn: withdrawn.then(|| reason.trim().chars().take(MAX_REASON).collect()),
    }
}

fn files(said: Option<&pb::LibraryFiles>) -> Files {
    let Some(said) = said else {
        return Files::default();
    };
    match &said.list {
        None => Files {
            files: kept(&said.files),
            ..Default::default()
        },
        Some(list) if opens(list) && list.size <= MAX_LIST as u64 => Files {
            list: Some(pb::Attachment {
                name: String::new(),
                r#type: String::new(),
                ..list.clone()
            }),
            ..Default::default()
        },
        Some(_) => Files {
            unopened: true,
            ..Default::default()
        },
    }
}

/// Whether `a` has what opens and fetches a file.
fn opens(a: &pb::Attachment) -> bool {
    a.blob.len() == 16 && a.key.len() == 32 && a.read_secret.len() == 32
}

fn whole(a: &pb::Attachment) -> bool {
    opens(a)
        && !a.name.is_empty()
        && a.name.chars().count() <= MAX_NAME
        && a.r#type.len() <= MAX_TYPE
        && a.size <= MAX_SIZE
}

/// Those of `files` that can be shown: the first of each name, whatever its
/// case, and at most [`MAX_FILES`].
fn kept(files: &[pb::LibraryFile]) -> Vec<pb::LibraryFile> {
    let mut names = BTreeSet::new();
    files
        .iter()
        .filter(|f| f.sha256.len() == 32)
        .filter(|f| {
            let file = f.file.as_ref().filter(|a| whole(a));
            file.is_some_and(|a| names.insert(a.name.to_lowercase()))
        })
        .take(MAX_FILES)
        .cloned()
        .collect()
}

/// `files` as the list of a release, sealed into a file where it is too long
/// for the message.
pub fn write_list(files: Vec<pb::LibraryFile>) -> Vec<u8> {
    pb::LibraryFiles { files, list: None }.encode_to_vec()
}

/// The files a list that was opened names; `None` where it is no list.
pub fn read_list(bytes: &[u8]) -> Option<Vec<pb::LibraryFile>> {
    if bytes.len() > MAX_LIST {
        return None;
    }
    let list = pb::LibraryFiles::decode(bytes).ok()?;
    // A list names no further list.
    list.list.is_none().then(|| kept(&list.files))
}

/// Why the library fields of `t` can't be sent, in words for the person.
pub(crate) fn check(t: &pb::Text) -> Result<(), &'static str> {
    const NOT_ONE: &str = "That isn't a release or a document.";
    if t.library_item.is_none() && t.library_version.is_none() && t.library_addition.is_none() {
        return Ok(());
    }
    if of_text(t).is_none() {
        return Err(NOT_ONE);
    }
    if let Some(v) = &t.library_version {
        if !(v.made_from.is_empty() || v.made_from.len() == 16) {
            return Err(NOT_ONE);
        }
        check_reason(&v.reason)?;
    }
    let said = match (&t.library_version, &t.library_addition) {
        (Some(v), _) => &v.files,
        (_, Some(a)) => &a.files,
        _ => return Ok(()),
    };
    let Some(said) = said else {
        return Err("Add at least one file.");
    };
    if said.list.is_some() {
        let listed = said.files.is_empty() && files(Some(said)).list.is_some();
        return listed.then_some(()).ok_or(NOT_ONE);
    }
    if said.files.is_empty() {
        return Err("Add at least one file.");
    }
    if said.files.len() > MAX_FILES {
        return Err("A release holds up to 1,000 files.");
    }
    if kept(&said.files).len() != said.files.len() {
        return Err("Each file needs a name of its own.");
    }
    if said.encoded_len() > MAX_INLINE_LIST {
        return Err("That list of files is too long for one message.");
    }
    Ok(())
}

pub(crate) fn check_reason(reason: &str) -> Result<(), &'static str> {
    if reason.chars().count() > MAX_REASON {
        return Err("Give a reason of up to 300 characters.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> pb::LibraryFile {
        pb::LibraryFile {
            file: Some(pb::Attachment {
                blob: vec![1; 16],
                read_secret: vec![2; 32],
                key: vec![3; 32],
                name: name.into(),
                size: 5,
                ..Default::default()
            }),
            sha256: vec![4; 32],
        }
    }

    fn version(files: pb::LibraryFiles) -> pb::Text {
        pb::Text {
            library_version: Some(pb::LibraryVersion {
                files: Some(files),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn inline(files: Vec<pb::LibraryFile>) -> pb::Text {
        version(pb::LibraryFiles { files, list: None })
    }

    fn shown(t: &pb::Text) -> Files {
        match of_text(t) {
            Some(Library::Version { files, .. }) => files,
            other => panic!("no version: {other:?}"),
        }
    }

    #[test]
    fn a_file_without_a_whole_hash_or_a_name_of_its_own_is_left_out() {
        let mut short = file("short");
        short.sha256.pop();
        let t = inline(vec![file("A"), short, file("a"), file(""), file("b")]);
        let names: Vec<_> = shown(&t)
            .files
            .iter()
            .map(|f| f.file.as_ref().unwrap().name.clone())
            .collect();
        assert_eq!(names, ["A", "b"]);
        assert!(check(&t).is_err());
        assert!(check(&inline(vec![file("A"), file("b")])).is_ok());
    }

    #[test]
    fn no_more_than_a_thousand_files_are_read_from_a_list() {
        let many = (0..=MAX_FILES).map(|i| file(&i.to_string())).collect();
        let list = write_list(many);
        assert!(list.len() <= MAX_LIST);
        assert_eq!(read_list(&list).unwrap().len(), MAX_FILES);
        assert_eq!(read_list(&vec![0; MAX_LIST + 1]), None);
        assert_eq!(read_list(&[0xFF; 8]), None);
    }

    #[test]
    fn a_list_too_long_is_not_opened() {
        let list = |size| {
            let attachment = pb::Attachment {
                size,
                ..file("list").file.unwrap()
            };
            version(pb::LibraryFiles {
                files: Vec::new(),
                list: Some(attachment),
            })
        };
        assert!(shown(&list(MAX_LIST as u64)).list.is_some());
        let long = shown(&list(MAX_LIST as u64 + 1));
        assert!(long.unopened && long.list.is_none());
        assert!(check(&list(MAX_LIST as u64 + 1)).is_err());
    }

    #[test]
    fn a_report_shows_a_versions_files_without_what_opens_them() {
        let mut short = file("short");
        short.sha256.pop();
        let long = file(&"n".repeat(MAX_NAME + 1));
        let mut t = inline(vec![file("a"), short, long, file("A"), file("b")]);
        t.thread = 7;
        t.library_version.as_mut().unwrap().number = 2;
        let said = |name: &str| ReportedFile {
            name: name.into(),
            size: 5,
            sha256: vec![4; 32],
        };
        assert_eq!(
            reported(&t),
            Some(ReportedNote::Version {
                item: 7,
                number: 2,
                files: vec![said("a"), said("b")],
                listed: false,
                state: State::default(),
            })
        );
        // No more than an app shows of any version.
        t = inline((0..=MAX_FILES).map(|i| file(&i.to_string())).collect());
        t.thread = 7;
        assert!(matches!(
            reported(&t),
            Some(ReportedNote::Version { files, .. }) if files.len() == MAX_FILES
        ));
        // A list of its own is said to be there, and no more.
        let mut listed = version(pb::LibraryFiles {
            files: Vec::new(),
            list: file("list").file,
        });
        listed.thread = 7;
        assert!(matches!(
            reported(&listed),
            Some(ReportedNote::Version { files, listed: true, .. }) if files.is_empty()
        ));
        // A version outside a thread shows nowhere, so not in a report either.
        listed.thread = 0;
        assert_eq!(reported(&listed), None);
    }

    #[test]
    fn a_report_shows_an_item_as_the_kind_it_is() {
        let mut t = pb::Text {
            library_item: Some(pb::LibraryItem {
                kind: pb::LibraryKind::Document as i32,
            }),
            ..Default::default()
        };
        assert_eq!(
            reported(&t),
            Some(ReportedNote::Item(pb::LibraryKind::Document))
        );
        t.thread = 7;
        assert_eq!(reported(&t), None);
        assert_eq!(reported(&pb::Text::default()), None);
    }

    #[test]
    fn a_report_of_an_edit_says_whether_it_is_of_an_item_or_a_version() {
        let mut e = pb::Edit {
            target: 7,
            target_ref: vec![1; 16],
            title: "Kit".into(),
            ..Default::default()
        };
        assert_eq!(reported_edit(&e), Some(ReportedNote::Edit(None)));
        e.library = Some(pb::LibraryEdit {
            pre_release: true,
            withdrawn: true,
            reason: "r".repeat(MAX_REASON + 1),
        });
        let state = State {
            pre_release: true,
            withdrawn: Some("r".repeat(MAX_REASON)),
        };
        assert_eq!(reported_edit(&e), Some(ReportedNote::Edit(Some(state))));
        // One that names no message, and a deletion, are shown as any edit.
        for bad in [
            pb::Edit {
                target: 0,
                ..e.clone()
            },
            pb::Edit {
                target_ref: vec![1; 15],
                ..e.clone()
            },
            pb::Edit {
                deleted: true,
                ..e.clone()
            },
        ] {
            assert_eq!(reported_edit(&bad), None);
        }
    }

    #[test]
    fn a_message_says_one_thing_of_a_library() {
        let mut t = inline(vec![file("a")]);
        t.library_item = Some(pb::LibraryItem {
            kind: pb::LibraryKind::Releases as i32,
        });
        assert_eq!(of_text(&t), None);
        assert!(check(&t).is_err());
        t.library_version = None;
        assert_eq!(of_text(&t), Some(Library::Item(pb::LibraryKind::Releases)));
        t.library_item = Some(pb::LibraryItem { kind: 9 });
        assert_eq!(of_text(&t), None);
    }
}
