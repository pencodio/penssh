//! The connection state of an SFTP window and the automatic reconnect of the brief: a first
//! connection that fails stops with Retry (screen 2.1d); a connection that was up and drops tries
//! again after 2, 5, 10, 20 and 30 s (screen 2.5b), then gives up (screen 2.5). Time is passed
//! in, so tests use a fake clock.

use std::time::{Duration, Instant};

/// Seconds to wait before each automatic attempt.
pub const DELAYS: [u64; 5] = [2, 5, 10, 20, 30];

/// What the window shows about the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// The first connection is being made.
    Connecting,
    Connected,
    /// The first connection failed (screen 2.1d).
    Failed {
        reason: String,
    },
    /// Lost, and trying again by itself (screen 2.5b).
    Reconnecting {
        /// "14:32".
        lost_at: String,
        reason: String,
        /// The attempt running or waiting, from 1.
        attempt: usize,
        attempts: usize,
        /// When the next attempt starts; None while one runs.
        next_attempt_at: Option<Instant>,
    },
    /// Lost, and the attempts gave up or were stopped (screen 2.5).
    Disconnected {
        lost_at: String,
        reason: String,
        attempts: usize,
    },
}

impl ConnectionState {
    /// Tells whether the remote pane can be used.
    ///
    /// @return true when connected.
    pub fn is_connected(&self) -> bool {
        *self == ConnectionState::Connected
    }
}

/// Where the connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// A first connection (or a Retry after it failed) runs.
    Connecting,
    Connected,
    Failed(String),
    /// Waiting for an automatic attempt.
    Waiting {
        attempt: usize,
        at: Instant,
    },
    /// An automatic attempt (or Reconnect now) runs.
    Trying {
        attempt: usize,
    },
    Disconnected,
}

/// The connection state machine.
#[derive(Debug, Clone)]
pub struct Link {
    phase: Phase,
    /// When and why the connection was lost.
    lost_at: String,
    lost_reason: String,
    /// Counts the connection attempts; events of older attempts are ignored.
    generation: u64,
}

impl Default for Link {
    fn default() -> Self {
        Link::new()
    }
}

impl Link {
    /// A link that starts connecting: call `generation` for the first attempt.
    ///
    /// @return the link.
    pub fn new() -> Link {
        Link {
            phase: Phase::Connecting,
            lost_at: String::new(),
            lost_reason: String::new(),
            generation: 1,
        }
    }

    /// The number of the current connection attempt.
    ///
    /// @return the generation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Tells whether an attempt runs (so its events count).
    ///
    /// @return true while connecting.
    pub fn is_trying(&self) -> bool {
        matches!(self.phase, Phase::Connecting | Phase::Trying { .. })
    }

    /// Tells whether the connection is up.
    ///
    /// @return true when connected.
    pub fn is_connected(&self) -> bool {
        self.phase == Phase::Connected
    }

    /// The attempt connected.
    pub fn connected(&mut self) {
        self.phase = Phase::Connected;
    }

    /// The attempt failed.
    ///
    /// @param now the time.
    /// @param reason the sentence.
    /// @param retry_can_help false for host key and login failures: no more automatic attempts.
    pub fn failed(&mut self, now: Instant, reason: &str, retry_can_help: bool) {
        match self.phase {
            Phase::Connecting => self.phase = Phase::Failed(reason.to_owned()),
            Phase::Trying { attempt } => {
                reason.clone_into(&mut self.lost_reason);
                if retry_can_help && attempt < DELAYS.len() {
                    self.wait(now, attempt + 1);
                } else {
                    self.phase = Phase::Disconnected;
                }
            }
            _ => {}
        }
    }

    /// The connection dropped after it was up.
    ///
    /// @param now the time.
    /// @param lost_at the wall-clock time for the banner ("14:32").
    /// @param reason why.
    pub fn lost(&mut self, now: Instant, lost_at: &str, reason: &str) {
        if self.phase != Phase::Connected {
            return;
        }
        lost_at.clone_into(&mut self.lost_at);
        reason.clone_into(&mut self.lost_reason);
        self.wait(now, 1);
    }

    /// Moves time on.
    ///
    /// @param now the time.
    /// @return true when an automatic attempt must start now.
    pub fn tick(&mut self, now: Instant) -> bool {
        if let Phase::Waiting { attempt, at } = self.phase
            && now >= at
        {
            self.start(Phase::Trying { attempt });
            return true;
        }
        false
    }

    /// Retry (2.1d), Reconnect (2.5) or Reconnect now (2.5b).
    ///
    /// @return true when an attempt must start now.
    pub fn reconnect_now(&mut self) -> bool {
        match self.phase {
            Phase::Failed(_) => self.start(Phase::Connecting),
            Phase::Waiting { attempt, .. } => self.start(Phase::Trying { attempt }),
            // Reconnect after giving up starts the attempts over.
            Phase::Disconnected => self.start(Phase::Trying { attempt: 1 }),
            _ => return false,
        }
        true
    }

    /// Stop (2.5b): no more attempts; a running one is dropped.
    pub fn stop(&mut self) {
        if matches!(self.phase, Phase::Waiting { .. } | Phase::Trying { .. }) {
            self.generation += 1;
            self.phase = Phase::Disconnected;
        }
    }

    /// What the window shows.
    ///
    /// @return the state.
    pub fn state(&self) -> ConnectionState {
        match &self.phase {
            Phase::Connecting => ConnectionState::Connecting,
            Phase::Connected => ConnectionState::Connected,
            Phase::Failed(reason) => ConnectionState::Failed {
                reason: reason.clone(),
            },
            Phase::Waiting { attempt, at } => ConnectionState::Reconnecting {
                lost_at: self.lost_at.clone(),
                reason: self.lost_reason.clone(),
                attempt: *attempt,
                attempts: DELAYS.len(),
                next_attempt_at: Some(*at),
            },
            Phase::Trying { attempt } => ConnectionState::Reconnecting {
                lost_at: self.lost_at.clone(),
                reason: self.lost_reason.clone(),
                attempt: *attempt,
                attempts: DELAYS.len(),
                next_attempt_at: None,
            },
            Phase::Disconnected => ConnectionState::Disconnected {
                lost_at: self.lost_at.clone(),
                reason: self.lost_reason.clone(),
                attempts: DELAYS.len(),
            },
        }
    }

    /// Waits for an automatic attempt.
    ///
    /// @param now the time.
    /// @param attempt the attempt, from 1.
    fn wait(&mut self, now: Instant, attempt: usize) {
        let seconds = DELAYS.get(attempt - 1).copied().unwrap_or(30);
        self.phase = Phase::Waiting {
            attempt,
            at: now + Duration::from_secs(seconds),
        };
    }

    /// Starts an attempt with a new generation.
    ///
    /// @param phase Connecting or Trying.
    fn start(&mut self, phase: Phase) {
        self.generation += 1;
        self.phase = phase;
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionState, DELAYS, Link};
    use std::time::{Duration, Instant};

    #[test]
    fn a_first_failure_does_not_retry() {
        let start = Instant::now();
        let mut link = Link::new();
        assert_eq!(link.state(), ConnectionState::Connecting);
        link.failed(start, "Connection refused.", true);
        assert_eq!(
            link.state(),
            ConnectionState::Failed {
                reason: "Connection refused.".to_owned()
            }
        );
        assert!(!link.tick(start + Duration::from_secs(600)));
        let before = link.generation();
        assert!(link.reconnect_now());
        assert_eq!(link.state(), ConnectionState::Connecting);
        assert!(link.generation() > before);
    }

    #[test]
    fn a_lost_connection_retries_after_the_delays_then_gives_up() {
        let mut now = Instant::now();
        let mut link = Link::new();
        link.connected();
        link.lost(now, "14:32", "Connection reset by the server.");
        for (index, delay) in DELAYS.iter().enumerate() {
            match link.state() {
                ConnectionState::Reconnecting {
                    attempt,
                    attempts,
                    next_attempt_at,
                    ..
                } => {
                    assert_eq!(attempt, index + 1);
                    assert_eq!(attempts, 5);
                    assert_eq!(next_attempt_at, Some(now + Duration::from_secs(*delay)));
                }
                other => panic!("expected reconnecting, got {other:?}"),
            }
            assert!(!link.tick(now + Duration::from_secs(delay - 1)));
            now += Duration::from_secs(*delay);
            assert!(link.tick(now));
            assert!(link.is_trying());
            link.failed(now, "Connection timed out.", true);
        }
        assert_eq!(
            link.state(),
            ConnectionState::Disconnected {
                lost_at: "14:32".to_owned(),
                reason: "Connection timed out.".to_owned(),
                attempts: 5
            }
        );
        // Reconnect starts over at attempt 1 and can connect.
        assert!(link.reconnect_now());
        link.connected();
        assert!(link.state().is_connected());
    }

    #[test]
    fn login_failures_and_stop_end_the_attempts() {
        let now = Instant::now();
        let mut link = Link::new();
        link.connected();
        link.lost(now, "09:00", "Keepalive timed out.");
        assert!(link.reconnect_now());
        link.failed(now, "Login failed.", false);
        assert!(matches!(link.state(), ConnectionState::Disconnected { .. }));

        let mut link = Link::new();
        link.connected();
        link.lost(now, "09:00", "Keepalive timed out.");
        let before = link.generation();
        link.stop();
        assert!(link.generation() > before);
        assert!(matches!(link.state(), ConnectionState::Disconnected { .. }));
        assert!(!link.tick(now + Duration::from_secs(60)));
    }
}
