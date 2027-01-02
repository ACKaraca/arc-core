//! What a person sees of the usage data ([`crate::telemetry`]): the question of the first start and
//! the part of the settings that shows what was sent, takes a new identifier and has the data
//! deleted. Both choices of the question are empty at first, and closing it is a no.

use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{Localize, Message, fonts};

use super::prompts::{Choice, dialog, ends_row};
use super::{Action, PanelContext};
use crate::settings::SettingValue;
use crate::telemetry;

const TITLE: Message = Message {
    message_id: "app-usage-title",
};
const ABOUT: Message = Message {
    message_id: "app-usage-about",
};
const BASIC: Message = Message {
    message_id: "app-usage-basic",
};
const BASIC_HINT: Message = Message {
    message_id: "app-usage-basic-hint",
};
const ADVANCED: Message = Message {
    message_id: "app-usage-advanced",
};
const ADVANCED_HINT: Message = Message {
    message_id: "app-usage-advanced-hint",
};
const NEVER: Message = Message {
    message_id: "app-usage-never",
};
const LIST: Message = Message {
    message_id: "app-usage-list",
};
const POLICY: Message = Message {
    message_id: "app-usage-policy",
};
const POLICY_HINT: Message = Message {
    message_id: "app-usage-policy-hint",
};
const SAVE: Message = Message {
    message_id: "app-usage-save",
};
const NOTHING: Message = Message {
    message_id: "app-usage-nothing",
};
const SHOW: Message = Message {
    message_id: "app-usage-show",
};
const NONE_SENT: Message = Message {
    message_id: "app-usage-none-sent",
};
const RENEW: Message = Message {
    message_id: "app-usage-renew",
};
const RENEW_HINT: Message = Message {
    message_id: "app-usage-renew-hint",
};
const FORGET: Message = Message {
    message_id: "app-usage-forget",
};
const FORGET_HINT: Message = Message {
    message_id: "app-usage-forget-hint",
};
const FORGETTING: Message = Message {
    message_id: "app-usage-forgetting",
};
const IDENTIFIER: Message = Message {
    message_id: "app-usage-identifier",
};

/// Where the complete list of fields is.
const FIELDS: &str = "github.com/ACKaraca/arc-core/blob/main/docs/usage-data.md";

/// Draws the question of the first start; `ticked` holds the two choices until it is answered.
pub(super) fn question(
    ui: &Ui,
    app: &str,
    ticked: &mut [bool; 2],
    localize: &dyn Localize,
    choices: &mut Vec<Choice>,
) {
    let modal = dialog(ui, "arc-app-usage").show(ui.ctx(), |ui| {
        let m = tokens(ui).metrics;
        ui.set_width(m.row_height * 20.0);
        ui.heading(arc_ui::resolve(
            localize,
            TITLE.message_id,
            &[("app", app.into())],
        ));
        ui.add_space(m.spacing);
        ui.label(ABOUT.text(localize));
        ui.add_space(m.margin);
        let [basic, advanced] = ticked;
        option(ui, basic, true, &BASIC, &BASIC_HINT, localize);
        ui.add_space(m.spacing);
        option(ui, advanced, *basic, &ADVANCED, &ADVANCED_HINT, localize);
        *advanced &= *basic;
        ui.add_space(m.margin);
        ui.label(NEVER.text(localize));
        ui.horizontal_wrapped(|ui| {
            ui.weak(LIST.text(localize));
            ui.weak(FIELDS);
        });
        policy(ui, localize);
        ui.add_space(m.margin);
        ends_row(ui, |ui| {
            // Neither answer is pushed forward: both buttons look the same.
            if ui.button(SAVE.text(localize)).clicked() {
                choices.push(Choice::Usage(*ticked));
            }
            if ui.button(NOTHING.text(localize)).clicked() {
                choices.push(Choice::Usage([false; 2]));
            }
        });
    });
    if modal.should_close() && choices.is_empty() {
        choices.push(Choice::Usage([false; 2]));
    }
}

/// Names the privacy policy. A click copies its address: the application opens no browser.
fn policy(ui: &mut Ui, localize: &dyn Localize) {
    let Some(address) = telemetry::policy() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.weak(POLICY.text(localize));
        let link = ui.link(&address);
        if link.on_hover_text(POLICY_HINT.text(localize)).clicked() {
            ui.ctx().copy_text(address);
        }
    });
}

fn option(
    ui: &mut Ui,
    on: &mut bool,
    enabled: bool,
    name: &Message,
    hint: &Message,
    localize: &dyn Localize,
) {
    ui.add_enabled_ui(enabled, |ui| {
        ui.checkbox(on, fonts::title(name.text(localize)));
        ui.indent(name.message_id, |ui| ui.weak(hint.text(localize)));
    });
}

/// The part of the settings below the two switches; nothing in a build without a receiver. The
/// product draws it where it shows its settings.
pub fn settings(ui: &mut Ui, cx: &mut PanelContext<'_>) {
    let localize = cx.localize;
    if !telemetry::is_available() {
        return;
    }
    let open = egui::Id::unique("arc-app-usage-sent");
    ui.horizontal_wrapped(|ui| {
        if ui.button(SHOW.text(localize)).clicked() {
            // Read when asked for, not in every frame.
            ui.data_mut(|d| d.insert_temp(open, telemetry::sent()));
        }
        let known = telemetry::identifier().is_some();
        let renew = ui.add_enabled(known, egui::Button::new(RENEW.text(localize)));
        if renew.on_hover_text(RENEW_HINT.text(localize)).clicked() {
            telemetry::renew();
        }
        let forget = ui.add_enabled(known, egui::Button::new(FORGET.text(localize)));
        if forget.on_hover_text(FORGET_HINT.text(localize)).clicked() {
            telemetry::forget();
            // Who has the data deleted does not want the next summary to go out at once.
            for key in [telemetry::ADVANCED, telemetry::BASIC] {
                cx.actions.push(Action::Setting {
                    key: key.to_owned(),
                    value: Some(SettingValue::Bool(false)),
                });
            }
        }
    });
    policy(ui, localize);
    if telemetry::is_forgetting() {
        ui.weak(FORGETTING.text(localize));
    }
    let Some(sent) = ui.data(|d| d.get_temp::<Vec<String>>(open)) else {
        return;
    };
    let mut stays = true;
    let m = tokens(ui).metrics;
    egui::Window::new(SHOW.text(localize))
        .id(open.with("window"))
        .open(&mut stays)
        .default_size([m.row_height * 20.0, m.row_height * 18.0])
        .show(ui.ctx(), |ui| {
            if let Some(id) = telemetry::identifier() {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(IDENTIFIER.text(localize));
                    ui.monospace(id);
                });
            }
            if sent.is_empty() {
                ui.label(NONE_SENT.text(localize));
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for text in &sent {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).monospace()).selectable(true),
                    );
                    ui.separator();
                }
            });
        });
    if !stays {
        ui.data_mut(|d| d.remove::<Vec<String>>(open));
    }
}
