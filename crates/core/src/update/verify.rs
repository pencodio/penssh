//! Checking a downloaded zip before anything of it is used (docs/spec.md, Milestone 19, "Download
//! and verify"): its size, its SHA-256, then the seven files PenSSH needs from it.

use std::io::{self, Cursor, Read, Write};

use sha2::{Digest, Sha256};
use thiserror::Error;
use zip::ZipArchive;

use super::FILES;
use super::release::{Release, Version, package_name};
use crate::errors::io_reason;

/// The most bytes the seven files may unpack to, together.
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;

/// Why a download was not installed. The text is the one of the Updates dialog (screen 1.12e).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VerifyError {
    #[error("The download was cut off.")]
    CutOff,
    #[error("The download is larger than GitHub says.")]
    TooLarge,
    #[error(
        "The download does not match the SHA-256 that GitHub gives for it, so it was thrown away."
    )]
    WrongSha256,
    #[error("The zip has no {0}.")]
    Missing(&'static str),
    /// Holds the reason, with a small first letter and no full stop.
    #[error("The zip cannot be read: {0}.")]
    Unreadable(String),
    #[error("The zip unpacks to too much data.")]
    TooMuchData,
}

/// A zip that passed every check. Only [`verify`] makes one.
#[derive(Clone)]
pub struct VerifiedZip {
    version: Version,
    bytes: Vec<u8>,
}

impl VerifiedZip {
    /// The version the zip holds.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Unpacks one of the seven files.
    ///
    /// @param name one of [`FILES`].
    /// @param to where its bytes go.
    /// @return the error of the zip or of the writer.
    pub(super) fn unpack(&self, name: &str, to: &mut dyn Write) -> io::Result<()> {
        let mut archive = ZipArchive::new(Cursor::new(self.bytes.as_slice()))?;
        unpack_limited(&mut archive, self.version, name, MAX_UNPACKED, to)?;
        Ok(())
    }
}

/// Checks a download against its release. Nothing in the zip is read before its SHA-256 matches.
///
/// @param release the release it was downloaded for.
/// @param zip the bytes.
/// @return the checked zip, or what is wrong with it.
pub fn verify(release: &Release, zip: Vec<u8>) -> Result<VerifiedZip, VerifyError> {
    let size = u64::try_from(zip.len()).unwrap_or(u64::MAX);
    if size < release.size() {
        return Err(VerifyError::CutOff);
    }
    if size > release.size() {
        return Err(VerifyError::TooLarge);
    }
    if Sha256::digest(&zip).as_slice() != release.sha256() {
        return Err(VerifyError::WrongSha256);
    }
    check_files(&zip, release.version(), MAX_UNPACKED)?;
    Ok(VerifiedZip {
        version: release.version(),
        bytes: zip,
    })
}

/// Checks that the zip has each of the seven files once and that each can be read to its end.
///
/// @param zip the bytes.
/// @param version the version in the name of the top folder.
/// @param limit the most bytes the seven may unpack to, together.
/// @return what is wrong.
fn check_files(zip: &[u8], version: Version, limit: u64) -> Result<(), VerifyError> {
    let mut archive = ZipArchive::new(Cursor::new(zip)).map_err(unreadable)?;
    // `ZipArchive` keeps only one of two entries with the same name; this refuses such a zip.
    archive.validate_header_consistency().map_err(unreadable)?;
    for name in FILES {
        let path = path_in_zip(version, name);
        if archive.index_for_name_raw(path.as_bytes()).is_none() {
            return Err(VerifyError::Missing(name));
        }
    }
    let mut left = limit;
    for name in FILES {
        let unpacked = unpack_limited(&mut archive, version, name, left, &mut io::sink())
            .map_err(|error| VerifyError::Unreadable(io_reason(&error)))?;
        left = left.checked_sub(unpacked).ok_or(VerifyError::TooMuchData)?;
    }
    Ok(())
}

/// Unpacks one file, at most one byte more than the limit. Reading to the end checks its CRC.
///
/// @param archive the zip.
/// @param version the version in the name of the top folder.
/// @param name one of [`FILES`].
/// @param limit the most bytes it may have.
/// @param to where its bytes go.
/// @return the bytes unpacked; more than the limit when the file is larger.
fn unpack_limited(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    version: Version,
    name: &str,
    limit: u64,
    to: &mut dyn Write,
) -> io::Result<u64> {
    let index = archive
        .index_for_name_raw(path_in_zip(version, name).as_bytes())
        .ok_or(io::ErrorKind::NotFound)?;
    let entry = archive.by_index(index)?;
    if !entry.is_file() {
        return Err(io::Error::other(format!("{name} is not a file")));
    }
    let size = entry.size();
    let unpacked = io::copy(&mut entry.take(limit.saturating_add(1)), to)?;
    if unpacked <= limit && unpacked != size {
        return Err(io::Error::other(format!("the size of {name} is wrong")));
    }
    Ok(unpacked)
}

/// The path of one of the seven files in the zip.
///
/// @param version the version in the name of the top folder.
/// @param name one of [`FILES`].
/// @return "penssh-0.7.0-windows-x64/penssh.exe".
fn path_in_zip(version: Version, name: &str) -> String {
    format!("{}/{name}", package_name(version))
}

/// Turns an error of the zip library into the dialog's.
fn unreadable(error: zip::result::ZipError) -> VerifyError {
    VerifyError::Unreadable(io_reason(&error.into()))
}

#[cfg(test)]
mod tests {
    use super::{VerifyError, check_files, verify};
    use crate::update::FILES;
    use crate::update::release::Version;
    use crate::update::test_files::{self, NEW_VERSION, content, new_version, release_for};

    /// Checks a zip with a release that fits it.
    fn verify_zip(zip: &[u8]) -> Result<(), VerifyError> {
        verify(&release_for(zip), zip.to_vec()).map(|_| ())
    }

    /// The seven files, as [`test_files::zip_of`] takes them.
    fn seven() -> Vec<(String, Vec<u8>)> {
        FILES
            .iter()
            .map(|name| (test_files::path_in_zip(name), content("new", name)))
            .collect()
    }

    /// Replaces bytes of the zip, each time they occur, by others of the same length.
    fn patch(zip: &mut [u8], from: &[u8], to: &[u8]) -> usize {
        assert_eq!(from.len(), to.len());
        let mut found = 0;
        for start in 0..=zip.len() - from.len() {
            if zip[start..].starts_with(from) {
                zip[start..start + from.len()].copy_from_slice(to);
                found += 1;
            }
        }
        found
    }

    #[test]
    fn a_good_zip_gives_its_seven_files() {
        let zip = test_files::zip_of(&seven());
        let verified = verify(&release_for(&zip), zip).unwrap();
        assert_eq!(verified.version().to_string(), NEW_VERSION);
        for name in FILES {
            let mut unpacked = Vec::new();
            verified.unpack(name, &mut unpacked).unwrap();
            assert_eq!(unpacked, content("new", name), "{name}");
        }
    }

    #[test]
    fn a_download_of_another_size_is_refused() {
        let zip = test_files::zip_of(&seven());
        let release = release_for(&zip);
        let shorter = zip[..zip.len() - 1].to_vec();
        assert_eq!(verify(&release, shorter).err(), Some(VerifyError::CutOff));
        let mut longer = zip;
        longer.push(0);
        assert_eq!(verify(&release, longer).err(), Some(VerifyError::TooLarge));
    }

    #[test]
    fn a_wrong_sha256_is_found_before_the_zip_is_read() {
        let release = release_for(&test_files::zip_of(&seven()));
        let size = usize::try_from(release.size()).unwrap();
        let not_a_zip = vec![0_u8; size];
        assert_eq!(
            verify(&release, not_a_zip).err(),
            Some(VerifyError::WrongSha256)
        );
    }

    #[test]
    fn each_of_the_seven_files_must_be_there() {
        for (index, name) in FILES.iter().enumerate() {
            let mut files = seven();
            files.remove(index);
            assert_eq!(
                verify_zip(&test_files::zip_of(&files)),
                Err(VerifyError::Missing(name))
            );
        }
        assert_eq!(
            VerifyError::Missing("LICENSE").to_string(),
            "The zip has no LICENSE."
        );
    }

    #[test]
    fn a_file_outside_the_top_folder_does_not_count() {
        for path in [
            "penssh.exe",
            "penssh-9.8.6-windows-x64/penssh.exe",
            "penssh-9.8.7-windows-x64\\penssh.exe",
            "penssh-9.8.7-windows-x64/bin/../penssh.exe",
            "penssh-9.8.7-windows-x64/PENSSH.EXE",
        ] {
            let mut files = seven();
            files.pop();
            files.push((path.to_owned(), b"evil".to_vec()));
            assert_eq!(
                verify_zip(&test_files::zip_of(&files)),
                Err(VerifyError::Missing("penssh.exe")),
                "{path}"
            );
        }
    }

    #[test]
    fn two_files_with_the_same_name_are_refused() {
        let mut files = seven();
        files.push((test_files::path_in_zip("LICENSX"), b"other".to_vec()));
        let mut zip = test_files::zip_of(&files);
        assert_eq!(patch(&mut zip, b"/LICENSX", b"/LICENSE"), 2);
        let error = verify_zip(&zip).unwrap_err().to_string();
        assert!(error.contains("duplicate file names"), "{error}");
    }

    #[test]
    fn a_folder_with_the_name_of_a_file_is_refused() {
        let mut files = seven();
        files.pop();
        files.push((test_files::path_in_zip("penssh.exe/"), Vec::new()));
        assert_eq!(
            verify_zip(&test_files::zip_of(&files)),
            Err(VerifyError::Missing("penssh.exe"))
        );
    }

    #[test]
    fn other_entries_and_their_names_are_ignored() {
        let mut files = seven();
        for path in ["../evil.exe", "C:/evil.exe", "/evil", "readme.txt"] {
            files.push((path.to_owned(), b"evil".to_vec()));
        }
        assert_eq!(verify_zip(&test_files::zip_of(&files)), Ok(()));
    }

    #[test]
    fn a_damaged_file_or_a_zip_that_is_none_is_refused() {
        let mut damaged = test_files::zip_of(&seven());
        assert_eq!(patch(&mut damaged, b"new penssh.exe", b"NEW penssh.exe"), 1);
        for zip in [damaged.as_slice(), b"not a zip", b"PK\x05\x06"] {
            let error = verify_zip(zip).unwrap_err();
            assert!(matches!(error, VerifyError::Unreadable(_)), "{error}");
            assert!(!error.to_string().ends_with(".."), "{error}");
        }
    }

    #[test]
    fn an_unpacked_size_that_lies_is_refused() {
        let size = u32::try_from(content("new", "penssh.exe").len()).unwrap();
        for lie in [size - 1, size + 1, 1, u32::MAX - 1] {
            let mut zip = test_files::zip_of(&seven());
            let entry = zip
                .windows(4)
                .enumerate()
                .filter(|(_, bytes)| *bytes == b"PK\x01\x02")
                .map(|(start, _)| start)
                .next_back()
                .unwrap();
            // The unpacked size is at byte 24 of an entry of the central directory.
            zip[entry + 24..entry + 28].copy_from_slice(&lie.to_le_bytes());
            let error = verify_zip(&zip).unwrap_err();
            assert!(
                matches!(error, VerifyError::Unreadable(_)),
                "{lie}: {error}"
            );
        }
    }

    #[test]
    fn unpacking_stops_at_the_limit_for_all_seven_together() {
        let zip = test_files::zip_of(&seven());
        let total: usize = FILES.iter().map(|name| content("new", name).len()).sum();
        let total = u64::try_from(total).unwrap();
        let version: Version = new_version();
        assert_eq!(check_files(&zip, version, total), Ok(()));
        assert_eq!(
            check_files(&zip, version, total - 1),
            Err(VerifyError::TooMuchData)
        );
        assert_eq!(check_files(&zip, version, 3), Err(VerifyError::TooMuchData));
    }
}
