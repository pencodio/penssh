//! Connects the main window (`ui/main-window.slint`) to its data.
//! Design screens: 1.1, 1.1b, 1.2, 1.3, 1.4.
//!
//! For now the window shows the fixture hosts and keys from `penssh_core::fixtures`; the
//! profile store, `~/.ssh/config` and the agent come with later milestones.

use std::cell::RefCell;
use std::rc::Rc;

use penssh_core::fixtures::{self, HostFixture, LoginKind as FixtureLogin};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::ui::{HostRow, KeyRow, LoginKind, MainWindow, ProfileForm, SftpWindow};

/// Everything the main window's callbacks share.
struct MainState {
    profiles: Vec<HostFixture>,
    config_hosts: Vec<HostFixture>,
    /// The selected profile, by its index in `profiles`.
    selected: Option<usize>,
    /// The current search text.
    search: String,
    /// SFTP windows opened from this window, kept alive while they are open.
    sftp_windows: Vec<SftpWindow>,
}

/// Opens the main window filled with fixture data, as on screen 1.1.
///
/// @return the window, not yet shown.
pub fn open_fixture_window() -> Result<MainWindow, slint::PlatformError> {
    let window = MainWindow::new()?;
    window.set_app_name(penssh_core::DISPLAY_NAME.into());
    window.set_app_version(env!("CARGO_PKG_VERSION").into());

    let state = Rc::new(RefCell::new(MainState {
        profiles: fixtures::profiles(),
        config_hosts: fixtures::config_hosts(),
        selected: Some(0),
        search: String::new(),
        sftp_windows: Vec::new(),
    }));
    window.set_profile_total(count(state.borrow().profiles.len()));
    window.set_config_total(count(state.borrow().config_hosts.len()));
    show_hosts(&window, &state.borrow());

    let keys: Vec<KeyRow> = fixtures::keys()
        .into_iter()
        .map(|key| KeyRow {
            name: key.name.into(),
            key_type: key.key_type.into(),
            detail: format!("{} · {}", key.path, key.fingerprint).into(),
            unlocked: key.unlocked_minutes_left.is_some(),
            lock_note: key.unlocked_minutes_left.map(|minutes| format!("locks in {minutes} min")).unwrap_or_default().into(),
            warning: key.warning.into(),
        })
        .collect();
    let unlocked = keys.iter().filter(|key| key.unlocked).count();
    window.set_unlocked_keys(count(unlocked));
    window.set_keys(ModelRc::new(VecModel::from(keys)));
    window.set_agent_pipe(r"\\.\pipe\penssh-agent-<user>".into());

    let weak = window.as_weak();
    let state_for_search = state.clone();
    window.on_search_edited(move |text| {
        let Some(window) = weak.upgrade() else { return };
        let mut state = state_for_search.borrow_mut();
        state.search = text.to_string();
        show_hosts(&window, &state);
    });

    let weak = window.as_weak();
    let state_for_press = state.clone();
    window.on_profile_pressed(move |row| {
        let Some(window) = weak.upgrade() else { return };
        let mut state = state_for_press.borrow_mut();
        state.selected = profile_index_of_row(&state, row);
        show_hosts(&window, &state);
    });

    let weak = window.as_weak();
    let state_for_edit = state.clone();
    window.on_edit_profile(move |row| {
        let Some(window) = weak.upgrade() else { return };
        let state = state_for_edit.borrow();
        if let Some(profile) = profile_index_of_row(&state, row).and_then(|index| state.profiles.get(index)) {
            window.set_profile_form(profile_form(profile));
            window.set_dialog(crate::ui::MainDialog::Profile);
        }
    });

    let state_for_sftp = state;
    window.on_open_sftp(move |_name| {
        // Every host opens the same fixture SFTP window until real connections exist.
        match crate::sftp_window::open_fixture_window() {
            Ok(sftp) => {
                if sftp.show().is_ok() {
                    state_for_sftp.borrow_mut().sftp_windows.push(sftp);
                }
            }
            Err(error) => eprintln!("could not open the SFTP window: {error}"),
        }
    });

    window.set_profile_form(profile_form(&fixtures::profiles()[1]));
    Ok(window)
}

/// Fills the two host lists, filtered and marked by the search text.
///
/// @param window the main window.
/// @param state the hosts, the selection and the search text.
fn show_hosts(window: &MainWindow, state: &MainState) {
    let mut profile_rows = Vec::new();
    for (index, host) in state.profiles.iter().enumerate() {
        if let Some(mut row) = host_row(host, &state.search, false) {
            row.selected = state.search.is_empty() && state.selected == Some(index);
            profile_rows.push(row);
        }
    }
    let config_rows: Vec<HostRow> =
        state.config_hosts.iter().filter_map(|host| host_row(host, &state.search, true)).collect();
    window.set_profiles(ModelRc::new(VecModel::from(profile_rows)));
    window.set_config_hosts(ModelRc::new(VecModel::from(config_rows)));
}

/// Builds a host row, or None when the host does not match the search.
///
/// @param host the host.
/// @param search the search text; empty matches everything.
/// @param from_config true for a host of `~/.ssh/config`.
/// @return the row with the match split out, or None.
fn host_row(host: &HostFixture, search: &str, from_config: bool) -> Option<HostRow> {
    let address = if host.port == 22 { host.address.to_owned() } else { format!("{}:{}", host.address, host.port) };
    let name_parts = split_match(host.name, search);
    let address_parts = split_match(&address, search);
    if !search.is_empty() && name_parts.1.is_empty() && address_parts.1.is_empty() {
        return None;
    }
    let (login, login_kind) = match host.login {
        FixtureLogin::Key => (host.login_text.to_owned(), LoginKind::Key),
        FixtureLogin::Password => ("Password".to_owned(), LoginKind::Password),
        FixtureLogin::Other => (host.login_text.to_owned(), LoginKind::Other),
    };
    Some(HostRow {
        name_before: name_parts.0,
        name_match: name_parts.1,
        name_after: name_parts.2,
        address_before: address_parts.0,
        address_match: address_parts.1,
        address_after: address_parts.2,
        login: login.into(),
        login_kind,
        from_config,
        selected: false,
    })
}

/// Splits a text around the first case-insensitive match of the search text.
///
/// @param text the text to search in.
/// @param search the search text.
/// @return the part before the match, the match, and the part after; the whole text comes first
///   when there is no match.
fn split_match(text: &str, search: &str) -> (SharedString, SharedString, SharedString) {
    if search.is_empty() {
        return (text.into(), SharedString::new(), SharedString::new());
    }
    let lower_text = text.to_lowercase();
    let lower_search = search.to_lowercase();
    // Lower-casing can change byte lengths for some scripts; only use the position when it is
    // still a valid split of the original text.
    match lower_text.find(&lower_search) {
        Some(start)
            if lower_text.len() == text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(start + search.len()) =>
        {
            let end = start + search.len();
            (text[..start].into(), text[start..end].into(), text[end..].into())
        }
        _ => (text.into(), SharedString::new(), SharedString::new()),
    }
}

/// Finds which profile a row of the (possibly filtered) profile list shows.
///
/// @param state the hosts and the search text.
/// @param row the row index.
/// @return the index in `state.profiles`, or None.
fn profile_index_of_row(state: &MainState, row: i32) -> Option<usize> {
    let row = usize::try_from(row).ok()?;
    state
        .profiles
        .iter()
        .enumerate()
        .filter(|(_, host)| host_row(host, &state.search, false).is_some())
        .nth(row)
        .map(|(index, _)| index)
}

/// Fills the Edit profile form from a profile.
///
/// @param profile the profile.
/// @return the form.
fn profile_form(profile: &HostFixture) -> ProfileForm {
    let (user, host) = profile.address.split_once('@').unwrap_or(("", profile.address));
    let login = match profile.login {
        FixtureLogin::Key => 0,
        FixtureLogin::Password => 1,
        FixtureLogin::Other => 2,
    };
    ProfileForm {
        name: profile.name.into(),
        host: host.into(),
        port: profile.port.to_string().into(),
        user: user.into(),
        login,
        key_file: if login == 0 { format!("~/.ssh/{}", profile.login_text).into() } else { SharedString::new() },
        proxy_jump: SharedString::new(),
        terminal: "Windows Terminal".into(),
        remote_folder: "/var/www/shop".into(),
    }
}

/// Converts a count for a Slint `int` property.
///
/// @param value the count.
/// @return the count, or i32::MAX when it does not fit.
fn count(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Puts the main window in one of the states of the design screens.
///
/// @param window the main window from `open_fixture_window`.
/// @param screen the design screen number: 1.1, 1.1b, 1.2, 1.3 or 1.4.
/// @return false when the screen is not a main window screen.
#[cfg(feature = "design-preview")]
pub fn show_screen(window: &MainWindow, screen: &str) -> bool {
    match screen {
        "1.1" => {}
        "1.1b" => {
            window.set_search("st".into());
            window.invoke_search_edited("st".into());
        }
        "1.2" => window.set_dialog(crate::ui::MainDialog::Profile),
        "1.3" => window.set_page(crate::ui::MainPage::Keys),
        "1.4" => window.set_dialog(crate::ui::MainDialog::About),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::split_match;

    #[test]
    fn splits_around_the_match() {
        let (before, hit, after) = split_match("shop-staging", "st");
        assert_eq!((before.as_str(), hit.as_str(), after.as_str()), ("shop-", "st", "aging"));
        let (before, hit, after) = split_match("web-01", "st");
        assert_eq!((before.as_str(), hit.as_str(), after.as_str()), ("web-01", "", ""));
    }
}
