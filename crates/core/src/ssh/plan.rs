//! What an SFTP window connects to: the hops of the ProxyJump chain and the destination, each with
//! its address, login and keepalive (docs/spec.md, Milestone 6, "Connection settings").

use std::time::Duration;

use crate::profiles::ssh_config::ConfigHost;
use crate::profiles::{Login, Profile, address_text};

/// The most hops a ProxyJump chain may have.
pub const MAX_HOPS: usize = 8;
/// Seconds between keepalives when nothing else is set.
pub const DEFAULT_KEEPALIVE_SECONDS: u64 = 15;
/// Keepalives without a reply before the connection counts as lost, when nothing else is set.
pub const DEFAULT_KEEPALIVE_MAX: usize = 3;
/// Seconds to reach one hop, when nothing else is set.
pub const DEFAULT_CONNECT_TIMEOUT_SECONDS: u64 = 15;

/// What an SFTP window was opened for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRef {
    /// A profile, by id.
    Profile(String),
    /// A host of `~/.ssh/config`, by name.
    ConfigHost(String),
}

/// How a hop logs in (docs/spec.md, "Login").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginPlan {
    /// A profile with Login = Key: the unlocked key of this file, else the file itself.
    KeyFile(String),
    /// A profile with Login = Password.
    Password,
    /// A profile with Login = Agent: every unlocked key.
    Agent,
    /// A config host or a ProxyJump hop: every unlocked key, then these key files in order, then
    /// a password when the server offers one.
    Config { identity_files: Vec<String> },
}

/// One SSH connection of the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// How prompts and the Log name it: the config host name, or `user@host:port`.
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub login: LoginPlan,
    /// The Credential Manager target of its password, or None when it cannot be remembered.
    pub password_target: Option<String>,
    pub keepalive_interval: Duration,
    pub keepalive_max: usize,
    pub connect_timeout: Duration,
}

impl Hop {
    /// The `user@host:port` text of the status line, with the port always written.
    ///
    /// @return the address.
    pub fn address(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }

    /// The `user@host` text of the Password dialog title.
    ///
    /// @return the text.
    pub fn user_at_host(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }
}

/// Everything an SFTP window needs to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The profile or host name: the window title.
    pub title: String,
    pub target: HostRef,
    /// The jump hosts in order, then the destination (always last, never empty).
    pub hops: Vec<Hop>,
    /// The folder to open on the server; empty for the login folder.
    pub remote_folder: String,
}

impl Plan {
    /// The server the window works on.
    ///
    /// @return the last hop.
    pub fn destination(&self) -> Option<&Hop> {
        self.hops.last()
    }

    /// The first jump host, for "Connecting … via bastion".
    ///
    /// @return its label, or None without ProxyJump.
    pub fn first_jump(&self) -> Option<&str> {
        if self.hops.len() < 2 {
            return None;
        }
        self.hops.first().map(|hop| hop.label.as_str())
    }
}

/// The Credential Manager target of a profile's password.
///
/// @param id the profile id.
/// @return `penssh/<id>`.
pub fn profile_password_target(id: &str) -> String {
    format!("{}/{id}", crate::APP_NAME)
}

/// The Credential Manager target of a config host's password.
///
/// @param name the host name.
/// @return `penssh/host/<name>`.
pub fn config_password_target(name: &str) -> String {
    format!("{}/host/{name}", crate::APP_NAME)
}

/// The user name ssh uses when none is set: the Windows user name.
///
/// @return the name, or "root" when Windows does not say.
pub fn windows_user() -> String {
    std::env::var("USERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "root".to_owned())
}

/// Builds the plan of a profile.
///
/// @param profile the profile.
/// @param config the hosts of `~/.ssh/config`, for ProxyJump hops named after one.
/// @param default_user the user name when the profile has none.
/// @return the plan, or why it cannot be made.
pub fn for_profile(
    profile: &Profile,
    config: &[ConfigHost],
    default_user: &str,
) -> Result<Plan, String> {
    let mut hops = jumps(&profile.proxy_jump, config, default_user, None)?;
    let login = match profile.login {
        Login::Key => LoginPlan::KeyFile(profile.key_file.clone()),
        Login::Password => LoginPlan::Password,
        Login::Agent => LoginPlan::Agent,
    };
    let user = if profile.user.trim().is_empty() {
        default_user.to_owned()
    } else {
        profile.user.trim().to_owned()
    };
    hops.push(Hop {
        label: profile.name.clone(),
        host: profile.host.clone(),
        port: profile.port,
        user,
        login,
        password_target: Some(profile_password_target(&profile.id)),
        keepalive_interval: Duration::from_secs(DEFAULT_KEEPALIVE_SECONDS),
        keepalive_max: DEFAULT_KEEPALIVE_MAX,
        connect_timeout: Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECONDS),
    });
    check_length(&hops)?;
    Ok(Plan {
        title: profile.name.clone(),
        target: HostRef::Profile(profile.id.clone()),
        hops,
        remote_folder: profile.remote_folder.trim().to_owned(),
    })
}

/// Builds the plan of a host of `~/.ssh/config`.
///
/// @param name the host name.
/// @param config every config host.
/// @param default_user the user name when the host has none.
/// @return the plan, or why it cannot be made.
pub fn for_config_host(
    name: &str,
    config: &[ConfigHost],
    default_user: &str,
) -> Result<Plan, String> {
    let host = config
        .iter()
        .find(|host| host.name == name)
        .ok_or_else(|| format!("{name} is no longer in ~/.ssh/config."))?;
    let mut hops = match host.proxy_jump.as_deref() {
        Some(jump) => jumps(jump, config, default_user, Some(name))?,
        None => Vec::new(),
    };
    hops.push(config_hop(host, default_user));
    check_length(&hops)?;
    Ok(Plan {
        title: name.to_owned(),
        target: HostRef::ConfigHost(name.to_owned()),
        hops,
        remote_folder: String::new(),
    })
}

/// Turns a config host into a hop with its own settings (its ProxyJump is not followed).
///
/// @param host the config host.
/// @param default_user the user name when the host has none.
/// @return the hop.
fn config_hop(host: &ConfigHost, default_user: &str) -> Hop {
    let interval = host
        .server_alive_interval
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_KEEPALIVE_SECONDS);
    let count = host
        .server_alive_count_max
        .filter(|count| *count > 0)
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or(DEFAULT_KEEPALIVE_MAX);
    let timeout = host
        .connect_timeout
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECONDS);
    Hop {
        label: host.name.clone(),
        host: host.host_name.clone().unwrap_or_else(|| host.name.clone()),
        port: host.port.unwrap_or(22),
        user: host.user.clone().unwrap_or_else(|| default_user.to_owned()),
        login: LoginPlan::Config {
            identity_files: host.identity_files.clone(),
        },
        password_target: Some(config_password_target(&host.name)),
        keepalive_interval: Duration::from_secs(interval),
        keepalive_max: count,
        connect_timeout: Duration::from_secs(timeout),
    }
}

/// Turns a ProxyJump value into hops.
///
/// @param proxy_jump the comma-separated hops.
/// @param config the config hosts, for hops named after one.
/// @param default_user the user name when a hop has none.
/// @param own_name the config host whose ProxyJump this is, which may not name itself.
/// @return the hops in order, or why the value is wrong.
fn jumps(
    proxy_jump: &str,
    config: &[ConfigHost],
    default_user: &str,
    own_name: Option<&str>,
) -> Result<Vec<Hop>, String> {
    let mut hops = Vec::new();
    for part in proxy_jump.split(',') {
        let part = part.trim();
        if part.is_empty() || part.eq_ignore_ascii_case("none") {
            continue;
        }
        if own_name.is_some_and(|own| own == part) {
            return Err(format!("The ProxyJump of {part} names {part} itself."));
        }
        if let Some(host) = config.iter().find(|host| host.name == part) {
            hops.push(config_hop(host, default_user));
            continue;
        }
        let (user, host, port) = parse_hop(part)?;
        let user = user.unwrap_or_else(|| default_user.to_owned());
        let port = port.unwrap_or(22);
        hops.push(Hop {
            label: address_text(&user, &host, port),
            host,
            port,
            user,
            login: LoginPlan::Config {
                identity_files: Vec::new(),
            },
            password_target: None,
            keepalive_interval: Duration::from_secs(DEFAULT_KEEPALIVE_SECONDS),
            keepalive_max: DEFAULT_KEEPALIVE_MAX,
            connect_timeout: Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECONDS),
        });
    }
    Ok(hops)
}

/// Splits one hop written as `[user@]host[:port]`, `[user@][host]:port` for IPv6 addresses, or
/// with an `ssh://` in front.
///
/// @param text the hop.
/// @return the user, host and port, or why it cannot be read.
pub fn parse_hop(text: &str) -> Result<(Option<String>, String, Option<u16>), String> {
    let text = text.strip_prefix("ssh://").unwrap_or(text);
    let (user, rest) = match text.rsplit_once('@') {
        Some((user, rest)) if !user.is_empty() => (Some(user.to_owned()), rest),
        _ => (None, text),
    };
    let (host, port) = if let Some(bracketed) = rest.strip_prefix('[') {
        let (host, after) = bracketed
            .split_once(']')
            .ok_or_else(|| format!("The ProxyJump hop {text} has no closing ]."))?;
        let port = after.strip_prefix(':').filter(|port| !port.is_empty());
        (host, port)
    } else {
        match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        }
    };
    if host.is_empty() {
        return Err(format!("The ProxyJump hop {text} has no host."));
    }
    let port = match port {
        Some(port) => Some(
            port.parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or_else(|| format!("The ProxyJump hop {text} has a wrong port."))?,
        ),
        None => None,
    };
    Ok((user, host.to_owned(), port))
}

/// Checks the number of hops.
///
/// @param hops the jumps and the destination.
/// @return an error when there are more jumps than allowed.
fn check_length(hops: &[Hop]) -> Result<(), String> {
    if hops.len() > MAX_HOPS + 1 {
        return Err(format!(
            "ProxyJump has {} hops; PenSSH goes through at most {MAX_HOPS}.",
            hops.len() - 1
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{HostRef, LoginPlan, MAX_HOPS, for_config_host, for_profile, parse_hop};
    use crate::profiles::ssh_config::ConfigHost;
    use crate::profiles::{Login, Profile};
    use std::time::Duration;

    fn config() -> Vec<ConfigHost> {
        vec![
            ConfigHost {
                name: "bastion".to_owned(),
                host_name: Some("bastion.example.com".to_owned()),
                user: Some("ops".to_owned()),
                identity_files: vec!["~/.ssh/ops".to_owned(), "~/.ssh/old".to_owned()],
                proxy_jump: Some("elsewhere".to_owned()),
                server_alive_interval: Some(30),
                server_alive_count_max: Some(0),
                connect_timeout: Some(5),
                ..ConfigHost::default()
            },
            ConfigHost {
                name: "web".to_owned(),
                host_name: Some("10.0.0.5".to_owned()),
                port: Some(2200),
                proxy_jump: Some("bastion,me@jump2:2222".to_owned()),
                ..ConfigHost::default()
            },
            ConfigHost {
                name: "loop".to_owned(),
                proxy_jump: Some("bastion,loop".to_owned()),
                ..ConfigHost::default()
            },
        ]
    }

    fn profile(proxy_jump: &str) -> Profile {
        Profile {
            id: "p1".to_owned(),
            name: "shop".to_owned(),
            host: "shop.example.com".to_owned(),
            port: 22,
            user: String::new(),
            login: Login::Key,
            key_file: "~/.ssh/shop".to_owned(),
            proxy_jump: proxy_jump.to_owned(),
            terminal: None,
            remote_folder: " /var/www ".to_owned(),
        }
    }

    #[test]
    fn hops_are_read_with_and_without_user_and_port() {
        assert_eq!(
            parse_hop("ops@bastion:2222").unwrap(),
            (Some("ops".to_owned()), "bastion".to_owned(), Some(2222))
        );
        assert_eq!(
            parse_hop("bastion").unwrap(),
            (None, "bastion".to_owned(), None)
        );
        assert_eq!(
            parse_hop("ssh://me@[fe80::1]:22").unwrap(),
            (Some("me".to_owned()), "fe80::1".to_owned(), Some(22))
        );
        assert!(parse_hop("host:99999").is_err());
        assert!(parse_hop("me@").is_err());
    }

    #[test]
    fn a_config_host_takes_its_hops_from_the_config() {
        let plan = for_config_host("web", &config(), "winuser").unwrap();
        assert_eq!(plan.target, HostRef::ConfigHost("web".to_owned()));
        assert_eq!(plan.hops.len(), 3);
        let bastion = &plan.hops[0];
        assert_eq!(bastion.label, "bastion");
        assert_eq!(bastion.address(), "ops@bastion.example.com:22");
        assert_eq!(
            bastion.login,
            LoginPlan::Config {
                identity_files: vec!["~/.ssh/ops".to_owned(), "~/.ssh/old".to_owned()]
            }
        );
        // Its own ProxyJump is not followed; 0 means the default.
        assert_eq!(bastion.keepalive_interval, Duration::from_secs(30));
        assert_eq!(bastion.keepalive_max, 3);
        assert_eq!(bastion.connect_timeout, Duration::from_secs(5));
        assert_eq!(
            bastion.password_target.as_deref(),
            Some("penssh/host/bastion")
        );
        let jump2 = &plan.hops[1];
        assert_eq!(jump2.address(), "me@jump2:2222");
        assert_eq!(jump2.password_target, None);
        let web = &plan.hops[2];
        assert_eq!(web.address(), "winuser@10.0.0.5:2200");
        assert_eq!(plan.first_jump(), Some("bastion"));
    }

    #[test]
    fn a_host_cannot_jump_through_itself() {
        let error = for_config_host("loop", &config(), "u").unwrap_err();
        assert!(error.contains("names loop itself"), "{error}");
        assert!(for_config_host("gone", &config(), "u").is_err());
    }

    #[test]
    fn at_most_eight_hops() {
        let eight = ["h"; MAX_HOPS].join(",");
        assert_eq!(
            for_profile(&profile(&eight), &[], "u").unwrap().hops.len(),
            9
        );
        let nine = ["h"; MAX_HOPS + 1].join(",");
        assert!(for_profile(&profile(&nine), &[], "u").is_err());
    }

    #[test]
    fn a_profile_keeps_its_login_and_folder() {
        let plan = for_profile(&profile("bastion"), &config(), "winuser").unwrap();
        let shop = plan.destination().unwrap();
        assert_eq!(shop.address(), "winuser@shop.example.com:22");
        assert_eq!(shop.login, LoginPlan::KeyFile("~/.ssh/shop".to_owned()));
        assert_eq!(shop.password_target.as_deref(), Some("penssh/p1"));
        assert_eq!(shop.keepalive_interval, Duration::from_secs(15));
        assert_eq!(shop.keepalive_max, 3);
        assert_eq!(plan.remote_folder, "/var/www");
        assert_eq!(plan.hops[0].label, "bastion");
        assert_eq!(plan.title, "shop");
    }
}
