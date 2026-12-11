//! `penssh list [--json]` (docs/spec.md, Milestone 11): the profiles, read from
//! `profiles.toml`; PenSSH need not run. No secrets and no paths of private key files.

use penssh_core::other_programs::alias;
use penssh_core::profiles::{Login, Profile};
use serde::Serialize;

use crate::commands::{Audience, Command, unknown_option};
use crate::context::Context;
use crate::exit::{Exit, Failure, Outcome};
use crate::output::{ascii_json, ascii_line};

/// `penssh list [--json]`.
pub const COMMAND: Command = Command {
    name: "list",
    usage: "penssh list [--json]",
    description: &["The profiles: host name for ssh, login (key or password), user@host:port."],
    audience: Audience::People,
    run: run_list,
};

/// The JSON output.
#[derive(Debug, Serialize)]
struct ListJson {
    format: u32,
    profiles: Vec<ProfileJson>,
}

/// One profile in the JSON output.
#[derive(Debug, Serialize)]
struct ProfileJson {
    /// The alias, the host name for ssh.
    host: String,
    name: String,
    hostname: String,
    port: u16,
    user: String,
    login: Login,
    proxy_jump: String,
    key: Option<KeyJson>,
}

/// A profile's key in the JSON output.
#[derive(Debug, Serialize)]
struct KeyJson {
    name: String,
    /// The type chip: "ED25519", "RSA 4096"; null when it cannot be read.
    #[serde(rename = "type")]
    type_label: Option<String>,
    /// `SHA256:...`; null when the public part is unknown.
    fingerprint: Option<String>,
    /// True for a key kept in PenSSH's key store (always false until the key store exists).
    stored: bool,
}

/// Prints the profiles as a table or as JSON.
///
/// @param context the command's context.
/// @param args the words after `list`: none or `--json`.
/// @return 0, or the failure (2 for a wrong word, 7 for a file that cannot be read).
fn run_list(context: &mut Context, args: &[String]) -> Outcome {
    let mut json = false;
    for word in args {
        if word == "--json" {
            json = true;
        } else {
            return Err(unknown_option(COMMAND.name, word));
        }
    }
    let profiles = crate::profiles::load(context)?;
    let aliases = alias::aliases(&profiles);
    let entries: Vec<ProfileJson> = profiles
        .iter()
        .zip(aliases)
        .map(|(profile, alias)| profile_json(context, profile, alias))
        .collect();
    let text = if json {
        let whole = ListJson {
            format: 1,
            profiles: entries,
        };
        let mut text = ascii_json(&whole).map_err(|error| {
            Failure::new(
                Exit::ProfilesUnreadable,
                format!("the profiles could not be written as JSON: {error}."),
            )
        })?;
        text.push('\n');
        text
    } else {
        table(&entries)
    };
    let _ = context.out.write_all(text.as_bytes());
    let _ = context.out.flush();
    Ok(0)
}

/// One profile as the list shows it. Reads the key file's public part, never its secret.
///
/// @param context the command's context.
/// @param profile the profile.
/// @param alias its alias.
/// @return the entry.
fn profile_json(context: &Context, profile: &Profile, alias: String) -> ProfileJson {
    let key = crate::profiles::key_file(profile, context).map(|file| {
        let info = penssh_core::agent::key_info::check_key_file(&file).ok();
        KeyJson {
            name: crate::profiles::key_name(&file),
            type_label: info.as_ref().and_then(|info| info.type_label()),
            fingerprint: info.as_ref().and_then(|info| info.fingerprint()),
            stored: false,
        }
    });
    ProfileJson {
        host: alias,
        name: profile.name.clone(),
        hostname: profile.host.clone(),
        port: profile.port,
        user: profile.user.clone(),
        login: profile.login,
        proxy_jump: profile.proxy_jump.clone(),
        key,
    }
}

/// The text table: `HOST  LOGIN  ADDRESS  KEY`, one line per profile, columns two spaces apart.
///
/// @param entries the profiles.
/// @return the text, in ASCII.
fn table(entries: &[ProfileJson]) -> String {
    let mut rows: Vec<[String; 4]> = vec![[
        "HOST".to_owned(),
        "LOGIN".to_owned(),
        "ADDRESS".to_owned(),
        "KEY".to_owned(),
    ]];
    for entry in entries {
        let login = match entry.login {
            Login::Key => "key",
            Login::Password => "password",
        };
        let key = entry
            .key
            .as_ref()
            .map_or_else(|| "none".to_owned(), |key| key.name.clone());
        rows.push([
            ascii_line(&entry.host),
            login.to_owned(),
            ascii_line(&penssh_core::profiles::address_text(
                &entry.user,
                &entry.hostname,
                entry.port,
            )),
            ascii_line(&key),
        ]);
    }
    let mut widths = [0_usize; 4];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.len());
        }
    }
    let mut text = String::new();
    for row in &rows {
        let mut line = String::new();
        for (column, (cell, width)) in row.iter().zip(widths).enumerate() {
            if column > 0 {
                line.push_str("  ");
            }
            line.push_str(&format!("{cell:<width$}"));
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use crate::test_support::{TestSetup, profile};
    use penssh_core::profiles::Login;

    #[test]
    fn the_table_lists_alias_login_address_and_key_name() {
        let setup = TestSetup::new("list-table");
        let key = setup.write_key("servers_ed25519");
        let mut web = profile("web-01", Login::Key, &key);
        web.user = "deploy".to_owned();
        let mut shop = profile("Shop staging", Login::Key, "");
        shop.port = 2222;
        let pw = profile("DB (backup)", Login::Password, "");
        setup.write_profiles(&[web, shop, pw]);
        let result = setup.run(&["list"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert_eq!(
            result.out,
            "HOST          LOGIN     ADDRESS                        KEY\n\
             web-01        key       deploy@web-01.example.com      servers_ed25519\n\
             shop-staging  key       shop-staging.example.com:2222  none\n\
             db-backup     password  db-backup.example.com          none\n"
        );
        assert_eq!(result.err, "");
    }

    #[test]
    fn json_has_format_first_and_no_key_paths() {
        let setup = TestSetup::new("list-json");
        let key = setup.write_key("servers_ed25519");
        let mut web = profile("Máy chủ", Login::Key, &key);
        web.proxy_jump = "bastion".to_owned();
        let broken = profile("broken", Login::Key, "~/.ssh/missing_key");
        setup.write_profiles(&[web, broken, profile("db", Login::Password, "")]);
        let result = setup.run(&["list", "--json"]);
        assert_eq!(result.code, 0, "{}", result.err);
        assert!(result.out.is_ascii(), "{}", result.out);
        assert!(result.out.trim_start().starts_with("{\n  \"format\": 1,"));
        assert!(!result.out.contains(".ssh"), "{}", result.out);
        let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        let profiles = value["profiles"].as_array().unwrap();
        assert_eq!(profiles.len(), 3);
        let first = &profiles[0];
        assert_eq!(first["host"], "m-y-ch");
        assert_eq!(first["name"], "Máy chủ");
        assert_eq!(first["hostname"], "m-y-ch.example.com");
        assert_eq!(first["port"], 22);
        assert_eq!(first["login"], "key");
        assert_eq!(first["proxy_jump"], "bastion");
        assert_eq!(first["key"]["name"], "servers_ed25519");
        assert_eq!(first["key"]["type"], "ED25519");
        assert!(
            first["key"]["fingerprint"]
                .as_str()
                .unwrap()
                .starts_with("SHA256:")
        );
        assert_eq!(first["key"]["stored"], false);
        // A key file that cannot be read keeps its name; type and fingerprint are null.
        assert_eq!(profiles[1]["key"]["name"], "missing_key");
        assert!(profiles[1]["key"]["type"].is_null());
        assert!(profiles[1]["key"]["fingerprint"].is_null());
        assert_eq!(profiles[2]["login"], "password");
        assert!(profiles[2]["key"].is_null());
    }

    #[test]
    fn a_wrong_word_and_an_unreadable_file_fail_with_their_codes() {
        let setup = TestSetup::new("list-errors");
        let result = setup.run(&["list", "--all"]);
        assert_eq!(result.code, 2);
        assert_eq!(
            result.err,
            "penssh: \"penssh list\" does not take \"--all\". Run \"penssh --help\" to see the commands.\n"
        );

        // No file: no profiles, only the header.
        let result = setup.run(&["list"]);
        assert_eq!(result.code, 0);
        assert_eq!(result.out, "HOST  LOGIN  ADDRESS  KEY\n");

        std::fs::write(setup.profiles_file(), "[[profile]]\nid = \n").unwrap();
        let result = setup.run(&["list", "--json"]);
        assert_eq!(result.code, 7);
        assert_eq!(result.out, "");
        let line = result.err.trim_end();
        assert!(line.starts_with("penssh: "), "{line}");
        assert!(
            line.contains("profiles.toml could not be read: line 2"),
            "{line}"
        );
        assert!(line.ends_with('.'), "{line}");
        assert!(line.is_ascii());
    }
}
