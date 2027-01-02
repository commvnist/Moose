//! Releases for tests, signed with a key of theirs, and the page they are on.
//! In tests, and only there, [`super::signature::trusted`] is that key.

use super::{NOTICE, RELEASES, SUMS, image, program, signature};
use crate::{
    machine::made_up::{Page, World, docker::Dockers},
    pipe::Sum,
    state::Version,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use std::collections::BTreeMap;

/// No secret: whoever reads this has it.
pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// A signature's file, as ssh-keygen writes it.
pub fn sign(key: &SigningKey, message: &[u8]) -> Vec<u8> {
    let data = signature::write_data(&signature::Signature {
        key: key.verifying_key().to_bytes(),
        signature: key.sign(&signature::signed(message)).to_bytes(),
    });
    let text = STANDARD.encode(data);
    let lines: Vec<&str> = (0..text.len())
        .step_by(70)
        .map(|at| &text[at..text.len().min(at + 70)])
        .collect();
    format!(
        "-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n",
        lines.join("\n")
    )
    .into_bytes()
}

/// A tar as the made-up machine takes it.
pub fn tar(files: &[(&str, &str)]) -> Vec<u8> {
    let files: String = files
        .iter()
        .map(|(name, text)| format!("{name}\n{}\n{text}", text.len()))
        .collect();
    format!("made-up tar\n{files}end\n").into_bytes()
}

#[derive(Clone)]
pub struct MadeUpRelease {
    pub version: Version,
    /// More lines for RELEASE, such as "urgent yes".
    pub says: Vec<String>,
    /// All but SHA256SUMS, its signature and RELEASE.
    pub files: BTreeMap<String, Vec<u8>>,
    pub key: SigningKey,
}

impl MadeUpRelease {
    /// With all a server needs. Its image is `id-<version>`.
    pub fn new(version: Version) -> MadeUpRelease {
        let image = Dockers::image_file(&format!("id-{version}"), &super::image_name(version));
        let age = tar(&[
            ("age", &format!("age of {version}")),
            ("age-keygen", &format!("age-keygen of {version}")),
            ("LICENSE", "free"),
        ]);
        let files = [
            (
                program::PROGRAM,
                format!("moose-host {version}").into_bytes(),
            ),
            (program::AGE, age),
            (image::FILE, image),
            (
                "compose.yaml",
                format!("# {version}\nservices:\n").into_bytes(),
            ),
        ];
        MadeUpRelease {
            version,
            says: vec!["date 2027-01-02".into()],
            files: files
                .into_iter()
                .map(|(name, data)| (name.to_string(), data))
                .collect(),
            key: key(),
        }
    }
    pub fn saying(mut self, line: &str) -> MadeUpRelease {
        self.says.push(line.into());
        self
    }

    /// Every file of it, the signed ones too.
    pub fn all(&self) -> BTreeMap<String, Vec<u8>> {
        let mut all = self.files.clone();
        let sizes = self
            .files
            .iter()
            .map(|(name, data)| format!("size {} {name}", data.len()));
        let lines: Vec<String> = [format!("Moose v{}", self.version)]
            .into_iter()
            .chain(self.says.iter().cloned())
            .chain(sizes)
            .collect();
        all.insert(NOTICE.into(), (lines.join("\n") + "\n").into_bytes());
        let sums: String = all
            .iter()
            .map(|(name, data)| format!("{}  {name}\n", Sum::of(data).sha256))
            .collect();
        all.insert(signature::FILES[0].into(), sign(&self.key, sums.as_bytes()));
        all.insert(SUMS.into(), sums.into_bytes());
        all
    }

    /// Puts it on Moose's page under its version.
    pub fn publish(&self, world: &mut World) {
        for (name, data) in self.all() {
            world
                .pages
                .insert(address(self.version, &name), Page::of(&data));
        }
    }
    /// The same, and as the newest.
    pub fn publish_newest(&self, world: &mut World) {
        for (name, data) in self.all() {
            world.pages.insert(newest_address(&name), Page::of(&data));
            world
                .pages
                .insert(address(self.version, &name), Page::of(&data));
        }
    }
    /// Takes it from under its version again: the page says that it isn't there.
    pub fn withdraw(&self, world: &mut World) {
        for name in self.all().keys() {
            let gone = Page {
                code: 404,
                ..Page::default()
            };
            world.pages.insert(address(self.version, name), gone);
        }
    }
}

/// Where a file of a release is on Moose's page.
pub fn address(version: Version, name: &str) -> String {
    format!("{RELEASES}/download/v{version}/{name}")
}
pub fn newest_address(name: &str) -> String {
    format!("{RELEASES}/latest/download/{name}")
}

/// Has the server's image say that it is this version.
pub fn image_says(world: &mut World, version: Version) {
    let said = format!("moosed {version}\n");
    world
        .docker
        .answers
        .push(std::sync::Arc::new(move |args, _| {
            (args == ["version"]).then(|| Ok(said.clone()))
        }));
}
