//! How the gate takes the answers of the Access requests dialog: the commands of the UI, unlocking
//! a key or typing a password, and allowing or refusing a request.

use super::{
    AccessCommand, CardKind, Gate, HostKeyDecision, Instant, KeyRef, ProgramUnlock, Secret,
    profile_names,
};

impl Gate {
    /// Carries out what the UI asked. Unlocks and file writes run on the engine thread.
    ///
    /// @param command the command.
    pub fn command(&self, command: AccessCommand) {
        let now = Instant::now();
        match command {
            AccessCommand::Allow {
                card,
                scope,
                passphrase,
                password,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.allow(card, scope, passphrase, password, remember)
                        .await;
                });
            }
            AccessCommand::LogIn {
                card,
                password,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.log_in(card, password, remember).await;
                });
            }
            AccessCommand::CancelPassword { card } => self.state().cancel_password(card),
            AccessCommand::Deny { card } => self.state().deny(card, now),
            AccessCommand::Unlock {
                card,
                passphrase,
                remember,
            } => {
                let gate = self.clone();
                self.inner.runtime.spawn(async move {
                    gate.unlock_card(card, passphrase, remember).await;
                });
            }
            AccessCommand::CancelUnlock { card } => self.state().cancel_unlock(card),
            AccessCommand::TrustHostKey { card, save } => {
                let gate = self.clone();
                self.inner.runtime.spawn_blocking(move || {
                    gate.trust_host_key(card, save);
                });
            }
            AccessCommand::CancelHostKey { card } => {
                self.state()
                    .finish_host_key(card, &HostKeyDecision::NotTrusted, "cancelled");
            }
            AccessCommand::Hide => self.state().set_hidden(true),
            AccessCommand::Show => {
                self.state().set_hidden(false);
                self.inner.setup.front.ask();
            }
            AccessCommand::EndGrants => self.state().end_grants(),
            AccessCommand::ClearLog => self.state().clear_log(),
        }
        self.changed();
    }

    /// Unlocks a card's key with a typed passphrase.
    ///
    /// @param card the card.
    /// @param key the key.
    /// @param passphrase the passphrase.
    /// @param remember store it in Credential Manager when it works.
    /// @return true when the key is unlocked now.
    pub(super) async fn unlock_with(
        &self,
        card: u64,
        key: &KeyRef,
        passphrase: crate::secrets::Secret,
        remember: bool,
    ) -> bool {
        self.state().mark_passphrase(card, true, false);
        self.changed();
        let unlocked = self
            .inner
            .setup
            .keys
            .unlock_for_program(key.file.clone(), Some(passphrase), remember)
            .await;
        match unlocked {
            ProgramUnlock::Unlocked => {
                self.state().key_unlocked(&key.fingerprint);
                true
            }
            ProgramUnlock::WrongPassphrase | ProgramUnlock::NeedsPassphrase => {
                self.state().mark_passphrase(card, false, true);
                false
            }
            ProgramUnlock::Unreadable(_) => {
                self.state().fail_card(card);
                false
            }
        }
    }

    /// Keeps a password typed in a card for the requests it answers, and saves it at once when
    /// Remember is ticked (PenSSH cannot see whether the login works).
    ///
    /// @param card the card.
    /// @param profile_id the card's profile.
    /// @param password the typed password.
    /// @param remember save it in Credential Manager, replacing the saved one.
    pub(super) async fn keep_typed_password(
        &self,
        card: u64,
        profile_id: &str,
        password: Secret,
        remember: bool,
    ) {
        if remember {
            let secrets = self.inner.setup.secrets.clone();
            let target = crate::ssh::plan::profile_password_target(profile_id);
            let saved = password.clone();
            let written = tokio::task::spawn_blocking(move || secrets.write(&target, &saved)).await;
            let failure = match written {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(_) => Some("PenSSH could not save it".to_owned()),
            };
            if failure.is_none() {
                // Other cards that ask for this password show only their buttons now.
                self.state().password_saved(profile_id);
            }
            if let Some(error) = failure {
                let view = self.state().view();
                let card_view = view.cards.iter().find(|found| found.id == card);
                if let Some(card_view) = card_view {
                    self.state().log(
                        &card_view.program.name,
                        &profile_names(&card_view.profiles),
                        "password",
                        &format!("password not saved: {error}"),
                    );
                }
            }
        }
        self.state()
            .keep_password_for_card(card, password, Instant::now());
    }

    /// "Log in" in the password prompt (1.8f).
    ///
    /// @param card the card.
    /// @param password the typed password; an empty one changes nothing.
    /// @param remember save it in Credential Manager, replacing the saved one.
    pub(super) async fn log_in(&self, card: u64, password: Secret, remember: bool) {
        let Some((kind, _, profile_id)) = self.state().card_password(card) else {
            return;
        };
        if kind != CardKind::Password || password.is_empty() {
            return;
        }
        self.keep_typed_password(card, &profile_id, password, remember)
            .await;
        self.state().log_in(card);
        self.changed();
    }

    /// A card's Allow: unlocks first when the card has a passphrase field; a password card with
    /// a Password field keeps the typed password for its requests.
    ///
    /// @param card the card.
    /// @param scope the button.
    /// @param passphrase the typed passphrase, for a card with a passphrase field.
    /// @param password the typed password, for a card with a Password field.
    /// @param remember store the passphrase in Credential Manager when it works, or the password
    ///   at once.
    pub(super) async fn allow(
        &self,
        card: u64,
        scope: super::super::access::AllowScope,
        passphrase: Option<Secret>,
        password: Option<Secret>,
        remember: bool,
    ) {
        let password_card = self.state().card_password(card);
        if let Some((kind, needs_password, profile_id)) = password_card {
            if kind != CardKind::Access {
                return;
            }
            if needs_password {
                let Some(password) = password.filter(|typed| !typed.is_empty()) else {
                    return;
                };
                self.keep_typed_password(card, &profile_id, password, remember)
                    .await;
            }
            self.state().allow(card, scope, Instant::now());
            self.changed();
            return;
        }
        let Some((kind, needs_passphrase, key)) = self.state().card_key(card) else {
            return;
        };
        if kind != CardKind::Access {
            return;
        }
        if let Some(key) = key.as_ref() {
            let ready = if needs_passphrase {
                match passphrase {
                    Some(passphrase) => self.unlock_with(card, key, passphrase, remember).await,
                    None => false,
                }
            } else {
                // The key may have been locked since the card opened (Lock all).
                let unlocked = self.unlock_quietly(key).await;
                if unlocked != ProgramUnlock::Unlocked {
                    self.state().mark_needs_passphrase(card);
                }
                unlocked == ProgramUnlock::Unlocked
            };
            if !ready {
                self.changed();
                return;
            }
        }
        self.state().allow(card, scope, Instant::now());
        self.changed();
    }

    /// Unlock in the unlock prompt of an allowed program (1.8d).
    ///
    /// @param card the card.
    /// @param passphrase the passphrase.
    /// @param remember store it in Credential Manager when it works.
    pub(super) async fn unlock_card(
        &self,
        card: u64,
        passphrase: crate::secrets::Secret,
        remember: bool,
    ) {
        let Some((_, _, Some(key))) = self.state().card_key(card) else {
            return;
        };
        self.unlock_with(card, &key, passphrase, remember).await;
        self.changed();
    }
}
