//! The agent's named pipe: `\\.\pipe\penssh-agent-<Windows user name>`, open to the current user
//! only, served by `server.rs`.

use std::io;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

use super::security::PipeSecurity;
use super::server::{KeyRing, serve_connection};

/// The pipe name for the current Windows user.
///
/// @return `\\.\pipe\penssh-agent-<user>`.
pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    pipe_name_for(&user)
}

/// The pipe name for a Windows user name. Characters other than letters, digits, `-`, `_` and
/// `.` become `_`, so the name survives ssh's option parsing.
///
/// @param user the Windows user name.
/// @return `\\.\pipe\penssh-agent-<user>`.
pub fn pipe_name_for(user: &str) -> String {
    let safe: String = user
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!(r"\\.\pipe\{}-agent-{safe}", crate::APP_NAME)
}

/// The value of ssh's `-o IdentityAgent=` for a pipe. ssh reads `\` as an escape in option
/// values, so every backslash is doubled (checked with `ssh -G`).
///
/// @param pipe the pipe name: `\\.\pipe\penssh-agent-dev`.
/// @return `\\\\.\\pipe\\penssh-agent-dev`.
pub fn identity_agent_value(pipe: &str) -> String {
    pipe.replace('\\', r"\\")
}

/// A pipe that is listening for agent clients.
pub struct AgentPipe {
    name: String,
    security: PipeSecurity,
    next: NamedPipeServer,
}

impl AgentPipe {
    /// Creates the pipe as its first instance, so a second PenSSH (or any other program that got
    /// there first) cannot share the name. Needs a tokio runtime.
    ///
    /// @param name the pipe name.
    /// @return the pipe, or why it could not be created.
    pub fn create(name: &str) -> io::Result<AgentPipe> {
        let security = PipeSecurity::current_user_only()?;
        let next = create_instance(name, &security, true)?;
        Ok(AgentPipe {
            name: name.to_owned(),
            security,
            next,
        })
    }

    /// Accepts clients for ever, each served on its own task.
    ///
    /// @param ring the unlocked keys.
    /// @return only when a new pipe instance cannot be created.
    pub async fn run(mut self, ring: KeyRing) -> io::Result<()> {
        loop {
            self.next.connect().await?;
            let fresh = create_instance(&self.name, &self.security, false)?;
            let connected = std::mem::replace(&mut self.next, fresh);
            tokio::spawn(serve_connection(connected, ring.clone()));
        }
    }
}

/// Creates one instance of the pipe.
///
/// @param name the pipe name.
/// @param security the current-user-only security attributes.
/// @param first true for the first instance, which fails when the name is taken.
/// @return the instance.
fn create_instance(
    name: &str,
    security: &PipeSecurity,
    first: bool,
) -> io::Result<NamedPipeServer> {
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    // SAFETY: the security attributes live in `security`, which outlives the call.
    unsafe { options.create_with_security_attributes_raw(name, security.as_attributes_ptr()) }
}

#[cfg(test)]
mod tests {
    use super::{AgentPipe, identity_agent_value, pipe_name_for};

    #[test]
    fn pipe_names_are_safe_for_ssh() {
        assert_eq!(pipe_name_for("dev"), r"\\.\pipe\penssh-agent-dev");
        assert_eq!(pipe_name_for("John Doe"), r"\\.\pipe\penssh-agent-John_Doe");
        assert_eq!(
            identity_agent_value(r"\\.\pipe\penssh-agent-dev"),
            r"\\\\.\\pipe\\penssh-agent-dev"
        );
    }

    #[test]
    fn a_second_pipe_with_the_same_name_is_refused() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let name = format!(r"\\.\pipe\penssh-test-{}", crate::profiles::new_id(&[]));
            let first = AgentPipe::create(&name).unwrap();
            assert!(AgentPipe::create(&name).is_err());
            drop(first);
        });
    }
}
