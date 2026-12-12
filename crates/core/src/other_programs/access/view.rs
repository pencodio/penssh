//! What access control shows: the view the UI reads, the toasts, and the outcome a card gives
//! `penssh ssh`.

use super::{
    AccessCard, AccessResult, AccessState, AccessView, CardKind, GrantUntil, GrantView, ProfileRef,
    SshOutcome, ToastAction, profile_names, profiles_title,
};

impl AccessState {
    /// What the UI shows.
    ///
    /// @return the view.
    pub fn view(&self) -> AccessView {
        AccessView {
            cards: self.cards.iter().map(|state| state.view.clone()).collect(),
            host_keys: self
                .host_keys
                .iter()
                .map(|dialog| dialog.view.clone())
                .collect(),
            hidden: self.hidden,
            grants: self
                .grants
                .iter()
                .map(|grant| GrantView {
                    program: grant.program.clone(),
                    program_path: grant.program_path.clone(),
                    profile: grant.profile.clone(),
                    until: match &grant.until {
                        GrantUntil::At(_, text) => Some(text.clone()),
                        GrantUntil::Once(_) | GrantUntil::Close => None,
                    },
                    once: matches!(grant.until, GrantUntil::Once(_)),
                })
                .collect(),
        }
    }

    /// The toast's text for the prompts that wait now.
    ///
    /// @return the text, or None when nothing waits.
    pub(super) fn toast_text(&self) -> Option<String> {
        let count = self.cards.len() + self.host_keys.len();
        if count >= 2 {
            return Some(format!(
                "{count} access requests waiting \u{2014} confirm in PenSSH"
            ));
        }
        if let Some(card) = self.cards.first() {
            return Some(format!(
                "{} wants to log in to {} \u{2014} confirm in PenSSH",
                card.view.program.name,
                profiles_title(&card.view.profiles)
            ));
        }
        self.host_keys.first().map(|dialog| {
            format!(
                "{} is connecting to {}, whose host key PenSSH does not know \u{2014} check it in PenSSH",
                dialog.view.program, dialog.view.host
            )
        })
    }

    /// What the toast must do after the last change: shown with sound when a new prompt came,
    /// replaced silently when the count went down, removed when nothing waits. Requests that
    /// join a card change nothing.
    ///
    /// @return the action, or None.
    pub fn toast_change(&mut self) -> Option<ToastAction> {
        let count = self.cards.len() + self.host_keys.len();
        let text = self.toast_text();
        let previous = self.toast_count;
        self.toast_count = count;
        if count == 0 {
            return self.toast_text.take().map(|_| ToastAction::Remove);
        }
        if text == self.toast_text {
            return None;
        }
        self.toast_text = text.clone();
        let text = text?;
        Some(ToastAction::Show {
            text,
            sound: count >= previous,
        })
    }
}

/// How a card's request ends when its wait is over: a key card that asks for a passphrase
/// leaves the key locked, the password prompt (1.8f) leaves the ssh without a password, and
/// the rest got no answer.
///
/// @param view the card.
/// @return Locked, NoPassword or NoAnswer.
pub(super) fn card_timeout_result(view: &AccessCard) -> AccessResult {
    if view.kind == CardKind::Unlock || view.needs_passphrase {
        AccessResult::Locked
    } else if view.kind == CardKind::Password {
        AccessResult::NoPassword
    } else {
        AccessResult::NoAnswer
    }
}

/// What a finished card means for the `penssh ssh` that started an ssh.
///
/// @param view the card.
/// @param result how it ended.
/// @return the outcome, or None for Allowed and Busy.
pub(super) fn outcome_for(view: &AccessCard, result: AccessResult) -> Option<SshOutcome> {
    let profile = profile_names(&view.profiles);
    let key = view
        .key
        .as_ref()
        .map_or_else(String::new, |key| key.name.clone());
    let result = match result {
        AccessResult::NoAnswer => card_timeout_result(view),
        other => other,
    };
    match result {
        AccessResult::Denied => Some(SshOutcome::Denied {
            program: view.program.name.clone(),
            profile,
        }),
        AccessResult::NoAnswer => Some(SshOutcome::NoAnswer { profile }),
        AccessResult::Locked => Some(SshOutcome::Locked { key }),
        AccessResult::NoPassword => Some(SshOutcome::NoPassword { profile }),
        AccessResult::Allowed | AccessResult::Busy => None,
    }
}

/// The outcome to note for a request that ended without access.
///
/// @param result how it ended.
/// @param program the program's name.
/// @param profiles the profiles.
/// @param key the key's name.
/// @return the outcome, or None for Allowed and Busy.
pub fn outcome_of(
    result: AccessResult,
    program: &str,
    profiles: &[ProfileRef],
    key: &str,
) -> Option<SshOutcome> {
    let profile = profile_names(profiles);
    match result {
        AccessResult::Denied => Some(SshOutcome::Denied {
            program: program.to_owned(),
            profile,
        }),
        AccessResult::NoAnswer => Some(SshOutcome::NoAnswer { profile }),
        AccessResult::Locked => Some(SshOutcome::Locked {
            key: key.to_owned(),
        }),
        AccessResult::NoPassword => Some(SshOutcome::NoPassword { profile }),
        AccessResult::Allowed | AccessResult::Busy => None,
    }
}
