//! The kept passwords of access control: asking for a password on a card, keeping it for the
//! rest of the session and taking it back.

use super::{
    AccessResult, AccessState, CardKind, Instant, KeptPassword, PasswordAsk, Secret, profile_names,
};

impl AccessState {
    /// What a password card needs before its Allow can be answered.
    ///
    /// @param card the card.
    /// @return its kind, whether it has a Password field (1.8c) and its profile id, or None
    ///   when the card is gone or asks for a key.
    pub fn card_password(&self, card: u64) -> Option<(CardKind, bool, String)> {
        let state = self.cards.iter().find(|state| state.view.id == card)?;
        if state.view.key.is_some() {
            return None;
        }
        let profile = state.view.profiles.first()?;
        Some((
            state.view.kind,
            state.view.needs_password,
            profile.id.clone(),
        ))
    }

    /// Keeps a password typed in a card for the requests it answers: each live request that
    /// takes passwords, and the next connection of that program and profile when none waits
    /// (`penssh request`, or a program that stopped waiting).
    ///
    /// @param card the card.
    /// @param password the typed password.
    /// @param now the current time.
    pub fn keep_password_for_card(&mut self, card: u64, password: Secret, now: Instant) {
        let Some(state) = self.cards.iter().find(|state| state.view.id == card) else {
            return;
        };
        let Some(profile) = state.view.profiles.first() else {
            return;
        };
        let takers = state
            .waiters
            .iter()
            .filter(|waiter| waiter.reply.is_some() && !waiter.from_request)
            .count();
        let for_next = takers == 0 || state.waiters.iter().any(|waiter| waiter.from_request);
        let uses = takers + usize::from(for_next);
        let program_key = state.program_key.clone();
        let profile_id = profile.id.clone();
        self.kept_passwords
            .retain(|kept| !(kept.program_key == program_key && kept.profile_id == profile_id));
        self.kept_passwords.push(KeptPassword {
            program_key,
            profile_id,
            password,
            uses,
            until: now + self.times.once,
        });
    }

    /// A password was saved for a profile: the open cards that ask for it (1.8c) show only their
    /// buttons now, as with a password saved before.
    ///
    /// @param profile_id the profile.
    pub fn password_saved(&mut self, profile_id: &str) {
        for state in &mut self.cards {
            let for_profile = state
                .view
                .profiles
                .first()
                .is_some_and(|profile| profile.id == profile_id);
            if for_profile && state.view.key.is_none() {
                state.view.needs_password = false;
            }
        }
    }

    /// Takes a kept password for a request of a program.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    /// @param now the current time.
    /// @return the password, when one is kept and not used up.
    pub fn take_password(
        &mut self,
        program_key: &str,
        profile_id: &str,
        now: Instant,
    ) -> Option<Secret> {
        self.drop_old(now);
        let index = self
            .kept_passwords
            .iter()
            .position(|kept| kept.program_key == program_key && kept.profile_id == profile_id)?;
        let kept = self.kept_passwords.get_mut(index)?;
        kept.uses = kept.uses.saturating_sub(1);
        let password = kept.password.clone();
        if kept.uses == 0 {
            self.kept_passwords.remove(index);
        }
        Some(password)
    }

    /// Tells whether a password is kept for a program and profile.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    /// @param now the current time.
    /// @return true when one is kept.
    pub fn has_kept_password(&mut self, program_key: &str, profile_id: &str, now: Instant) -> bool {
        self.drop_old(now);
        self.kept_passwords
            .iter()
            .any(|kept| kept.program_key == program_key && kept.profile_id == profile_id)
    }

    /// Drops a kept password: the server did not accept it.
    ///
    /// @param program_key the program's grant key.
    /// @param profile_id the profile.
    pub fn drop_kept_password(&mut self, program_key: &str, profile_id: &str) {
        self.kept_passwords
            .retain(|kept| !(kept.program_key == program_key && kept.profile_id == profile_id));
    }

    /// What became of the earlier password requests of an `ssh.exe`.
    ///
    /// @param ssh_pid its process id.
    /// @param now the current time.
    /// @return the last one, if any.
    pub fn password_ask(&mut self, ssh_pid: u32, now: Instant) -> Option<PasswordAsk> {
        self.drop_old(now);
        self.password_asks.get(&ssh_pid).map(|(ask, _)| *ask)
    }

    /// Notes what became of a password request of an `ssh.exe`.
    ///
    /// @param ssh_pid its process id.
    /// @param ask given, or how it failed.
    /// @param now the current time.
    pub fn note_password_ask(&mut self, ssh_pid: u32, ask: PasswordAsk, now: Instant) {
        self.password_asks.insert(ssh_pid, (ask, now));
    }

    /// "Log in" in the password prompt (1.8f): answers its requests; their password was kept
    /// with [`AccessState::keep_password_for_card`] first.
    ///
    /// @param card the card.
    pub fn log_in(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Allowed) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            "password",
            "password typed",
        );
    }

    /// Cancel in the password prompt (1.8f): its requests get no password.
    ///
    /// @param card the card.
    pub fn cancel_password(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::NoPassword) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            "password",
            "cancelled",
        );
    }
}
