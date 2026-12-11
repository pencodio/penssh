//! Host names for ssh (docs/spec.md, Milestone 11, "Host names"): every profile has an alias,
//! made from its name and never stored, that the generated ssh config and the `penssh` command
//! know it by.

use crate::profiles::Profile;

/// The alias of an empty or unusable name.
pub const EMPTY_ALIAS: &str = "profile";

/// The alias a name gives before clashes are counted: lower-case ASCII letters, digits, `.`, `_`
/// and `-`; any other character becomes `-`, runs of `-` become one, and `-` and `.` are trimmed
/// at both ends.
///
/// @param name the profile's name: "Shop staging".
/// @return the alias: `shop-staging`, or `profile` when nothing is left.
pub fn base_alias(name: &str) -> String {
    let mut alias = String::with_capacity(name.len());
    for character in name.chars() {
        let kept = if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
            character.to_ascii_lowercase()
        } else {
            '-'
        };
        if kept == '-' && alias.ends_with('-') {
            continue;
        }
        alias.push(kept);
    }
    let trimmed = alias.trim_matches(|character| character == '-' || character == '.');
    if trimmed.is_empty() {
        EMPTY_ALIAS.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The aliases of every profile, in `profiles.toml` order. When an earlier profile has the same
/// alias, `-2`, `-3`… is added.
///
/// @param profiles the profiles in their saved order.
/// @return one alias per profile, in the same order.
pub fn aliases(profiles: &[Profile]) -> Vec<String> {
    let mut taken: Vec<String> = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let base = base_alias(&profile.name);
        let mut alias = base.clone();
        let mut number = 2;
        while taken.contains(&alias) {
            alias = format!("{base}-{number}");
            number += 1;
        }
        taken.push(alias);
    }
    taken
}

/// Finds the profile a host name given to `penssh` or the control pipe means: its alias first,
/// then its name, ignoring case.
///
/// @param profiles the profiles in their saved order.
/// @param host the host name as given: "web-01", "Shop staging".
/// @return the profile's place in the list, or None when none matches.
pub fn find_profile(profiles: &[Profile], host: &str) -> Option<usize> {
    let aliases = aliases(profiles);
    aliases
        .iter()
        .position(|alias| alias.eq_ignore_ascii_case(host))
        .or_else(|| {
            let wanted = host.to_lowercase();
            profiles
                .iter()
                .position(|profile| profile.name.to_lowercase() == wanted)
        })
}

#[cfg(test)]
mod tests {
    use super::{aliases, base_alias, find_profile};
    use crate::profiles::{Login, Profile};

    /// A profile with only a name.
    fn named(name: &str) -> Profile {
        Profile {
            id: format!("id-{name}"),
            name: name.to_owned(),
            host: "example.com".to_owned(),
            port: 22,
            user: String::new(),
            login: Login::Key,
            key_file: String::new(),
            proxy_jump: String::new(),
            terminal: None,
            remote_folder: String::new(),
        }
    }

    #[test]
    fn the_spec_examples() {
        assert_eq!(base_alias("web-01"), "web-01");
        assert_eq!(base_alias("Shop staging"), "shop-staging");
        assert_eq!(base_alias("DB (backup)"), "db-backup");
    }

    #[test]
    fn other_characters_become_one_dash_and_the_ends_are_trimmed() {
        assert_eq!(base_alias("a  /  b"), "a-b");
        assert_eq!(base_alias("--web.01.."), "web.01");
        assert_eq!(base_alias(".hidden_host-"), "hidden_host");
        assert_eq!(base_alias("A_B.C-D"), "a_b.c-d");
    }

    #[test]
    fn empty_and_non_ascii_names() {
        assert_eq!(base_alias(""), "profile");
        assert_eq!(base_alias("   "), "profile");
        assert_eq!(base_alias("..--.."), "profile");
        assert_eq!(base_alias("Máy chủ"), "m-y-ch");
        assert_eq!(base_alias("服务器"), "profile");
        assert_eq!(base_alias("Ünïcode 2"), "n-code-2");
    }

    #[test]
    fn a_clash_with_an_earlier_profile_gets_a_number() {
        let profiles = [
            named("Web"),
            named("web!"),
            named("WEB?"),
            named("web-2"),
            named(""),
            named("服务器"),
        ];
        assert_eq!(
            aliases(&profiles),
            ["web", "web-2", "web-3", "web-2-2", "profile", "profile-2"]
        );
    }

    #[test]
    fn a_host_is_found_by_alias_then_name_ignoring_case() {
        let profiles = [
            named("Shop staging"),
            named("DB (backup)"),
            named("db-backup"),
        ];
        assert_eq!(find_profile(&profiles, "shop-staging"), Some(0));
        assert_eq!(find_profile(&profiles, "SHOP-STAGING"), Some(0));
        assert_eq!(find_profile(&profiles, "shop staging"), Some(0));
        // The alias wins over another profile's name: "db-backup" is the alias of the second
        // profile, and the name of the third (whose alias is db-backup-2).
        assert_eq!(find_profile(&profiles, "db-backup"), Some(1));
        assert_eq!(find_profile(&profiles, "db-backup-2"), Some(2));
        assert_eq!(find_profile(&profiles, "DB (Backup)"), Some(1));
        assert_eq!(find_profile(&profiles, "nothing"), None);
    }
}
