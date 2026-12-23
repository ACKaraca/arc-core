//! The secret field (CORE-UI-011): nothing it shows or reports holds the secret.
#![allow(clippy::unwrap_used)]

use arc_base::error::Value;
use arc_ui::egui;
use arc_ui::{Localize, SecretAction, SecretField};

struct Ids;
impl Localize for Ids {
    fn message(&self, _: &str, _: &[(&str, Value)]) -> Option<String> {
        None
    }
}

#[test]
fn a_typed_key_is_masked_saved_once_and_forgotten() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut field = SecretField::default();
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = None;
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let asked = field.show(ui, None, true, &Ids);
            if asked.is_some() {
                action = asked;
            }
        });
        // Neither the clipboard nor assistive technology is given the text.
        let platform = &output.platform_output;
        let shown = format!(
            "{:?} {:?} {:?}",
            platform.commands, platform.events, platform.accesskit_update
        );
        assert!(!shown.contains("s3cr3t"), "{shown}");
        output.textures_delta.clear();
        action
    };
    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(Vec::new());
    frame(vec![press(egui::Key::Tab)]);
    frame(vec![egui::Event::Text("s3cr3t-value".into())]);
    frame(vec![egui::Event::Copy]);
    let action = frame(vec![press(egui::Key::Enter)]);
    let action = action.unwrap();
    assert_eq!(action, SecretAction::Save("s3cr3t-value".into()));
    assert!(!format!("{action:?}").contains("s3cr3t"));
    // Undo does not bring it back.
    frame(vec![press(egui::Key::Tab)]);
    let undo = egui::Event::Key {
        key: egui::Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    frame(vec![undo]);
    let again = frame(vec![press(egui::Key::Enter)]);
    assert!(again.is_none(), "{again:?}");
}

#[test]
fn a_saved_key_shows_its_last_four_characters_only() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut field = SecretField::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = field.show(ui, Some("s3cr3t-value"), true, &Ids);
    });
    output.textures_delta.clear();
    let shown = format!("{:?}", output.platform_output.accesskit_update);
    assert!(
        shown.contains("\u{2022}\u{2022}\u{2022}\u{2022}alue"),
        "{shown}"
    );
    assert!(!shown.contains("-value"), "{shown}");
}
