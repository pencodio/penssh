//! The agent's named pipes, open to the current user only, served by `server.rs`: the pipe for
//! other programs, `\\.\pipe\penssh-agent-<Windows user name>`, and the pipe of PenSSH's own
//! terminals, the same name and 16 random hex digits (docs/spec.md, Milestone 11, "Two agent
//! pipes").

use std::io;
use std::time::Duration;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

use super::security::PipeSecurity;
use super::server::{KeyRing, serve_connection, serve_programs};

/// The agent pipe for other programs, for the current Windows user, with the test pipe suffix
/// of a debug build (`pipe_names::test_pipe_suffix`). PenSSH's own terminals use another pipe
/// (`pipe_names::terminal_pipe_for`).
///
/// @return `\\.\pipe\penssh-agent-<user>`.
pub fn pipe_name() -> String {
    crate::pipe_names::agent_pipe_for(
        &crate::pipe_names::current_user(),
        crate::pipe_names::test_pipe_suffix().as_deref(),
    )
}

/// The agent pipe name for a Windows user name, without a test suffix. Characters other than
/// letters, digits, `-`, `_` and `.` become `_`, so the name survives ssh's option parsing.
///
/// @param user the Windows user name.
/// @return `\\.\pipe\penssh-agent-<user>`.
pub fn pipe_name_for(user: &str) -> String {
    crate::pipe_names::agent_pipe_for(user, None)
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
    /// @return only when the pipe cannot get a listening instance back ([`accept_clients`]).
    pub async fn run(self, ring: KeyRing) -> io::Result<()> {
        let serve = |connected: NamedPipeServer| {
            tokio::spawn(serve_connection(connected, ring.clone()));
        };
        accept_clients(&self.name, &self.security, self.next, serve).await
    }

    /// Accepts clients of the pipe for other programs for ever: each is served on its own task,
    /// and its signatures go through the gate (docs/spec.md, Milestone 11, "Access control").
    ///
    /// @param ring the unlocked keys.
    /// @param slot where the gate is.
    /// @return only when the pipe cannot get a listening instance back ([`accept_clients`]).
    pub async fn run_for_programs(
        self,
        ring: KeyRing,
        slot: super::ProgramsSlot,
    ) -> io::Result<()> {
        let serve = |connected: NamedPipeServer| {
            let client = client_process_id(&connected);
            tokio::spawn(serve_programs(
                connected,
                client,
                ring.clone(),
                slot.clone(),
            ));
        };
        accept_clients(&self.name, &self.security, self.next, serve).await
    }
}

/// How many times in a row a new pipe instance is tried before the pipe gives up.
const RECREATE_ATTEMPTS: u32 = 6;

/// The wait before the second try to create a pipe instance; it doubles after each failure.
const RECREATE_FIRST_WAIT: Duration = Duration::from_millis(50);

/// Accepts the clients of a pipe for ever. A client that fails to connect costs only its own
/// instance: a new one listens and the loop goes on. A new instance that Windows refuses is tried
/// again after a short, growing wait.
///
/// @param name the pipe name.
/// @param security the current-user-only security attributes.
/// @param first the instance that already listens (made by `create`).
/// @param serve called with each connected instance; it starts serving it on its own task.
/// @return only when no listening instance could be made in [`RECREATE_ATTEMPTS`] tries: the
///   last error.
pub(crate) async fn accept_clients<F>(
    name: &str,
    security: &PipeSecurity,
    first: NamedPipeServer,
    serve: F,
) -> io::Result<()>
where
    F: FnMut(NamedPipeServer),
{
    let make = || create_instance(name, security, false);
    accept_with(name, first, make, serve).await
}

/// A listening pipe instance as the accept loop sees it, so tests can make a connect fail.
trait Listener {
    /// Waits until a client connects to this instance.
    ///
    /// @return Ok once a client is connected, or why the connect failed.
    fn wait_for_client(&self) -> impl Future<Output = io::Result<()>> + Send;
}

impl Listener for NamedPipeServer {
    /// Waits with `ConnectNamedPipe`.
    ///
    /// @return Ok once a client is connected, or the system error.
    fn wait_for_client(&self) -> impl Future<Output = io::Result<()>> + Send {
        self.connect()
    }
}

/// [`accept_clients`] with the instances and the way new ones are made given, so tests can make
/// them fail.
///
/// @param name the pipe name, for the messages.
/// @param first the instance that already listens.
/// @param make creates one more instance of the pipe.
/// @param serve called with each connected instance.
/// @return only when `make` failed [`RECREATE_ATTEMPTS`] times in a row: the last error.
async fn accept_with<L, M, F>(name: &str, first: L, mut make: M, mut serve: F) -> io::Result<()>
where
    L: Listener,
    M: FnMut() -> io::Result<L>,
    F: FnMut(L),
{
    let mut next = first;
    loop {
        match next.wait_for_client().await {
            Ok(()) => {
                let fresh = recreate_instance(name, &mut make).await?;
                let connected = std::mem::replace(&mut next, fresh);
                serve(connected);
            }
            Err(error) => {
                // Only the pipe name and the system error: nothing secret.
                eprintln!("PenSSH: a client of {name} could not connect: {error}");
                // The failed instance closes once its replacement listens.
                next = recreate_instance(name, &mut make).await?;
            }
        }
    }
}

/// Creates one more instance of a pipe, trying again with a growing wait when it fails.
///
/// @param name the pipe name, for the messages.
/// @param make creates the instance.
/// @return the instance, or the last error after [`RECREATE_ATTEMPTS`] tries.
async fn recreate_instance<L, M>(name: &str, make: &mut M) -> io::Result<L>
where
    M: FnMut() -> io::Result<L>,
{
    let mut wait = RECREATE_FIRST_WAIT;
    let mut attempt = 1;
    loop {
        match make() {
            Ok(instance) => return Ok(instance),
            Err(error) if attempt >= RECREATE_ATTEMPTS => return Err(error),
            Err(error) => {
                eprintln!("PenSSH: {name} could not make a new instance, trying again: {error}");
                tokio::time::sleep(wait).await;
                wait *= 2;
                attempt += 1;
            }
        }
    }
}

/// The process id of a pipe's client.
///
/// @param pipe the connected server end.
/// @return the id, or 0 when Windows does not tell.
pub fn client_process_id(pipe: &NamedPipeServer) -> u32 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;

    let mut pid: u32 = 0;
    // SAFETY: the pipe is connected and open; `pid` lives for the call.
    let read = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &raw mut pid) };
    if read == 0 { 0 } else { pid }
}

/// Creates one instance of the pipe.
///
/// @param name the pipe name.
/// @param security the current-user-only security attributes.
/// @param first true for the first instance, which fails when the name is taken.
/// @return the instance.
pub(crate) fn create_instance(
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
    use std::time::Duration;

    use std::io;

    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

    use super::{
        AgentPipe, Listener, accept_with, create_instance, identity_agent_value, pipe_name_for,
    };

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

    /// Opens a client of a pipe, waiting up to two seconds for an instance to listen.
    async fn open_client(name: &str) -> Option<NamedPipeClient> {
        for _ in 0..100 {
            match ClientOptions::new().open(name) {
                Ok(opened) => return Some(opened),
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        None
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn a_refused_new_instance_is_tried_again_and_the_pipe_goes_on() {
        runtime().block_on(async {
            let name = format!(r"\\.\pipe\penssh-test-{}", crate::profiles::new_id(&[]));
            let pipe = AgentPipe::create(&name).unwrap();
            // Windows refuses the next two instances, then gives them again.
            let mut refusals = 2;
            let security = pipe.security;
            let maker_name = name.clone();
            let make = move || {
                if refusals > 0 {
                    refusals -= 1;
                    return Err(io::Error::other("refused for the test"));
                }
                create_instance(&maker_name, &security, false)
            };
            let (served, mut connections) = tokio::sync::mpsc::unbounded_channel();
            let serve = move |connected| {
                let _ = served.send(connected);
            };
            let loop_name = name.clone();
            let server =
                tokio::spawn(async move { accept_with(&loop_name, pipe.next, make, serve).await });
            for _ in 0..2 {
                let client = open_client(&name).await;
                assert!(client.is_some(), "no pipe instance listens");
                let connected =
                    tokio::time::timeout(Duration::from_secs(5), connections.recv()).await;
                assert!(matches!(connected, Ok(Some(_))), "the pipe stopped");
            }
            assert!(!server.is_finished());
        });
    }

    /// A fake instance: the first fails to connect, the second connects, later ones wait for
    /// ever.
    struct FakeInstance(u32);

    impl Listener for FakeInstance {
        fn wait_for_client(&self) -> impl Future<Output = io::Result<()>> + Send {
            let number = self.0;
            async move {
                match number {
                    0 => Err(io::Error::other("the client went away")),
                    1 => Ok(()),
                    _ => std::future::pending().await,
                }
            }
        }
    }

    #[test]
    fn a_failed_connect_gets_a_new_instance_and_the_pipe_goes_on() {
        runtime().block_on(async {
            let mut made = 0;
            let make = move || {
                made += 1;
                Ok(FakeInstance(made))
            };
            let (served, mut connections) = tokio::sync::mpsc::unbounded_channel();
            let serve = move |connected: FakeInstance| {
                let _ = served.send(connected.0);
            };
            let server =
                tokio::spawn(
                    async move { accept_with("fake", FakeInstance(0), make, serve).await },
                );
            let connected = tokio::time::timeout(Duration::from_secs(5), connections.recv()).await;
            assert_eq!(connected.ok().flatten(), Some(1), "the pipe stopped");
            assert!(!server.is_finished());
        });
    }

    #[test]
    fn a_pipe_that_cannot_make_instances_any_more_returns_the_error() {
        runtime().block_on(async {
            let name = format!(r"\\.\pipe\penssh-test-{}", crate::profiles::new_id(&[]));
            let pipe = AgentPipe::create(&name).unwrap();
            let make = || Err(io::Error::other("refused for the test"));
            let serve = |_connected| {};
            let loop_name = name.clone();
            let server =
                tokio::spawn(async move { accept_with(&loop_name, pipe.next, make, serve).await });
            let _client = open_client(&name).await.unwrap();
            let ended = tokio::time::timeout(Duration::from_secs(10), server)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(ended.unwrap_err().to_string(), "refused for the test");
        });
    }
}
