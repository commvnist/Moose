//! Real files. The calls are single ones of the system, so each is done or not.

use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Files, Form, Held, Look, Room},
    pipe::{Out, Sink, too_big},
    time::Moment,
};
use rustix::fs::OFlags;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

pub struct RealFiles;

/// The environment's word for the number of a lock that was handed over.
pub const HANDED: &str = "MOOSE_HOST_LOCK";

/// Puts the path before what the system said.
fn at<T>(path: &Path, done: io::Result<T>) -> Done<T> {
    done.map_err(|e| Fault::from(e).during(&path.display().to_string()))
}

fn flags(flags: OFlags) -> i32 {
    flags.bits() as i32
}

/// Opens a plain file that is there, following no link and waiting for no pipe.
fn open(path: &Path, options: &mut OpenOptions) -> Done<File> {
    let file = at(
        path,
        options
            .custom_flags(flags(OFlags::NOFOLLOW | OFlags::NONBLOCK))
            .open(path),
    )?;
    if !at(path, file.metadata())?.is_file() {
        return Err(Fault::failed(format!("{} isn't a file", path.display())));
    }
    Ok(file)
}

/// What the mask of this program would take from the access, and the owner.
/// For a file that is root's alone there is nothing left to do.
fn finish_access(path: &Path, file: &File, mode: u32, access: Access) -> Done {
    if let Some((user, group)) = access.owner {
        at(
            path,
            std::os::unix::fs::fchown(file, Some(user), Some(group)),
        )?;
    }
    if mode & 0o077 != 0 {
        at(path, file.set_permissions(fs::Permissions::from_mode(mode)))?;
    }
    Ok(())
}

fn create(path: &Path, access: Access) -> Done<File> {
    let file = at(
        path,
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(access.mode)
            .open(path),
    )?;
    finish_access(path, &file, access.mode, access)?;
    Ok(file)
}

struct Written {
    file: File,
    path: PathBuf,
}

impl Write for Written {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Out for Written {
    fn finish(self: Box<Self>) -> Done {
        at(&self.path, self.file.sync_all())
    }
}

impl Files for RealFiles {
    fn look(&self, path: &Path) -> Done<Option<Look>> {
        let found = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            found => at(path, found)?,
        };
        let form = match found.file_type() {
            kind if kind.is_file() => Form::File,
            kind if kind.is_dir() => Form::Folder,
            kind if kind.is_symlink() => Form::Link,
            _ => Form::Other,
        };
        Ok(Some(Look {
            form,
            bytes: found.len(),
            mode: found.mode() & 0o7777,
            user: found.uid(),
            changed: Moment(found.mtime()),
            names: found.nlink(),
        }))
    }
    fn list(&self, folder: &Path) -> Done<Vec<String>> {
        let mut names = Vec::new();
        for entry in at(folder, fs::read_dir(folder))? {
            let name = at(folder, entry)?.file_name();
            let name = name.into_string().map_err(|_| {
                Fault::failed(format!("{} has a name that isn't text", folder.display()))
            })?;
            names.push(name);
        }
        names.sort_unstable();
        Ok(names)
    }
    fn read(&self, path: &Path, most: u64) -> Done<Vec<u8>> {
        let file = open(path, OpenOptions::new().read(true))?;
        let mut data = Vec::new();
        at(
            path,
            file.take(most.saturating_add(1)).read_to_end(&mut data),
        )?;
        if data.len() as u64 > most {
            Err(too_big(most).during(&path.display().to_string()))
        } else {
            Ok(data)
        }
    }
    fn pour(&self, path: &Path, out: Sink) -> Done<u64> {
        let mut file = open(path, OpenOptions::new().read(true))?;
        let mut piece = vec![0; 64 << 10];
        let mut whole = 0;
        loop {
            match at(path, file.read(&mut piece))? {
                0 => return Ok(whole),
                n => {
                    out.write_all(&piece[..n])?;
                    whole += n as u64;
                }
            }
        }
    }
    fn create(&self, path: &Path, access: Access) -> Done<Box<dyn Out>> {
        Ok(Box::new(Written {
            file: create(path, access)?,
            path: path.to_path_buf(),
        }))
    }
    fn go_on(&self, path: &Path) -> Done<Box<dyn Out>> {
        Ok(Box::new(Written {
            file: open(path, OpenOptions::new().append(true))?,
            path: path.to_path_buf(),
        }))
    }
    fn append(&self, path: &Path, data: &[u8], access: Access) -> Done {
        let mut file = match open(path, OpenOptions::new().append(true)) {
            Err(fault) if fault.is(Kind::Gone) => create(path, access)?,
            file => file?,
        };
        at(path, file.write_all(data))
    }
    fn overwrite(&self, path: &Path, from: u64, data: &[u8]) -> Done {
        let file = open(path, OpenOptions::new().write(true))?;
        if at(path, file.metadata())?.len() < from + data.len() as u64 {
            return Err(Fault::new(
                Kind::TooBig,
                format!("{} is shorter than that", path.display()),
            ));
        }
        at(path, file.write_all_at(data, from))
    }
    fn flush(&self, path: &Path) -> Done {
        at(path, File::open(path).and_then(|file| file.sync_all()))
    }
    fn flush_disk(&self, path: &Path) -> Done {
        at(
            path,
            File::open(path).and_then(|file| Ok(rustix::fs::syncfs(file)?)),
        )
    }
    fn rename(&self, from: &Path, to: &Path) -> Done {
        at(from, fs::rename(from, to))
    }
    fn link(&self, target: &Path, path: &Path) -> Done {
        at(path, std::os::unix::fs::symlink(target, path))
    }
    fn read_link(&self, path: &Path) -> Done<PathBuf> {
        at(path, fs::read_link(path))
    }
    fn same_file(&self, from: &Path, to: &Path) -> Done {
        at(to, fs::hard_link(from, to))
    }
    fn make_folder(&self, path: &Path, access: Access) -> Done {
        let mode = access.of_folder();
        at(path, DirBuilder::new().mode(mode).create(path))?;
        if mode & 0o077 == 0 && access.owner.is_none() {
            return Ok(());
        }
        let only = flags(OFlags::NOFOLLOW | OFlags::DIRECTORY);
        let folder = at(
            path,
            OpenOptions::new().read(true).custom_flags(only).open(path),
        )?;
        finish_access(path, &folder, mode, access)
    }
    fn remove(&self, path: &Path) -> Done {
        let gone = match self.look(path)? {
            None => return Ok(()),
            Some(look) if look.form == Form::Folder => fs::remove_dir(path),
            Some(_) => fs::remove_file(path),
        };
        at(path, gone)
    }
    fn remove_all(&self, folder: &Path) -> Done {
        match self.look(folder)? {
            Some(look) if look.form == Form::Folder => at(folder, fs::remove_dir_all(folder)),
            _ => self.remove(folder),
        }
    }
    fn room(&self, path: &Path) -> Done<Room> {
        let found = at(path, rustix::fs::statvfs(path).map_err(io::Error::from))?;
        Ok(Room {
            free: found.f_bavail * found.f_frsize,
            whole: found.f_blocks * found.f_frsize,
        })
    }
    fn lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>> {
        let options = || OpenOptions::new().read(true).write(true).clone();
        let file = match open(path, &mut options()) {
            // Two that make it at once: one of them finds it there.
            Err(fault) if fault.is(Kind::Gone) => {
                match options().create_new(true).mode(0o600).open(path) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        open(path, &mut options())?
                    }
                    made => at(path, made)?,
                }
            }
            file => file?,
        };
        match file.try_lock() {
            Ok(()) => Ok(Some(Box::new(OneLock {
                file,
                path: path.to_path_buf(),
            }))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => at(path, Err(e)),
        }
    }
    fn handed_lock(&self, path: &Path) -> Done<Option<Box<dyn Held>>> {
        let number = std::env::var(HANDED)
            .ok()
            .and_then(|text| text.parse::<i32>().ok())
            .filter(|number| *number > 2);
        let Some(number) = number else {
            return Ok(None);
        };
        // The number is looked at by its name in /proc first: it has to be open,
        // and the very file the lock is on.
        let there = fs::metadata(format!("/proc/self/fd/{number}"));
        let (Ok(there), Ok(wanted)) = (there, fs::metadata(path)) else {
            return Ok(None);
        };
        if (there.dev(), there.ino()) != (wanted.dev(), wanted.ino())
            || TAKEN.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(None);
        }
        // SAFETY: the number is open, as was just seen, and nothing else in this
        // program owns it: the program before this one left it open for this
        // alone, and TAKEN has it taken once.
        #[allow(unsafe_code)]
        let file = unsafe { File::from_raw_fd(number) };
        // Not for the programs that this one starts.
        at(
            path,
            rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::CLOEXEC).map_err(io::Error::from),
        )?;
        Ok(Some(Box::new(OneLock {
            file,
            path: path.to_path_buf(),
        })))
    }
}

static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lets the program that this one becomes keep an open file.
pub fn keep_open(held: &dyn Held) -> Done {
    // SAFETY: `held` owns the number, and lives longer than this borrow of it.
    #[allow(unsafe_code)]
    let number = unsafe { std::os::fd::BorrowedFd::borrow_raw(held.number()) };
    Ok(rustix::io::fcntl_setfd(number, rustix::io::FdFlags::empty()).map_err(io::Error::from)?)
}

struct OneLock {
    file: File,
    path: PathBuf,
}

impl Held for OneLock {
    fn note(&self, what: &str) -> Done {
        at(
            &self.path,
            self.file
                .set_len(0)
                .and_then(|()| self.file.write_all_at(what.as_bytes(), 0)),
        )
    }
    fn number(&self) -> i32 {
        self.file.as_raw_fd()
    }
}
