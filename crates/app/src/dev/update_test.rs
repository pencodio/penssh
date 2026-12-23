//! PenSSH as `crates/core/tests/update_real.rs` runs it: it clicks Download and Restart now by
//! itself and writes what its window knows to `%LOCALAPPDATA%\penssh\update-test.log`. It does
//! nothing without the variables of `penssh_core::update::local_test`.

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use penssh_core::update::local_test;
use penssh_core::update::updater::{UpdateBanner, UpdateCommand, UpdateState, UpdateView};

use crate::main_window::MainWindow;

/// Answers the question of the test before anything of PenSSH starts.
pub fn print_isolation_if_asked() -> bool {
    let asked = std::env::args().nth(1).as_deref() == Some(local_test::ISOLATION_ARGUMENT);
    if asked {
        println!("{}", local_test::isolation().join("\n"));
    }
    asked
}

pub struct UpdateDriver {
    log: PathBuf,
    last_line: String,
}

impl UpdateDriver {
    pub fn start() -> Option<UpdateDriver> {
        local_test::server_port()?;
        Some(UpdateDriver {
            log: penssh_core::paths::local_data_dir()?.join("update-test.log"),
            last_line: String::new(),
        })
    }

    pub fn follow(&mut self, main: &mut MainWindow) {
        let view = main.updates.view();
        self.note(&describe(&view));
        // After an undo the same update would only fail again.
        if matches!(view.banner, Some(UpdateBanner::LastUpdate(_))) {
            return;
        }
        match view.state {
            UpdateState::Idle => main.updates.send(UpdateCommand::Check),
            UpdateState::Newer { .. } => main.updates.send(UpdateCommand::Download),
            UpdateState::Ready { .. } => {
                self.note("restart clicked");
                main.restart.clicked = true;
            }
            _ => {}
        }
    }

    fn note(&mut self, line: &str) {
        if line == self.last_line {
            return;
        }
        line.clone_into(&mut self.last_line);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis());
        let whole = format!(
            "{now}\t{}\t{}\t{line}\n",
            std::process::id(),
            penssh_core::VERSION
        );
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log);
        if let Ok(mut file) = file {
            let _ = file.write_all(whole.as_bytes());
        }
    }
}

fn describe(view: &UpdateView) -> String {
    let state = match &view.state {
        UpdateState::Downloading { version, .. } => format!("downloading {version}"),
        UpdateState::Installed(_) => "installed".to_owned(),
        UpdateState::Failed(failure) => format!("failed: {} {}", failure.title(), failure.reason),
        other => format!("{other:?}"),
    };
    format!("{state} | {:?} | {:?}", view.banner, view.stuck)
}
