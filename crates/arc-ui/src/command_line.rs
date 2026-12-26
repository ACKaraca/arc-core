//! The command line widget (CORE-UI-006) with the Escape and Enter standard (CORE-UI-031) and
//! undo keys (CORE-UI-032).
//!
//! The widget draws the state of an `arc_command::CommandLine` driver: the active prompt with its
//! keyword options, the input field, the completion candidates the caller computed with
//! `CommandLine::complete`, and a searchable history. It never calls the driver: it returns a
//! [`LineAction`] that the application applies (`submit`, `repeat_last`, `back`, `cancel`, or
//! invoking an [`Intent`]). [`escape`], [`enter`], [`undo`] and [`redo`] are the decisions as
//! pure functions of a [`LineStatus`].

use std::collections::VecDeque;

use arc_base::error::Value;
use arc_command::line::{Completion, MAX_LINE_BYTES};
use arc_command::{CommandLine, Prompt};
use egui::{EventFilter, Key, Label, Modifiers, Role, Sense, TextEdit, TextStyle, Ui, WidgetInfo};

use crate::command::Intent;
use crate::text::{Direction, Localize, messages, resolve};
use crate::theme::tokens;
use crate::{controls, fonts};

/// History entries kept.
pub const MAX_HISTORY: usize = 200;
/// Completion candidates shown.
pub const MAX_SHOWN_CANDIDATES: usize = 10;

/// The commands the line emits for keys that do not belong to the active command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineCommands {
    /// Undo in the document.
    pub undo: String,
    /// Redo in the document.
    pub redo: String,
    /// Clear the selection.
    pub clear_selection: String,
}

/// What the key decisions read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineStatus {
    /// A command is active (prompting).
    pub active: bool,
    /// The answers the active command has collected.
    pub answers: usize,
    /// The selection is not empty.
    pub has_selection: bool,
    /// A completed command can be repeated.
    pub has_last: bool,
}

impl LineStatus {
    /// The status of `line` with the caller's selection state.
    #[must_use]
    pub fn of(line: &CommandLine, has_selection: bool) -> Self {
        Self {
            active: line.active().is_some(),
            answers: line.active().map_or(0, |s| s.answers().len()),
            has_selection,
            has_last: line.last().is_some(),
        }
    }
}

/// What the application does after a key or click in the command line.
#[derive(Debug, Clone, PartialEq)]
pub enum LineAction {
    /// Clear the typed text (the widget already did).
    ClearInput,
    /// `CommandLine::submit` with the text; an empty text accepts the prompt's default.
    Submit(String),
    /// `CommandLine::repeat_last`.
    Repeat,
    /// `CommandLine::back`: step back one answer.
    Back,
    /// `CommandLine::cancel`.
    Cancel,
    /// Invoke the intent.
    Invoke(Intent),
    /// `CommandLine::cancel`, then invoke the intent.
    CancelThen(Intent),
}

/// Escape: clear typed text, else cancel the active command whatever it has collected, else
/// clear the selection; `None` when there is nothing to cancel. Stepping back one answer is
/// undo's job, not Escape's.
#[must_use]
pub fn escape(status: LineStatus, typed: &str, commands: &LineCommands) -> Option<LineAction> {
    Some(if !typed.is_empty() {
        LineAction::ClearInput
    } else if status.active {
        LineAction::Cancel
    } else if status.has_selection {
        LineAction::Invoke(Intent::new(commands.clear_selection.clone()))
    } else {
        return None;
    })
}

/// Enter: answer the prompt (empty text accepts its default), run a typed line, else repeat the
/// last command; `None` when idle with nothing to repeat.
#[must_use]
pub fn enter(status: LineStatus, typed: &str) -> Option<LineAction> {
    let typed = typed.trim();
    if status.active || !typed.is_empty() {
        Some(LineAction::Submit(typed.to_owned()))
    } else if status.has_last {
        Some(LineAction::Repeat)
    } else {
        None
    }
}

/// Undo: step back inside the active command first (cancelling it at its first prompt), else
/// undo in the document. It always resolves.
#[must_use]
pub fn undo(status: LineStatus, commands: &LineCommands) -> LineAction {
    if status.active && status.answers > 0 {
        LineAction::Back
    } else if status.active {
        LineAction::Cancel
    } else {
        LineAction::Invoke(Intent::new(commands.undo.clone()))
    }
}

/// Redo: redo in the document; an active command is cancelled first, because its answers may
/// refer to the state that redo replaces. It always resolves.
#[must_use]
pub fn redo(status: LineStatus, commands: &LineCommands) -> LineAction {
    let intent = Intent::new(commands.redo.clone());
    if status.active {
        LineAction::CancelThen(intent)
    } else {
        LineAction::Invoke(intent)
    }
}

/// Submitted lines, most recent first, without repeats.
#[derive(Debug, Clone, Default)]
pub struct History {
    entries: VecDeque<String>,
}

impl History {
    /// Records `line` (trimmed, cut to the driver's line limit); a blank line is not recorded.
    /// An earlier equal entry moves to the front; the oldest entry beyond [`MAX_HISTORY`] goes.
    pub fn push(&mut self, line: &str) {
        let mut line = line.trim();
        if line.is_empty() {
            return;
        }
        while line.len() > MAX_LINE_BYTES {
            let mut end = MAX_LINE_BYTES.min(line.len());
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line = line.get(..end).unwrap_or_default();
        }
        self.entries.retain(|e| e != line);
        self.entries.push_front(line.to_owned());
        self.entries.truncate(MAX_HISTORY);
    }

    /// The entries containing `query` (ignoring case), most recent first.
    pub fn search<'a>(&'a self, query: &str) -> impl Iterator<Item = &'a str> + 'a {
        let query = query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(move |e| e.to_lowercase().contains(&query))
            .map(String::as_str)
    }

    /// The number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What the widget reads besides the driver.
#[derive(Clone, Copy)]
pub struct LineContext<'a> {
    /// The message source.
    pub localize: &'a dyn Localize,
    /// The selection is not empty.
    pub has_selection: bool,
    /// The commands for undo, redo and clearing the selection.
    pub commands: &'a LineCommands,
}

/// The command line widget's state.
#[derive(Debug, Clone, Default)]
pub struct CommandLineView {
    /// The typed text.
    pub input: String,
    /// The submitted lines.
    pub history: History,
    /// The language tag of the labels; its direction orders the options and aligns the text.
    pub language: String,
    /// Overrides the direction the language gives.
    pub direction: Option<Direction>,
    /// The name of the running command, shown before the prompt.
    pub command: Option<String>,
    /// Space ends the typed input like Enter, unless the prompt takes free text or the input
    /// already holds a space. A host whose command syntax has spaces (inline arguments) leaves
    /// it off, which is the default.
    pub space_submits: bool,
    /// Actions of further submits in the same frame; the host takes them with
    /// [`Self::take_queued`] after each draw.
    queued: Vec<LineAction>,
    /// The input field, once drawn.
    field: Option<egui::Id>,
    /// Moves keyboard focus to the input field in the next pass; cleared by [`Self::show_with`].
    /// A host sets it when the user types outside any text field.
    pub take_focus: bool,
    /// Another text field had the keyboard focus when the frame began: Enter and Escape that field
    /// gave up in this frame are not the line's. A host sets it before each frame.
    pub defer_keys: bool,
    highlighted: Option<usize>,
    recall: Option<(String, usize)>,
}

/// The text of `prompt` in the language of `localize`, with the default it shows, if any.
#[must_use]
pub fn prompt_text(prompt: &Prompt, localize: &dyn Localize) -> String {
    let args: Vec<(&str, Value)> = prompt
        .message
        .args
        .iter()
        .map(|(k, v)| (k.as_str(), Value::Text(v.clone())))
        .collect();
    let mut text = resolve(localize, &prompt.message.id, &args);
    // A product that shows the default of the prompt (the remembered value, in the units the
    // person reads) names it in the message argument `default`.
    if let Some(default) = prompt.message.args.get("default") {
        text.push_str(&format!(" <{default}>"));
    }
    text
}

/// The keyword options of `prompt` as buttons; the answer of a click.
fn keyword_buttons(
    ui: &mut Ui,
    direction: Direction,
    prompt: &Prompt,
    localize: &dyn Localize,
) -> Option<LineAction> {
    direction
        .row(ui, true, |ui| {
            let mut action = None;
            for option in prompt.keyword_options() {
                let mut text = resolve(localize, &option.label, &[]);
                if let Some(c) = option.shortcut {
                    text = format!("{text} ({c})");
                }
                if ui.button(text).clicked() {
                    action = Some(LineAction::Submit(option.id.clone()));
                }
            }
            action
        })
        .inner
}

/// Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z. They also work while a widget that is no text field has the
/// focus (the viewport after a click): only a text field keeps them for its own text.
fn undo_redo_keys(ui: &Ui, status: LineStatus, context: &LineContext<'_>) -> Option<LineAction> {
    let (redo_shift, undo_key, redo_key) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
            i.consume_key(Modifiers::COMMAND, Key::Z),
            i.consume_key(Modifiers::COMMAND, Key::Y),
        )
    });
    if redo_shift || redo_key {
        Some(redo(status, context.commands))
    } else if undo_key {
        Some(undo(status, context.commands))
    } else {
        None
    }
}

impl CommandLineView {
    /// Draws the prompt, its keyword options, the input field and the completion candidates of
    /// `completion` (computed by the caller for [`CommandLineView::input`]), and handles keys:
    /// Escape, Enter, Up and Down (completion highlight, or history entries containing the typed
    /// text), and Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z (Cmd on macOS) while the field or nothing has
    /// focus, before the field's own text undo can take them.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        line: &CommandLine,
        completion: &Completion,
        context: &LineContext<'_>,
    ) -> Option<LineAction> {
        let status = LineStatus::of(line, context.has_selection);
        let prompt = line.active().and_then(|s| s.prompt());
        self.show_with(ui, status, prompt, true, completion, context)
    }

    /// Draws the command line for a prompt and status the caller supplies, instead of a
    /// [`CommandLine`]: a product whose controller keeps the line. `prompt` labels the field and,
    /// with `keywords`, adds its keyword options as buttons; a product that shows the options in
    /// its own option bar passes `keywords: false`. Keys and actions are the same as
    /// [`CommandLineView::show`].
    #[allow(
        clippy::too_many_lines,
        reason = "one line with its keys and candidates"
    )]
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        status: LineStatus,
        prompt: Option<&Prompt>,
        keywords: bool,
        completion: &Completion,
        context: &LineContext<'_>,
    ) -> Option<LineAction> {
        let id = ui.make_persistent_id("arc-command-line");
        self.field = Some(id);
        if std::mem::take(&mut self.take_focus) {
            ui.memory_mut(|m| m.request_focus(id));
            self.cursor_to_end(ui, id);
        }
        let focused = ui.memory(|m| m.focused());
        let in_field = focused == Some(id);
        let ours = in_field || (focused.is_none() && !self.defer_keys);
        let shown = completion.candidates.len().min(MAX_SHOWN_CANDIDATES);
        let mut action = None;
        if in_field {
            action = self.apply_typing_in_order(ui, id, status, completion);
        }
        if ours || !ui.ctx().text_edit_focused() {
            action = undo_redo_keys(ui, status, context).or(action);
        }
        if ours {
            let keys = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Escape),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    in_field && i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    in_field && i.consume_key(Modifiers::NONE, Key::ArrowDown),
                )
            });
            let (esc, ret, up, down) = keys;
            if esc {
                action = escape(status, &self.input, context.commands);
                if action == Some(LineAction::ClearInput) {
                    self.input.clear();
                }
            } else if ret {
                match self.highlighted.and_then(|h| completion.candidates.get(h)) {
                    Some(candidate) => self.complete(completion, &candidate.text),
                    None => action = self.submit(status),
                }
            } else if (up || down) && shown > 0 && !self.input.is_empty() {
                let last = shown - 1;
                self.highlighted = Some(match (self.highlighted, down) {
                    (None, true) => 0,
                    (None, false) => last,
                    (Some(h), true) => (h + 1).min(last),
                    (Some(h), false) => h.saturating_sub(1),
                });
            } else if up || down {
                self.recall(up);
            }
        }

        let label_text = prompt.map_or_else(
            || messages::COMMAND_LINE.text(context.localize),
            |p| prompt_text(p, context.localize),
        );
        let label_text = match (&self.command, prompt) {
            (Some(name), Some(_)) => format!("{name}  {label_text}"),
            _ => label_text,
        };
        let direction = self.layout_direction();
        if let Some(prompt) = prompt.filter(|_| keywords) {
            action = keyword_buttons(ui, direction, prompt, context.localize).or(action);
        }
        // Space ends the input like Enter, except where the prompt takes free text or the
        // typed text already holds a space or is a command identifier, which takes parameters.
        let space_submits = self.space_submits
            && !prompt.is_some_and(|p| {
                p.accepts
                    .iter()
                    .any(|a| matches!(a, arc_command::prompt::Accept::Text { .. }))
            });
        let field = self.input_row(ui, id, &label_text, prompt.is_some(), direction);
        if field.changed() {
            self.highlighted = None;
            self.recall = None;
            let typed = self.input.trim_end_matches(' ');
            if space_submits
                && self.input.ends_with(' ')
                && !typed.trim_start().contains(' ')
                && (prompt.is_some()
                    || !typed
                        .trim_start()
                        .trim_start_matches(['_', '-', '.'])
                        .contains('.'))
                && action.is_none()
            {
                self.input = typed.trim_start().to_owned();
                action = self.submit(status);
            }
        }
        if !self.input.is_empty() {
            let t = tokens(ui);
            let font = TextStyle::Monospace.resolve(ui.style());
            let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
            for (index, candidate) in completion.candidates.iter().take(shown).enumerate() {
                let on = self.highlighted == Some(index);
                let text = candidate.text.as_str();
                let (rect, row) = controls::list_row(ui, on, Sense::click());
                row.widget_info(|| WidgetInfo::selected(Role::Button, true, on, text));
                let color = t.colors.text;
                let galley =
                    controls::elided(ui.painter(), text, font.clone(), color, rect.width());
                controls::text_at_start(ui.painter(), rect, galley, direction.is_right_to_left());
                if row.clicked() {
                    self.complete(completion, &candidate.text);
                    field.request_focus();
                }
            }
            ui.spacing_mut().item_spacing.y = gap;
        }
        action
    }

    /// Gives up the keyboard focus the field kept after a finished command, when a Delete press
    /// has nothing to delete in it: the line is empty and no command runs, so the key is meant
    /// for the selection. A host calls it before it reads its key bindings.
    pub fn yield_delete(&self, ctx: &egui::Context, events: &[egui::Event]) {
        let delete = |e: &egui::Event| {
            matches!(
                e,
                egui::Event::Key {
                    key: Key::Delete,
                    pressed: true,
                    ..
                }
            )
        };
        if self.input.is_empty()
            && self.command.is_none()
            && let Some(id) = self.field
            && events.iter().any(delete)
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    /// The further actions of the last draw, oldest first: a frame that carries several Enters
    /// submits several lines, and [`Self::show_with`] returns only the first.
    pub fn take_queued(&mut self) -> Vec<LineAction> {
        std::mem::take(&mut self.queued)
    }

    /// When the frame holds an Enter, applies its text events and Enters in the order they came,
    /// so characters typed before an Enter are in the line it submits, and returns the first
    /// submit; the others are queued. Without an Enter the field takes the text itself.
    fn apply_typing_in_order(
        &mut self,
        ui: &Ui,
        id: egui::Id,
        status: LineStatus,
        completion: &Completion,
    ) -> Option<LineAction> {
        let is_enter = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.any());
        let events = ui.input(|i| i.events.clone());
        if !events.iter().any(is_enter) {
            return None;
        }
        ui.input_mut(|i| {
            i.events
                .retain(|e| !matches!(e, egui::Event::Text(_)) && !is_enter(e))
        });
        let mut actions = Vec::new();
        for event in &events {
            match event {
                egui::Event::Text(t) => {
                    self.input.extend(t.chars().filter(|c| !c.is_control()));
                    self.highlighted = None;
                    self.recall = None;
                }
                e if is_enter(e) => {
                    match self.highlighted.and_then(|h| completion.candidates.get(h)) {
                        Some(candidate) => self.complete(completion, &candidate.text),
                        None => actions.extend(self.submit(status)),
                    }
                }
                _ => {}
            }
        }
        // The field must continue after the text this function put into the line.
        self.cursor_to_end(ui, id);
        let mut actions = actions.into_iter();
        let first = actions.next();
        self.queued.extend(actions);
        first
    }

    /// Puts the text cursor behind the typed text.
    fn cursor_to_end(&self, ui: &Ui, id: egui::Id) {
        let end = egui::text::CCursor::new(self.input.chars().count());
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), id);
    }

    /// The row of the label and the input field.
    fn input_row(
        &mut self,
        ui: &mut Ui,
        id: egui::Id,
        label: &str,
        asking: bool,
        direction: Direction,
    ) -> egui::Response {
        direction
            .row(ui, false, |ui| {
                // A prompt asks for something; the name of the idle line only labels it.
                let label = if asking {
                    // A long prompt is cut, with the whole in a tooltip, and leaves the field room.
                    let width = ui.available_width() * 0.6;
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        ui.add(Label::new(fonts::title(label)).truncate())
                    })
                    .inner
                } else {
                    ui.weak(label)
                };
                ui.add(
                    TextEdit::singleline(&mut self.input)
                        .id(id)
                        .font(TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .align(direction.start_align())
                        // Escape and the vertical arrows belong to the command line, not to
                        // focus movement.
                        .event_filter(EventFilter {
                            tab: false,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                        }),
                )
                .labelled_by(label.id)
            })
            .inner
    }

    /// The layout direction: [`CommandLineView::direction`] when set, else the direction of
    /// [`CommandLineView::language`].
    #[must_use]
    pub fn layout_direction(&self) -> Direction {
        Direction::resolve(&self.language, self.direction)
    }

    fn submit(&mut self, status: LineStatus) -> Option<LineAction> {
        let action = enter(status, &self.input);
        if matches!(action, Some(LineAction::Submit(_))) {
            self.history.push(&self.input);
            self.input.clear();
        }
        self.highlighted = None;
        self.recall = None;
        action
    }

    fn complete(&mut self, completion: &Completion, text: &str) {
        let span = completion
            .span
            .map_or(0..self.input.len(), |s| s.start..s.end);
        if self.input.get(span.clone()).is_some() {
            self.input.replace_range(span, text);
        }
        self.highlighted = None;
    }

    /// Up (`older`) or Down through the history entries containing the text typed before
    /// recall started.
    fn recall(&mut self, older: bool) {
        let (query, at) = self
            .recall
            .clone()
            .unwrap_or((self.input.clone(), usize::MAX));
        let found: Vec<&str> = self.history.search(&query).collect();
        let next = match (at, older) {
            (usize::MAX, true) => 0,
            (usize::MAX, false) => return,
            (n, true) => (n + 1).min(found.len().saturating_sub(1)),
            (0, false) => {
                self.input = query;
                self.recall = None;
                return;
            }
            (n, false) => n - 1,
        };
        if let Some(entry) = found.get(next) {
            self.input = (*entry).to_owned();
            self.recall = Some((query, next));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> LineCommands {
        LineCommands {
            undo: "core.edit.undo".into(),
            redo: "core.edit.redo".into(),
            clear_selection: "core.select.clear".into(),
        }
    }

    fn status(active: bool, answers: usize, has_selection: bool, has_last: bool) -> LineStatus {
        LineStatus {
            active,
            answers,
            has_selection,
            has_last,
        }
    }

    #[test]
    fn escape_steps_back_through_text_prompt_command_and_selection() {
        let c = commands();
        assert_eq!(
            escape(status(true, 2, true, true), "12", &c),
            Some(LineAction::ClearInput)
        );
        // One Escape cancels the whole command, whatever it has collected.
        assert_eq!(
            escape(status(true, 2, true, true), "", &c),
            Some(LineAction::Cancel)
        );
        assert_eq!(
            escape(status(true, 0, true, true), "", &c),
            Some(LineAction::Cancel)
        );
        assert_eq!(
            escape(status(false, 0, true, true), "", &c),
            Some(LineAction::Invoke(Intent::new("core.select.clear")))
        );
        assert_eq!(escape(status(false, 0, false, true), "", &c), None);
    }

    #[test]
    fn enter_accepts_default_runs_line_or_repeats() {
        assert_eq!(
            enter(status(true, 1, false, true), "  "),
            Some(LineAction::Submit(String::new()))
        );
        assert_eq!(
            enter(status(false, 0, false, true), " line 3 "),
            Some(LineAction::Submit("line 3".into()))
        );
        assert_eq!(
            enter(status(false, 0, false, true), ""),
            Some(LineAction::Repeat)
        );
        assert_eq!(enter(status(false, 0, false, false), ""), None);
    }

    #[test]
    fn undo_and_redo_always_resolve() {
        let c = commands();
        assert_eq!(undo(status(true, 1, false, false), &c), LineAction::Back);
        assert_eq!(undo(status(true, 0, false, false), &c), LineAction::Cancel);
        assert_eq!(
            undo(status(false, 0, false, false), &c),
            LineAction::Invoke(Intent::new("core.edit.undo"))
        );
        assert_eq!(
            redo(status(true, 3, false, false), &c),
            LineAction::CancelThen(Intent::new("core.edit.redo"))
        );
        assert_eq!(
            redo(status(false, 0, false, false), &c),
            LineAction::Invoke(Intent::new("core.edit.redo"))
        );
    }

    #[test]
    fn history_is_bounded_searchable_and_without_repeats() {
        let mut h = History::default();
        for i in 0..MAX_HISTORY + 20 {
            h.push(&format!("line {i}"));
        }
        h.push("  ");
        h.push("circle 5");
        h.push("line 300");
        h.push("circle 5");
        assert_eq!(h.len(), MAX_HISTORY);
        assert_eq!(h.search("CIRC").collect::<Vec<_>>(), ["circle 5"]);
        assert_eq!(h.search("").next(), Some("circle 5"));
        h.push(&"é".repeat(MAX_LINE_BYTES));
        assert!(
            h.search("é")
                .next()
                .is_some_and(|e| e.len() <= MAX_LINE_BYTES)
        );
    }

    #[test]
    fn recall_walks_matching_entries_and_returns_to_the_typed_text() {
        let mut v = CommandLineView::default();
        for line in ["move", "line 1", "copy", "line 2"] {
            v.history.push(line);
        }
        v.input = "line".into();
        v.recall(true);
        assert_eq!(v.input, "line 2");
        v.recall(true);
        assert_eq!(v.input, "line 1");
        v.recall(true);
        assert_eq!(v.input, "line 1");
        v.recall(false);
        v.recall(false);
        assert_eq!(v.input, "line");
    }
}
