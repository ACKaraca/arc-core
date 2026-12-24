//! Dynamic input near the cursor (CORE-UI-009).
//!
//! During point input the panel floats beside the pointer and shows the prompt, a distance
//! field and an angle field in degrees. The fields are measured from the last point. The distance
//! field shows meters unless [`DynamicInput::distance_format`] carries the document's length
//! display format, in which case it shows that unit and a typed number is read in it. The fields
//! hold the number only, with the unit beside it, and read text through [`QuantityField`], the
//! reader of every typed value, echoing the reading below.
//!
//! Typing in a field locks it: a locked field emits what was typed. An unlocked field follows
//! the values the caller derives from the pointer ([`Relative`]), and emits those exact values
//! (not their displayed text). Tab moves between the fields, Enter emits the two values as
//! point input, and the panel stays inside the viewport rectangle: it flips to the other side of
//! the pointer near an edge and is clamped into the viewport when neither side fits.
//!
//! The widget emits values in meters and radians. It never computes geometry and never runs a
//! command.

use arc_base::{Dimension, DisplayFormat, Quantity, Unit};
use egui::{
    Area, Context, Frame, Id, Key, Modifiers, Order, Pos2, Rect, Role, TextStyle, Vec2, WidgetInfo,
};

use crate::quantity::{QuantityField, echo_line, select_all};
use crate::text::{Localize, messages, resolve};

/// The gap between the pointer and the panel, in logical points.
pub const POINTER_GAP: f32 = 16.0;

/// The size assumed for the panel before it has been drawn once.
const ESTIMATED_SIZE: Vec2 = Vec2::new(220.0, 96.0);

/// A point relative to the last point: a distance in meters and an angle in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Relative {
    /// The distance from the last point, in meters.
    pub distance: f64,
    /// The angle from the x axis, in radians.
    pub angle: f64,
}

/// One field: its text and whether typing locked it.
#[derive(Debug, Clone, Default)]
struct Field {
    text: String,
    locked: bool,
    /// Enter did not take the text; cleared when it changes.
    rejected: bool,
}

/// The dynamic input's state: its two fields, the focused one, the distance display format and
/// the panel's last size.
#[derive(Debug, Clone)]
pub struct DynamicInput {
    fields: [Field; 2],
    focus: usize,
    /// The distance field takes focus once, when the input starts.
    focus_pending: bool,
    size: Vec2,
    /// The format the distance field shows: the document's length display format. `None` shows
    /// meters. A format whose unit does not measure length is ignored.
    pub distance_format: Option<DisplayFormat>,
    /// The decimal separator of the user's locale.
    pub decimal_separator: char,
}

impl Default for DynamicInput {
    fn default() -> Self {
        Self {
            fields: [Field::default(), Field::default()],
            focus: 0,
            focus_pending: true,
            size: ESTIMATED_SIZE,
            distance_format: None,
            decimal_separator: '.',
        }
    }
}

/// The place of a panel of `size` next to `pointer`: right and below the pointer, flipped to the
/// left or upward when it would leave `viewport`, then clamped into `viewport`.
#[must_use]
pub fn place(pointer: Pos2, size: Vec2, viewport: Rect) -> Pos2 {
    let mut x = pointer.x + POINTER_GAP;
    if x + size.x > viewport.right() {
        x = pointer.x - POINTER_GAP - size.x;
    }
    let mut y = pointer.y + POINTER_GAP;
    if y + size.y > viewport.bottom() {
        y = pointer.y - POINTER_GAP - size.y;
    }
    Pos2::new(
        clamp_into(x, viewport.left(), viewport.right(), size.x),
        clamp_into(y, viewport.top(), viewport.bottom(), size.y),
    )
}

/// `value` moved into `[low, high - length]`, or to `low` when the span is shorter than `length`.
fn clamp_into(value: f32, low: f32, high: f32, length: f32) -> f32 {
    let top = (high - length).max(low);
    value.clamp(low, top)
}

/// A plain number typed in a field, read as [`QuantityField`] reads it: a decimal point or
/// comma and arithmetic.
#[must_use]
pub fn parse_number(text: &str) -> Option<f64> {
    let field = QuantityField::new(Dimension::NONE, None);
    field.evaluate(text).ok().map(Quantity::value)
}

/// The format of a unit of the registry with `precision` decimals, all kept.
fn fixed(unit: &str, precision: u8) -> Option<DisplayFormat> {
    Unit::by_name(unit).ok().map(|unit| DisplayFormat {
        precision,
        trailing_zeros: true,
        ..DisplayFormat::new(*unit)
    })
}

impl DynamicInput {
    /// How field `index` (0 distance, 1 angle) reads and shows its value.
    fn quantity(&self, index: usize) -> QuantityField {
        let (dimension, format) = if index == 0 {
            let format = self.length_format().or_else(|| fixed("meter", 3));
            (Dimension::LENGTH, format)
        } else {
            (Dimension::ANGLE, fixed("degree", 2))
        };
        QuantityField {
            decimal_separator: self.decimal_separator,
            ..QuantityField::new(dimension, format)
        }
    }

    /// Draws the panel for `prompt` (a message identifier) beside `pointer`, inside `viewport`,
    /// with `derived` as the pointer's distance and angle. Returns the point input when Enter is
    /// pressed in a field: each locked field's typed value and each unlocked field's derived
    /// value. Returns `None` when Enter gives no complete value.
    pub fn show(
        &mut self,
        ctx: &Context,
        localize: &dyn Localize,
        prompt: &str,
        viewport: Rect,
        pointer: Pos2,
        derived: Option<Relative>,
    ) -> Option<Relative> {
        let ids = [field_id(0), field_id(1)];
        let anything_focused = ctx.memory(|m| m.focused().is_some());
        let ours = ctx.memory(|m| ids.iter().any(|id| m.has_focus(*id)));
        let focused_id = ids.get(self.focus).copied().unwrap_or(ids[0]);
        // Tab moves between the fields through egui's own focus order, which needs the fields'
        // focus to be set by egui; requesting focus on every frame would break that order.
        if self.focus_pending && !anything_focused {
            ctx.memory_mut(|m| m.request_focus(focused_id));
        }
        // Enter is read before the fields draw, so a value typed in the same frame is not lost.
        let enter = ours && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));

        // The values are those of the fields before this frame draws, the state Enter refers to.
        let emitted = if enter { self.values(derived) } else { None };
        let fields = [self.quantity(0), self.quantity(1)];
        if enter {
            for (field, quantity) in self.fields.iter_mut().zip(&fields) {
                field.rejected = field.locked && quantity.evaluate(&field.text).is_err();
            }
        }
        let mut focus_index = self.focus;
        let position = place(pointer, self.size, viewport);
        let response = Area::new(Id::unique("arc-dynamic-input"))
            .order(Order::Foreground)
            .fixed_pos(position)
            .show(ctx, |ui| {
                panel(ui).show(ui, |ui| {
                    let field_width = ui.spacing().interact_size.x * 2.0;
                    ui.weak(resolve(localize, prompt, &[]));
                    let texts = derived.map(|d| {
                        [
                            fields[0].number(Quantity::new(d.distance, Dimension::LENGTH)),
                            fields[1].number(Quantity::new(d.angle, Dimension::ANGLE)),
                        ]
                    });
                    let labels = [messages::DYNAMIC_DISTANCE, messages::DYNAMIC_ANGLE];
                    let names = labels.map(|m| m.text(localize));
                    let label_width = widest(ui, names.iter());
                    for (index, field) in self.fields.iter_mut().enumerate() {
                        let (Some(label_message), Some(quantity)) =
                            (labels.get(index), fields.get(index))
                        else {
                            continue;
                        };
                        if !field.locked
                            && let Some(text) = texts.as_ref().and_then(|t| t.get(index))
                        {
                            field.text.clone_from(text);
                        }
                        let id = ids.get(index).copied().unwrap_or(focused_id);
                        ui.horizontal(|ui| {
                            let label = name_in(ui, &label_message.text(localize), label_width);
                            let edit = ui
                                .add(
                                    egui::TextEdit::singleline(&mut field.text)
                                        .id(id)
                                        .font(TextStyle::Monospace)
                                        .align(egui::Align2::LEFT_CENTER)
                                        .desired_width(field_width),
                                )
                                .labelled_by(label.id);
                            ui.weak(quantity.unit_symbol());
                            if edit.has_focus() {
                                focus_index = index;
                            }
                            if edit.changed() {
                                field.locked = !field.text.trim().is_empty();
                                field.rejected = false;
                            }
                            // The derived value stays selected, so typing replaces it.
                            if edit.has_focus() && !field.locked {
                                select_all(ui.ctx(), id, field.text.chars().count());
                            }
                        });
                        if field.rejected
                            && let Err(error) = quantity.evaluate(&field.text)
                        {
                            let text = quantity.error_message(&error, "", localize);
                            ui.colored_label(ui.visuals().error_fg_color, text);
                        } else if field.locked
                            && let Some(echo) = quantity.echo(&field.text, None, localize)
                        {
                            echo_line(ui, &echo.text, echo.warning);
                        }
                    }
                });
            })
            .response;
        self.focus = focus_index;
        if ours || ctx.memory(|m| ids.iter().any(|id| m.has_focus(*id))) {
            self.focus_pending = false;
        }
        self.size = response.rect.size();
        let name = messages::DYNAMIC_INPUT.text(localize);
        response.widget_info(|| WidgetInfo::labeled(Role::Group, true, name.as_str()));
        emitted
    }

    /// The point input from the fields: a locked field gives its typed value, an unlocked one the
    /// derived value. A typed number is read in the unit beside the field. `None` when a needed
    /// value is missing or does not read.
    fn values(&self, derived: Option<Relative>) -> Option<Relative> {
        let typed = |index: usize| -> Option<Option<f64>> {
            let field = self.fields.get(index)?;
            if !field.locked {
                return Some(None);
            }
            let q = self.quantity(index).evaluate(&field.text).ok()?;
            Some(Some(q.value()))
        };
        let distance = match typed(0)? {
            Some(distance) => distance,
            None => derived?.distance,
        };
        let angle = match typed(1)? {
            Some(angle) => angle,
            None => derived?.angle,
        };
        Some(Relative { distance, angle })
    }

    /// The distance display format, when its unit measures length.
    fn length_format(&self) -> Option<DisplayFormat> {
        self.distance_format
            .filter(|format| format.unit.dimension == Dimension::LENGTH)
    }

    /// The index of the focused field: 0 for distance, 1 for angle.
    #[must_use]
    pub fn focused_field(&self) -> usize {
        self.focus
    }

    /// Whether field `index` (0 distance, 1 angle) is locked by typing.
    #[must_use]
    pub fn is_locked(&self, index: usize) -> bool {
        self.fields.get(index).is_some_and(|f| f.locked)
    }
}

/// Most fields a product's dynamic input shows; more are not drawn.
pub const MAX_FIELDS: usize = 8;

/// A field a product supplies to the dynamic input. The product owns the text and the lock: the
/// widget shows what it is given and reports what the user does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DynamicField {
    /// The label's message identifier.
    pub label: String,
    /// The text the field shows.
    pub text: String,
    /// Whether the product holds the field's value against the pointer (a typed value).
    pub locked: bool,
    /// Whether the field takes the keyboard focus this frame.
    pub focused: bool,
    /// Whether the text is selected when the field gains the focus, and stays selected while the
    /// product does not hold the value, so typing replaces it.
    pub select_all: bool,
    /// The unit beside the field ([`QuantityField::unit_symbol`]); empty for none.
    pub unit: String,
    /// A line under the field: what the text reads as ([`QuantityField::echo`]) or why it does
    /// not read ([`QuantityField::error_message`]); empty for none.
    pub note: String,
    /// Whether the note is shown in the warning color ([`crate::Echo::warning`]).
    pub warning: bool,
    /// Whether Escape in the field is consumed and reported as [`DynamicEvent::Cancel`]. Off,
    /// Escape is left to the shell.
    pub escape_cancels: bool,
}

/// What the user did in the dynamic input, for the product to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynamicEvent {
    /// The text of field `index` changed to `text`.
    Edited {
        /// The field.
        index: usize,
        /// The new text.
        text: String,
    },
    /// Escape in field `index`, which asked for it with [`DynamicField::escape_cancels`].
    Cancel {
        /// The field the key was pressed in.
        index: usize,
    },
    /// Tab in field `index`: the product moves the focus.
    Tab {
        /// The field the key was pressed in.
        index: usize,
    },
    /// Enter in field `index`: the product takes the point input.
    Enter {
        /// The field the key was pressed in.
        index: usize,
    },
}

/// Draws the product's dynamic input `fields` in a panel beside `pointer`, inside `viewport`,
/// under the prompt message `prompt`, and returns what the user did this frame. The panel keeps
/// the size it last had, so it flips to the other side of the pointer at an edge of `viewport`
/// using that size. Tab and Enter are consumed while a field has the focus; Tab does not move the
/// focus here, the product sets it through [`DynamicField::focused`]. At most [`MAX_FIELDS`]
/// fields are drawn.
pub fn show_fields(
    ctx: &Context,
    localize: &dyn Localize,
    prompt: &str,
    viewport: Rect,
    pointer: Pos2,
    fields: &[DynamicField],
) -> Vec<DynamicEvent> {
    let fields = &fields[..fields.len().min(MAX_FIELDS)];
    let ids: Vec<Id> = (0..fields.len()).map(field_id).collect();
    let size_id = Id::unique("arc-dynamic-input-fields-size");
    let size = ctx
        .data(|d| d.get_temp::<Vec2>(size_id))
        .unwrap_or(ESTIMATED_SIZE);
    let mut events = Vec::new();
    let ours = ctx.memory(|m| ids.iter().any(|id| m.has_focus(*id)));
    let mut keys = Vec::new();
    // The keys pressed after the last edit of this pass are reported after that edit.
    let mut late = Vec::new();
    if ours {
        let focused = ctx.memory(|m| ids.iter().position(|id| m.has_focus(*id)));
        if let Some(index) = focused {
            for (key, event) in [
                (Key::Tab, DynamicEvent::Tab { index }),
                (Key::Enter, DynamicEvent::Enter { index }),
            ] {
                let after = follows_the_edits(ctx, key);
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    if after { &mut late } else { &mut keys }.push(event);
                }
            }
        }
    }
    // egui drops the focus at the start of a pass in which Escape is pressed, so the field that
    // had it in the previous frame is the one Escape was pressed in.
    let focus_id = Id::unique("arc-dynamic-input-fields-focus");
    let was = ctx.data(|d| d.get_temp::<usize>(focus_id));
    if let Some(index) = was
        && fields.get(index).is_some_and(|f| f.escape_cancels)
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
    {
        keys.push(DynamicEvent::Cancel { index });
    }
    let position = place(pointer, size, viewport);
    let response = Area::new(Id::unique("arc-dynamic-input-fields"))
        .order(Order::Foreground)
        .fixed_pos(position)
        .show(ctx, |ui| {
            panel(ui).show(ui, |ui| {
                let field_width = ui.spacing().interact_size.x * 2.0;
                ui.weak(resolve(localize, prompt, &[]));
                let names: Vec<String> = fields
                    .iter()
                    .map(|f| resolve(localize, &f.label, &[]))
                    .collect();
                let label_width = widest(ui, names.iter());
                for (index, field) in fields.iter().enumerate() {
                    let mut text = field.text.clone();
                    let Some(name) = names.get(index) else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        let label = name_in(ui, name, label_width);
                        let edit = ui
                            .add(
                                egui::TextEdit::singleline(&mut text)
                                    .id(field_id(index))
                                    .font(TextStyle::Monospace)
                                    .align(egui::Align2::LEFT_CENTER)
                                    .desired_width(field_width),
                            )
                            .labelled_by(label.id);
                        if field.focused && !edit.has_focus() {
                            edit.request_focus();
                        }
                        // Not in the pass that edited the text: the next key would replace it.
                        if field.select_all
                            && !edit.changed()
                            && (edit.gained_focus() || (edit.has_focus() && !field.locked))
                        {
                            select_all(ui.ctx(), field_id(index), text.chars().count());
                        }
                        if !field.unit.is_empty() {
                            ui.weak(&field.unit);
                        }
                        if edit.changed() {
                            events.push(DynamicEvent::Edited { index, text });
                        }
                    });
                    if !field.note.is_empty() {
                        echo_line(ui, &field.note, field.warning);
                    }
                }
            });
        })
        .response;
    ctx.data_mut(|d| d.insert_temp(size_id, response.rect.size()));
    let now = ctx.memory(|m| ids.iter().position(|id| m.has_focus(*id)));
    ctx.data_mut(|d| {
        if let Some(index) = now {
            d.insert_temp(focus_id, index);
        } else {
            d.remove::<usize>(focus_id);
        }
    });
    let name = messages::DYNAMIC_INPUT.text(localize);
    response.widget_info(|| WidgetInfo::labeled(Role::Group, true, name.as_str()));
    keys.extend(events);
    keys.extend(late);
    keys
}

/// Whether `key` is pressed after the last event of the pass that edits a text.
fn follows_the_edits(ctx: &Context, key: Key) -> bool {
    let pressed = |event: &egui::Event, wanted: &[Key]| matches!(event, egui::Event::Key { key, pressed: true, .. } if wanted.contains(key));
    ctx.input(|i| {
        i.events
            .iter()
            .rev()
            .take_while(|e| {
                !matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Cut
                        | egui::Event::Ime(_)
                ) && !pressed(e, &[Key::Backspace, Key::Delete])
            })
            .any(|e| pressed(e, &[key]))
    })
}

/// The width of the widest of `names`: the column that puts the fields under one another.
fn widest<'a>(ui: &egui::Ui, names: impl Iterator<Item = &'a String>) -> f32 {
    let font = TextStyle::Body.resolve(ui.style());
    let color = egui::Color32::PLACEHOLDER;
    names
        .map(|n| ui.painter().layout_no_wrap(n.clone(), font.clone(), color))
        .fold(0.0, |w, galley| galley.size().x.max(w))
}

/// The raised panel of the fields.
fn panel(ui: &egui::Ui) -> Frame {
    Frame::popup(ui.style()).inner_margin(ui.spacing().window_margin)
}

/// The name of a field in a column `width` wide.
fn name_in(ui: &mut egui::Ui, name: &str, width: f32) -> egui::Response {
    let size = egui::vec2(width, ui.spacing().interact_size.y);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_width(width);
        ui.label(name)
    })
    .inner
}

fn field_id(index: usize) -> Id {
    Id::unique(("arc-dynamic-input-field", index))
}
