//! The connection side of the SFTP task: connecting, the events of a connection, losing it and
//! closing it, and what follows a connection that is up.

use super::{
    Answers, Attempt, CLOSE_JOBS_WAIT, Core, Done, Event, Folder, GOODBYE_WAIT, Instant, Lister,
    Live, LogLevel, OpenPrompt, Side, Talk, connect, first_that_lists, opening_sender, remote_list,
    remote_start_tries, start_folder,
};

impl Core {
    /// Ends the connection and forgets this window's answers (the window closed, or the app
    /// quits). Unfinished transfers are paused, not cancelled: their jobs stop and keep their
    /// part files (on the server and on this PC), so they can be resumed later. This waits for
    /// the jobs at most [`CLOSE_JOBS_WAIT`] before the connection says goodbye. The copies of
    /// opened files are deleted (a copy its app still holds stays until PenSSH starts again).
    /// The engine waits for this before it stops.
    pub(super) async fn close(&mut self) {
        // First, so no listing starts while the window closes.
        self.watching.stop();
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
        if let Some(chmod) = self.chmod.take() {
            chmod.job.abort();
        }
        if let Ok(mut answers) = self.answers.lock() {
            *answers = Answers::default();
        }
        let edit_folders = self.transfers.edit_folders();
        let mut jobs = self.transfers.close();
        let _ = tokio::time::timeout(CLOSE_JOBS_WAIT, async {
            for job in &mut jobs {
                let _ = job.await;
            }
        })
        .await;
        for job in &jobs {
            job.abort();
        }
        // The paused rows and the part files the stopped jobs recorded go to the journal.
        if let Some(writer) = self.transfers.finish_journal() {
            let _ = writer.await;
        }
        // After the journal, and only for a short while: a slow places file never costs the
        // resume data the time to be written.
        self.save_last_folders().await;
        let _ = tokio::task::spawn_blocking(move || {
            for folder in edit_folders {
                let _ = std::fs::remove_dir_all(folder);
            }
        })
        .await;
        if let Some(live) = self.live.take() {
            let _ = tokio::time::timeout(GOODBYE_WAIT, async {
                for handle in live.handles.iter().rev() {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                }
            })
            .await;
        }
    }

    /// Drops the live connection after it was lost, saying goodbye to the server.
    pub(super) fn drop_live(&mut self) {
        self.lister = None;
        if let Some(live) = self.live.take() {
            tokio::spawn(async move {
                for handle in live.handles.iter().rev() {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "", "en")
                        .await;
                }
            });
        }
    }

    /// Starts a connection attempt for the link's current generation.
    pub(super) fn connect(&mut self) {
        if let Some(attempt) = self.attempt.take() {
            attempt.abort();
        }
        self.reply = None;
        self.snapshot.prompt = None;
        let generation = self.link.generation();
        let plan = self.setup.plan.clone();
        let settings = self.setup.settings.clone();
        let agent = self.setup.agent.clone();
        let answers = self.answers.clone();
        let talk = Talk::new(self.events.clone(), generation);
        let done = self.done.clone();
        self.attempt = Some(tokio::spawn(async move {
            let attempt = Attempt {
                plan: &plan,
                settings: &settings,
                agent: &agent,
                answers: &answers,
                talk: &talk,
            };
            let result = connect::connect(&attempt).await;
            let _ = done.send(Done::Connected { generation, result });
        }));
    }

    /// Handles an event of a connection.
    ///
    /// @param generation the attempt it belongs to.
    /// @param event the event.
    pub(super) fn event(&mut self, generation: u64, event: Event) {
        if generation != self.link.generation() {
            return;
        }
        match event {
            Event::Ask(prompt, reply) => {
                self.prompt_serial += 1;
                self.reply = Some(reply);
                self.snapshot.prompt = Some(OpenPrompt {
                    serial: self.prompt_serial,
                    prompt,
                });
            }
            Event::Log(level, text) => self.log(level, &text),
            Event::Lost(reason) => self.lost(&reason),
        }
    }

    /// The connection dropped.
    ///
    /// @param reason why.
    pub(super) fn lost(&mut self, reason: &str) {
        if !self.link.is_connected() {
            return;
        }
        self.transfers.disconnected();
        self.chmod_lost();
        self.drop_live();
        self.link
            .lost(Instant::now(), &crate::time::local_hours_minutes(), reason);
        self.log(LogLevel::Warning, &format!("Connection lost: {reason}"));
    }

    /// The chain is up: open the folder of before (after a reconnect) or the start folder.
    ///
    /// @param live the connection.
    pub(super) fn connected(&mut self, live: Live) {
        let reconnected = self.remote_folder.is_some();
        self.link.connected();
        // An unknown login folder stays unknown for the deletes (they fail closed); the start
        // folder falls back to `/`.
        let known_home = live.home.as_deref().map(Folder::from_remote_path);
        self.snapshot.remote.home = known_home.clone();
        let home = known_home
            .clone()
            .unwrap_or_else(|| Folder::from_remote_path("/"));
        let lister = Lister::new(
            live.listing.clone(),
            live.handles.last().cloned(),
            live.sftp.clone(),
        );
        self.lister = Some(lister.clone());
        if let Some(destination) = live.handles.last() {
            self.transfers
                .connected(destination.clone(), live.sftp.clone(), known_home);
        }
        self.live = Some(live);
        if reconnected {
            self.log(LogLevel::Info, "Reconnected");
        } else {
            self.log(
                LogLevel::Info,
                &format!("Connected to {}.", self.snapshot.address),
            );
        }
        let start = start_folder(&self.setup.plan.remote_folder, &home);
        let previous = self.remote_folder.clone();
        let places = self.places.clone();
        let request = self.request(Side::Remote);
        let done = self.done.clone();
        tokio::spawn(async move {
            // After a reconnect the folder of before opens; the last folder only when the
            // window opens.
            let last = if previous.is_none() {
                tokio::task::spawn_blocking(move || {
                    places
                        .host
                        .as_deref()
                        .and_then(|host| places.store.last_folders(host).remote)
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let tries = remote_start_tries(previous, last.as_deref(), start, home);
            let trying = opening_sender(&done, Side::Remote, request);
            let outcome = first_that_lists(
                tries,
                |folder| {
                    let lister = lister.clone();
                    async move { remote_list(&lister, folder).await }
                },
                trying,
            )
            .await;
            outcome.send(&done, Side::Remote, request);
        });
    }
}
