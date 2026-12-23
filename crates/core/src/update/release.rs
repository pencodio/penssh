//! GitHub's answer about the latest release: reading it, comparing versions and deciding whether
//! PenSSH may install it (docs/spec.md, Milestone 19, "The check").

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::http::HttpError;

/// Where the zips of the releases are.
const DOWNLOAD_ROOT: &str = "https://github.com/pencodio/penssh/releases/download";

/// The largest zip PenSSH downloads.
pub const MAX_ZIP_SIZE: u64 = 64 * 1024 * 1024;

/// The reason when GitHub gives no digest, or one of another algorithm.
const NO_SHA256: &str = "GitHub gives no SHA-256 for its zip";

/// A version of three plain numbers: 0.6.1. Compared number by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    // The derived order compares the fields from top to bottom.
    major: u32,
    minor: u32,
    patch: u32,
}

impl Version {
    /// Reads "0.6.1". Signs, spaces, leading zeros and anything after the third number are
    /// refused, so a version always prints as it was read.
    ///
    /// @param text the version.
    /// @return the version, or None when it is not three plain numbers.
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.');
        let version = Version {
            major: plain_number(parts.next()?)?,
            minor: plain_number(parts.next()?)?,
            patch: plain_number(parts.next()?)?,
        };
        parts.next().is_none().then_some(version)
    }

    /// The version of this build.
    ///
    /// @return the version, or None when the build has another kind of version (0.7.0-beta).
    pub fn own() -> Option<Version> {
        Version::parse(crate::VERSION)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Version, String> {
        Version::parse(&text).ok_or_else(|| format!("{text} is not a version"))
    }
}

impl From<Version> for String {
    fn from(version: Version) -> String {
        version.to_string()
    }
}

/// Reads one number of a version.
///
/// @param text the digits.
/// @return the number, or None for anything else than digits without a leading zero.
fn plain_number(text: &str) -> Option<u32> {
    let digits_only = text.bytes().all(|byte| byte.is_ascii_digit());
    let leading_zero = text.len() > 1 && text.starts_with('0');
    if !digits_only || leading_zero {
        return None;
    }
    text.parse().ok()
}

/// A newer release that passed every rule. Only [`judge`] makes one, so the download address is
/// always the expected one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    version: Version,
    zip_url: String,
    size: u64,
    sha256: [u8; 32],
}

impl Release {
    /// The version of the release, higher than the running one.
    pub fn version(&self) -> Version {
        self.version
    }

    /// The address of the zip on github.com.
    pub fn zip_url(&self) -> &str {
        &self.zip_url
    }

    /// The size of the zip in bytes: 1 to [`MAX_ZIP_SIZE`].
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The SHA-256 that GitHub gives for the zip.
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
}

/// What a good check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestRelease {
    /// The latest release is this version or a lower one.
    NothingNewer,
    /// A higher version that PenSSH may install.
    Newer(Release),
}

/// Why a check gave no usable answer. The text is the one of the Updates dialog (screen 1.12e).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CheckError {
    /// HTTP 403 or 429.
    #[error("GitHub limits how often this internet address may ask. Try again in an hour.")]
    RateLimited,
    /// Not the JSON PenSSH expects, over 1 MiB, or a tag that is not a version.
    #[error("GitHub's answer could not be read.")]
    Unreadable,
    /// A newer release that breaks a rule; the dialog offers its page.
    #[error("PenSSH {version} is out, but it cannot be installed from here: {reason}.")]
    CannotInstall { version: Version, reason: String },
    /// No connection, another HTTP status, or cancelled.
    #[error(transparent)]
    Http(HttpError),
}

impl From<HttpError> for CheckError {
    fn from(error: HttpError) -> CheckError {
        match error {
            HttpError::Status(403 | 429) => CheckError::RateLimited,
            HttpError::TooLarge => CheckError::Unreadable,
            other => CheckError::Http(other),
        }
    }
}

/// The parts of GitHub's answer that PenSSH reads.
#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

/// One file of the release.
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

/// The name of a release's zip without `.zip`, which is also its top folder.
///
/// @param version the version.
/// @return "penssh-0.7.0-windows-x64".
pub(super) fn package_name(version: Version) -> String {
    format!("penssh-{version}-windows-x64")
}

/// Decides what GitHub's answer means for the running version.
///
/// @param answer the body of GitHub's answer.
/// @param own the running version.
/// @return the newer release or that there is none, or why the answer cannot be used.
pub fn judge(answer: &[u8], own: Version) -> Result<LatestRelease, CheckError> {
    let answer: Answer = serde_json::from_slice(answer).map_err(|_| CheckError::Unreadable)?;
    let version = answer
        .tag_name
        .strip_prefix('v')
        .and_then(Version::parse)
        .ok_or(CheckError::Unreadable)?;
    if version <= own {
        return Ok(LatestRelease::NothingNewer);
    }
    installable(&answer, version)
        .map(LatestRelease::Newer)
        .map_err(|reason| CheckError::CannotInstall { version, reason })
}

/// Checks the rules for a release that PenSSH may install.
///
/// @param answer GitHub's answer.
/// @param version the version of its tag.
/// @return the release, or the reason for "it cannot be installed from here: <reason>."
fn installable(answer: &Answer, version: Version) -> Result<Release, String> {
    if answer.draft {
        return Err("it is a draft".to_owned());
    }
    if answer.prerelease {
        return Err("it is a pre-release".to_owned());
    }
    let name = format!("{}.zip", package_name(version));
    let mut zips = answer.assets.iter().filter(|asset| asset.name == name);
    let zip = zips
        .next()
        .ok_or_else(|| format!("its release has no {name}"))?;
    if zips.next().is_some() {
        return Err(format!("its release has more than one {name}"));
    }
    let zip_url = format!("{DOWNLOAD_ROOT}/v{version}/{name}");
    if zip.browser_download_url != zip_url {
        return Err("its zip is at an unexpected address".to_owned());
    }
    if zip.size == 0 {
        return Err("its zip is empty".to_owned());
    }
    if zip.size > MAX_ZIP_SIZE {
        return Err("its zip is larger than 64 MiB".to_owned());
    }
    let digest = zip.digest.as_deref().ok_or(NO_SHA256)?;
    let hex = digest.strip_prefix("sha256:").ok_or(NO_SHA256)?;
    let sha256 =
        read_sha256(hex).ok_or("the SHA-256 that GitHub gives for its zip cannot be read")?;
    Ok(Release {
        version,
        zip_url,
        size: zip.size,
        sha256,
    })
}

/// Reads the 64 hex digits of a SHA-256.
///
/// @param hex the digits.
/// @return the 32 bytes, or None when it is anything else.
fn read_sha256(hex: &str) -> Option<[u8; 32]> {
    let mut sha256 = [0_u8; 32];
    if hex.len() != sha256.len() * 2 {
        return None;
    }
    let (pairs, _) = hex.as_bytes().as_chunks::<2>();
    for (byte, [high, low]) in sha256.iter_mut().zip(pairs) {
        *byte = hex_digit(*high)? * 16 + hex_digit(*low)?;
    }
    Some(sha256)
}

/// Reads one hex digit.
///
/// @param digit the ASCII character.
/// @return 0 to 15, or None.
fn hex_digit(digit: u8) -> Option<u8> {
    let value = char::from(digit).to_digit(16)?;
    u8::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::{CheckError, LatestRelease, MAX_ZIP_SIZE, Release, Version, judge};
    use crate::update::http::HttpError;
    use serde_json::{Value, json};

    /// GitHub's answer of 2026-12-23, word for word.
    const REAL_ANSWER: &str = include_str!("github-latest.json");

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// A good answer about 0.10.0, to be broken by a test.
    fn good_answer() -> Value {
        json!({
            "tag_name": "v0.10.0",
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": "penssh-0.10.0-windows-x64.zip",
                "browser_download_url": "https://github.com/pencodio/penssh/releases/download/v0.10.0/penssh-0.10.0-windows-x64.zip",
                "size": 1000,
                "digest": format!("sha256:{}", "0a".repeat(32)),
            }],
        })
    }

    fn judge_value(answer: &Value, own: &str) -> Result<LatestRelease, CheckError> {
        judge(answer.to_string().as_bytes(), version(own))
    }

    fn newer(answer: &Value) -> Release {
        match judge_value(answer, "0.9.0") {
            Ok(LatestRelease::Newer(release)) => release,
            other => panic!("not a newer release: {other:?}"),
        }
    }

    /// The reason why the answer, changed by the test, cannot be installed.
    fn refusal(change: impl FnOnce(&mut Value)) -> String {
        let mut answer = good_answer();
        change(&mut answer);
        match judge_value(&answer, "0.9.0") {
            Err(CheckError::CannotInstall { version, reason }) => {
                assert_eq!(version.to_string(), "0.10.0");
                reason
            }
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert!(version("0.10.0") > version("0.9.0"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert!(version("0.6.2") > version("0.6.1"));
        assert_eq!(version("0.6.1"), version("0.6.1"));
        assert_eq!(version("0.10.0").to_string(), "0.10.0");
    }

    #[test]
    fn only_three_plain_numbers_are_a_version() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "v1.2.3",
            "1..3",
            "1.2.",
            "+1.2.3",
            "-1.2.3",
            " 1.2.3",
            "01.2.3",
            "1.2.4294967296",
            "1.2.\u{0663}",
            "1.2.3/../../evil",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn this_build_has_a_version_that_can_be_compared() {
        assert_eq!(Version::own().unwrap().to_string(), crate::VERSION);
    }

    #[test]
    fn the_real_answer_of_github_is_a_newer_release_for_an_older_version() {
        let Ok(LatestRelease::Newer(release)) = judge(REAL_ANSWER.as_bytes(), version("0.5.9"))
        else {
            panic!("the real answer is refused");
        };
        assert_eq!(release.version(), version("0.6.0"));
        assert_eq!(
            release.zip_url(),
            "https://github.com/pencodio/penssh/releases/download/v0.6.0/penssh-0.6.0-windows-x64.zip"
        );
        assert_eq!(release.size(), 10_394_615);
        assert_eq!(release.sha256()[..3], [0xa6, 0xc5, 0x9d]);
        assert_eq!(release.sha256()[31], 0x19);
    }

    #[test]
    fn the_same_or_a_lower_version_is_nothing_newer() {
        for own in ["0.6.0", "0.6.1", "1.0.0"] {
            assert_eq!(
                judge(REAL_ANSWER.as_bytes(), version(own)),
                Ok(LatestRelease::NothingNewer),
                "{own}"
            );
        }
    }

    #[test]
    fn a_tag_that_is_not_v_and_a_version_is_unreadable() {
        for tag in ["0.10.0", "v0.10", "V0.10.0", "v0.10.0-rc1", "vv0.10.0", ""] {
            let mut answer = good_answer();
            answer["tag_name"] = json!(tag);
            assert_eq!(
                judge_value(&answer, "0.9.0"),
                Err(CheckError::Unreadable),
                "{tag}"
            );
        }
    }

    #[test]
    fn a_draft_or_a_pre_release_is_not_installed() {
        assert_eq!(
            refusal(|answer| answer["draft"] = json!(true)),
            "it is a draft"
        );
        assert_eq!(
            refusal(|answer| answer["prerelease"] = json!(true)),
            "it is a pre-release"
        );
    }

    #[test]
    fn the_release_needs_exactly_one_zip_of_its_version() {
        assert_eq!(
            refusal(|answer| answer["assets"] = json!([])),
            "its release has no penssh-0.10.0-windows-x64.zip"
        );
        assert_eq!(
            refusal(|answer| answer["assets"][0]["name"] = json!("penssh-0.9.1-windows-x64.zip")),
            "its release has no penssh-0.10.0-windows-x64.zip"
        );
        assert_eq!(
            refusal(|answer| {
                let zip = answer["assets"][0].clone();
                answer["assets"].as_array_mut().unwrap().push(zip);
            }),
            "its release has more than one penssh-0.10.0-windows-x64.zip"
        );
    }

    #[test]
    fn a_zip_at_another_address_is_refused() {
        for url in [
            "http://github.com/pencodio/penssh/releases/download/v0.10.0/penssh-0.10.0-windows-x64.zip",
            "https://github.com/evil/penssh/releases/download/v0.10.0/penssh-0.10.0-windows-x64.zip",
            "https://github.com/pencodio/penssh/releases/download/v0.9.0/penssh-0.10.0-windows-x64.zip",
            "https://github.com/pencodio/penssh/releases/download/v0.10.0/penssh-0.10.0-windows-x64.zip?x",
        ] {
            assert_eq!(
                refusal(|answer| answer["assets"][0]["browser_download_url"] = json!(url)),
                "its zip is at an unexpected address",
                "{url}"
            );
        }
    }

    #[test]
    fn an_empty_or_too_large_zip_is_refused() {
        assert_eq!(
            refusal(|answer| answer["assets"][0]["size"] = json!(0)),
            "its zip is empty"
        );
        assert_eq!(
            refusal(|answer| answer["assets"][0]["size"] = json!(MAX_ZIP_SIZE + 1)),
            "its zip is larger than 64 MiB"
        );
        let mut largest = good_answer();
        largest["assets"][0]["size"] = json!(MAX_ZIP_SIZE);
        assert_eq!(newer(&largest).size(), MAX_ZIP_SIZE);
    }

    #[test]
    fn without_a_sha256_nothing_is_installed() {
        let no_sha256 = "GitHub gives no SHA-256 for its zip";
        assert_eq!(
            refusal(|answer| answer["assets"][0]["digest"] = Value::Null),
            no_sha256
        );
        assert_eq!(
            refusal(|answer| {
                answer["assets"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("digest");
            }),
            no_sha256
        );
        let sha512 = format!("sha512:{}", "0a".repeat(64));
        assert_eq!(
            refusal(|answer| answer["assets"][0]["digest"] = json!(sha512)),
            no_sha256
        );
        for hex in [
            String::new(),
            "0a".repeat(31),
            "0a".repeat(33),
            "0g".repeat(32),
            "+a".repeat(32),
            "\u{e9}".repeat(32),
        ] {
            assert_eq!(
                refusal(|answer| answer["assets"][0]["digest"] = json!(format!("sha256:{hex}"))),
                "the SHA-256 that GitHub gives for its zip cannot be read",
                "{hex}"
            );
        }
        assert_eq!(newer(&good_answer()).sha256(), &[0x0a; 32]);
    }

    #[test]
    fn a_broken_or_hostile_answer_is_an_error_not_a_panic() {
        let nested = "[".repeat(200_000);
        let nested_in_an_unread_field = format!("{{\"body\":{nested}");
        for answer in [
            "",
            "null",
            "[]",
            "{}",
            "<html></html>",
            "{\"tag_name\":\"v0.10.0\"",
            nested.as_str(),
            nested_in_an_unread_field.as_str(),
        ] {
            assert_eq!(
                judge(answer.as_bytes(), version("0.9.0")),
                Err(CheckError::Unreadable)
            );
        }
        assert_eq!(
            judge(&[0xff, 0xfe, 0x00], version("0.9.0")),
            Err(CheckError::Unreadable)
        );
        for size in [json!(-1), json!(1.5), json!("1000"), json!(1e300)] {
            let mut answer = good_answer();
            answer["assets"][0]["size"] = size;
            assert_eq!(judge_value(&answer, "0.9.0"), Err(CheckError::Unreadable));
        }
    }

    #[test]
    fn a_failed_check_says_why() {
        let text = |error: HttpError| CheckError::from(error).to_string();
        let limited =
            "GitHub limits how often this internet address may ask. Try again in an hour.";
        assert_eq!(text(HttpError::Status(403)), limited);
        assert_eq!(text(HttpError::Status(429)), limited);
        assert_eq!(
            text(HttpError::Status(301)),
            "GitHub answered with HTTP 301. Try again later."
        );
        assert_eq!(
            text(HttpError::TooLarge),
            "GitHub's answer could not be read."
        );
        assert_eq!(
            text(HttpError::Unreachable(
                "the connection timed out".to_owned()
            )),
            "GitHub could not be reached: the connection timed out. Check the internet connection \
             and try again."
        );
        let refused = CheckError::CannotInstall {
            version: version("0.10.0"),
            reason: "GitHub gives no SHA-256 for its zip".to_owned(),
        };
        assert_eq!(
            refused.to_string(),
            "PenSSH 0.10.0 is out, but it cannot be installed from here: GitHub gives no SHA-256 \
             for its zip."
        );
    }
}
