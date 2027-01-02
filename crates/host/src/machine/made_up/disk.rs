//! A disk in memory that knows, for every file and every folder, what is
//! really on it and what the system only promises.

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Form, Look, Room},
    time::Moment,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

#[derive(Clone)]
enum Node {
    /// What programs read, and what is there after the power was cut.
    File {
        live: Vec<u8>,
        kept: Vec<u8>,
    },
    Folder {
        live: BTreeMap<String, usize>,
        kept: BTreeMap<String, usize>,
    },
    Link(PathBuf),
}

#[derive(Clone)]
struct Entry {
    node: Node,
    mode: u32,
    user: u32,
    changed: Moment,
}

#[derive(Clone)]
pub struct Disk {
    /// The first is `/`. One without a name left stays here, and counts for nothing.
    entries: Vec<Entry>,
    /// From here on nothing more goes onto it. What is there can be written
    /// over, renamed and deleted, and a link or an empty file still fits into
    /// its folder.
    pub full: bool,
    pub size: u64,
    /// Folders between which something was renamed: one reaches the disk with
    /// the other, as in a journal.
    moves: Vec<(usize, usize)>,
}

/// What a cut of the power does to names whose folder wasn't flushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    Lost,
    /// The system wrote them by itself before, though not what the files hold.
    Kept,
}

fn gone(path: &Path) -> Fault {
    Fault::new(Kind::Gone, format!("{}: nothing is there", path.display()))
}

fn full() -> Fault {
    Fault::new(Kind::Full, "No space left on the disk")
}

impl Default for Disk {
    fn default() -> Disk {
        let root = Entry {
            node: Node::Folder {
                live: BTreeMap::new(),
                kept: BTreeMap::new(),
            },
            mode: 0o755,
            user: 0,
            changed: Moment(0),
        };
        Disk {
            entries: vec![root],
            full: false,
            size: 100 << 30,
            moves: Vec::new(),
        }
    }
}

impl Disk {
    // ---- What a test does with it: all of it is on the disk at once ----

    /// A file with these bytes, and the folders above it.
    pub fn set(&mut self, path: &Path, data: &[u8]) {
        self.set_with(path, data, Access::SECRET);
    }
    pub fn set_with(&mut self, path: &Path, data: &[u8], access: Access) {
        self.set_folder(path.parent().expect("a path with a folder"));
        if self.find(path, false).is_none() {
            self.create(path, access, Moment(0)).expect("a new file");
        }
        let at = self.find(path, true).expect("a file");
        self.entries[at].node = Node::File {
            live: data.to_vec(),
            kept: data.to_vec(),
        };
        self.keep_all();
    }
    pub fn set_folder(&mut self, path: &Path) {
        let mut so_far = PathBuf::new();
        for part in path.components() {
            so_far.push(part);
            if self.find(&so_far, true).is_none() {
                let was = std::mem::take(&mut self.full);
                self.make_folder(&so_far, Access::OPEN, Moment(0))
                    .expect("a new folder");
                self.full = was;
            }
        }
        self.keep_all();
    }
    pub fn get(&self, path: &Path) -> Option<Vec<u8>> {
        match &self.entries[self.find(path, true)?].node {
            Node::File { live, .. } => Some(live.clone()),
            _ => None,
        }
    }
    pub fn text(&self, path: &Path) -> Option<String> {
        self.get(path)
            .map(|data| String::from_utf8_lossy(&data).into_owned())
    }
    pub fn is_there(&self, path: &Path) -> bool {
        self.find(path, false).is_some()
    }
    /// Whether any file ever held this, also one that was deleted since.
    pub fn ever_held(&self, text: &str) -> bool {
        self.entries.iter().any(|entry| match &entry.node {
            Node::File { live, .. } => live.windows(text.len()).any(|part| part == text.as_bytes()),
            _ => false,
        })
    }
    /// Every file, folder and link below `folder`, in order.
    pub fn below(&self, folder: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let Some(at) = self.find(folder, true) else {
            return found;
        };
        if let Node::Folder { live, .. } = &self.entries[at].node {
            for (name, child) in live {
                let path = folder.join(name);
                found.push(path.clone());
                if matches!(self.entries[*child].node, Node::Folder { .. }) {
                    found.extend(self.below(&path));
                }
            }
        }
        found
    }
    /// The path with every link on it followed.
    pub fn real(&self, path: &Path) -> PathBuf {
        self.walk(path, true)
            .map_or_else(|| path.to_path_buf(), |(_, real)| real)
    }

    // ---- Lost power ----

    /// Everything reaches the disk.
    pub fn keep_all(&mut self) {
        for entry in &mut self.entries {
            match &mut entry.node {
                Node::File { live, kept } => {
                    if live != kept {
                        kept.clone_from(live);
                    }
                }
                Node::Folder { live, kept } => kept.clone_from(live),
                Node::Link(_) => {}
            }
        }
        self.moves.clear();
    }

    /// What wasn't flushed is lost. Of what was being written into a file the
    /// first half got there, so that nobody takes it for whole by chance.
    pub fn cut_power(&mut self, names: Names) {
        for entry in &mut self.entries {
            match &mut entry.node {
                Node::File { live, kept } => {
                    if live != kept {
                        let half = live.len() / 2;
                        let mut torn = live[..half].to_vec();
                        torn.extend(kept.iter().skip(half));
                        (*live, *kept) = (torn.clone(), torn);
                    }
                }
                Node::Folder { live, kept } => match names {
                    Names::Lost => live.clone_from(kept),
                    Names::Kept => kept.clone_from(live),
                },
                Node::Link(_) => {}
            }
        }
        self.moves.clear();
    }

    // ---- What `Files` needs ----

    fn walk(&self, path: &Path, last: bool) -> Option<(usize, PathBuf)> {
        let mut todo: Vec<PathBuf> = path
            .components()
            .rev()
            .map(|c| PathBuf::from(c.as_os_str()))
            .collect();
        let (mut at, mut real) = (vec![0], PathBuf::from("/"));
        let mut links = 0;
        while let Some(part) = todo.pop() {
            match part.components().next()? {
                Component::RootDir => (at, real) = (vec![0], PathBuf::from("/")),
                Component::CurDir | Component::Prefix(_) => {}
                Component::ParentDir => {
                    if at.len() > 1 {
                        at.pop();
                        real.pop();
                    }
                }
                Component::Normal(name) => {
                    let Node::Folder { live, .. } = &self.entries[*at.last()?].node else {
                        return None;
                    };
                    let next = *live.get(name.to_str()?)?;
                    match &self.entries[next].node {
                        Node::Link(target) if last || !todo.is_empty() => {
                            links += 1;
                            if links > 40 {
                                return None;
                            }
                            todo.extend(
                                target
                                    .components()
                                    .rev()
                                    .map(|c| PathBuf::from(c.as_os_str())),
                            );
                        }
                        _ => {
                            at.push(next);
                            real.push(name);
                        }
                    }
                }
            }
        }
        Some((*at.last()?, real))
    }

    fn find(&self, path: &Path, last: bool) -> Option<usize> {
        self.walk(path, last).map(|(at, _)| at)
    }

    fn at(&self, path: &Path, last: bool) -> Done<usize> {
        self.find(path, last).ok_or_else(|| gone(path))
    }

    fn names(&mut self, folder: usize) -> Done<&mut BTreeMap<String, usize>> {
        match &mut self.entries[folder].node {
            Node::Folder { live, .. } => Ok(live),
            _ => Err(Fault::failed("It isn't a folder")),
        }
    }

    /// The folder a path is in, and its name there.
    fn place(&self, path: &Path) -> Done<(usize, String)> {
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| Fault::failed("It has no name"))?;
        let folder = self.at(path.parent().unwrap_or(Path::new("/")), true)?;
        Ok((folder, name.to_string()))
    }

    fn add(&mut self, path: &Path, node: Node, mode: u32, user: u32, now: Moment) -> Done<usize> {
        let (folder, name) = self.place(path)?;
        let new = self.entries.len();
        let names = self.names(folder)?;
        if names.contains_key(&name) {
            return Err(Fault::new(
                Kind::There,
                format!("{} is there already", path.display()),
            ));
        }
        names.insert(name, new);
        self.entries.push(Entry {
            node,
            mode,
            user,
            changed: now,
        });
        Ok(new)
    }

    pub fn create(&mut self, path: &Path, access: Access, now: Moment) -> Done<usize> {
        let node = Node::File {
            live: Vec::new(),
            kept: Vec::new(),
        };
        self.add(
            path,
            node,
            access.mode,
            access.owner.map_or(0, |o| o.0),
            now,
        )
    }

    pub fn make_folder(&mut self, path: &Path, access: Access, now: Moment) -> Done {
        if self.full && self.find(path, false).is_none() {
            return Err(full());
        }
        let node = Node::Folder {
            live: BTreeMap::new(),
            kept: BTreeMap::new(),
        };
        self.add(
            path,
            node,
            access.of_folder(),
            access.owner.map_or(0, |o| o.0),
            now,
        )
        .map(|_| ())
    }

    pub fn link(&mut self, target: &Path, at: &Path, now: Moment) -> Done {
        self.add(at, Node::Link(target.to_path_buf()), 0o777, 0, now)
            .map(|_| ())
    }

    pub fn read_link(&self, path: &Path) -> Done<PathBuf> {
        match &self.entries[self.at(path, false)?].node {
            Node::Link(target) => Ok(target.clone()),
            _ => Err(Fault::failed(format!("{} isn't a link", path.display()))),
        }
    }

    pub fn same_file(&mut self, from: &Path, to: &Path) -> Done {
        let file = self.at(from, false)?;
        if !matches!(self.entries[file].node, Node::File { .. }) {
            return Err(Fault::failed(format!("{} isn't a file", from.display())));
        }
        let (folder, name) = self.place(to)?;
        let names = self.names(folder)?;
        if names.contains_key(&name) {
            return Err(Fault::new(
                Kind::There,
                format!("{} is there already", to.display()),
            ));
        }
        names.insert(name, file);
        Ok(())
    }

    pub fn look(&self, path: &Path) -> Option<Look> {
        let at = self.find(path, false)?;
        let entry = &self.entries[at];
        let (form, bytes) = match &entry.node {
            Node::File { live, .. } => (Form::File, live.len() as u64),
            Node::Folder { .. } => (Form::Folder, 0),
            Node::Link(target) => (Form::Link, target.as_os_str().len() as u64),
        };
        let names = self
            .used_entries()
            .into_iter()
            .filter(|used| *used == at)
            .count() as u64;
        Some(Look {
            form,
            bytes,
            mode: entry.mode,
            user: entry.user,
            changed: entry.changed,
            names: names.max(1),
        })
    }

    pub fn list(&self, folder: &Path) -> Done<Vec<String>> {
        match &self.entries[self.at(folder, true)?].node {
            Node::Folder { live, .. } => Ok(live.keys().cloned().collect()),
            _ => Err(Fault::failed(format!(
                "{} isn't a folder",
                folder.display()
            ))),
        }
    }

    pub fn read(&self, path: &Path) -> Done<Vec<u8>> {
        match &self.entries[self.at(path, false)?].node {
            Node::File { live, .. } => Ok(live.clone()),
            _ => Err(Fault::failed(format!("{} isn't a file", path.display()))),
        }
    }

    /// The file at a path, to write into it also once it has another name.
    pub fn file(&self, path: &Path) -> Done<usize> {
        let at = self.at(path, false)?;
        match self.entries[at].node {
            Node::File { .. } => Ok(at),
            _ => Err(Fault::failed(format!("{} isn't a file", path.display()))),
        }
    }

    pub fn write(&mut self, file: usize, data: &[u8], now: Moment) -> Done {
        if data.len() as u64 > self.room().free {
            return Err(full());
        }
        let entry = &mut self.entries[file];
        entry.changed = now;
        if let Node::File { live, .. } = &mut entry.node {
            live.extend_from_slice(data);
        }
        Ok(())
    }

    /// Puts this in place of all it holds.
    pub fn rewrite(&mut self, file: usize, data: &[u8], now: Moment) {
        let entry = &mut self.entries[file];
        entry.changed = now;
        if let Node::File { live, .. } = &mut entry.node {
            *live = data.to_vec();
        }
    }

    pub fn overwrite(&mut self, path: &Path, from: u64, data: &[u8], now: Moment) -> Done {
        let file = self.file(path)?;
        let entry = &mut self.entries[file];
        let Node::File { live, .. } = &mut entry.node else {
            return Ok(());
        };
        let from = from as usize;
        let into = live.get_mut(from..from + data.len());
        into.ok_or_else(|| Fault::new(Kind::TooBig, "The file is shorter than that"))?
            .copy_from_slice(data);
        entry.changed = now;
        Ok(())
    }

    pub fn flush(&mut self, at: usize) {
        match &mut self.entries[at].node {
            Node::File { live, kept } => kept.clone_from(live),
            Node::Folder { live, kept } => {
                kept.clone_from(live);
                let (with, rest): (Vec<_>, Vec<_>) = self
                    .moves
                    .drain(..)
                    .partition(|(from, to)| *from == at || *to == at);
                self.moves = rest;
                for (from, to) in with {
                    self.flush(if from == at { to } else { from });
                }
            }
            Node::Link(_) => {}
        }
    }

    pub fn flush_path(&mut self, path: &Path) -> Done {
        let at = self.at(path, true)?;
        self.flush(at);
        Ok(())
    }

    pub fn rename(&mut self, from: &Path, to: &Path) -> Done {
        let moved = self.at(from, false)?;
        let ((old, name), (new, renamed)) = (self.place(from)?, self.place(to)?);
        if let Some(there) = self.names(new)?.get(&renamed).copied() {
            if there == moved {
                return Ok(());
            }
            let folder = matches!(self.entries[moved].node, Node::Folder { .. });
            match &self.entries[there].node {
                Node::Folder { live, .. } if !folder || !live.is_empty() => {
                    return Err(Fault::new(
                        Kind::There,
                        format!("{} is a folder", to.display()),
                    ));
                }
                Node::File { .. } | Node::Link(_) if folder => {
                    return Err(Fault::new(
                        Kind::There,
                        format!("{} is there already", to.display()),
                    ));
                }
                _ => {}
            }
        }
        self.names(old)?.remove(&name);
        self.names(new)?.insert(renamed, moved);
        if old != new {
            self.moves.push((old, new));
        }
        Ok(())
    }

    pub fn remove(&mut self, path: &Path, all: bool) -> Done {
        let Some(at) = self.find(path, false) else {
            return Ok(());
        };
        if let Node::Folder { live, .. } = &self.entries[at].node
            && !live.is_empty()
            && !all
        {
            return Err(Fault::failed(format!("{} isn't empty", path.display())));
        }
        let (folder, name) = self.place(path)?;
        self.names(folder)?.remove(&name);
        Ok(())
    }

    /// Every entry by each of its names.
    fn used_entries(&self) -> Vec<usize> {
        let mut used = vec![0];
        let mut at = 0;
        while at < used.len() {
            if let Node::Folder { live, .. } = &self.entries[used[at]].node {
                used.extend(live.values());
            }
            at += 1;
        }
        used
    }

    pub fn room(&self) -> Room {
        let mut used = self.used_entries();
        used.sort_unstable();
        used.dedup();
        let bytes = |at: usize| match &self.entries[at].node {
            Node::File { live, .. } => live.len() as u64,
            _ => 0,
        };
        let used: u64 = used.into_iter().map(bytes).sum();
        Room {
            free: if self.full {
                0
            } else {
                self.size.saturating_sub(used)
            },
            whole: self.size,
        }
    }
}
