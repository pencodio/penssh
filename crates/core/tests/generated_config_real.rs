//! The generated ssh config read by the real ssh of Windows (docs/spec.md, Milestone 11, Tests):
//! `ssh -G <alias>` through a temporary config that Includes it shows the right HostName, User,
//! IdentityFile, IdentityAgent and PreferredAuthentications.
//!
//! Run with `cargo test -p penssh-core --test generated_config_real -- --ignored`. It needs the
//! OpenSSH Client of Windows, `~/.ssh/servers_rsa` and `cayhost-buondua` in `~/.ssh/config`.
//! `ssh -G` only prints the configuration: it connects to nothing. Every file goes to a temporary
//! folder, and the agent pipe has a test suffix.

use std::path::{Path, PathBuf};

use penssh_core::other_programs::generated_config::{
    ConfigProfile, ConfigSettings, config_text, identity_file_for, write_if_changed,
};
use penssh_core::other_programs::{alias, system_ssh};
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::profiles::{Login, Profile};

/// A temporary folder under the user's temp folder, deleted at the end.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The value of one option in `ssh -G` output.
///
/// @param output what `ssh -G` printed.
/// @param option the option, lower-case.
/// @return the value, or None.
fn value_of<'a>(output: &'a str, option: &str) -> Option<&'a str> {
    output.lines().find_map(|line| {
        let (name, value) = line.split_once(' ')?;
        (name == option).then(|| value.trim())
    })
}

/// A path as ssh printed it, made comparable: `~` expanded, `/` as `\`, lower-case.
///
/// @param printed the printed path.
/// @param home the user folder.
/// @return the normalised path.
fn normalised(printed: &str, home: &Path) -> String {
    penssh_core::paths::expand_tilde(printed, Some(home))
        .display()
        .to_string()
        .replace('/', "\\")
        .to_lowercase()
}

#[test]
#[ignore = "needs the OpenSSH Client of Windows, ~/.ssh/servers_rsa and cayhost-buondua in ~/.ssh/config"]
fn ssh_reads_the_generated_config_through_an_include() {
    let ssh = system_ssh::find().expect("the OpenSSH Client of Windows");
    // The ssh -V check of step 1.
    let version = system_ssh::version_of(&ssh).expect("ssh -V prints a version");
    println!("ssh of Windows: {version:?}");

    let home = penssh_core::paths::home_dir().unwrap();
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let config = SshConfig::load(&ssh_dir.join("config"), &ssh_dir, Some(&home));
    let host = config
        .hosts
        .iter()
        .find(|host| host.name == "cayhost-buondua")
        .expect("cayhost-buondua in ~/.ssh/config");
    let address = host.host_name.clone().unwrap_or_else(|| host.name.clone());
    let user = host.user.clone().expect("a User for cayhost-buondua");
    let port = host.port.unwrap_or(22);

    let test_id = penssh_core::profiles::new_id(&[]);
    let folder = Folder(std::env::temp_dir().join(format!("penssh-test-ssh-g-{test_id}")));
    std::fs::create_dir_all(&folder.0).unwrap();
    let public_dir = folder.0.join("public");

    let profile = Profile {
        id: test_id.clone(),
        name: format!("PenSSH test {test_id}"),
        host: address.clone(),
        port,
        user: user.clone(),
        login: Login::Key,
        key_file: "~/.ssh/servers_rsa".to_owned(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    };
    let password = Profile {
        id: format!("{test_id}-password"),
        name: format!("PenSSH password {test_id}"),
        user: r"DOMAIN\backup".to_owned(),
        login: Login::Password,
        key_file: String::new(),
        ..profile.clone()
    };
    // A zone id: ssh would read %e as a token unless it is doubled.
    let zone = Profile {
        id: format!("{test_id}-zone"),
        name: format!("PenSSH zone {test_id}"),
        host: "fe80::1%eth0".to_owned(),
        ..password.clone()
    };
    let identity =
        identity_file_for(&profile, Some(&home), Some(&public_dir)).expect("servers_rsa has a key");
    assert_eq!(
        identity.parent(),
        Some(public_dir.as_path()),
        "the public file of servers_rsa"
    );
    let suffix = format!("t{}", &test_id[..8]);
    let agent_pipe = penssh_core::pipe_names::agent_pipe_for("dev", Some(&suffix));
    let settings = ConfigSettings {
        agent_pipe: agent_pipe.clone(),
        known_hosts: ssh_dir.join("known_hosts"),
        home: Some(home.clone()),
        known_hosts_command: None,
    };
    let entries = [
        ConfigProfile {
            profile: profile.clone(),
            identity_file: Some(identity.clone()),
        },
        ConfigProfile {
            profile: password.clone(),
            identity_file: None,
        },
        ConfigProfile {
            profile: zone.clone(),
            identity_file: None,
        },
    ];
    let generated = folder.0.join("penssh").join("ssh_config");
    assert!(write_if_changed(&generated, &config_text(&entries, &settings)).unwrap());

    // A user config that includes it, as Add to ~/.ssh/config does (with a full path here).
    let user_config = folder.0.join("config");
    std::fs::write(
        &user_config,
        format!(
            "# PenSSH profiles.\nInclude \"{}\"\n",
            generated.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();

    let aliases = alias::aliases(&[profile, password, zone]);
    let run = |alias: &str| {
        let output = std::process::Command::new(&ssh)
            .arg("-G")
            .arg("-F")
            .arg(&user_config)
            .arg(alias)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ssh -G {alias} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let key = run(&aliases[0]);
    assert_eq!(value_of(&key, "hostname"), Some(address.as_str()), "{key}");
    assert_eq!(value_of(&key, "user"), Some(user.as_str()), "{key}");
    assert_eq!(
        value_of(&key, "port"),
        Some(port.to_string().as_str()),
        "{key}"
    );
    let identity_files: Vec<String> = key
        .lines()
        .filter_map(|line| line.strip_prefix("identityfile "))
        .map(|printed| normalised(printed, &home))
        .collect();
    assert_eq!(
        identity_files,
        [identity.display().to_string().to_lowercase()],
        "{key}"
    );
    assert_eq!(value_of(&key, "identitiesonly"), Some("yes"), "{key}");
    assert_eq!(
        value_of(&key, "identityagent"),
        Some(agent_pipe.as_str()),
        "{key}"
    );
    assert_eq!(
        value_of(&key, "preferredauthentications"),
        Some("publickey"),
        "{key}"
    );
    let known_hosts = value_of(&key, "userknownhostsfile").unwrap_or_default();
    assert_eq!(
        normalised(known_hosts, &home),
        ssh_dir
            .join("known_hosts")
            .display()
            .to_string()
            .to_lowercase(),
        "{key}"
    );

    let password = run(&aliases[1]);
    assert_eq!(
        value_of(&password, "hostname"),
        Some(address.as_str()),
        "{password}"
    );
    assert_eq!(
        value_of(&password, "preferredauthentications"),
        Some("password,keyboard-interactive"),
        "{password}"
    );
    // ssh reads the backslash and the % back as they were.
    assert_eq!(
        value_of(&password, "user"),
        Some(r"DOMAIN\backup"),
        "{password}"
    );
    let zone = run(&aliases[2]);
    assert_eq!(value_of(&zone, "hostname"), Some("fe80::1%eth0"), "{zone}");
}
