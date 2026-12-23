//! The style of buttons and fields, and the small pieces several widgets share: headers,
//! hairlines, row fills, icon and primary buttons, a segmented toggle and an empty state. All of
//! it reads the tokens [`Appearance::apply`](crate::Appearance::apply) installed.

use std::sync::Arc;

use egui::{
    Align2, Button, Color32, Context, CornerRadius, FontId, Galley, Painter, Rect, Response, Role,
    Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, WidgetText,
    class::{ClassName, HasClasses as _},
    pos2,
    text::{LayoutJob, TextWrapping},
    theme::{DefaultStyle, StyleProvider},
    vec2,
    widget_style::{
        ButtonStyle, CheckboxStyle, SeparatorStyle, StyleArgs, TextEditStyle, WidgetState,
    },
};

use crate::fonts;
use crate::theme::{Theme, tokens};

/// The class of the one button of a view that carries out its purpose; see [`primary_button`].
const PRIMARY: ClassName = ClassName::from_static("arc::primary");

/// Styles buttons, fields, check boxes and separators from the tokens.
#[derive(Debug, Clone, Copy)]
struct Controls;

/// Registers the style of buttons, fields, check boxes and separators in `ctx`.
pub(crate) fn register(ctx: &Context) {
    ctx.add_widget_theme::<ButtonStyle>(Controls);
    ctx.add_widget_theme::<TextEditStyle>(Controls);
    ctx.add_widget_theme::<CheckboxStyle>(Controls);
    ctx.add_widget_theme::<SeparatorStyle>(Controls);
}

/// A theme whose fills do not set a control off from its surface needs the outline everywhere.
fn outlined(t: &Theme) -> bool {
    t.colors.control == t.colors.surface
}

fn focus_stroke(t: &Theme) -> Stroke {
    Stroke::new(t.metrics.focus_stroke, t.colors.focus)
}

/// `frame` with `stroke` inside its bounds, so a stroke never moves the contents.
fn stroked(frame: egui::Frame, stroke: Stroke) -> egui::Frame {
    let padding = frame.inner_margin + egui::Margin::from(frame.stroke.width);
    egui::Frame {
        stroke,
        inner_margin: padding - egui::Margin::from(stroke.width),
        ..frame
    }
}

impl StyleProvider<ButtonStyle> for Controls {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut out = DefaultStyle.style(args);
        let classes = args.classes;
        if classes.has_class(&Button::CLASS_NO_FRAME) {
            return out;
        }
        let t = tokens(args.ctx);
        let c = &t.colors;
        let layout = &mut out.atom_layout;
        let quiet = classes.has_class(&Button::CLASS_HIDE_FRAME_WHEN_INACTIVE);
        let selected = classes.has_class(&Button::CLASS_SELECTED);
        let pressed = args.state == WidgetState::Active && args.ctx.input(|i| i.pointer.any_down());
        let focused = args.state == WidgetState::Active && !pressed;
        // Menus take the outline away from their items; it is not brought back here.
        let menu_item = args.style.visuals.widgets.inactive.bg_stroke.width <= 0.0;
        if menu_item {
            // The menu style leaves its items almost no room at the sides.
            let side = egui::Margin::from(t.metrics.padding_x).left;
            layout.frame.inner_margin.left = side;
            layout.frame.inner_margin.right = side;
        }
        if args.state == WidgetState::Noninteractive {
            layout.frame = stroked(layout.frame, Stroke::new(t.metrics.stroke, c.separator));
            return out;
        }
        let mut stroke = Stroke::NONE;
        if classes.has_class(&PRIMARY) {
            layout.frame.fill = match args.state {
                WidgetState::Hovered => c.accent_hover,
                _ => c.accent,
            };
            layout.text_style.color = c.on_accent;
            layout.image_tint = c.on_accent;
        } else if selected {
            layout.frame.fill = c.accent_subtle;
            if !quiet && !menu_item || outlined(&t) {
                stroke = Stroke::new(t.metrics.stroke, c.accent);
            }
        } else if !quiet && !menu_item && outlined(&t) {
            stroke = Stroke::new(t.metrics.stroke, c.border);
        }
        if focused {
            stroke = focus_stroke(&t);
        }
        layout.frame = stroked(layout.frame, stroke);
        out
    }
}

impl StyleProvider<TextEditStyle> for Controls {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut out: TextEditStyle = DefaultStyle.style(args);
        let t = tokens(args.ctx);
        let stroke = match args.state {
            WidgetState::Active => focus_stroke(&t),
            WidgetState::Noninteractive => Stroke::new(t.metrics.stroke, t.colors.separator),
            _ => Stroke::new(t.metrics.stroke, t.colors.border),
        };
        out.atom_layout.frame = stroked(out.atom_layout.frame, stroke);
        out
    }
}

impl StyleProvider<CheckboxStyle> for Controls {
    fn style(&mut self, args: &StyleArgs<'_>) -> CheckboxStyle {
        let mut out: CheckboxStyle = DefaultStyle.style(args);
        let t = tokens(args.ctx);
        let c = &t.colors;
        out.checkbox_frame.fill = match args.state {
            WidgetState::Hovered => c.hover,
            _ => c.field,
        };
        out.checkbox_frame.corner_radius = CornerRadius::from(t.metrics.radius_small);
        out.checkbox_frame.stroke = match args.state {
            WidgetState::Active => focus_stroke(&t),
            _ => Stroke::new(t.metrics.stroke, c.border),
        };
        out.check_stroke = Stroke::new(t.metrics.indicator, c.accent);
        out
    }
}

impl StyleProvider<SeparatorStyle> for Controls {
    fn style(&mut self, args: &StyleArgs<'_>) -> SeparatorStyle {
        let t = tokens(args.ctx);
        SeparatorStyle {
            spacing: t.metrics.margin,
            stroke: hairline(&t),
        }
    }
}

/// The stroke of a line between regions, groups or rows.
#[must_use]
pub fn hairline(t: &Theme) -> Stroke {
    Stroke::new(t.metrics.stroke, t.colors.separator)
}

/// A line along the bottom of `rect`, inside it.
pub fn line_below(painter: &Painter, rect: Rect, t: &Theme) {
    let line = hairline(t);
    painter.hline(rect.x_range(), rect.bottom() - line.width * 0.5, line);
}

/// The keyboard focus ring around `rect` when `response` has the focus.
pub fn focus_ring(painter: &Painter, response: &Response, rect: Rect, t: &Theme) {
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            t.metrics.radius_control,
            focus_stroke(t),
            StrokeKind::Inside,
        );
    }
}

/// The fill of a row that spans the width of its list: nothing at rest, a neutral fill when
/// `hovered`, and when `selected` the subtle accent fill with an accent bar at the left, the start
/// in a left-to-right layout. [`list_row`] follows the direction of its `Ui`.
pub fn row_fill(painter: &Painter, rect: Rect, selected: bool, hovered: bool, t: &Theme) {
    fill_row(painter, rect, (selected, hovered), false, t);
}

/// [`row_fill`] with the bar at the logical start.
pub(crate) fn fill_row(
    painter: &Painter,
    rect: Rect,
    (selected, hovered): (bool, bool),
    right_to_left: bool,
    t: &Theme,
) {
    let c = &t.colors;
    if selected {
        painter.rect_filled(rect, 0.0, c.accent_subtle);
        let bar = if right_to_left {
            rect.with_min_x(rect.right() - t.metrics.indicator)
        } else {
            rect.with_max_x(rect.left() + t.metrics.indicator)
        };
        painter.rect_filled(bar, 0.0, c.accent);
    } else if hovered {
        painter.rect_filled(rect, 0.0, c.hover);
    }
}

/// A row of a list over the full width: the token row height, filled by [`row_fill`]. Returns the
/// rectangle for its contents and the response, whose name the caller gives.
pub fn list_row(ui: &mut Ui, selected: bool, sense: Sense) -> (Rect, Response) {
    let t = tokens(ui);
    let size = vec2(ui.available_width(), t.metrics.row_height);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let hovered = response.hovered() && sense.interactive();
    let rtl = ui.layout().prefer_right_to_left();
    fill_row(ui.painter(), rect, (selected, hovered), rtl, &t);
    focus_ring(ui.painter(), &response, rect, &t);
    (rect.shrink2(vec2(t.metrics.padding_x, 0.0)), response)
}

/// `text` on one line, cut with an ellipsis at `width`.
#[must_use]
pub fn elided(
    painter: &Painter,
    text: impl Into<String>,
    font: FontId,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// Paints `text` elided in `rect` at the logical start, centered on its height.
pub fn text_at_start(painter: &Painter, rect: Rect, text: Arc<Galley>, right_to_left: bool) {
    let x = if right_to_left {
        rect.right() - text.size().x
    } else {
        rect.left()
    };
    let y = rect.center().y - text.size().y * 0.5;
    painter.galley(pos2(x, y), text, Color32::PLACEHOLDER);
}

/// A field over the width that filters or searches what is under it; `name` is its hint and its
/// accessible name.
pub fn search_field(ui: &mut Ui, text: &mut String, name: &str) -> Response {
    let align = if ui.layout().prefer_right_to_left() {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let field = TextEdit::singleline(text)
        .align(align)
        .hint_text(name.to_owned())
        .desired_width(f32::INFINITY);
    let response = ui.add(field);
    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, name));
    response
}

/// The accent line that marks the active tab, along the bottom of `rect`.
pub fn tab_indicator(painter: &Painter, rect: Rect, t: &Theme) {
    let line = Rect::from_min_max(
        pos2(rect.left(), rect.bottom() - t.metrics.indicator),
        rect.max,
    );
    painter.rect_filled(line, 0.0, t.colors.accent);
}

/// The disclosure mark of a tree row or a section, centered in `rect`: it points down when `open`
/// and to the logical end otherwise.
pub fn chevron(painter: &Painter, rect: Rect, open: bool, right_to_left: bool, color: Color32) {
    let center = rect.center();
    let r = rect.height().min(rect.width()) * 0.25;
    let side = if right_to_left { -1.0 } else { 1.0 };
    let points = if open {
        [vec2(-r, -r * 0.5), vec2(0.0, r * 0.5), vec2(r, -r * 0.5)]
    } else {
        [
            vec2(-r * 0.5 * side, -r),
            vec2(r * 0.5 * side, 0.0),
            vec2(-r * 0.5 * side, r),
        ]
    };
    let stroke = Stroke::new((r * 0.375).max(1.0), color);
    painter.line(points.map(|p| center + p).to_vec(), stroke);
}

/// The sort direction of a column centered in `rect`: a small arrow up when `up`.
pub(crate) fn sort_mark(painter: &Painter, rect: Rect, up: bool, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.22;
    let tip = if up { -r } else { r };
    let stroke = Stroke::new((r * 0.4).max(1.0), color);
    painter.line_segment([c - vec2(0.0, tip), c + vec2(0.0, tip)], stroke);
    let head = [vec2(-r, 0.0), vec2(0.0, tip), vec2(r, 0.0)];
    painter.line(head.map(|p| c + p).to_vec(), stroke);
}

/// The mark of a combo box, for [`egui::ComboBox::icon`]: a quiet chevron.
pub fn combo_mark(ui: &Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _open: bool) {
    chevron(ui.painter(), rect, true, false, visuals.fg_stroke.color);
}

/// The mark of a handle dragged sideways to change a number: two small arrows apart, quiet until
/// `response` is hovered or focused.
pub(crate) fn scrub_mark(ui: &Ui, rect: Rect, response: &Response) {
    let t = tokens(ui);
    let hot = response.hovered() || response.dragged();
    if hot {
        let radius = t.metrics.radius_control;
        ui.painter()
            .rect_filled(rect, radius, t.colors.control_hover);
    }
    let color = if hot {
        t.colors.text
    } else {
        t.colors.text_muted
    };
    let side = rect.width() * 0.5;
    let half = Rect::from_center_size(rect.center(), vec2(side, side));
    let apart = vec2(side * 0.4, 0.0);
    chevron(ui.painter(), half.translate(-apart), false, true, color);
    chevron(ui.painter(), half.translate(apart), false, false, color);
    focus_ring(ui.painter(), response, rect, &t);
}

/// The close mark centered in `rect`.
pub fn cross(painter: &Painter, rect: Rect, color: Color32) {
    let center = rect.center();
    let r = rect.height().min(rect.width()) * 0.2;
    let stroke = Stroke::new((r * 0.3).max(1.0), color);
    painter.line_segment([center - vec2(r, r), center + vec2(r, r)], stroke);
    painter.line_segment([center + vec2(-r, r), center + vec2(r, -r)], stroke);
}

/// The title row of a section inside a panel: a semibold title over the full width, with a
/// disclosure mark that a click, Enter or Space turns when `open` is given.
pub fn section_header(ui: &mut Ui, title: &str, open: Option<&mut bool>) -> Response {
    let t = tokens(ui);
    let m = &t.metrics;
    let sense = if open.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), m.header_height), sense);
    let rtl = ui.layout().prefer_right_to_left();
    let painter = ui.painter_at(rect);
    let mut inner = rect.shrink2(vec2(m.padding_x, 0.0));
    let state = open.map(|open| {
        if response.clicked() {
            *open = !*open;
        }
        *open
    });
    if let Some(open) = state {
        if response.hovered() {
            painter.rect_filled(rect, 0.0, t.colors.hover);
        }
        let mark = if rtl {
            Rect::from_min_max(pos2(inner.right() - m.icon, inner.top()), inner.max)
        } else {
            Rect::from_min_size(inner.min, vec2(m.icon, inner.height()))
        };
        chevron(&painter, mark, open, rtl, t.colors.text_muted);
        if rtl {
            inner.max.x = mark.left() - m.spacing;
        } else {
            inner.min.x = mark.right() + m.spacing;
        }
    }
    let (at, align) = if rtl {
        (inner.right_center(), Align2::RIGHT_CENTER)
    } else {
        (inner.left_center(), Align2::LEFT_CENTER)
    };
    let font = FontId::new(m.text_body, fonts::semibold());
    painter.text(at, align, title, font, t.colors.text);
    focus_ring(&painter, &response, rect, &t);
    response.widget_info(|| match state {
        Some(open) => WidgetInfo::selected(Role::Button, true, open, title),
        None => WidgetInfo::labeled(Role::Heading, true, title),
    });
    response
}

/// The button that carries out the purpose of a view: one per view, filled with the accent.
pub fn primary_button<'a>(label: impl Into<String>) -> Button<'a> {
    Button::new(fonts::title(label)).with_class(PRIMARY)
}

/// A button without a fill at rest: tools, icons and secondary actions in rows and headers.
/// `selected` shows it checked.
pub fn quiet_button<'a>(content: impl egui::IntoAtoms<'a>, selected: bool) -> Button<'a> {
    Button::new(content)
        .selected(selected)
        .frame(true)
        .frame_when_inactive(selected)
}

/// A square button with the close mark; `name` is its accessible name and tooltip.
pub fn close_button(ui: &mut Ui, name: &str) -> Response {
    let t = tokens(ui);
    let side = t.metrics.row_height;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let color = if response.hovered() {
        let radius = t.metrics.radius_control;
        ui.painter()
            .rect_filled(rect, radius, t.colors.control_hover);
        t.colors.text
    } else {
        t.colors.text_muted
    };
    cross(ui.painter(), rect, color);
    focus_ring(ui.painter(), &response, rect, &t);
    response.on_hover_text(name)
}

/// A radio button whose mark is in the accent color.
pub fn radio(ui: &mut Ui, checked: bool, text: &str) -> Response {
    let response = ui.radio(checked, text);
    if checked && ui.is_rect_visible(response.rect) {
        let t = tokens(ui);
        let center = pos2(
            response.rect.left() + t.metrics.icon * 0.5,
            response.rect.center().y,
        );
        ui.painter()
            .circle_filled(center, t.metrics.icon * 0.25, t.colors.accent);
    }
    response
}

/// One choice among a few in a single frame. `choices` are the labels; returns the index of a
/// clicked one that is not `current`.
pub fn segmented(ui: &mut Ui, current: usize, choices: &[&str]) -> Option<usize> {
    let t = tokens(ui);
    let mut chosen = None;
    egui::Frame::new()
        .fill(t.colors.control)
        .corner_radius(t.metrics.radius_control)
        .stroke(if outlined(&t) {
            Stroke::new(t.metrics.stroke, t.colors.border)
        } else {
            Stroke::NONE
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (index, label) in choices.iter().enumerate() {
                    let on = index == current;
                    let button = Button::selectable(on, *label);
                    if ui.add(button).clicked() && !on {
                        chosen = Some(index);
                    }
                }
            });
        });
    chosen
}

/// What an empty panel shows: `title` in the middle of the free space with a muted `hint` under
/// it, wrapped to the width. An empty `hint` is left out.
pub fn empty_state(ui: &mut Ui, title: &str, hint: impl Into<WidgetText>) {
    let t = tokens(ui);
    let hint = hint.into();
    let free = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space((free * 0.3).min(t.metrics.row_height * 4.0));
        ui.set_max_width(ui.available_width().min(t.metrics.row_height * 14.0));
        ui.label(fonts::title(title));
        if !hint.is_empty() {
            ui.label(hint.color(t.colors.text_muted));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, ThemeId};

    fn style(id: ThemeId, button: &Button<'_>, state: WidgetState) -> ButtonStyle {
        let ctx = Context::default();
        Appearance {
            theme: id,
            ..Appearance::default()
        }
        .apply(&ctx);
        let mut out = None;
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            out = Some(Controls.style(&StyleArgs {
                classes: button.classes(),
                state,
                stack: ui.stack(),
                style: ui.style(),
                ctx: ui,
            }));
        });
        full.textures_delta.clear();
        out.unwrap()
    }

    #[test]
    fn button_states_differ_and_never_move_the_contents() {
        for id in ThemeId::ALL {
            let c = id.theme().colors;
            let plain = Button::new("a");
            let rest = style(id, &plain, WidgetState::Inactive).atom_layout.frame;
            let focus = style(id, &plain, WidgetState::Active).atom_layout.frame;
            let on = Button::new("a").selected(true);
            let on = style(id, &on, WidgetState::Inactive).atom_layout.frame;
            let primary = style(id, &primary_button("a"), WidgetState::Inactive).atom_layout;
            assert_eq!(focus.stroke.color, c.focus);
            assert_eq!((on.fill, on.stroke.color), (c.accent_subtle, c.accent));
            assert_eq!(
                (primary.frame.fill, primary.text_style.color),
                (c.accent, c.on_accent)
            );
            for f in [focus, on, primary.frame] {
                assert_eq!(f.total_margin().sum(), rest.total_margin().sum(), "{id:?}");
            }
        }
    }
}
