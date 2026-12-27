//! The connection of an assistant or another program to the open document: the panel that allows
//! it and takes it away again, and the card that asks before a client changes a document.

use std::collections::BTreeMap;

use arc_base::error::Value;
use arc_command::Permission;
use arc_ui::controls;
use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{Localize, Message, SecretAction, SecretField, fonts, resolve};

use super::{Action, Panel, PanelContext, prompts};
use crate::application::Application;
use crate::automation::{
    ASSISTANT, Answer, AutomationRequest, AutomationView, ChatView, ClientInfo, Endpoint, Question,
    Trial, UNASKED_RUN, assist::Turn,
};
use crate::secrets::Secret;

const UNAVAILABLE: Message = Message {
    message_id: "app-assistant-unavailable",
};
const NONE: Message = Message {
    message_id: "app-assistant-none",
};
const NONE_HINT: Message = Message {
    message_id: "app-assistant-none-hint",
};
const ALLOW: Message = Message {
    message_id: "app-assistant-allow",
};
const CONNECTED: Message = Message {
    message_id: "app-assistant-connected",
};
const WAITING: Message = Message {
    message_id: "app-assistant-waiting",
};
const COPY: Message = Message {
    message_id: "app-assistant-copy",
};
const COPY_HINT: Message = Message {
    message_id: "app-assistant-copy-hint",
};
const NO_CLI: Message = Message {
    message_id: "app-assistant-no-cli",
};
const REVOKE: Message = Message {
    message_id: "app-assistant-revoke",
};
const FAILED: Message = Message {
    message_id: "app-assistant-failed",
};
const ASK: Message = Message {
    message_id: "app-assistant-ask",
};
const ASK_UNDO: Message = Message {
    message_id: "app-assistant-ask-undo",
};
const ASK_REDO: Message = Message {
    message_id: "app-assistant-ask-redo",
};
const HIGHLIGHTED: Message = Message {
    message_id: "app-assistant-highlighted",
};
const EFFECT: Message = Message {
    message_id: "app-assistant-effect",
};
const APPLY: Message = Message {
    message_id: "app-assistant-apply",
};
const DECLINE: Message = Message {
    message_id: "app-assistant-decline",
};
const APPLY_RUN: Message = Message {
    message_id: "app-assistant-apply-run",
};
const UNASKED: Message = Message {
    message_id: "app-assistant-unasked",
};
const ASK_AGAIN: Message = Message {
    message_id: "app-assistant-ask-again",
};

const CHAT: Message = Message {
    message_id: "app-assistant-chat",
};
const EXTERNAL: Message = Message {
    message_id: "app-assistant-external",
};
const ADDRESS_LABEL: Message = Message {
    message_id: "app-assistant-address",
};
const MODEL_LABEL: Message = Message {
    message_id: "app-assistant-model",
};
const SAVE: Message = Message {
    message_id: "app-assistant-save",
};
const SETTINGS: Message = Message {
    message_id: "app-assistant-settings",
};
const START: Message = Message {
    message_id: "app-assistant-start",
};
const START_HINT: Message = Message {
    message_id: "app-assistant-start-hint",
};
const SCOPE: Message = Message {
    message_id: "app-assistant-scope",
};
const TALK: Message = Message {
    message_id: "app-assistant-talk",
};
const NOT_SENT: Message = Message {
    message_id: "app-assistant-not-sent",
};
const ALLOW_DOCUMENT: Message = Message {
    message_id: "app-assistant-allow-document",
};
const TRYING: Message = Message {
    message_id: "app-assistant-trying",
};
const WORKS: Message = Message {
    message_id: "app-assistant-works",
};
const MESSAGE: Message = Message {
    message_id: "app-assistant-message",
};
const SEND: Message = Message {
    message_id: "app-assistant-send",
};
const STOP: Message = Message {
    message_id: "app-assistant-stop",
};
const CLEAR: Message = Message {
    message_id: "app-assistant-clear",
};
const WORKING: Message = Message {
    message_id: "app-assistant-working",
};
const YOU: Message = Message {
    message_id: "app-assistant-you",
};
const NAME_LABEL: Message = Message {
    message_id: "app-assistant-name",
};
const USED: Message = Message {
    message_id: "app-assistant-used",
};
const NOT_USED: Message = Message {
    message_id: "app-assistant-not-used",
};

/// The longest message, in characters.
const MAX_MESSAGE: usize = 16_000;

fn permission(permission: Permission) -> Message {
    match permission {
        Permission::Read => Message {
            message_id: "app-permission-read",
        },
        Permission::Edit => Message {
            message_id: "app-permission-edit",
        },
        Permission::FileRead => Message {
            message_id: "app-permission-file-read",
        },
        Permission::FileWrite => Message {
            message_id: "app-permission-file-write",
        },
        Permission::Network => Message {
            message_id: "app-permission-network",
        },
        Permission::Process => Message {
            message_id: "app-permission-process",
        },
        Permission::Settings => Message {
            message_id: "app-permission-settings",
        },
    }
}

/// The panel of the assistant (CORE-APP-020, CORE-APP-023): the conversation with the user's own
/// model, and the programs that may work on the open document, which it allows and takes the
/// grant away from.
#[derive(Default)]
pub struct AssistantPanel {
    /// The other programs are shown instead of the conversation.
    external: bool,
    /// The address and the model being typed; `None` while the settings are closed.
    settings: Option<(String, String)>,
    /// The typed address and model were saved; the form closes when they are in effect.
    saved: bool,
    /// The key being typed for a provider.
    key: SecretField,
    /// The message being typed.
    message: String,
    /// How many turns the last frame showed.
    shown: usize,
}

impl Panel for AssistantPanel {
    fn needs_document(&self) -> bool {
        false
    }

    fn show(&mut self, ui: &mut Ui, cx: &mut PanelContext<'_>) {
        let l = cx.localize;
        let Some(view) = cx.automation else {
            ui.label(UNAVAILABLE.text(l));
            return;
        };
        let (chat, external) = (CHAT.text(l), EXTERNAL.text(l));
        let current = usize::from(self.external);
        if let Some(chosen) = controls::segmented(ui, current, &[&chat, &external]) {
            self.external = chosen == 1;
        }
        ui.add_space(tokens(ui).metrics.spacing);
        if self.external {
            show_external(ui, view, l, cx.actions);
            return;
        }
        let chat = &view.chat;
        // A provider needs its key next, so the form stays until the user goes on.
        if self.saved
            && !chat.hosted
            && let Some((address, model)) = &self.settings
            && address.trim() == chat.address
            && model.trim() == chat.model
        {
            self.settings = None;
            self.saved = false;
        }
        if self.settings.is_none() && Endpoint::new(&chat.address, &chat.model).is_err() {
            self.settings = Some((chat.address.clone(), chat.model.clone()));
        }
        if self.settings.is_some() {
            // The key and the way on to the conversation stay in reach in a low panel.
            egui::ScrollArea::vertical()
                .id_salt("arc-app-assistant-settings")
                .auto_shrink(false)
                .show(ui, |ui| self.show_settings(ui, chat, l, cx.actions));
        } else {
            self.show_chat(ui, chat, cx.tab.is_some(), l, cx.actions);
        }
    }
}

impl AssistantPanel {
    fn show_settings(
        &mut self,
        ui: &mut Ui,
        chat: &ChatView,
        l: &dyn Localize,
        actions: &mut Vec<Action>,
    ) {
        let Some((address, model)) = &mut self.settings else {
            return;
        };
        ui.add(egui::Label::new(START_HINT.text(l)).wrap());
        ui.add_space(tokens(ui).metrics.spacing);
        let label = ui.label(ADDRESS_LABEL.text(l));
        let edit = egui::TextEdit::singleline(address).hint_text("http://localhost:8080/v1");
        let mut edited = ui.add(edit).labelled_by(label.id).changed();
        let label = ui.label(MODEL_LABEL.text(l));
        edited |= ui
            .text_edit_singleline(model)
            .labelled_by(label.id)
            .changed();
        self.saved &= !edited;
        let problem = Endpoint::new(address, model).err();
        if let Some(problem) = &problem
            && !address.is_empty()
        {
            let text = resolve(l, problem.message_id(), &[]);
            let color = tokens(ui).colors.error;
            ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
        }
        ui.add_space(tokens(ui).metrics.spacing);
        let save = controls::primary_button(SAVE.text(l));
        if ui.add_enabled(problem.is_none(), save).clicked() {
            actions.push(Action::Automation(AutomationRequest::SetModel {
                address: address.trim().to_owned(),
                model: model.trim().to_owned(),
            }));
            self.saved = true;
        }
        let set = address.trim() == chat.address && model.trim() == chat.model;
        if set && problem.is_none() && chat.hosted {
            self.show_key(ui, chat, l, actions);
        }
    }

    /// The key of the provider, and the way on to the conversation.
    fn show_key(
        &mut self,
        ui: &mut Ui,
        chat: &ChatView,
        l: &dyn Localize,
        actions: &mut Vec<Action>,
    ) {
        ui.add_space(tokens(ui).metrics.margin);
        let action = self.key.show(ui, chat.key.as_deref(), chat.keeps_keys, l);
        if let Some(action) = action {
            actions.push(Action::Automation(match action {
                SecretAction::Save(key) => AutomationRequest::SetKey(Secret::new(key)),
                SecretAction::Test => AutomationRequest::TryModel,
                SecretAction::Remove => AutomationRequest::RemoveKey,
            }));
        }
        match &chat.trial {
            Some(Trial::Running) => drop(ui.weak(TRYING.text(l))),
            Some(Trial::Works) => drop(ui.label(WORKS.text(l))),
            Some(Trial::Failed {
                message_id,
                arguments,
            }) => show_problem(ui, message_id, arguments, l),
            None => {}
        }
        ui.add_space(tokens(ui).metrics.spacing);
        if ui.button(TALK.text(l)).clicked() {
            self.settings = None;
            self.saved = false;
        }
    }

    fn show_chat(
        &mut self,
        ui: &mut Ui,
        chat: &ChatView,
        document: bool,
        l: &dyn Localize,
        actions: &mut Vec<Action>,
    ) {
        let m = tokens(ui).metrics;
        // The message and what is below it stay in place under the conversation.
        egui::Panel::bottom("arc-app-assistant-message")
            .show_separator_line(false)
            .show(ui, |ui| self.show_message(ui, chat, document, l, actions));
        egui::ScrollArea::vertical()
            .id_salt("arc-app-assistant-chat")
            .auto_shrink([false, false])
            // In a low panel the conversation gets what is left, not a part of the message.
            .min_scrolled_height(0.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if chat.turns.is_empty() {
                    controls::empty_state(ui, &START.text(l), START_HINT.text(l));
                }
                for turn in chat.turns.iter() {
                    show_turn(ui, turn, l);
                    ui.add_space(m.spacing);
                }
                if chat.busy {
                    ui.weak(WORKING.text(l));
                }
            });
        // The area moves to a new end in the frame after it.
        if std::mem::replace(&mut self.shown, chat.turns.len()) != chat.turns.len() {
            ui.ctx().request_repaint();
        }
    }

    fn show_message(
        &mut self,
        ui: &mut Ui,
        chat: &ChatView,
        document: bool,
        l: &dyn Localize,
        actions: &mut Vec<Action>,
    ) {
        let label = MESSAGE.text(l);
        let id = ui.make_persistent_id("arc-app-assistant-text");
        // Enter sends; Shift+Enter starts a new line.
        let open = !chat.hosted || chat.allowed;
        let ready = document && open && !chat.busy && !self.message.trim().is_empty();
        let enter = ready
            && ui.memory(|memory| memory.has_focus(id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let edit = egui::TextEdit::multiline(&mut self.message)
            .id(id)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .char_limit(MAX_MESSAGE)
            .hint_text(&label);
        let name = ui.add_enabled(document, edit);
        name.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::MultilineTextInput, document, &label)
        });
        let to = [("address", Value::from(chat.address.as_str()))];
        if document && !open {
            ui.add(egui::Label::new(resolve(l, NOT_SENT.message_id, &to)).wrap());
            if ui.button(ALLOW_DOCUMENT.text(l)).clicked() {
                actions.push(Action::Automation(AutomationRequest::AllowDocument));
            }
        } else {
            let text = egui::RichText::new(resolve(l, SCOPE.message_id, &to)).weak();
            ui.add(egui::Label::new(text).wrap());
        }
        let send = ui
            .horizontal_wrapped(|ui| {
                let mut send = false;
                if chat.busy {
                    if ui.button(STOP.text(l)).clicked() {
                        actions.push(Action::Automation(AutomationRequest::StopModel));
                    }
                } else {
                    let button = controls::primary_button(SEND.text(l));
                    send = ui.add_enabled(ready, button).clicked();
                }
                let clear = egui::Button::new(CLEAR.text(l));
                if ui.add_enabled(!chat.turns.is_empty(), clear).clicked() {
                    actions.push(Action::Automation(AutomationRequest::ClearChat));
                }
                if ui.button(SETTINGS.text(l)).clicked() {
                    self.settings = Some((chat.address.clone(), chat.model.clone()));
                }
                send
            })
            .inner;
        if send || enter {
            let text = std::mem::take(&mut self.message).trim().to_owned();
            actions.push(Action::Automation(AutomationRequest::Send(text)));
        }
    }
}

fn show_turn(ui: &mut Ui, turn: &Turn, l: &dyn Localize) {
    let said = |ui: &mut Ui, who: Message, text: &str| {
        ui.label(fonts::title(who.text(l)));
        ui.add(egui::Label::new(text).wrap().selectable(true));
    };
    match turn {
        Turn::User(text) => said(ui, YOU, text),
        Turn::Model(text) => said(ui, NAME_LABEL, text),
        Turn::Tool { name, failed } => {
            let message = if *failed { NOT_USED } else { USED };
            let name = [("name", Value::from(name.as_str()))];
            ui.weak(resolve(l, message.message_id, &name));
        }
        Turn::Failed {
            message_id,
            arguments,
        } => show_problem(ui, message_id, arguments, l),
    }
}

fn show_problem(
    ui: &mut Ui,
    message_id: &str,
    arguments: &BTreeMap<&'static str, Value>,
    l: &dyn Localize,
) {
    let arguments: Vec<_> = arguments.iter().map(|(k, v)| (*k, v.clone())).collect();
    let text = resolve(l, message_id, &arguments);
    let color = tokens(ui).colors.error;
    ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
}

/// The programs that may work on the open document.
fn show_external(ui: &mut Ui, view: &AutomationView, l: &dyn Localize, actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .id_salt("arc-app-assistant")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(code) = &view.failure {
                let code = [("code", Value::from(code.as_str()))];
                let text = resolve(l, FAILED.message_id, &code);
                ui.colored_label(tokens(ui).colors.error, text);
            }
            for client in &view.clients {
                show_client(ui, client, view, l, actions);
            }
            if view.clients.iter().any(|c| c.label == ASSISTANT) {
                return;
            }
            if view.clients.is_empty() {
                controls::empty_state(ui, &NONE.text(l), NONE_HINT.text(l));
            }
            ui.vertical_centered(|ui| {
                ui.add_space(tokens(ui).metrics.margin);
                if ui.add(controls::primary_button(ALLOW.text(l))).clicked() {
                    actions.push(Action::Automation(AutomationRequest::AllowAssistant));
                }
            });
        });
}

fn show_client(
    ui: &mut Ui,
    client: &ClientInfo,
    view: &AutomationView,
    l: &dyn Localize,
    actions: &mut Vec<Action>,
) {
    let t = tokens(ui);
    ui.label(fonts::title(&client.label));
    let connected = view
        .connections
        .iter()
        .any(|c| c.client_id == client.client_id);
    let state = if connected { CONNECTED } else { WAITING };
    ui.add(egui::Label::new(state.text(l)).wrap());
    let permissions: Vec<String> = client
        .permissions
        .iter()
        .map(|p| permission(*p).text(l))
        .collect();
    ui.weak(permissions.join(", "));
    ui.add_space(t.metrics.spacing);
    ui.horizontal_wrapped(|ui| {
        if let Some(setup) = &view.setup {
            let copy = ui.button(COPY.text(l)).on_hover_text(COPY_HINT.text(l));
            if copy.clicked() {
                ui.copy_text(setup.clone());
            }
        }
        if ui.button(REVOKE.text(l)).clicked() {
            let revoke = AutomationRequest::Revoke(client.label.clone());
            actions.push(Action::Automation(revoke));
        }
    });
    if view.setup.is_none() {
        ui.add(egui::Label::new(NO_CLI.text(l)).wrap());
    }
    ui.add_space(t.metrics.margin);
}

/// The text of a question: the command, and what it does to how many objects.
fn describe(app: &Application, question: &Question, l: &dyn Localize) -> (String, Option<String>) {
    let change = &question.change;
    let document = app
        .tabs()
        .iter()
        .find(|t| question.is_for(t.document()))
        .and_then(crate::application::Tab::title)
        .unwrap_or_else(|| prompts::UNTITLED.text(l));
    let document = ("document", Value::from(document.as_str()));
    match change.command.as_str() {
        "history.undo" => (resolve(l, ASK_UNDO.message_id, &[document]), None),
        "history.redo" => (resolve(l, ASK_REDO.message_id, &[document]), None),
        id => {
            let spec = app.product().headless().registry.get(id);
            let label = spec.map_or_else(|| id.to_owned(), |s| resolve(l, s.label(), &[]));
            let text = resolve(
                l,
                ASK.message_id,
                &[("command", label.as_str().into()), document],
            );
            let count = |what: &str| {
                let count = change
                    .summary
                    .get("counts")
                    .and_then(|c| c.get(what)?.as_i64());
                Value::from(count.unwrap_or(0))
            };
            let counts = ["created", "modified", "deleted"].map(|what| (what, count(what)));
            (text, Some(resolve(l, EFFECT.message_id, &counts)))
        }
    }
}

/// Draws the question of a client over the panels, or how many changes still apply without one.
/// It takes neither the focus nor the pointer from the drawing, so the user can go on working and
/// look at the drawing before the answer.
pub(super) fn question(
    ui: &Ui,
    app: &Application,
    view: &AutomationView,
    l: &dyn Localize,
    actions: &mut Vec<Action>,
) {
    if view.question.is_none() && view.unasked == 0 {
        return;
    }
    let t = tokens(ui);
    let m = t.metrics;
    let at = ui.available_rect_before_wrap().right_top()
        + egui::vec2(-m.margin * 2.0, m.tab_height + m.margin * 2.0);
    egui::Area::new(egui::Id::unique("arc-app-assistant-question"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            let frame = egui::Frame::popup(ui.style()).inner_margin(egui::Margin::from(m.margin));
            frame.show(ui, |ui| {
                ui.set_width(m.row_height * 14.0);
                let Some(question) = &view.question else {
                    let left = [("count", Value::from(i64::from(view.unasked)))];
                    ui.label(resolve(l, UNASKED.message_id, &left));
                    if ui.button(ASK_AGAIN.text(l)).clicked() {
                        actions.push(Action::Automation(AutomationRequest::AskAgain));
                    }
                    return;
                };
                let (text, effect) = describe(app, question, l);
                ui.label(fonts::title(text));
                if let Some(effect) = effect {
                    ui.label(effect);
                }
                if !question.touched().is_empty() {
                    ui.weak(HIGHLIGHTED.text(l));
                }
                if let Some(params) = question.change.params.as_object() {
                    egui::ScrollArea::vertical()
                        .id_salt("arc-app-assistant-params")
                        .max_height(m.row_height * 5.0)
                        .show(ui, |ui| {
                            for (name, value) in params {
                                ui.weak(format!("{name}: {value}"));
                            }
                        });
                }
                ui.add_space(m.spacing);
                let run = [("count", Value::from(i64::from(UNASKED_RUN)))];
                let answers = [
                    (controls::primary_button(APPLY.text(l)), Answer::Apply),
                    (egui::Button::new(DECLINE.text(l)), Answer::Decline),
                    (
                        egui::Button::new(resolve(l, APPLY_RUN.message_id, &run)),
                        Answer::ApplyRun,
                    ),
                ];
                ui.horizontal_wrapped(|ui| {
                    for (button, answer) in answers {
                        if ui.add(button).clicked() {
                            let answer = AutomationRequest::Answer(question.number, answer);
                            actions.push(Action::Automation(answer));
                        }
                    }
                });
            });
        });
}
