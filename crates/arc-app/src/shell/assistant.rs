//! The connection of an assistant or another program to the open document: the panel that allows
//! it and takes it away again, and the card that asks before a client changes a document.

use arc_base::error::Value;
use arc_command::Permission;
use arc_ui::controls;
use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{Localize, Message, fonts, resolve};

use super::{Action, Panel, PanelContext, prompts};
use crate::application::Application;
use crate::automation::{
    ASSISTANT, Answer, AutomationRequest, AutomationView, ClientInfo, Question, UNASKED_RUN,
};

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

/// The panel of the programs that may work on the open document (CORE-APP-020): allows an
/// assistant, copies the settings it connects with, lists the clients and takes a grant away.
#[derive(Debug, Default)]
pub struct AssistantPanel;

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
                    show_client(ui, client, view, l, cx.actions);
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
                        cx.actions
                            .push(Action::Automation(AutomationRequest::AllowAssistant));
                    }
                });
            });
    }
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
                let list = change
                    .summary
                    .get(what)
                    .and_then(serde_json::Value::as_array);
                Value::from(list.map_or(0, |l| i64::try_from(l.len()).unwrap_or(i64::MAX)))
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
