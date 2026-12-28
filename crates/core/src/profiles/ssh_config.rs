//! Reading `~/.ssh/config` for the Hosts page. PenSSH never writes this file.
//!
//! Only what the host list, Import and the SFTP window need is read: the names on `Host` lines
//! and, for each, the HostName, User, Port, every IdentityFile (in order), ProxyJump,
//! ServerAliveInterval, ServerAliveCountMax and ConnectTimeout, with OpenSSH's rule that the
//! first value found wins. `Include` is followed and `Match` blocks are skipped, except the
//! Include of PenSSH's own generated config, whose hosts are the profiles again.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::store::modified_time;
use crate::other_programs::generated_config::HEADER as GENERATED_CONFIG_HEADER;

/// How deep `Include` may nest, as in OpenSSH.
const MAX_INCLUDE_DEPTH: usize = 16;

/// One host of `~/.ssh/config`, with the values that apply to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigHost {
    /// The name on the `Host` line; `ssh <name>` connects to it.
    pub name: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// Every IdentityFile, in order, as written (`~` allowed).
    pub identity_files: Vec<String>,
    pub proxy_jump: Option<String>,
    /// ServerAliveInterval in seconds; None when missing.
    pub server_alive_interval: Option<u64>,
    /// ServerAliveCountMax; None when missing.
    pub server_alive_count_max: Option<u64>,
    /// ConnectTimeout in seconds; None when missing.
    pub connect_timeout: Option<u64>,
}

impl ConfigHost {
    /// The `user@host:port` text of the list.
    ///
    /// @return the address.
    pub fn address(&self) -> String {
        super::address_text(
            self.user.as_deref().unwrap_or(""),
            self.host_name.as_deref().unwrap_or(&self.name),
            self.port.unwrap_or(22),
        )
    }
}

/// The hosts read from the config, and what is needed to notice changes.
#[derive(Debug, Default)]
pub struct SshConfig {
    /// The hosts in file order.
    pub hosts: Vec<ConfigHost>,
    /// True when the main file exists.
    pub exists: bool,
    /// What went wrong while reading, if anything.
    pub error: Option<String>,
    /// True when it includes PenSSH's generated config, so ssh knows every profile by its alias.
    pub includes_profiles: bool,
    /// Every file read and every folder of a wildcard `Include`, with its modified time then
    /// (None for a missing one).
    files: Vec<(PathBuf, Option<SystemTime>)>,
}

/// The files a config was read from, with their modified times then, to notice a change on
/// another thread (`watch.rs`).
#[derive(Debug, Clone, Default)]
pub struct ConfigFiles(Vec<(PathBuf, Option<SystemTime>)>);

impl ConfigFiles {
    /// Tells whether a file changed, appeared or went away since the config was read.
    ///
    /// @return true when the config should be read again.
    pub fn changed(&self) -> bool {
        self.0
            .iter()
            .any(|(path, seen)| modified_time(path) != *seen)
    }
}

impl SshConfig {
    /// Reads a config file and the files it includes.
    ///
    /// @param path the file: `~/.ssh/config`.
    /// @param ssh_dir the folder relative `Include` paths start from: `~/.ssh`.
    /// @param home the user folder, for `~`.
    /// @return the hosts; a missing file gives no hosts and no error.
    pub fn load(path: &Path, ssh_dir: &Path, home: Option<&Path>) -> SshConfig {
        let mut reader = Reader {
            ssh_dir,
            home,
            blocks: vec![Block::everything()],
            files: Vec::new(),
            error: None,
            includes_profiles: false,
        };
        let exists = path.is_file();
        reader.read_file(path, 0);
        let hosts = resolve(&reader.blocks);
        SshConfig {
            hosts,
            exists,
            error: reader.error,
            includes_profiles: reader.includes_profiles,
            files: reader.files,
        }
    }

    /// A config made of given hosts, read from no file (fixtures and tests).
    ///
    /// @param hosts the hosts.
    /// @return the config; it never reports a change.
    pub fn from_hosts(hosts: Vec<ConfigHost>) -> SshConfig {
        SshConfig {
            hosts,
            exists: true,
            error: None,
            includes_profiles: false,
            files: Vec::new(),
        }
    }

    /// Tells whether a file read last time changed, appeared or went away.
    ///
    /// @return true when the config should be read again.
    pub fn changed(&self) -> bool {
        self.files
            .iter()
            .any(|(path, seen)| modified_time(path) != *seen)
    }

    /// The files this config was read from, with their modified times then.
    ///
    /// @return the files.
    pub fn files(&self) -> ConfigFiles {
        ConfigFiles(self.files.clone())
    }
}

/// One `Host` block, or the lines before the first `Host`, or a skipped `Match` block.
#[derive(Debug)]
struct Block {
    /// The `Host` patterns; empty for the lines before the first `Host`.
    patterns: Vec<String>,
    /// True for a `Match` block, which PenSSH does not apply.
    skipped: bool,
    /// Options in order: lower-case keyword and its first value.
    options: Vec<(String, String)>,
}

impl Block {
    /// The block of the lines before the first `Host`, which applies to every host.
    ///
    /// @return the block.
    fn everything() -> Block {
        Block {
            patterns: Vec::new(),
            skipped: false,
            options: Vec::new(),
        }
    }

    /// Tells whether the block applies to a host name.
    ///
    /// @param name the host name.
    /// @return true when it applies.
    fn applies_to(&self, name: &str) -> bool {
        if self.skipped {
            return false;
        }
        if self.patterns.is_empty() {
            return true;
        }
        let mut matched = false;
        for pattern in &self.patterns {
            if let Some(negated) = pattern.strip_prefix('!') {
                if wildcard_match(negated, name) {
                    return false;
                }
            } else if wildcard_match(pattern, name) {
                matched = true;
            }
        }
        matched
    }
}

/// The state while reading the main file and its includes.
struct Reader<'a> {
    ssh_dir: &'a Path,
    home: Option<&'a Path>,
    blocks: Vec<Block>,
    files: Vec<(PathBuf, Option<SystemTime>)>,
    error: Option<String>,
    includes_profiles: bool,
}

impl Reader<'_> {
    /// Reads one file into the blocks.
    ///
    /// @param path the file.
    /// @param depth how many `Include`s led here.
    fn read_file(&mut self, path: &Path, depth: usize) {
        self.files.push((path.to_path_buf(), modified_time(path)));
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                self.note_error(format!("{} could not be read: {error}", path.display()));
                return;
            }
        };
        // PenSSH's own generated config only repeats the profiles (docs/spec.md, Milestone 11).
        if depth > 0 && text.starts_with(GENERATED_CONFIG_HEADER) {
            self.includes_profiles = true;
            return;
        }
        for line in text.lines() {
            let Some((keyword, values)) = split_line(line) else {
                continue;
            };
            match keyword.as_str() {
                "host" => self.blocks.push(Block {
                    patterns: values,
                    skipped: false,
                    options: Vec::new(),
                }),
                "match" => self.blocks.push(Block {
                    patterns: Vec::new(),
                    skipped: true,
                    options: Vec::new(),
                }),
                "include" => {
                    if depth + 1 > MAX_INCLUDE_DEPTH {
                        self.note_error(format!(
                            "{}: Include goes deeper than {MAX_INCLUDE_DEPTH} levels.",
                            path.display()
                        ));
                        continue;
                    }
                    for value in values {
                        for file in self.include_files(&value) {
                            self.read_file(&file, depth + 1);
                        }
                    }
                }
                _ => {
                    if let (Some(block), Some(value)) = (self.blocks.last_mut(), values.first()) {
                        block.options.push((keyword, value.clone()));
                    }
                }
            }
        }
    }

    /// Finds the files of one `Include` value.
    ///
    /// @param value the path as written: `config.d/*`, `~/.ssh/work`.
    /// @return the files, sorted by name; `*` and `?` work in the last part.
    fn include_files(&mut self, value: &str) -> Vec<PathBuf> {
        let expanded = crate::paths::expand_tilde(value, self.home);
        let full = if expanded.is_absolute() {
            expanded
        } else {
            self.ssh_dir.join(expanded)
        };
        let file_name = full
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !file_name.contains(['*', '?']) {
            return vec![full];
        }
        let Some(folder) = full.parent() else {
            return Vec::new();
        };
        // A folder's modified time changes when a file is added, removed or renamed in it, so a
        // new file that matches the pattern is noticed too.
        self.files
            .push((folder.to_path_buf(), modified_time(folder)));
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .filter(|entry| wildcard_match(&file_name, &entry.file_name().to_string_lossy()))
            .map(|entry| entry.path())
            .collect();
        files.sort();
        files
    }

    /// Keeps the first error to show.
    ///
    /// @param message the error.
    fn note_error(&mut self, message: String) {
        if self.error.is_none() {
            self.error = Some(message);
        }
    }
}

/// Splits one config line into its keyword and values.
///
/// @param line the line.
/// @return the lower-case keyword and the values (double quotes removed), or None for an empty
///   line or a comment.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|character: char| character.is_whitespace() || character == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword.to_lowercase(), split_values(rest)))
}

/// Splits the values of a line at spaces; double-quoted parts may hold spaces.
///
/// @param text the text after the keyword.
/// @return the values.
fn split_values(text: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_value = false;
    for character in text.chars() {
        match character {
            '"' => {
                in_quotes = !in_quotes;
                has_value = true;
            }
            character if character.is_whitespace() && !in_quotes => {
                if has_value {
                    values.push(std::mem::take(&mut current));
                    has_value = false;
                }
            }
            character => {
                current.push(character);
                has_value = true;
            }
        }
    }
    if has_value {
        values.push(current);
    }
    values
}

/// Builds the host list from the blocks.
///
/// @param blocks every block in file order.
/// @return one host per plain name on a `Host` line, in file order.
fn resolve(blocks: &[Block]) -> Vec<ConfigHost> {
    let mut names: Vec<&str> = Vec::new();
    for block in blocks {
        for pattern in &block.patterns {
            let plain = !pattern.contains(['*', '?', '!']);
            if plain && !names.contains(&pattern.as_str()) {
                names.push(pattern);
            }
        }
    }
    names
        .into_iter()
        .map(|name| {
            let value = |keyword: &str| first_value(blocks, name, keyword);
            ConfigHost {
                name: name.to_owned(),
                host_name: value("hostname").map(|host| host.replace("%h", name)),
                user: value("user"),
                port: value("port").and_then(|port| port.parse().ok()),
                identity_files: all_values(blocks, name, "identityfile")
                    .into_iter()
                    .filter(|file| !file.eq_ignore_ascii_case("none"))
                    .collect(),
                proxy_jump: value("proxyjump").filter(|jump| !jump.eq_ignore_ascii_case("none")),
                server_alive_interval: value("serveraliveinterval")
                    .and_then(|seconds| seconds.parse().ok()),
                server_alive_count_max: value("serveralivecountmax")
                    .and_then(|count| count.parse().ok()),
                connect_timeout: value("connecttimeout").and_then(|seconds| seconds.parse().ok()),
            }
        })
        .collect()
}

/// Finds every value of an option that may be given more than once (IdentityFile), in order.
///
/// @param blocks every block in file order.
/// @param name the host name.
/// @param keyword the lower-case keyword.
/// @return the values from every block that applies, without repeats.
fn all_values(blocks: &[Block], name: &str, keyword: &str) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for (option, value) in blocks
        .iter()
        .filter(|block| block.applies_to(name))
        .flat_map(|block| block.options.iter())
    {
        if option == keyword && !values.contains(value) {
            values.push(value.clone());
        }
    }
    values
}

/// Finds the first value of an option for a host, as OpenSSH does.
///
/// @param blocks every block in file order.
/// @param name the host name.
/// @param keyword the lower-case keyword.
/// @return the value from the first block that applies and sets it.
fn first_value(blocks: &[Block], name: &str, keyword: &str) -> Option<String> {
    blocks
        .iter()
        .filter(|block| block.applies_to(name))
        .flat_map(|block| block.options.iter())
        .find(|(option, _)| option == keyword)
        .map(|(_, value)| value.clone())
}

/// Matches a name against a pattern with `*` (any text) and `?` (one character), ignoring case.
///
/// @param pattern the pattern.
/// @param name the name.
/// @return true when it matches.
fn wildcard_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and the name position it is trying to cover up to.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&character) if character == '?' || Some(&character) == name.get(n) => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|character| *character == '*'))
}

#[cfg(test)]
mod tests {
    use super::{SshConfig, split_values, wildcard_match};

    struct TempFolder(std::path::PathBuf);

    impl TempFolder {
        fn new(name: &str) -> TempFolder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-{name}-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempFolder(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*", "web"));
        assert!(wildcard_match("web-*", "WEB-01"));
        assert!(wildcard_match("w?b*1", "web-01"));
        assert!(!wildcard_match("web-?", "web-01"));
        assert!(wildcard_match("*.example.*", "a.example.com"));
        assert!(!wildcard_match("db", "db2"));
    }

    #[test]
    fn quoted_values() {
        assert_eq!(split_values(r#""C:\My Keys\a" b"#), [r"C:\My Keys\a", "b"]);
        assert_eq!(split_values(r#""""#), [""]);
    }

    #[test]
    fn reads_hosts_defaults_and_includes() {
        let folder = TempFolder::new("ssh-config");
        let ssh = folder.0.join(".ssh");
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::write(
            ssh.join("config"),
            "# top\nInclude config.d/*.conf\n\
             Host bastion\n  HostName bastion.example.com\n  User=ops\n  IdentityFile ~/.ssh/ops_rsa\n\
             Host build-runner web-*\n  HostName %h.example.com\n  ProxyJump bastion\n\
             Match host foo\n  User nobody\n\
             Host * !pi-home\n  User fallback\n  Port 2200\n\
             Host pi-home\n  HostName 192.168.1.40\n  User pi\n",
        )
        .unwrap();
        std::fs::write(
            ssh.join("config.d").join("work.conf"),
            "Host web-01\n  User deploy\n  IdentityFile none\n",
        )
        .unwrap();

        let config = SshConfig::load(&ssh.join("config"), &ssh, Some(&folder.0));
        assert!(config.exists);
        assert_eq!(config.error, None);
        let names: Vec<&str> = config.hosts.iter().map(|host| host.name.as_str()).collect();
        assert_eq!(names, ["web-01", "bastion", "build-runner", "pi-home"]);

        let web = &config.hosts[0];
        assert_eq!(web.user.as_deref(), Some("deploy"));
        assert_eq!(web.host_name.as_deref(), Some("web-01.example.com"));
        assert!(web.identity_files.is_empty());
        assert_eq!(web.port, Some(2200));
        assert_eq!(web.address(), "deploy@web-01.example.com:2200");

        let bastion = &config.hosts[1];
        assert_eq!(bastion.user.as_deref(), Some("ops"));
        assert_eq!(bastion.identity_files, ["~/.ssh/ops_rsa"]);

        let runner = &config.hosts[2];
        assert_eq!(runner.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(runner.user.as_deref(), Some("fallback"));

        let pi = &config.hosts[3];
        assert_eq!(pi.user.as_deref(), Some("pi"));
        assert_eq!(pi.port, None);

        assert!(!config.changed());
        std::fs::write(ssh.join("config"), "Host other\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(ssh.join("config"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(config.changed());
    }

    #[test]
    fn penssh_own_generated_config_is_not_followed() {
        // Its hosts are PenSSH's profiles again, with the public key files PenSSH wrote: an
        // Import of one would give a profile whose key is a `.pub` file.
        let folder = TempFolder::new("ssh-own-include");
        std::fs::write(
            folder.0.join("config"),
            "Include generated\nHost bastion\n  IdentityFile ~/.ssh/ops_rsa\n",
        )
        .unwrap();
        std::fs::write(
            folder.0.join("generated"),
            format!(
                "{}\nHost web-01\n  IdentityFile \"~/AppData/Local/penssh/public/a.pub\"\n",
                crate::other_programs::generated_config::HEADER
            ),
        )
        .unwrap();
        let config = SshConfig::load(&folder.0.join("config"), &folder.0, None);
        let names: Vec<&str> = config.hosts.iter().map(|host| host.name.as_str()).collect();
        assert_eq!(names, ["bastion"]);
        assert!(config.includes_profiles);

        std::fs::write(folder.0.join("config"), "Host bastion\n").unwrap();
        let config = SshConfig::load(&folder.0.join("config"), &folder.0, None);
        assert!(!config.includes_profiles);
    }

    #[test]
    fn a_new_file_for_a_wildcard_include_is_noticed() {
        let folder = TempFolder::new("ssh-wildcard");
        std::fs::create_dir_all(folder.0.join("config.d")).unwrap();
        std::fs::write(folder.0.join("config"), "Include config.d/*\n").unwrap();
        let config = SshConfig::load(&folder.0.join("config"), &folder.0, None);
        assert!(config.hosts.is_empty());
        assert!(!config.changed());
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(folder.0.join("config.d").join("new"), "Host added\n").unwrap();
        assert!(config.changed());
    }

    #[test]
    fn reads_every_identity_file_keepalive_and_timeout() {
        let folder = TempFolder::new("ssh-keywords");
        std::fs::write(
            folder.0.join("config"),
            "Host db\n  IdentityFile ~/.ssh/first\n  IdentityFile ~/.ssh/second\n\
             ServerAliveInterval 30\n  ServerAliveCountMax 4\n  ConnectTimeout 7\n\
             Host *\n  IdentityFile ~/.ssh/fallback\n  IdentityFile ~/.ssh/first\n\
             ServerAliveInterval 60\n",
        )
        .unwrap();
        let config = SshConfig::load(&folder.0.join("config"), &folder.0, None);
        let db = &config.hosts[0];
        assert_eq!(
            db.identity_files,
            ["~/.ssh/first", "~/.ssh/second", "~/.ssh/fallback"]
        );
        assert_eq!(db.server_alive_interval, Some(30));
        assert_eq!(db.server_alive_count_max, Some(4));
        assert_eq!(db.connect_timeout, Some(7));
    }

    #[test]
    fn a_missing_file_has_no_hosts() {
        let folder = TempFolder::new("ssh-missing");
        let config = SshConfig::load(&folder.0.join("config"), &folder.0, None);
        assert!(!config.exists);
        assert!(config.hosts.is_empty());
        assert_eq!(config.error, None);
    }
}
