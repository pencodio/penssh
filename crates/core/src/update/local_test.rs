//! What the feature `update-test` adds (docs/spec.md, Milestone 19, "Tests"): a server on this PC in
//! place of GitHub, for a debug build that a test runs with its own pipes and folders. Every rule
//! about addresses, sizes and digests stays: only the connection goes elsewhere.

/// `http://127.0.0.1:<port>`, nothing else.
pub const SERVER_VARIABLE: &str = "PENSSH_UPDATE_TEST_URL";

/// The argument that makes `penssh.exe` print [`isolation`] and end.
pub const ISOLATION_ARGUMENT: &str = "--update-test-isolation";

/// The port of the test server.
///
/// @return the port; None without the variable, and without a pipe suffix: then this PenSSH shares
///   its pipes and the mutex with the one that the user runs.
pub fn server_port() -> Option<u16> {
    crate::pipe_names::test_pipe_suffix()?;
    port_of(&std::env::var(SERVER_VARIABLE).ok()?)
}

fn port_of(url: &str) -> Option<u16> {
    let port = url.strip_prefix("http://127.0.0.1:")?;
    let digits_only = port.bytes().all(|byte| byte.is_ascii_digit());
    port.parse()
        .ok()
        .filter(|number| digits_only && *number != 0)
}

/// Every name and folder that this process would share with another PenSSH, one a line, so a test
/// can refuse to run it.
pub fn isolation() -> Vec<String> {
    let folders = [
        crate::paths::home_dir(),
        crate::paths::app_data_dir(),
        crate::paths::local_data_dir(),
        Some(std::env::temp_dir()),
    ];
    let folders = folders.into_iter().map(|folder| {
        let folder = folder.map(|folder| folder.display().to_string());
        format!("folder {}", folder.unwrap_or_default())
    });
    let names = [
        crate::pipe_names::control_pipe(),
        crate::agent::pipe::pipe_name(),
        crate::pipe_names::start_mutex(),
        crate::pipe_names::launch_mutex(),
        crate::pipe_names::update_mutex(),
    ];
    let names = names.into_iter().map(|name| format!("name {name}"));
    let port = server_port().unwrap_or(0);
    folders
        .chain(names)
        .chain([
            format!("port {port}"),
            format!("version {}", crate::VERSION),
        ])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::port_of;

    #[test]
    fn only_a_server_on_this_pc_can_stand_in_for_github() {
        assert_eq!(port_of("http://127.0.0.1:8080"), Some(8080));
        for url in [
            "",
            "http://127.0.0.1",
            "http://127.0.0.1:",
            "http://127.0.0.1:0",
            "http://127.0.0.1:65536",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:80/",
            "http://127.0.0.1:80@evil.example",
            "http://127.0.0.10:80",
            "http://localhost:80",
            "http://evil.example:80",
            "https://127.0.0.1:80",
        ] {
            assert_eq!(port_of(url), None, "{url}");
        }
    }

    #[test]
    fn without_the_variables_a_debug_build_does_not_update_itself() {
        assert_eq!(super::server_port(), None);
        assert_eq!(crate::update::UpdatePlaces::from_environment(), None);
    }
}
