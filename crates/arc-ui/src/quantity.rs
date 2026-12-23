//! Numeric and unit input (CORE-UI-011).
//!
//! A [`QuantityField`] is the one reader of typed values: an expression with units through
//! `arc-solve`, where a bare number takes the display unit, a comma or a point separates the
//! decimals, a number that could be grouped thousands is refused and, where a value cannot be
//! negative, a leading sign changes the current value. [`QuantityInput`] is the field: the number
//! with its unit beside it, selected on focus, with the reading echoed below while the text is
//! more than a plain number. A value the shown number rounds is marked and can be set exactly to
//! what is shown. Invalid text stays in the field with the error's localized message below it,
//! and nothing is returned for it or for an untouched field. A drag handle next to the field
//! scrubs the value and returns it once when the drag ends; with the handle focused the Up and
//! Down keys step it.

use arc_base::error::Value;
use arc_base::{Dimension, DisplayFormat, Error, Quantity, Result, Tolerance};
use egui::{CursorIcon, Id, Key, Modifiers, Role, Sense, TextEdit, TextStyle, Ui, WidgetInfo};

use crate::controls;
use crate::error::codes;
use crate::text::{Localize, messages, resolve};

/// How a numeric field reads and shows its value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuantityField {
    /// The dimension of the value; [`Dimension::NONE`] for plain numbers.
    pub dimension: Dimension,
    /// The display format; `None` shows SI base units without a symbol and leaves bare
    /// numbers dimensionless.
    pub format: Option<DisplayFormat>,
    /// The decimal separator of the user's locale.
    pub decimal_separator: char,
    /// The inclusive range in SI base units.
    pub range: Option<(f64, f64)>,
    /// Only whole numbers (in SI base units) are accepted.
    pub integer: bool,
    /// The scrub step per logical point of drag and per arrow key, in the display unit.
    pub step: f64,
}

impl QuantityField {
    /// A field for `dimension` shown in `format`, with a step of one display unit.
    #[must_use]
    pub fn new(dimension: Dimension, format: Option<DisplayFormat>) -> Self {
        Self {
            dimension,
            format,
            decimal_separator: '.',
            range: None,
            integer: false,
            step: 1.0,
        }
    }

    /// Reads `text` as a value on its own.
    ///
    /// # Errors
    ///
    /// Those of [`Self::read`] without a current value.
    pub fn evaluate(&self, text: &str) -> Result<Quantity> {
        self.read(text, None)
    }

    /// Reads `text` typed over `current`: an expression in which each term may carry its own unit
    /// and a bare number takes the display unit. A comma between two digits reads as a point. In
    /// a field whose range starts at zero or above, text with a leading `+` or `-` changes
    /// `current` by what it says instead of replacing it.
    ///
    /// # Errors
    ///
    /// `ui.quantity.grouped` for a number that could be grouped thousands;
    /// `ui.quantity.no_current` for a change without a current value; the errors of
    /// `arc_solve::parse_quantity`; `ui.quantity.out_of_range` outside the range;
    /// `ui.quantity.not_integer` for a fraction in an integer field.
    pub fn read(&self, text: &str, current: Option<Quantity>) -> Result<Quantity> {
        if let Some(error) = self.grouped(text) {
            return Err(error);
        }
        let mut context = arc_solve::Context::new();
        if let Some(format) = &self.format {
            context = context.with_bare_unit(format.unit);
        }
        let q = arc_solve::parse_quantity(
            &self.with_point(text),
            &context,
            self.decimal_separator,
            self.dimension,
        )?;
        if !self.is_change(text) {
            return self.admit(q);
        }
        let base = current.ok_or_else(|| Error::new(codes::QUANTITY_NO_CURRENT))?;
        self.admit(Quantity::new(base.value() + q.value(), self.dimension))
    }

    /// The error for the first number of `text` written like grouped thousands: one to three
    /// digits, the separator that is not the decimal one and exactly three digits (`1,250` where
    /// the decimals follow a point). It would be read a thousand times too small.
    fn grouped(&self, text: &str) -> Option<Error> {
        let group = match self.decimal_separator {
            '.' => ',',
            ',' => '.',
            _ => return None,
        };
        let run = text
            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
            .find(|run| {
                let mut parts = run.split(group);
                let head = parts.next().unwrap_or_default();
                let three = |p: &str| p.chars().take_while(char::is_ascii_digit).count() == 3;
                (1..=3).contains(&head.len())
                    && head.bytes().all(|b| b.is_ascii_digit())
                    && !head.starts_with('0')
                    && parts.next().is_some_and(three)
            })?;
        let mut separator = [0; 4];
        let separator = self.decimal_separator.encode_utf8(&mut separator);
        Some(
            Error::new(codes::QUANTITY_GROUPED)
                .with_arg("text", run.to_owned())
                .with_arg("plain", run.replace(group, ""))
                .with_arg("decimal", run.replace(group, separator)),
        )
    }

    /// `text` with a comma between two digits written as a point, which reads in every locale.
    fn with_point(&self, text: &str) -> String {
        if self.decimal_separator != '.' {
            return text.to_owned();
        }
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let mut previous = None;
        let mut chars = text.chars().peekable();
        std::iter::from_fn(|| {
            let c = chars.next()?;
            let point = c == ',' && digit(previous) && digit(chars.peek().copied());
            previous = Some(c);
            Some(if point { '.' } else { c })
        })
        .collect()
    }

    /// Whether `text` changes the current value instead of replacing it.
    fn is_change(&self, text: &str) -> bool {
        let signed = text.trim_start().starts_with(['+', '-']);
        let offset = self.format.is_some_and(|f| f.unit.offset != 0.0);
        signed && !offset && self.range.is_some_and(|(min, _)| min >= 0.0)
    }

    /// What `text` reads as, for a line under the field: `None` for a plain number, which says
    /// itself, and for text that does not read.
    #[must_use]
    pub fn echo(&self, text: &str, current: Option<Quantity>) -> Option<String> {
        let plain = self
            .with_point(text.trim())
            .replace(self.decimal_separator, ".");
        if !self.is_change(text) && plain.parse::<f64>().is_ok() {
            return None;
        }
        let q = self.read(text, current).ok()?;
        Some(format!("= {}", self.display(q)))
    }

    /// The value the shown number stands for, when it differs from `q` by more than a tolerance:
    /// the display format hides a rounding.
    #[must_use]
    pub fn hidden_rounding(&self, q: Quantity) -> Option<Quantity> {
        self.format?;
        let shown = self.evaluate(&self.number(q)).ok()?;
        let slack = if self.dimension == Dimension::LENGTH {
            Tolerance::DEFAULT.linear
        } else {
            Tolerance::DEFAULT.angular * q.value().abs().max(1.0)
        };
        ((shown.value() - q.value()).abs() > slack).then_some(shown)
    }

    /// What a line under the field named `label` (empty for no name) says about `error`: for a
    /// value outside the range, the range and the name; for text that does not read as a value of
    /// the field, an example of what is accepted, in the decimal separator and the display unit of
    /// the field. A whole-number, grouped-thousands or missing-value error is its message.
    #[must_use]
    pub fn error_message(&self, error: &Error, label: &str, localize: &dyn Localize) -> String {
        let named = !label.is_empty();
        let mut args: Vec<(&str, Value)> = error
            .arguments()
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        if named {
            args.push(("field", Value::Text(label.to_owned())));
        }
        let own = [
            codes::QUANTITY_NOT_INTEGER,
            codes::QUANTITY_GROUPED,
            codes::QUANTITY_NO_CURRENT,
        ];
        let id = if error.code() == codes::QUANTITY_OUT_OF_RANGE.code {
            if named {
                messages::QUANTITY_RANGE_FIELD.message_id
            } else {
                error.message_id()
            }
        } else if own.iter().any(|c| error.code() == c.code) {
            error.message_id()
        } else {
            // A leading 3.5 shown in the field's own unit and separator is the example.
            let example = self.display(Quantity::new(3.5, self.dimension));
            args = vec![("example", Value::Text(example))];
            if named {
                args.push(("field", Value::Text(label.to_owned())));
                messages::QUANTITY_EXPECTED_FIELD.message_id
            } else {
                messages::QUANTITY_EXPECTED.message_id
            }
        };
        resolve(localize, id, &args)
    }

    /// The unit that stands beside the field; empty for a plain number.
    #[must_use]
    pub fn unit_symbol(&self) -> &'static str {
        self.format.map_or("", |f| f.unit.symbol)
    }

    /// The number of `q` as the field shows it: [`Self::display`] without the unit.
    #[must_use]
    pub fn number(&self, q: Quantity) -> String {
        let bare = Self {
            format: self.format.map(|f| DisplayFormat {
                show_symbol: false,
                ..f
            }),
            ..*self
        };
        bare.display(q)
    }

    fn admit(&self, q: Quantity) -> Result<Quantity> {
        if let Some((min, max)) = self.range
            && !(min..=max).contains(&q.value())
        {
            let min = self.display(Quantity::new(min, self.dimension));
            let max = self.display(Quantity::new(max, self.dimension));
            return Err(Error::new(codes::QUANTITY_OUT_OF_RANGE)
                .with_arg("min", min)
                .with_arg("max", max));
        }
        if self.integer && q.value().fract() != 0.0 {
            return Err(Error::new(codes::QUANTITY_NOT_INTEGER));
        }
        Ok(q)
    }

    /// The text of `q` in the display format, or its SI value when there is none or it does not
    /// fit.
    #[must_use]
    pub fn display(&self, q: Quantity) -> String {
        self.format
            .and_then(|f| f.format(q, self.decimal_separator).ok())
            .unwrap_or_else(|| {
                let text = q.value().to_string();
                if self.decimal_separator == '.' {
                    text
                } else {
                    text.replace('.', self.decimal_separator.encode_utf8(&mut [0; 4]))
                }
            })
    }

    /// `q` moved by `steps` scrub steps, rounded to a whole number in an integer field and
    /// clamped into the range; `None` when the result is not finite.
    #[must_use]
    pub fn scrub(&self, q: Quantity, steps: f64) -> Option<Quantity> {
        let unit = self.format.map(|f| f.unit);
        let per_step = unit.map_or(self.step, |u| u.to_si(self.step) - u.to_si(0.0));
        let mut value = q.value() + steps * per_step;
        if self.integer {
            value = value.round();
        }
        if let Some((min, max)) = self.range {
            value = value.clamp(min, max);
        }
        value
            .is_finite()
            .then(|| Quantity::new(value, self.dimension))
    }
}

/// The editing state of one field.
#[derive(Debug, Default)]
pub struct QuantityInput {
    /// The text in the field.
    pub text: String,
    editing: bool,
    /// The field gained the focus and its text is still to be selected.
    select: bool,
    /// The user changed the text since it was last shown from the value.
    touched: bool,
    scrubbed: Option<Quantity>,
    /// The error of the last rejected text.
    pub error: Option<Error>,
    /// The readable name of the field, which the error line names; empty for none.
    pub label: String,
    /// Whether a `None` value is an unset value and shows an empty field; otherwise `None` is the
    /// mixed state of several differing objects.
    pub unset: bool,
}

/// The localized text of an error.
#[must_use]
pub fn error_text(error: &Error, localize: &dyn Localize) -> String {
    let args: Vec<(&str, Value)> = error
        .arguments()
        .iter()
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    resolve(localize, error.message_id(), &args)
}

impl QuantityInput {
    /// Draws the scrub handle and the field for `value` (`None` shows the mixed-value text, or an empty field when [`Self::unset`] is set) and
    /// returns a new value when the user commits a valid, changed text (Enter or leaving the
    /// field) or ends a scrub. Escape restores the shown value. `label` names the field for
    /// assistive technology.
    #[allow(clippy::too_many_lines, reason = "one frame of the field")]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        field: &QuantityField,
        value: Option<Quantity>,
        localize: &dyn Localize,
        label: Option<Id>,
    ) -> Option<Quantity> {
        let shown = match (self.scrubbed, value) {
            (Some(q), _) | (None, Some(q)) => field.number(q),
            (None, None) if self.unset => String::new(),
            (None, None) => messages::PROPERTY_MIXED.text(localize),
        };
        if !self.editing {
            self.text.clone_from(&shown);
        }
        let rounding = value
            .filter(|_| self.scrubbed.is_none() && !self.editing)
            .and_then(|q| Some((q, field.hidden_rounding(q)?)));
        let unit = field.unit_symbol();
        let mut result = None;
        ui.horizontal(|ui| {
            // The scrub handle stands at the end, so the fields of a column begin on one line.
            let side = ui.spacing().interact_size.y;
            let gap = ui.spacing().item_spacing.x;
            let mut after = side + gap;
            if !unit.is_empty() {
                let font = TextStyle::Body.resolve(ui.style());
                let color = egui::Color32::PLACEHOLDER;
                let galley = ui.painter().layout_no_wrap(unit.to_owned(), font, color);
                after += galley.size().x + gap;
            }
            if rounding.is_some() {
                after += side + gap;
            }
            let free = ui.available_width() - after;
            let width = free.clamp(side * 2.0, ui.spacing().text_edit_width.max(side * 2.0));
            let field_edit = TextEdit::singleline(&mut self.text).id(id);
            let mut edit = ui.add_sized([width, side], field_edit);
            if let Some(label) = label {
                edit = edit.labelled_by(label);
            }
            if edit.gained_focus() {
                self.editing = true;
                self.select = true;
            }
            // After the button is released, which would move the cursor; a drag keeps what it
            // selected.
            if self.select {
                let (down, dragging) =
                    ui.input(|i| (i.pointer.any_down(), i.pointer.is_decidedly_dragging()));
                if !down && !dragging {
                    select_all(ui.ctx(), edit.id, self.text.chars().count());
                }
                self.select = down && !dragging;
            }
            if edit.changed() {
                self.touched = true;
            }
            if edit.lost_focus() {
                // The Enter that commits the field must not also reach the command line.
                let entered = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                // Escape ends the edit and is not also the command line's (which would clear the
                // selection).
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    self.editing = false;
                    self.touched = false;
                    self.error = None;
                } else if (!self.touched || self.text == shown) && self.error.is_none() {
                    // Untouched means unchanged, also when the value changed meanwhile.
                    self.editing = false;
                    self.touched = false;
                } else {
                    match field.read(&self.text, value) {
                        Ok(q) => {
                            self.editing = false;
                            self.touched = false;
                            self.error = None;
                            result = Some(q);
                        }
                        Err(error) => {
                            self.error = Some(error);
                            // After Enter the text stays in the field, which keeps the focus
                            // for the correction: typing goes on here, not to the command line.
                            if entered {
                                edit.request_focus();
                            }
                        }
                    }
                }
            }
            if !unit.is_empty() {
                ui.weak(unit);
            }
            if let Some((exact, shown)) = rounding {
                let name = messages::QUANTITY_SET_EXACTLY.text(localize);
                let precise = field.format.map_or_else(
                    || exact.value().to_string(),
                    |f| format!("{} {}", f.unit.from_si(exact.value()), f.unit.symbol),
                );
                let args = [
                    ("exact", Value::Text(precise)),
                    ("shown", Value::Text(field.display(shown))),
                ];
                let hint = resolve(localize, messages::QUANTITY_ROUNDED.message_id, &args);
                let mark = ui.add(egui::Button::new("≈").frame(false));
                mark.widget_info(|| WidgetInfo::labeled(Role::Button, true, name.as_str()));
                if mark.on_hover_text(hint).clicked() {
                    result = Some(shown);
                }
            }
            let scrub_name = messages::QUANTITY_SCRUB.text(localize);
            let (rect, handle) =
                ui.allocate_exact_size(egui::vec2(side, side), Sense::click_and_drag());
            controls::scrub_mark(ui, rect, &handle);
            let handle = handle.on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
            handle.widget_info(|| WidgetInfo::labeled(Role::SpinButton, true, scrub_name.as_str()));
            if let Some(base) = self.scrubbed.or(value) {
                let factor = ui.input(|i| {
                    if i.modifiers.shift {
                        0.1
                    } else if i.modifiers.command {
                        10.0
                    } else {
                        1.0
                    }
                });
                if handle.dragged() {
                    let dx = f64::from(handle.drag_delta().x);
                    self.scrubbed = field.scrub(base, dx * factor).or(self.scrubbed);
                }
                if handle.has_focus() {
                    let (up, down) = ui.input_mut(|i| {
                        (
                            i.consume_key(Modifiers::NONE, Key::ArrowUp),
                            i.consume_key(Modifiers::NONE, Key::ArrowDown),
                        )
                    });
                    let steps = f64::from(u8::from(up)) - f64::from(u8::from(down));
                    if steps != 0.0 {
                        result = field.scrub(base, steps);
                    }
                }
            }
            if handle.drag_stopped() {
                result = self.scrubbed.take();
            }
        });
        if let Some(error) = &self.error {
            let text = field.error_message(error, &self.label, localize);
            ui.colored_label(ui.visuals().error_fg_color, text);
        } else if self.editing
            && self.touched
            && let Some(echo) = field.echo(&self.text, value)
        {
            ui.weak(echo);
        }
        result
    }
}

/// Selects the whole text of the text field `id`, `chars` characters long, so typing replaces it.
pub(crate) fn select_all(ctx: &egui::Context, id: Id, chars: usize) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let range =
        egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(chars));
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_base::Unit;
    use proptest::prelude::*;

    fn mm() -> QuantityField {
        let unit = *Unit::by_symbol("mm").unwrap();
        QuantityField::new(Dimension::LENGTH, Some(DisplayFormat::new(unit)))
    }

    struct Mixed;

    impl Localize for Mixed {
        fn message(&self, _: &str, _: &[(&str, Value)]) -> Option<String> {
            Some("(mixed)".into())
        }
    }

    #[test]
    fn a_missing_value_shows_mixed_unless_it_is_unset() {
        let ctx = egui::Context::default();
        let shown = |unset: bool| {
            let mut input = QuantityInput {
                unset,
                ..QuantityInput::default()
            };
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                input.show(ui, Id::NULL.with("q"), &mm(), None, &Mixed, None);
            });
            out.textures_delta.clear();
            input.text
        };
        assert_eq!(shown(false), "(mixed)");
        assert_eq!(shown(true), "");
    }

    #[test]
    fn expressions_with_units_evaluate_in_display_units() {
        let f = mm();
        let q = f.evaluate("1200 + 3 in").unwrap();
        assert!((q.value() - 1.2762).abs() < 1e-12);
        assert_eq!(f.display(q), "1276.2 mm");
        assert_eq!((f.number(q).as_str(), f.unit_symbol()), ("1276.2", "mm"));
        let mut comma = mm();
        comma.decimal_separator = ',';
        assert!((comma.evaluate("2,5 m").unwrap().value() - 2.5).abs() < 1e-12);
        assert_eq!(
            comma.display(Quantity::new(0.0015, Dimension::LENGTH)),
            "1,5 mm"
        );
    }

    #[test]
    fn a11_a_comma_or_a_point_separates_decimals_and_grouped_thousands_are_refused() {
        let point = mm();
        let mut comma = mm();
        comma.decimal_separator = ',';
        for field in [point, comma] {
            for text in ["2,5 m", "2.5 m", "1 m + 1,5 m", "250 cm"] {
                assert!(
                    (field.evaluate(text).unwrap().value() - 2.5).abs() < 1e-12,
                    "{text}"
                );
            }
        }
        // The separator that would group thousands is refused before exactly three digits.
        for (field, text, plain, decimal) in [
            (point, "1,250", "1250", "1.250"),
            (point, "2 m + 12,500 mm", "12500", "12.500"),
            (point, "1,250.5", "1250.5", "1.250.5"),
            (comma, "1.250", "1250", "1,250"),
        ] {
            let e = field.evaluate(text).unwrap_err();
            assert_eq!(e.code(), "ui.quantity.grouped", "{text}");
            let arg = |name| e.arguments().get(name).cloned().unwrap();
            assert_eq!(arg("plain"), Value::Text(plain.into()), "{text}");
            assert_eq!(arg("decimal"), Value::Text(decimal.into()), "{text}");
        }
        for text in ["0,125", "12,5", "1,2500", "1250"] {
            assert!(point.evaluate(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn a11_a_sign_changes_the_value_only_where_it_cannot_be_negative() {
        let free = mm();
        let mut length = mm();
        length.range = Some((0.0, f64::INFINITY));
        let now = Quantity::new(1.0, Dimension::LENGTH);
        let value = |f: &QuantityField, t| f.read(t, Some(now)).unwrap().value();
        assert!((value(&length, "+200") - 1.2).abs() < 1e-12);
        assert!((value(&length, "-10 cm") - 0.9).abs() < 1e-12);
        assert!((value(&length, "200") - 0.2).abs() < 1e-12);
        assert!((value(&free, "-200") + 0.2).abs() < 1e-12);
        assert_eq!(
            length.read("-2 m", Some(now)).unwrap_err().code(),
            "ui.quantity.out_of_range"
        );
        assert_eq!(
            length.read("+1", None).unwrap_err().code(),
            "ui.quantity.no_current"
        );
        assert_eq!(length.echo("+200", Some(now)).unwrap(), "= 1200 mm");
        assert_eq!(length.echo("200", Some(now)), None);
        assert_eq!(length.echo("1 m + 2 cm", Some(now)).unwrap(), "= 1020 mm");
    }

    #[test]
    fn a11_only_a_hidden_rounding_is_marked() {
        let mut f = mm();
        let q = |meters| Quantity::new(meters, Dimension::LENGTH);
        // A thousandth of a millimeter is the model's tolerance: rounding below it hides nothing.
        assert_eq!(f.hidden_rounding(q(1.234_567_8)), None);
        f.format = f.format.map(|d| DisplayFormat { precision: 0, ..d });
        let shown = f.hidden_rounding(q(1.234_567_8)).unwrap();
        assert!((shown.value() - 1.235).abs() < 1e-12);
        assert_eq!(f.hidden_rounding(q(1.234)), None);
        // Floating-point noise is below the tolerance.
        assert_eq!(f.hidden_rounding(q(0.1 + 0.2)), None);
    }

    /// One frame of the field with `events`; the committed value.
    fn run(
        ctx: &egui::Context,
        input: &mut QuantityInput,
        value: Quantity,
        events: Vec<egui::Event>,
    ) -> (Option<Quantity>, egui::Rect) {
        let raw = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..egui::RawInput::default()
        };
        let mut result = (None, egui::Rect::NOTHING);
        let mut out = ctx.run_ui(raw, |ui| {
            let id = Id::unique("q");
            result.0 = input.show(ui, id, &mm(), Some(value), &Mixed, None);
            if let Some(response) = ui.ctx().read_response(id) {
                result.1 = response.rect;
            }
        });
        out.textures_delta.clear();
        result
    }

    fn pointer(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn enter() -> egui::Event {
        egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn a11_focus_selects_all_and_an_untouched_field_writes_nothing() {
        let ctx = egui::Context::default();
        let mut input = QuantityInput::default();
        let value = Quantity::new(1.234_567_8, Dimension::LENGTH);
        let (_, field) = run(&ctx, &mut input, value, Vec::new());
        assert_eq!(input.text, "1234.568");
        let at = field.center();
        let click = |ctx: &egui::Context, input: &mut QuantityInput| {
            run(
                ctx,
                input,
                value,
                vec![egui::Event::PointerMoved(at), pointer(at, true)],
            );
            run(ctx, input, value, vec![pointer(at, false)]);
            run(ctx, input, value, Vec::new());
        };
        // Focus and Enter: the rounded text is not written over the exact value.
        click(&ctx, &mut input);
        assert_eq!(run(&ctx, &mut input, value, vec![enter()]).0, None);
        // A second visit: the first key replaces the whole text.
        run(&ctx, &mut input, value, Vec::new());
        click(&ctx, &mut input);
        run(&ctx, &mut input, value, vec![egui::Event::Text("5".into())]);
        assert_eq!(input.text, "5");
        let committed = run(&ctx, &mut input, value, vec![enter()]).0.unwrap();
        assert!((committed.value() - 0.005).abs() < 1e-12);
    }

    #[test]
    fn invalid_input_reports_message_ids() {
        let mut f = mm();
        assert_eq!(
            f.evaluate("2 kg").unwrap_err().code(),
            "solve.expr.dimension_mismatch"
        );
        assert!(f.evaluate("2 +").unwrap_err().code().starts_with("solve."));
        assert!(f.evaluate("").is_err());
        f.range = Some((0.0, 1.0));
        let e = f.evaluate("2 m").unwrap_err();
        assert_eq!(e.code(), "ui.quantity.out_of_range");
        assert_eq!(e.message_id(), "ui-quantity-out-of-range");
        let mut n = QuantityField::new(Dimension::NONE, None);
        n.integer = true;
        assert_eq!(
            n.evaluate("7 / 2").unwrap_err().code(),
            "ui.quantity.not_integer"
        );
        assert_eq!(n.evaluate("7 * 2").unwrap().value(), 14.0);
    }

    #[test]
    fn scrub_steps_in_display_units_and_clamps() {
        let mut f = mm();
        f.range = Some((0.0, 0.01));
        let q = Quantity::new(0.005, Dimension::LENGTH);
        assert!((f.scrub(q, 2.0).unwrap().value() - 0.007).abs() < 1e-12);
        assert_eq!(f.scrub(q, 1e9).unwrap().value(), 0.01);
        assert_eq!(f.scrub(q, f64::NAN), None);
    }

    proptest! {
        #[test]
        fn displayed_text_reads_back_and_extremes_never_panic(
            mantissa in -9.999f64..9.999, exponent in -300i32..300,
        ) {
            let f = QuantityField::new(Dimension::NONE, None);
            let q = Quantity::new(mantissa * 10f64.powi(exponent), Dimension::NONE);
            let text = f.display(q);
            if let Ok(back) = f.evaluate(&text) {
                prop_assert_eq!(back.value(), q.value());
            }
            let _ = f.scrub(q, 1e300);
            let _ = mm().evaluate(&format!("{text} m * 1e300"));
        }
    }
}
