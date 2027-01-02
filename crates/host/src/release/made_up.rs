//! Releases for tests, signed with a key of theirs, and the page they are on.
//! In tests, and only there, [`trust`] is what a new [`super::Releases`] goes by.

use super::{NOTICE, RELEASES, SUMS, history, image, program, signature};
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
pub fn second_key() -> SigningKey {
    SigningKey::from_bytes(&[9; 32])
}
pub fn trust() -> signature::Trust {
    signature::Trust {
        keys: signature::Keys::of(vec![key().verifying_key()]),
        needed: 1,
    }
}
/// As [`trust`] is once a second key is needed.
pub fn trust_in_both() -> signature::Trust {
    signature::Trust {
        keys: signature::Keys::of(vec![key().verifying_key(), second_key().verifying_key()]),
        needed: 2,
    }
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
    /// Who signs it too.
    pub second: Option<SigningKey>,
    /// Its list of the releases before it. None: it is as old as having none.
    pub list: Option<String>,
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
            second: None,
            list: Some(history::BEGIN.into()),
        }
    }
    /// The same as the one after `before`, whose line its list ends with.
    pub fn after(mut self, before: &MadeUpRelease) -> MadeUpRelease {
        self.list = Some(before.list_with_it());
        self
    }
    /// The list that the next one brings.
    pub fn list_with_it(&self) -> String {
        let list = self.list.clone().unwrap_or(history::BEGIN.into());
        let read = history::lines(list.as_bytes()).unwrap();
        let sums = Sum::of(&self.all()[SUMS]).sha256;
        format!(
            "{list}{} {} 2027-01-02 {sums} {}\n",
            read.number() + 1,
            self.version,
            read.last()
        )
    }
    pub fn saying(mut self, line: &str) -> MadeUpRelease {
        self.says.push(line.into());
        self
    }

    /// Every file of it, the signed ones too.
    pub fn all(&self) -> BTreeMap<String, Vec<u8>> {
        let mut all = self.files.clone();
        let mut log = None;
        if let Some(list) = &self.list {
            let read = history::lines(list.as_bytes()).unwrap();
            log = Some(format!("log {} {}", read.number(), read.last()));
            all.insert(history::LIST.into(), list.clone().into_bytes());
        }
        let sizes: Vec<String> = all
            .iter()
            .map(|(name, data)| format!("size {} {name}", data.len()))
            .collect();
        let lines: Vec<String> = [format!("Moose v{}", self.version)]
            .into_iter()
            .chain(self.says.iter().cloned())
            .chain(log)
            .chain(sizes)
            .collect();
        all.insert(NOTICE.into(), (lines.join("\n") + "\n").into_bytes());
        let sums: String = all
            .iter()
            .map(|(name, data)| format!("{}  {name}\n", Sum::of(data).sha256))
            .collect();
        all.insert(signature::FILES[0].into(), sign(&self.key, sums.as_bytes()));
        if let Some(second) = &self.second {
            all.insert(signature::FILES[1].into(), sign(second, sums.as_bytes()));
        }
        all.insert(SUMS.into(), sums.into_bytes());
        all
    }

    /// Its files as pages. The page says of a signature it lacks that it isn't
    /// there.
    fn pages(&self) -> BTreeMap<String, Page> {
        let gone = signature::FILES.map(|name| (name.to_string(), not_there()));
        let all = self.all().into_iter();
        gone.into_iter()
            .chain(all.map(|(name, data)| (name, Page::of(&data))))
            .collect()
    }
    /// Puts it on Moose's page under its version.
    pub fn publish(&self, world: &mut World) {
        for (name, page) in self.pages() {
            world.pages.insert(address(self.version, &name), page);
        }
    }
    /// The same, and as the newest.
    pub fn publish_newest(&self, world: &mut World) {
        self.publish(world);
        for (name, page) in self.pages() {
            world.pages.insert(newest_address(&name), page);
        }
    }
    /// Takes it from under its version again: the page says that it isn't there.
    pub fn withdraw(&self, world: &mut World) {
        for name in self.all().keys() {
            world.pages.insert(address(self.version, name), not_there());
        }
    }
}

fn not_there() -> Page {
    Page {
        code: 404,
        ..Page::default()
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
