//! What the shell draws above the dock: the start-up recovery prompt (CORE-APP-006) and the
//! active document's banners (CORE-APP-005). Both only collect the user's choices as
//! [`Choice`]s; the shell carries them out after the frame.

use arc_base::error::Value;
use arc_doc::package::recovery::Orphan;
use arc_ui::controls::{self, hairline};
use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{Icons, Localize, Message, fonts, resolve};

use crate::application::{Banner, Comparison, Tab, TabId};

const TITLE: Message = Message {
    message_id: "app-recovery-title",
};
const ENTRY: Message = Message {
    message_id: "app-recovery-entry",
};
pub(super) const UNTITLED: Message = Message {
    message_id: "app-recovery-untitled",
};
const UNREADABLE: Message = Message {
    message_id: "app-recovery-unreadable",
};
const RECOVER: Message = Message {
    message_id: "app-recovery-recover",
};
const COMPARE: Message = Message {
    message_id: "app-recovery-compare",
};
const DISCARD: Message = Message {
    message_id: "app-recovery-discard",
};
const LATER: Message = Message {
    message_id: "app-recovery-later",
};
const BASE: Message = Message {
    message_id: "app-recovery-compare-base",
};
const NO_BASE: Message = Message {
    message_id: "app-recovery-compare-no-base",
};
const UNCHANGED: Message = Message {
    message_id: "app-recovery-compare-unchanged",
};
const CHANGED: Message = Message {
    message_id: "app-recovery-compare-changed",
};
const OBJECTS: Message = Message {
    message_id: "app-recovery-compare-objects",
};
const RECORDS: Message = Message {
    message_id: "app-recovery-compare-records",
};
const CLOSE_SAVE: Message = Message {
    message_id: "app-close-save",
};
const CLOSE_DISCARD: Message = Message {
    message_id: "app-close-discard",
};
const CLOSE_CANCEL: Message = Message {
    message_id: "app-close-cancel",
};
const UNSAVED: Message = Message {
    message_id: "app-dialog-unsaved",
};
const TAKE_OVER: Message = Message {
    message_id: "app-banner-take-over",
};

/// The banner whose cause the user can remove by taking over the edit lock.
pub const STALE_LOCK: &str = "app-banner-stale-lock";
/// The same banner for a holder whose lock names no user.
pub const STALE_LOCK_ANONYMOUS: &str = "app-banner-stale-lock-anonymous";

/// A recoverable session in the prompt.
#[derive(Debug)]
pub struct RecoveryEntry {
    /// The session as the recovery scan found it.
    pub orphan: Orphan,
    /// What [`Application::compare`](crate::application::Application::compare) reported, once
    /// the user asked for it.
    pub comparison: Option<Comparison>,
}

/// A choice made in the prompt or on a banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Recover the entry at this position.
    Recover(usize),
    /// Compare the entry at this position with its base.
    Compare(usize),
    /// Discard the entry at this position.
    Discard(usize),
    /// Close the prompt; the sessions stay for the next start.
    Later,
    /// Take over the stale edit lock of the tab.
    TakeOver(TabId),
    /// The answer to the close question of the window.
    Close(crate::application::CloseAnswer),
    /// The answer to the question about usage data: basic and advanced.
    Usage([bool; 2]),
}

fn count(n: u64) -> Value {
    i64::try_from(n).unwrap_or(i64::MAX).into()
}

/// The name of an entry: its base file's name, or the untitled text.
fn name(orphan: &Orphan, localize: &dyn Localize) -> String {
    orphan
        .base
        .as_ref()
        .and_then(|b| {
            std::path::Path::new(&b.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| UNTITLED.text(localize))
}

fn comparison(ui: &mut Ui, c: &Comparison, localize: &dyn Localize) {
    ui.visuals_mut().override_text_color = Some(tokens(ui).colors.text_muted);
    match &c.base {
        Some(path) => {
            let path = path.display().to_string();
            ui.label(resolve(
                localize,
                BASE.message_id,
                &[("path", path.as_str().into())],
            ));
            let state = if c.base_unchanged { UNCHANGED } else { CHANGED };
            ui.label(state.text(localize));
        }
        None => {
            ui.label(NO_BASE.text(localize));
        }
    }
    if let Some(objects) = c.base_objects {
        ui.label(resolve(
            localize,
            OBJECTS.message_id,
            &[("objects", count(objects))],
        ));
    }
    ui.label(resolve(
        localize,
        RECORDS.message_id,
        &[("records", count(c.records))],
    ));
}

/// Draws the recovery prompt as a modal over the frame while `entries` is not empty.
pub fn recovery(
    ui: &Ui,
    entries: &[RecoveryEntry],
    localize: &dyn Localize,
    choices: &mut Vec<Choice>,
) {
    if entries.is_empty() {
        return;
    }
    let t = tokens(ui);
    dialog(ui, "arc-app-recovery").show(ui.ctx(), |ui| {
        ui.set_width(t.metrics.row_height * 20.0);
        ui.heading(TITLE.text(localize));
        egui::ScrollArea::vertical()
            .max_height(t.metrics.row_height * 16.0)
            .show(ui, |ui| {
                for (at, entry) in entries.iter().enumerate() {
                    ui.separator();
                    let o = &entry.orphan;
                    let text = resolve(
                        localize,
                        ENTRY.message_id,
                        &[
                            ("name", name(o, localize).as_str().into()),
                            ("records", count(o.records)),
                        ],
                    );
                    ui.label(fonts::title(text));
                    ui.horizontal(|ui| {
                        if o.problem.is_some() {
                            ui.label(UNREADABLE.text(localize));
                        } else {
                            let recover = controls::primary_button(RECOVER.text(localize));
                            if ui.add(recover).clicked() {
                                choices.push(Choice::Recover(at));
                            }
                            if ui.button(COMPARE.text(localize)).clicked() {
                                choices.push(Choice::Compare(at));
                            }
                        }
                        if ui.button(DISCARD.text(localize)).clicked() {
                            choices.push(Choice::Discard(at));
                        }
                    });
                    if let Some(c) = &entry.comparison {
                        ui.scope(|ui| comparison(ui, c, localize));
                    }
                }
            });
        ui.separator();
        ends_row(ui, |ui| {
            if ui.button(LATER.text(localize)).clicked() {
                choices.push(Choice::Later);
            }
        });
    });
}

/// A dialog of the shell, with more room around its text than a menu or a panel has.
pub(super) fn dialog(ui: &Ui, name: &str) -> egui::Modal {
    let margin = egui::Margin::from(tokens(ui).metrics.margin * 2.0);
    egui::Modal::new(egui::Id::unique(name))
        .frame(egui::Frame::popup(ui.style()).inner_margin(margin))
}

/// The answers of a dialog in a row at its logical end; the first one added stands last.
pub(super) fn ends_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let height = tokens(ui).metrics.row_height;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::right_to_left(egui::Align::Center),
        add,
    );
}

fn banner_text(banner: &Banner, localize: &dyn Localize) -> String {
    let args: Vec<(&str, Value)> = banner
        .arguments
        .iter()
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    resolve(localize, banner.message_id, &args)
}

/// Draws the banners of `tab` in quiet strips at the top of the frame, each with an icon and at most
/// one action at its end; nothing without banners.
pub fn banners(
    ui: &mut Ui,
    tab: &Tab,
    icons: Option<&Icons>,
    localize: &dyn Localize,
    choices: &mut Vec<Choice>,
) {
    if tab.banners().is_empty() {
        return;
    }
    let t = tokens(ui);
    let m = &t.metrics;
    let frame = egui::Frame::new()
        .fill(t.colors.surface)
        .inner_margin(egui::vec2(m.margin, m.spacing));
    let strip = egui::Panel::top("arc-app-banners")
        .frame(frame)
        .show_separator_line(false);
    let shown = strip.show(ui, |ui| {
        for banner in tab.banners() {
            // An edit lock is a state the user works around; the rest needs attention.
            let (icon, color) = if banner.message_id.contains("lock") {
                ("lock", t.colors.text_muted)
            } else {
                ("warning", t.colors.warning)
            };
            let take_over = matches!(banner.message_id, STALE_LOCK | STALE_LOCK_ANONYMOUS);
            ui.horizontal(|ui| {
                ui.set_min_height(m.row_height);
                if let Some(image) =
                    icons.and_then(|i| i.image(icon, egui::Vec2::splat(m.icon), color))
                {
                    ui.add(image);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if take_over && ui.button(TAKE_OVER.text(localize)).clicked() {
                        choices.push(Choice::TakeOver(tab.id()));
                    }
                    let text = banner_text(banner, localize);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(text).wrap());
                    });
                });
            });
        }
    });
    let rect = shown.response.rect;
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - m.stroke * 0.5, hairline(&t));
}

/// Draws the question about closing the document `name` with unsaved changes as a modal: Save,
/// Discard or Cancel (Escape cancels). The shell asks it when the platform has no native dialog.
/// `draft` is the message of unfinished work ([`super::Interaction::unfinished`]), asked instead.
pub fn close_question(
    ui: &Ui,
    name: &str,
    draft: Option<&str>,
    localize: &dyn Localize,
    choices: &mut Vec<Choice>,
) {
    use crate::application::CloseAnswer;
    let modal = dialog(ui, "arc-app-close").show(ui.ctx(), |ui| {
        let m = tokens(ui).metrics;
        ui.set_width(m.row_height * 16.0);
        ui.heading(name);
        ui.add_space(m.spacing);
        match draft {
            Some(id) => ui.label(arc_ui::resolve(localize, id, &[])),
            None => ui.label(UNSAVED.text(localize)),
        };
        ui.add_space(m.margin);
        ends_row(ui, |ui| {
            let save = controls::primary_button(CLOSE_SAVE.text(localize));
            for (button, answer) in [
                (save, CloseAnswer::Save),
                (
                    egui::Button::new(CLOSE_DISCARD.text(localize)),
                    CloseAnswer::Discard,
                ),
                (
                    egui::Button::new(CLOSE_CANCEL.text(localize)),
                    CloseAnswer::Cancel,
                ),
            ] {
                if ui.add(button).clicked() {
                    choices.push(Choice::Close(answer));
                }
            }
        });
    });
    if modal.should_close() && choices.is_empty() {
        choices.push(Choice::Close(CloseAnswer::Cancel));
    }
}
