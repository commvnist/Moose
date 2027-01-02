//! The server's image out of a release.

use super::{Release, Releases};
use crate::{
    fault::{Done, Fault, Kind},
    machine::{Access, Errand, Image},
    state::Version,
};
use std::path::Path;

/// The image among a release's files.
pub const FILE: &str = "moose-image-linux-amd64.tar.gz";
/// Names that only this machine gives, so no registry has one.
const NAME: &str = "moose-release:";
/// Where Docker keeps images besides its own folder, where it does.
const CONTAINERD: &str = "/var/lib/containerd";
/// What the disk must have left.
const SPARE: u64 = 1 << 30;

/// What Docker calls the image of a release.
pub fn image_name(version: Version) -> String {
    format!("{NAME}{version}")
}

impl Releases<'_> {
    /// Has Docker hold the release's image, and gives its name. It is on the
    /// disk after this.
    pub fn image(&self, release: &Release) -> Done<String> {
        let docker = &self.machine.docker;
        let name = image_name(release.version());
        let mut other_names = Vec::new();
        if let Some(image) = docker.image(&name)? {
            if self.is_whole(&name, release.version())? {
                // It may be from a run that was cut off right after it came.
                self.flush_images()?;
                return Ok(name);
            }
            self.let_go(&image)?;
            other_names = image.names;
            other_names.retain(|other| *other != name);
        }
        self.load_image(release, &name)?;
        for other in other_names {
            docker.name_image(&name, &other)?;
        }
        Ok(name)
    }

    /// Docker says it has an image before all of it is on the disk. After a
    /// power cut soon after that it holds one whose programs are empty, and
    /// takes it for whole for ever. So it is asked which version it is.
    fn is_whole(&self, name: &str, version: Version) -> Done<bool> {
        let errand = Errand {
            image: name,
            args: &["version"],
            ..Errand::default()
        };
        match self.machine.docker.run(&errand, 1_000) {
            Ok(said) => Ok(said.trim() == format!("moosed {version}")),
            Err(fault) if matches!(fault.kind, Kind::Stopped | Kind::Away | Kind::Full) => {
                Err(fault)
            }
            Err(_) => Ok(false),
        }
    }

    /// Has the disk hold what Docker holds.
    pub fn flush_images(&self) -> Done {
        let files = &self.machine.files;
        files.flush_disk(&self.machine.docker.about()?.folder)?;
        if files.look(Path::new(CONTAINERD))?.is_some() {
            files.flush_disk(Path::new(CONTAINERD))?;
        }
        Ok(())
    }

    /// As long as Docker has a container of a broken image, one that never ran
    /// too, it takes the same broken files again.
    fn let_go(&self, image: &Image) -> Done {
        let docker = &self.machine.docker;
        let parts = docker.parts()?;
        let ended: Vec<&str> = parts
            .iter()
            .filter(|part| part.image_id == image.id && !part.running)
            .map(|part| part.id.as_str())
            .collect();
        if !ended.is_empty() {
            docker.remove(&ended)?;
        }
        image
            .names
            .iter()
            .try_for_each(|name| docker.remove_image(name))
    }

    fn load_image(&self, release: &Release, name: &str) -> Done {
        let (machine, version) = (self.machine, release.version());
        let (docker, files) = (&machine.docker, &machine.files);
        let folder = docker.about()?.folder;
        // The file, and what Docker makes of it: unpacked it's a few times that.
        let needs = release.size(FILE).saturating_mul(8);
        for place in [&machine.places.home, &folder] {
            let free = files.room(place)?.free;
            if free < needs.saturating_add(SPARE) {
                return Err(Fault::new(
                    Kind::Full,
                    format!(
                        "The disk is nearly full: the new version needs {} MB while it's put in place and must leave 1 GB free, and {} has {} MB",
                        needs / 1_000_000,
                        place.display(),
                        free / 1_000_000
                    ),
                ));
            }
        }
        let next = machine.places.next();
        machine.ensure_folder(&next, Access::SECRET)?;
        let file = next.join(FILE);
        files.remove(&file)?;
        let loaded = self
            .save(release, FILE, &file)
            .and_then(|()| docker.load(&file));
        files.remove_all(&next)?;
        loaded?;
        self.flush_images()?;
        if docker.image(name)?.is_none() || !self.is_whole(name, version)? {
            return Err(Fault::damaged(format!(
                "The release's image isn't called {name} or isn't {version}, so it wasn't used"
            )));
        }
        Ok(())
    }

    /// Lets go of the images of all releases but these. What a set needs has a
    /// name of its own too, and stays by that.
    pub fn drop_images(&self, keep: &[Version]) -> Done {
        let keep: Vec<String> = keep.iter().map(|version| image_name(*version)).collect();
        let docker = &self.machine.docker;
        for name in docker.images()?.into_iter().flat_map(|image| image.names) {
            if !name.starts_with(NAME) || keep.contains(&name) {
                continue;
            }
            match docker.remove_image(&name) {
                // A container still uses it: the next time, then.
                Err(fault) if fault.is(Kind::Failed) => {}
                removed => removed?,
            }
        }
        Ok(())
    }
}
