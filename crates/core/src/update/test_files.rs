//! What the tests of the updater share: a release zip made in memory, an installed PenSSH in a
//! temporary folder, and a disk that stops or fails at any operation.

use std::cell::{Cell, RefCell};
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::disk::{Content, Disk, Target, WindowsDisk};
use super::release::{LatestRelease, Release, Version, judge};
use super::verify::{VerifiedZip, verify};
use super::{FILES, UpdatePlaces};

pub const OLD_VERSION: &str = "9.8.0";
pub const NEW_VERSION: &str = "9.8.7";

pub fn old_version() -> Version {
    Version::parse(OLD_VERSION).unwrap()
}

pub fn new_version() -> Version {
    Version::parse(NEW_VERSION).unwrap()
}

/// The content of one of the seven files: "new penssh.exe".
pub fn content(age: &str, name: &str) -> Vec<u8> {
    format!("{age} {name}").into_bytes()
}

pub fn path_in_zip(name: &str) -> String {
    format!("penssh-{NEW_VERSION}-windows-x64/{name}")
}

/// A zip with the given entries, not compressed, so a test can find and change their bytes.
pub fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (path, bytes) in files {
        if path.ends_with('/') {
            writer.add_directory(path.as_str(), options).unwrap();
        } else {
            writer.start_file(path.as_str(), options).unwrap();
            writer.write_all(bytes).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

/// The release that GitHub would describe for this zip.
pub fn release_for(zip: &[u8]) -> Release {
    let digest: String = Sha256::digest(zip)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let name = format!("penssh-{NEW_VERSION}-windows-x64.zip");
    let answer = serde_json::json!({
        "tag_name": format!("v{NEW_VERSION}"),
        "draft": false,
        "prerelease": false,
        "assets": [{
            "name": name,
            "browser_download_url": format!(
                "https://github.com/pencodio/penssh/releases/download/v{NEW_VERSION}/{name}"
            ),
            "size": zip.len(),
            "digest": format!("sha256:{digest}"),
        }],
    });
    match judge(answer.to_string().as_bytes(), old_version()) {
        Ok(LatestRelease::Newer(release)) => release,
        other => panic!("not a release: {other:?}"),
    }
}

/// The new version, with other bytes for some of the files.
pub fn new_zip_with(special: &[(&str, &[u8])]) -> VerifiedZip {
    let files: Vec<(String, Vec<u8>)> = FILES
        .iter()
        .map(|name| {
            let bytes = special
                .iter()
                .find(|(special_name, _)| special_name == name)
                .map_or_else(|| content("new", name), |(_, bytes)| bytes.to_vec());
            (path_in_zip(name), bytes)
        })
        .collect();
    let zip = zip_of(&files);
    verify(&release_for(&zip), zip).unwrap()
}

pub fn new_zip() -> VerifiedZip {
    new_zip_with(&[])
}

/// The old version installed in a temporary folder, with its data in another one.
pub struct Installed {
    root: PathBuf,
    pub places: UpdatePlaces,
}

impl Installed {
    pub fn new() -> Installed {
        let root = std::env::temp_dir().join(format!(
            "penssh-update-files-test-{}",
            crate::profiles::new_id(&[])
        ));
        let app = root.join("app");
        std::fs::create_dir_all(app.join("LICENSES")).unwrap();
        for name in FILES {
            std::fs::write(app.join(name), content("old", name)).unwrap();
        }
        std::fs::write(app.join("notes.txt"), "of the user").unwrap();
        let data = root.join("data");
        Installed {
            places: UpdatePlaces {
                exe: app.join("penssh.exe"),
                pending: data.join("pending.json"),
                check: data.join("check.json"),
                lock: format!(r"Local\penssh-files-test-{}", crate::profiles::new_id(&[])),
            },
            root,
        }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.places.app_dir().join(name)
    }

    /// What a file holds, or None when it is missing.
    pub fn text(&self, name: &str) -> Option<String> {
        let bytes = std::fs::read(self.file(name)).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Asserts that all seven files are of one version.
    pub fn assert_all(&self, age: &str, context: &str) {
        for name in FILES {
            let expected = format!("{age} {name}");
            assert_eq!(self.text(name), Some(expected), "{name}, {context}");
        }
    }

    /// Every file of the app folder that is not one of the seven or the user's.
    pub fn leftovers(&self) -> Vec<String> {
        let mut found = Vec::new();
        for folder in ["", "LICENSES/"] {
            for entry in std::fs::read_dir(self.file(folder)).unwrap() {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                let name = format!("{folder}{name}");
                let expected = ["LICENSES", "notes.txt"].contains(&name.as_str());
                if !expected && !FILES.contains(&name.as_str()) {
                    found.push(name);
                }
            }
        }
        found
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// One operation on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Write(PathBuf),
    Rename(PathBuf, PathBuf),
    Remove(PathBuf),
}

impl Operation {
    /// Whether it renames a file to a name, both given by the end of their paths.
    pub fn renames(&self, from: &str, to: &str) -> bool {
        matches!(self, Operation::Rename(source, target)
            if source.ends_with(from) && target.ends_with(to))
    }
}

/// What [`Stoppable`] throws in place of the operation at which the PC goes off.
struct PowerLoss;

/// The real disk, which can go off before an operation or refuse it.
pub struct Stoppable<'a> {
    goes_off_before: Option<usize>,
    refuses: &'a dyn Fn(&Operation) -> bool,
    count: Cell<usize>,
    pub operations: RefCell<Vec<Operation>>,
}

impl<'a> Stoppable<'a> {
    /// A disk that goes off before the operation with this number, counted from 0.
    pub fn goes_off_before(number: usize) -> Stoppable<'static> {
        Stoppable {
            goes_off_before: Some(number),
            refuses: &|_| false,
            count: Cell::new(0),
            operations: RefCell::default(),
        }
    }

    /// A disk that refuses some operations as if the file were open in another program.
    pub fn refusing(refuses: &'a dyn Fn(&Operation) -> bool) -> Stoppable<'a> {
        Stoppable {
            goes_off_before: None,
            refuses,
            count: Cell::new(0),
            operations: RefCell::default(),
        }
    }

    /// The same disk, but also refusing some operations.
    pub fn and_refusing(self, refuses: &'a dyn Fn(&Operation) -> bool) -> Stoppable<'a> {
        Stoppable { refuses, ..self }
    }

    /// Runs something on this disk.
    ///
    /// @return its result, or None when the disk went off.
    pub fn run<T>(&self, action: impl FnOnce(&dyn Disk) -> T) -> Option<T> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self)));
        match result {
            Ok(value) => Some(value),
            Err(payload) if payload.is::<PowerLoss>() => None,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    fn before(&self, operation: Operation) -> io::Result<()> {
        let number = self.count.get();
        if self.goes_off_before == Some(number) {
            std::panic::resume_unwind(Box::new(PowerLoss));
        }
        self.count.set(number + 1);
        let refused = (self.refuses)(&operation);
        self.operations.borrow_mut().push(operation);
        if refused {
            return Err(io::Error::from_raw_os_error(32));
        }
        Ok(())
    }
}

impl Disk for Stoppable<'_> {
    fn write(&self, path: &Path, content: &mut Content<'_>) -> io::Result<()> {
        self.before(Operation::Write(path.to_path_buf()))?;
        WindowsDisk.write(path, content)
    }

    fn rename(&self, from: &Path, to: &Path, target: Target) -> io::Result<()> {
        self.before(Operation::Rename(from.to_path_buf(), to.to_path_buf()))?;
        WindowsDisk.rename(from, to, target)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        self.before(Operation::Remove(path.to_path_buf()))?;
        WindowsDisk.remove(path)
    }

    fn wait(&self) {}
}
