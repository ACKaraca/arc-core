//! Named workspaces in the shell (CORE-UI-002): the View menu's entries, the name dialog and the
//! file that keeps the saved workspaces and the last arrangement. The model is
//! [`arc_ui::Workspaces`]; the built-in workspace is the product's default layout.

use std::path::Path;

use arc_base::Result;
use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{DockLayout, Localize, MAX_NAME_CHARS, Message, Workspace, Workspaces};
use toml::{Table, Value};

use crate::{codes, settings_file};

/// The name of the built-in workspace, which the menu shows translated.
pub const DEFAULT_WORKSPACE: &str = "Default";

const MENU: Message = Message {
    message_id: "app-workspaces",
};
const DEFAULT: Message = Message {
    message_id: "app-workspace-default",
};
const SAVE: Message = Message {
    message_id: "app-workspace-save",
};
const SAVE_AS: Message = Message {
    message_id: "app-workspace-save-as",
};
const RENAME: Message = Message {
    message_id: "app-workspace-rename",
};
const DELETE: Message = Message {
    message_id: "app-workspace-delete",
};
const RESET: Message = Message {
    message_id: "app-workspace-reset",
};
const EXPORT: Message = Message {
    message_id: "app-workspace-export",
};
const IMPORT: Message = Message {
    message_id: "app-workspace-import",
};
const NAME: Message = Message {
    message_id: "app-workspace-name",
};
const TEXT: Message = Message {
    message_id: "app-workspace-text",
};
const ASK_DELETE: Message = Message {
    message_id: "app-workspace-ask-delete",
};
const OK: Message = Message {
    message_id: "app-workspace-ok",
};
const CANCEL: Message = Message {
    message_id: "app-close-cancel",
};

/// What the user does with workspaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceAction {
    /// Shows the arrangement of another workspace.
    Switch(String),
    /// Stores the current arrangement in the active workspace.
    Save,
    /// Stores the current arrangement as a workspace of this name and makes it active.
    SaveAs(String),
    /// Renames the active workspace, which is one of the user's own.
    Rename(String),
    /// Deletes the active workspace, which is one of the user's own.
    Delete,
    /// Returns to the active workspace as delivered (the built-in one) or as saved.
    Reset,
    /// Copies the active workspace with the current arrangement to the clipboard.
    Export,
    /// Adds the workspace an export text holds and switches to it.
    Import(String),
    /// Opens the dialog that asks for a name or a text.
    Ask(Question),
    /// Closes the dialog.
    Dismiss,
}

/// What the workspace dialog asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The name of [`WorkspaceAction::SaveAs`].
    SaveAs,
    /// The name of [`WorkspaceAction::Rename`].
    Rename,
    /// The text of [`WorkspaceAction::Import`].
    Import,
    /// Whether [`WorkspaceAction::Delete`] is meant.
    Delete,
}

/// What the View menu lists.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceRows {
    /// The names, the built-in one first.
    pub names: Vec<String>,
    /// The active one.
    pub active: String,
    /// The active one is the user's own, so it can be renamed and deleted.
    pub own: bool,
    /// The arrangement on screen differs from the active one as saved; a dot shows it.
    pub changed: bool,
}

/// Draws the workspaces submenu.
pub(super) fn menu(
    ui: &mut Ui,
    rows: &WorkspaceRows,
    localize: &dyn Localize,
) -> Option<WorkspaceAction> {
    let mut chosen = None;
    let dot = |label: String, shown: bool| {
        if shown {
            format!("{label} \u{2022}")
        } else {
            label
        }
    };
    ui.menu_button(dot(MENU.text(localize), rows.changed), |ui| {
        for name in &rows.names {
            let label = if name == DEFAULT_WORKSPACE {
                DEFAULT.text(localize)
            } else {
                name.clone()
            };
            let active = *name == rows.active;
            if ui
                .radio(active, dot(label, active && rows.changed))
                .clicked()
            {
                chosen = Some(WorkspaceAction::Switch(name.clone()));
            }
        }
        ui.separator();
        for (message, action, enabled) in [
            (SAVE, WorkspaceAction::Save, true),
            (SAVE_AS, WorkspaceAction::Ask(Question::SaveAs), true),
            (RENAME, WorkspaceAction::Ask(Question::Rename), rows.own),
            (DELETE, WorkspaceAction::Ask(Question::Delete), rows.own),
            (RESET, WorkspaceAction::Reset, true),
            (EXPORT, WorkspaceAction::Export, true),
            (IMPORT, WorkspaceAction::Ask(Question::Import), true),
        ] {
            let button = egui::Button::new(message.text(localize));
            if ui.add_enabled(enabled, button).clicked() {
                chosen = Some(action);
            }
        }
        if chosen.is_some() {
            ui.close();
        }
    });
    chosen
}

/// Draws the dialog asking `question`, with what is typed so far in `text`.
pub(super) fn dialog(
    ui: &Ui,
    question: Question,
    text: &mut String,
    localize: &dyn Localize,
) -> Option<WorkspaceAction> {
    let margin = egui::Margin::from(tokens(ui).metrics.margin * 2.0);
    let mut chosen = None;
    let modal = egui::Modal::new(egui::Id::unique("arc-app-workspace"))
        .frame(egui::Frame::popup(ui.style()).inner_margin(margin))
        .show(ui.ctx(), |ui| {
            let m = tokens(ui).metrics;
            ui.set_width(m.row_height * 16.0);
            let mut enter = false;
            if question == Question::Delete {
                ui.label(ASK_DELETE.text(localize));
                ui.strong(text.as_str());
            } else {
                let (label, field) = match question {
                    Question::Import => (TEXT, egui::TextEdit::multiline(text).desired_rows(8)),
                    _ => (NAME, egui::TextEdit::singleline(text)),
                };
                let label = ui.label(label.text(localize));
                // A long text scrolls: the buttons stay in the window.
                let response = egui::ScrollArea::vertical()
                    .max_height(m.row_height * 10.0)
                    .show(ui, |ui| ui.add(field.desired_width(f32::INFINITY)))
                    .inner
                    .labelled_by(label.id);
                // Asked first: taking the focus back would hide that Enter gave it up.
                enter = question != Question::Import
                    && response.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !enter && ui.memory(|memory| memory.focused().is_none()) {
                    response.request_focus();
                }
            }
            ui.add_space(m.margin);
            ui.horizontal(|ui| {
                if ui.button(OK.text(localize)).clicked() || enter {
                    let typed = text.trim().to_owned();
                    chosen = Some(match question {
                        Question::SaveAs => WorkspaceAction::SaveAs(typed),
                        Question::Rename => WorkspaceAction::Rename(typed),
                        Question::Import => WorkspaceAction::Import(typed),
                        Question::Delete => WorkspaceAction::Delete,
                    });
                }
                if ui.button(CANCEL.text(localize)).clicked() {
                    chosen = Some(WorkspaceAction::Dismiss);
                }
            });
        });
    if chosen.is_none() && modal.should_close() {
        chosen = Some(WorkspaceAction::Dismiss);
    }
    chosen
}

/// What [`load`] read.
pub(super) struct Loaded {
    pub(super) all: Workspaces,
    /// The arrangement as it was left, when one was kept.
    pub(super) current: Option<DockLayout>,
    /// Entries this version cannot read; [`save`] writes them back unchanged.
    pub(super) unread: Vec<String>,
    /// Why the file or an entry of it could not be used.
    pub(super) problems: Vec<arc_base::Error>,
    /// The file could not be read: it must not be written over.
    pub(super) unreadable: bool,
}

/// `name`, or with the first number that makes it one no workspace has.
pub(super) fn free_name(all: &Workspaces, name: &str) -> String {
    if all.get(name).is_none() {
        return name.to_owned();
    }
    // More numbers than there can be workspaces.
    (2..200)
        .map(|n| {
            let suffix = format!(" {n}");
            let keep = MAX_NAME_CHARS.saturating_sub(suffix.len());
            let head: String = name.chars().take(keep).collect();
            format!("{}{suffix}", head.trim_end())
        })
        .find(|n| all.get(n).is_none())
        .unwrap_or_default()
}

/// Reads the file at `path` into `all`, which holds the built-in workspaces. A file that is not
/// readable is set aside as for settings files; an entry that is not is kept for [`save`].
pub(super) fn load(path: &Path, mut all: Workspaces) -> Loaded {
    let mut problems = Vec::new();
    let mut unread = Vec::new();
    let mut unreadable = false;
    let table = match settings_file::load(path) {
        Ok(loaded) => {
            problems.extend(loaded.set_aside.map(|a| a.problem));
            loaded.table
        }
        Err(e) => {
            unreadable = true;
            problems.push(arc_base::Error::new(codes::WORKSPACE_UNREADABLE).with_source(e));
            Table::new()
        }
    };
    let entries = table.get("saved").and_then(Value::as_array);
    for text in entries.into_iter().flatten().filter_map(Value::as_str) {
        if let Err(e) = Workspaces::import(text).and_then(|w| all.save(w)) {
            problems.push(e);
            unread.push(text.to_owned());
        }
    }
    let current = table.get("current").and_then(Value::as_str);
    let current =
        current.and_then(|text| Workspaces::import(text).map_err(|e| problems.push(e)).ok());
    if let Some(name) = table.get("active").and_then(Value::as_str) {
        // A workspace that is gone leaves the built-in one active.
        let _ = all.switch(name);
    }
    Loaded {
        all,
        current: current.map(|w| w.layout().clone()),
        unread,
        problems,
        unreadable,
    }
}

/// Writes the saved workspaces, the active name and the arrangement `current`.
pub(super) fn save(
    path: &Path,
    all: &Workspaces,
    current: &DockLayout,
    unread: &[String],
) -> Result<()> {
    let active = all.active().name().to_owned();
    let now = Workspaces::new(vec![Workspace::new(
        active.clone(),
        current.clone(),
        Vec::new(),
        Vec::new(),
    )?])?;
    let mut saved = Vec::new();
    for workspace in all.saved() {
        saved.push(Value::String(all.export(workspace.name())?));
    }
    saved.extend(unread.iter().cloned().map(Value::String));
    let mut table = Table::new();
    table.insert("current".into(), Value::String(now.export(&active)?));
    table.insert("active".into(), Value::String(active));
    table.insert("saved".into(), Value::Array(saved));
    settings_file::save(path, &table)
}
