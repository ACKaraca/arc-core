//! The field of a secret such as an API key (CORE-UI-011): masked entry with Save, and Test,
//! Replace and Remove once one is kept. Of the kept secret the field shows and is read out as
//! its last four characters at most.

use std::fmt;

use egui::{Id, TextEdit, Ui};

use crate::text::{Localize, messages};

/// What the user asks of the product.
#[derive(Clone, PartialEq, Eq)]
pub enum SecretAction {
    /// Keep this secret.
    Save(String),
    /// Try the kept secret against its provider.
    Test,
    /// Remove the kept secret.
    Remove,
}

impl fmt::Debug for SecretAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Save(_) => "Save(..)",
            Self::Test => "Test",
            Self::Remove => "Remove",
        })
    }
}

/// The state of one secret field between frames.
#[derive(Default)]
pub struct SecretField {
    typed: String,
    replacing: bool,
}

impl SecretField {
    /// Draws the field. `kept` is the end of the secret kept for the current address, to tell
    /// which one it is (empty for none to show), or `None` when none is kept; only its last four
    /// characters are used. `persists` says the product can keep one beyond the session.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        kept: Option<&str>,
        persists: bool,
        localize: &dyn Localize,
    ) -> Option<SecretAction> {
        let id = ui.make_persistent_id("arc-secret");
        let mut action = None;
        let label = ui.label(messages::SECRET_KEY.text(localize));
        if let Some(end) = kept.filter(|_| !self.replacing) {
            let from = end.char_indices().rev().nth(3).map_or(0, |(at, _)| at);
            let saved = messages::SECRET_SAVED.text(localize);
            let dots = "\u{2022}".repeat(4);
            ui.label(format!("{saved} {dots}{}", &end[from..]))
                .labelled_by(label.id);
            ui.horizontal(|ui| {
                if ui.button(messages::SECRET_TEST.text(localize)).clicked() {
                    action = Some(SecretAction::Test);
                }
                if ui.button(messages::SECRET_REPLACE.text(localize)).clicked() {
                    self.replacing = true;
                }
                if ui.button(messages::SECRET_REMOVE.text(localize)).clicked() {
                    action = Some(SecretAction::Remove);
                }
            });
        } else {
            let edit = TextEdit::singleline(&mut self.typed).password(true).id(id);
            let entered = ui.add(edit).labelled_by(label.id).lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                let ready = !self.typed.trim().is_empty();
                let save = egui::Button::new(messages::SECRET_SAVE.text(localize));
                if ui.add_enabled(ready, save).clicked() || (ready && entered) {
                    action = Some(SecretAction::Save(self.typed.trim().to_owned()));
                    self.forget(ui, id);
                }
                if self.replacing
                    && ui
                        .button(messages::PROGRESS_CANCEL.text(localize))
                        .clicked()
                {
                    self.forget(ui, id);
                }
            });
        }
        if !persists {
            ui.label(messages::SECRET_SESSION.text(localize));
        }
        action
    }

    /// Drops what was typed, the text field's undo history included.
    fn forget(&mut self, ui: &Ui, id: Id) {
        self.typed.clear();
        self.replacing = false;
        ui.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
    }
}
