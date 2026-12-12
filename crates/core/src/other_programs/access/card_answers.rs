//! How a card of the Access requests dialog ends: allowed, denied, cancelled, failed, or answered by
//! a key that was unlocked.

use super::{
    AccessCard, AccessResult, AccessState, AllowScope, CardKind, CardState, Denial, Grant,
    GrantUntil, HOUR, Instant, hours_minutes_after, outcome_for, profile_names,
};

impl AccessState {
    /// Answers every live request of a card and takes the card away.
    ///
    /// @param card the card.
    /// @param result the answer.
    /// @return the card, when it was there.
    pub(super) fn finish_card(&mut self, card: u64, result: AccessResult) -> Option<CardState> {
        let index = self.cards.iter().position(|state| state.view.id == card)?;
        let mut state = self.cards.remove(index);
        for waiter in &mut state.waiters {
            if let Some(reply) = waiter.reply.take() {
                let _ = reply.send(result);
            }
            if result != AccessResult::Allowed
                && let Some(pid) = waiter.ssh_pid
            {
                let outcome = outcome_for(&state.view, result);
                if let (Some(outcome), Some(note)) = (outcome, self.ssh.get_mut(&pid)) {
                    note.outcome = Some(outcome);
                }
            }
        }
        Some(state)
    }

    /// "What" a card asks for, in the log: "key servers_ed25519".
    ///
    /// @param view the card.
    /// @return the text.
    pub(super) fn card_what(view: &AccessCard) -> String {
        match view.key.as_ref() {
            Some(key) => format!("key {}", key.name),
            None => "password".to_owned(),
        }
    }

    /// One of a card's Allow buttons, after its key was unlocked when it had to be: grants for
    /// each profile and answers its requests.
    ///
    /// @param card the card.
    /// @param scope the button.
    /// @param now the current time.
    pub fn allow(&mut self, card: u64, scope: AllowScope, now: Instant) {
        let Some(state) = self.finish_card(card, AccessResult::Allowed) else {
            return;
        };
        let program_waited = state.waiters.iter().any(|waiter| waiter.from_request);
        let stopped = state.view.stopped_waiting;
        let until = match scope {
            AllowScope::Once if stopped || program_waited => {
                Some(GrantUntil::Once(now + self.times.once))
            }
            AllowScope::Once => None,
            AllowScope::Hour => Some(GrantUntil::At(now + HOUR, hours_minutes_after(HOUR))),
            AllowScope::UntilClose => Some(GrantUntil::Close),
        };
        if state.view.kind == CardKind::Access
            && let Some(until) = until
        {
            for profile in &state.view.profiles {
                self.grants.retain(|grant| {
                    !(grant.program_key == state.program_key && grant.profile_id == profile.id)
                });
                self.grants.push(Grant {
                    program_key: state.program_key.clone(),
                    program: state.view.program.name.clone(),
                    program_path: state.view.program.path.clone(),
                    profile_id: profile.id.clone(),
                    profile: profile.name.clone(),
                    until: until.clone(),
                });
            }
        }
        let result = match (state.view.kind, scope) {
            (CardKind::Unlock, _) => "unlocked".to_owned(),
            (CardKind::Password, _) => "password typed".to_owned(),
            (CardKind::Access, AllowScope::Once) => "allowed once".to_owned(),
            (CardKind::Access, AllowScope::Hour) => "allowed for 1 hour".to_owned(),
            (CardKind::Access, AllowScope::UntilClose) => "allowed until PenSSH closes".to_owned(),
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            &result,
        );
    }

    /// A card's Deny: answers its requests, and refuses the same program and profiles for a
    /// while without a card.
    ///
    /// @param card the card.
    /// @param now the current time.
    pub fn deny(&mut self, card: u64, now: Instant) {
        let Some(state) = self.finish_card(card, AccessResult::Denied) else {
            return;
        };
        for profile in &state.view.profiles {
            self.denials.push(Denial {
                program_key: state.program_key.clone(),
                profile_id: profile.id.clone(),
                at: now,
            });
        }
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "denied",
        );
    }

    /// Cancel in the unlock prompt of an allowed program: its requests fail with a locked key.
    ///
    /// @param card the card.
    pub fn cancel_unlock(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Locked) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "cancelled",
        );
    }

    /// A card whose key cannot be read any more: its requests fail with a locked key.
    ///
    /// @param card the card.
    pub fn fail_card(&mut self, card: u64) {
        let Some(state) = self.finish_card(card, AccessResult::Locked) else {
            return;
        };
        self.log(
            &state.view.program.name,
            &profile_names(&state.view.profiles),
            &AccessState::card_what(&state.view),
            "key locked",
        );
    }

    /// A key was unlocked (in a card, or anywhere else): every card waiting on it loses its
    /// passphrase field, and the unlock prompts of allowed programs on it are answered.
    ///
    /// @param fingerprint the key's fingerprint.
    pub fn key_unlocked(&mut self, fingerprint: &str) {
        let unlock_cards: Vec<u64> = self
            .cards
            .iter()
            .filter(|state| {
                state.view.kind == CardKind::Unlock
                    && state
                        .view
                        .key
                        .as_ref()
                        .is_some_and(|key| key.fingerprint == fingerprint)
            })
            .map(|state| state.view.id)
            .collect();
        for state in &mut self.cards {
            if state
                .view
                .key
                .as_ref()
                .is_some_and(|key| key.fingerprint == fingerprint)
            {
                state.view.needs_passphrase = false;
                state.view.wrong_passphrase = false;
                state.view.checking = false;
            }
        }
        for card in unlock_cards {
            if let Some(state) = self.finish_card(card, AccessResult::Allowed) {
                self.log(
                    &state.view.program.name,
                    &profile_names(&state.view.profiles),
                    &AccessState::card_what(&state.view),
                    "unlocked",
                );
            }
        }
    }

    /// The fingerprints of the keys that cards ask a passphrase for.
    ///
    /// @return the fingerprints, each once.
    pub fn locked_fingerprints(&self) -> Vec<String> {
        let mut found: Vec<String> = self
            .cards
            .iter()
            .filter(|state| state.view.needs_passphrase || state.view.kind == CardKind::Unlock)
            .filter_map(|state| state.view.key.as_ref().map(|key| key.fingerprint.clone()))
            .collect();
        found.sort();
        found.dedup();
        found
    }
}
