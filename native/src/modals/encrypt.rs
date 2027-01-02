//! OpenPGP passphrase modal: encrypt the current capsule to `.eml.asc`, lock
//! vault pages (one or all), or decrypt an `.eml.asc` file back into the vault.

use egui::{vec2, Align, Layout, Rect, RichText, Sense, Stroke, UiBuilder};

use crate::i18n::{t, Key, Locale};
use crate::theme;
use crate::{primary_button, secondary_button};

/// What the modal is currently used for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncryptMode {
    /// Encrypt the capsule with this file name into `.eml.asc`.
    Encrypt { file_name: String },
    /// Decrypt this `.eml.asc` file and import the `.eml` inside.
    Decrypt { file_name: String },
    /// Lock the capsule inside the vault: write `.eml.asc` beside it and
    /// remove the plaintext (only after a decrypt check in the shell).
    Lock { file_name: String },
    /// Lock every plaintext page in the vault with one passphrase.
    LockAll { count: usize },
}

impl EncryptMode {
    /// True for modes that create encrypted output and therefore require a
    /// non-empty passphrase repeated twice.
    pub fn is_encrypting(&self) -> bool {
        matches!(
            self,
            EncryptMode::Encrypt { .. }
                | EncryptMode::Lock { .. }
                | EncryptMode::LockAll { .. }
        )
    }
}

/// Validation failure of the passphrase fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassError {
    Empty,
    Mismatch,
}

/// Pure validation shared by the modal buttons, Enter handling and tests.
/// Decrypting does not require a confirmation field.
pub fn validate_passphrase(
    encrypting: bool,
    password: &str,
    confirm: &str,
) -> Result<(), PassError> {
    if password.is_empty() {
        return Err(PassError::Empty);
    }
    if encrypting && password != confirm {
        return Err(PassError::Mismatch);
    }
    Ok(())
}

/// Overwrite the bytes of a secret string with zeros before clearing it.
pub fn wipe_secret(s: &mut String) {
    // SAFETY: we overwrite every byte with 0 before clearing; 0 is valid UTF-8
    // and the string is emptied immediately after, so no invalid UTF-8 is ever
    // observed by safe code.
    unsafe {
        for byte in s.as_bytes_mut() {
            *byte = 0;
        }
    }
    s.clear();
}

#[derive(Default)]
pub struct EncryptState {
    pub open: bool,
    pub mode: Option<EncryptMode>,
    pub password: String,
    pub confirm: String,
    pub error: Option<String>,
    /// Set once per open so the passphrase field gets keyboard focus.
    focus_requested: bool,
}

impl EncryptState {
    pub fn open(&mut self, mode: EncryptMode) {
        wipe_secret(&mut self.password);
        wipe_secret(&mut self.confirm);
        self.open = true;
        self.mode = Some(mode);
        self.error = None;
        self.focus_requested = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.mode = None;
        wipe_secret(&mut self.password);
        wipe_secret(&mut self.confirm);
        self.error = None;
        self.focus_requested = false;
    }
}

pub enum EncryptAction {
    None,
    /// Confirmed with the entered passphrase (already validated: non-empty,
    /// and repeated correctly in encrypt mode).
    Confirm(String),
    Cancel,
}

fn pass_error_text(locale: Locale, error: PassError) -> String {
    match error {
        PassError::Empty => t(locale, Key::PassEmpty).to_string(),
        PassError::Mismatch => t(locale, Key::PassMismatch).to_string(),
    }
}

pub fn draw_encrypt_modal(
    state: &mut EncryptState,
    locale: Locale,
    ctx: &egui::Context,
) -> EncryptAction {
    if !state.open {
        return EncryptAction::None;
    }
    let mut action = EncryptAction::None;
    let encrypting = state
        .mode
        .as_ref()
        .map(EncryptMode::is_encrypting)
        .unwrap_or(false);

    let pass_id = egui::Id::new("encrypt-passphrase-field");
    if !state.focus_requested {
        ctx.memory_mut(|memory| memory.request_focus(pass_id));
        state.focus_requested = true;
    }

    egui::Area::new(egui::Id::new("encrypt-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(ctx.content_rect().min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(ctx.content_rect().size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
            let panel = Rect::from_center_size(rect.center(), vec2(440.0, 300.0));
            ui.painter().rect(
                panel,
                theme::RADIUS,
                theme::panel(),
                Stroke::new(1.0, theme::line_strong()),
                egui::StrokeKind::Inside,
            );
            let mut body = ui.new_child(
                UiBuilder::new()
                    .max_rect(panel.shrink(20.0))
                    .layout(Layout::top_down(Align::Min)),
            );

            let (title, source) = match &state.mode {
                Some(EncryptMode::Lock { file_name }) => (
                    t(locale, Key::LockTitle).to_string(),
                    Some(file_name.clone()),
                ),
                Some(EncryptMode::LockAll { count }) => (
                    t(locale, Key::EncryptAllTitle).replace("{n}", &count.to_string()),
                    None,
                ),
                Some(EncryptMode::Encrypt { file_name }) => (
                    t(locale, Key::EncryptTitle).to_string(),
                    Some(file_name.clone()),
                ),
                Some(EncryptMode::Decrypt { file_name }) => (
                    t(locale, Key::DecryptTitle).to_string(),
                    Some(file_name.clone()),
                ),
                None => (String::new(), None),
            };
            body.label(
                RichText::new(title)
                    .family(theme::medium())
                    .size(14.0)
                    .color(theme::ink()),
            );
            if let Some(file_name) = &source {
                body.add_space(4.0);
                body.label(
                    RichText::new(format!("{}: {file_name}", t(locale, Key::EncryptSource)))
                        .size(11.5)
                        .color(theme::muted()),
                );
            }
            body.add_space(4.0);
            body.label(
                RichText::new(t(locale, Key::EncryptHint))
                    .size(10.5)
                    .color(theme::faint()),
            );
            if encrypting {
                body.add_space(4.0);
                body.label(
                    RichText::new(t(locale, Key::PassUnrecoverable))
                        .size(10.5)
                        .color(theme::bad()),
                );
            }
            body.add_space(10.0);

            body.label(
                RichText::new(t(locale, Key::Passphrase))
                    .size(11.0)
                    .color(theme::muted()),
            );
            let pass_response = body.add(
                egui::TextEdit::singleline(&mut state.password)
                    .id(pass_id)
                    .password(true)
                    .font(egui::FontId::new(12.5, theme::mono()))
                    .desired_width(f32::INFINITY),
            );
            if encrypting {
                body.add_space(6.0);
                body.label(
                    RichText::new(t(locale, Key::RepeatPassphrase))
                        .size(11.0)
                        .color(theme::muted()),
                );
                body.add(
                    egui::TextEdit::singleline(&mut state.confirm)
                        .id(egui::Id::new("encrypt-confirm-field"))
                        .password(true)
                        .font(egui::FontId::new(12.5, theme::mono()))
                        .desired_width(f32::INFINITY),
                );
            }
            let _ = pass_response;

            if let Some(error) = &state.error {
                body.add_space(6.0);
                body.label(RichText::new(error).size(11.5).color(theme::bad()));
            }

            body.add_space(12.0);
            body.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let confirm_label = if encrypting {
                    t(locale, Key::EncryptNow)
                } else {
                    t(locale, Key::DecryptNow)
                };
                if primary_button(ui, confirm_label, 28.0).clicked() {
                    match validate_passphrase(encrypting, &state.password, &state.confirm) {
                        Ok(()) => action = EncryptAction::Confirm(state.password.clone()),
                        Err(err) => state.error = Some(pass_error_text(locale, err)),
                    }
                }
                if secondary_button(ui, None, t(locale, Key::Cancel), 28.0).clicked() {
                    action = EncryptAction::Cancel;
                }
            });

            // Enter confirms from either field, Escape cancels.
            if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                match validate_passphrase(encrypting, &state.password, &state.confirm) {
                    Ok(()) => action = EncryptAction::Confirm(state.password.clone()),
                    Err(err) => state.error = Some(pass_error_text(locale, err)),
                }
            }
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                action = EncryptAction::Cancel;
            }
        });

    if matches!(action, EncryptAction::Cancel) {
        state.close();
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_passphrase_rejects_empty() {
        assert_eq!(validate_passphrase(true, "", ""), Err(PassError::Empty));
        assert_eq!(validate_passphrase(false, "", "x"), Err(PassError::Empty));
    }

    #[test]
    fn validate_passphrase_rejects_mismatch_when_encrypting() {
        assert_eq!(
            validate_passphrase(true, "one", "two"),
            Err(PassError::Mismatch)
        );
    }

    #[test]
    fn validate_passphrase_accepts_matching_pair() {
        assert_eq!(validate_passphrase(true, "secret", "secret"), Ok(()));
    }

    #[test]
    fn validate_passphrase_decrypt_needs_no_confirmation() {
        assert_eq!(validate_passphrase(false, "secret", ""), Ok(()));
        assert_eq!(validate_passphrase(false, "secret", "other"), Ok(()));
    }

    #[test]
    fn open_and_close_wipe_passwords_and_error() {
        let mut state = EncryptState::default();
        state.open(EncryptMode::Lock {
            file_name: "page.eml".into(),
        });
        state.password = "hunter2".into();
        state.confirm = "hunter2".into();
        state.error = Some("boom".into());
        state.close();
        assert!(!state.open);
        assert!(state.mode.is_none());
        assert!(state.password.is_empty());
        assert!(state.confirm.is_empty());
        assert!(state.error.is_none());

        state.open(EncryptMode::Decrypt {
            file_name: "page.eml.asc".into(),
        });
        assert!(state.open);
        assert!(state.mode.is_some());
        assert!(state.password.is_empty());
        assert!(state.confirm.is_empty());
        assert!(state.error.is_none());
    }

    #[test]
    fn wipe_secret_empties_the_string() {
        let mut s = String::from("top secret passphrase");
        wipe_secret(&mut s);
        assert!(s.is_empty());
    }

    #[test]
    fn modes_classify_encrypting_correctly() {
        assert!(EncryptMode::Encrypt {
            file_name: "a.eml".into()
        }
        .is_encrypting());
        assert!(EncryptMode::Lock {
            file_name: "a.eml".into()
        }
        .is_encrypting());
        assert!(EncryptMode::LockAll { count: 3 }.is_encrypting());
        assert!(!EncryptMode::Decrypt {
            file_name: "a.eml.asc".into()
        }
        .is_encrypting());
    }
}
