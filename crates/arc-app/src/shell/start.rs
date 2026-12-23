//! The start screen: what the main window shows while no document is open. The product's name and
//! version, New, Open and the product's own ways to start, and the recent documents with their
//! folder and the time of their last change, to open, pin or take off the list. It only collects
//! actions; the shell carries them out.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arc_base::error::Value;
use arc_ui::controls;
use arc_ui::egui::{self, Ui};
use arc_ui::theme::tokens;
use arc_ui::{Icons, Intent, Localize, Message, fonts, resolve};

use super::{Action, ShellAction, commands};
use crate::recent::RecentFiles;

const RECENT: Message = Message {
    message_id: "app-start-recent",
};
const RECENT_NONE: Message = Message {
    message_id: "app-start-recent-none",
};
const RECENT_NONE_HINT: Message = Message {
    message_id: "app-start-recent-none-hint",
};
const MISSING: Message = Message {
    message_id: "app-start-missing",
};
const MODIFIED_NOW: Message = Message {
    message_id: "app-start-modified-now",
};
const MODIFIED_MINUTES: Message = Message {
    message_id: "app-start-modified-minutes",
};
const MODIFIED_HOURS: Message = Message {
    message_id: "app-start-modified-hours",
};
const MODIFIED_DAYS: Message = Message {
    message_id: "app-start-modified-days",
};
const PIN: Message = Message {
    message_id: "app-start-pin",
};
const UNPIN: Message = Message {
    message_id: "app-start-unpin",
};
const FORGET: Message = Message {
    message_id: "app-start-forget",
};

/// How often the start screen looks whether the times of the listed files are known.
const TIMES_POLL: Duration = Duration::from_millis(100);
/// The most recent documents listed.
const SHOWN: usize = 12;

/// The time each listed file changed last; `None` for a file that cannot be read.
type Times = Vec<Option<SystemTime>>;

/// The files listed and what is known about them. The times are read on a thread of their own: a
/// folder on a network that does not answer must not hold up the window.
#[derive(Debug, Default)]
pub(super) struct StartState {
    paths: Vec<PathBuf>,
    times: Arc<OnceLock<Times>>,
}

impl StartState {
    /// Forgets what was read unless the start screen still shows, so the next one looks at the
    /// files again.
    pub(super) fn keep(&mut self, shown: bool) {
        if !shown {
            *self = Self::default();
        }
    }

    /// Reads the times of the listed files when the list changed.
    fn refresh(&mut self, ctx: &egui::Context, recent: &RecentFiles) {
        let same = self.paths.len() == recent.len().min(SHOWN)
            && recent.iter().zip(&self.paths).all(|(e, p)| e.path == *p);
        if self.times.get().is_none() && !recent.is_empty() {
            ctx.request_repaint_after(TIMES_POLL);
        }
        if same {
            return;
        }
        self.paths = recent.iter().take(SHOWN).map(|e| e.path.clone()).collect();
        self.times = Arc::new(OnceLock::new());
        let (paths, times) = (self.paths.clone(), Arc::clone(&self.times));
        let started = std::thread::Builder::new()
            .name("recent-files".into())
            .spawn(move || {
                let read = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
                let _ = times.set(paths.iter().map(read).collect());
            });
        if started.is_err() {
            // Without a thread the list shows no times.
            let _ = self.times.set(Vec::new());
        }
    }
}

/// What the start screen draws with besides the interface context.
pub(super) struct StartInput<'a> {
    /// The product's name.
    pub(super) title: Option<&'a str>,
    /// The product's version.
    pub(super) version: &'a str,
    /// The recent documents.
    pub(super) recent: &'a RecentFiles,
    /// The commands offered, in order.
    pub(super) actions: &'a [StartAction],
    /// The icon atlas, when it built.
    pub(super) icons: Option<&'a Icons>,
    /// The message source.
    pub(super) localize: &'a dyn Localize,
}

/// What an entry of the start screen does.
#[derive(Clone)]
pub(super) enum StartWith {
    /// An application command.
    Command(&'static str),
    /// A new document, and this on it.
    Document(Intent),
}

/// A command offered on the start screen.
pub(super) struct StartAction {
    /// What a click asks for.
    pub(super) action: StartWith,
    /// Its label.
    pub(super) label: String,
    /// What it does.
    pub(super) description: String,
    /// The icon name.
    pub(super) icon: Option<String>,
    /// The display text of its key binding.
    pub(super) binding: Option<String>,
}

/// Draws the start screen into the space that is left.
pub(super) fn show(
    ui: &mut Ui,
    state: &mut StartState,
    input: &StartInput<'_>,
    actions: &mut Vec<Action>,
) {
    state.refresh(ui.ctx(), input.recent);
    let t = tokens(ui);
    let m = &t.metrics;
    let all = ui.available_rect_before_wrap();
    ui.painter().rect_filled(all, 0.0, t.colors.surface);
    let tall = ui.scope_id().with("start-height");
    egui::ScrollArea::vertical()
        .id_salt("arc-app-start")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let side = m.row_height * 13.0;
            let gap = m.row_height * 2.5;
            let list = m.row_height * 25.0;
            let room = ui.available_width() - 4.0 * m.margin;
            // Beside each other where both fit, else the list below the actions.
            let wide = room >= side + gap + side;
            let width = if wide {
                room.min(side + gap + list)
            } else {
                room.min(list)
            };
            let left = (ui.available_width() - width) / 2.0;
            // The block stands a little above the middle; its height is known from the last frame.
            let height = ui.data(|d| d.get_temp::<f32>(tall)).unwrap_or(all.height());
            ui.add_space(((all.height() - height) * 0.4).max(m.margin * 2.0));
            let block = ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(left);
                if wide {
                    column(ui, side, |ui| offer(ui, input, actions));
                    ui.add_space(gap);
                    column(ui, width - side - gap, |ui| {
                        documents(ui, state, input, actions);
                    });
                } else {
                    column(ui, width, |ui| {
                        offer(ui, input, actions);
                        ui.add_space(m.row_height);
                        documents(ui, state, input, actions);
                    });
                }
            });
            let now = block.response.rect.height();
            if (now - height).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(tall, now));
                ui.ctx().request_repaint();
            }
            ui.add_space(m.margin * 2.0);
        });
}

/// The title over a column with a hairline below it, and a muted note after it: the titles of both
/// columns share a line.
fn heading(ui: &mut Ui, title: &str, note: &str, size: f32) {
    let t = tokens(ui);
    let m = &t.metrics;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), m.row_height * 2.0),
        egui::Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, title));
    // Texts of every size stand on one line, a quarter of their size above their lower edge.
    let line = rect.bottom() - m.margin * 1.5;
    let mut x = rect.left() + m.padding_x;
    for (text, size, family, color) in [
        (title, size, fonts::semibold(), t.colors.text),
        (
            note,
            m.text_body,
            egui::FontFamily::Proportional,
            t.colors.text_muted,
        ),
    ] {
        let text =
            ui.painter()
                .layout_no_wrap(text.to_owned(), egui::FontId::new(size, family), color);
        let width = text.size().x;
        let at = egui::pos2(x, line + size * 0.25 - text.size().y);
        ui.painter().galley(at, text, color);
        x += width + m.margin;
    }
    controls::line_below(ui.painter(), rect, &t);
    ui.add_space(m.margin);
}

fn column(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

/// The product's name and version, and the commands.
fn offer(ui: &mut Ui, input: &StartInput<'_>, actions: &mut Vec<Action>) {
    let m = tokens(ui).metrics;
    let title = input.title.unwrap_or_default();
    heading(ui, title, input.version, m.text_heading * 1.6);
    for action in input.actions {
        if action_row(ui, action, input.icons).clicked() {
            actions.push(match &action.action {
                StartWith::Command(command) => Action::Start(Intent::new(*command)),
                StartWith::Document(intent) => Action::Shell(ShellAction::NewWith(intent.clone())),
            });
        }
    }
}

/// A command as a wide row: icon, label, what it does, and its key binding at the end.
fn action_row(ui: &mut Ui, action: &StartAction, icons: Option<&Icons>) -> egui::Response {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let height = m.row_height * 2.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, action.label.as_str()));
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if response.hovered() {
        painter.rect_filled(rect, m.radius_control, c.hover);
    }
    let mut x = rect.left() + m.padding_x;
    let edge = m.icon * 1.25;
    let icon = action.icon.as_deref().zip(icons);
    if let Some(image) = icon.and_then(|(n, i)| i.image(n, egui::Vec2::splat(edge), c.accent)) {
        let at = egui::pos2(x + edge / 2.0, rect.center().y);
        image.paint_at(
            ui,
            egui::Rect::from_center_size(at, egui::Vec2::splat(edge)),
        );
        x += edge + m.margin * 1.5;
    }
    let body = egui::FontId::new(m.text_body, fonts::semibold());
    painter.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_BOTTOM,
        &action.label,
        body,
        c.text,
    );
    let small = egui::TextStyle::Small.resolve(ui.style());
    painter.text(
        egui::pos2(x, rect.center().y + m.spacing * 0.5),
        egui::Align2::LEFT_TOP,
        &action.description,
        small.clone(),
        c.text_muted,
    );
    if let Some(binding) = &action.binding {
        painter.text(
            egui::pos2(rect.right() - m.padding_x, rect.center().y),
            egui::Align2::RIGHT_BOTTOM,
            binding,
            small,
            c.text_muted,
        );
    }
    controls::focus_ring(&painter, &response, rect, &t);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

/// The recent documents, or what to do when there is none.
fn documents(ui: &mut Ui, state: &StartState, input: &StartInput<'_>, actions: &mut Vec<Action>) {
    let title = RECENT.text(input.localize);
    heading(ui, &title, "", tokens(ui).metrics.text_heading);
    if state.paths.is_empty() {
        controls::empty_state(
            ui,
            &RECENT_NONE.text(input.localize),
            RECENT_NONE_HINT.text(input.localize),
        );
        return;
    }
    let now = SystemTime::now();
    let times = state.times.get();
    for (n, (path, entry)) in state.paths.iter().zip(input.recent.iter()).enumerate() {
        let document = Document {
            path,
            pinned: entry.pinned,
            time: times.map(|t| t.get(n).copied().flatten()),
        };
        actions.extend(document_row(ui, &document, now, input));
    }
}

/// A recent document as its row shows it.
struct Document<'a> {
    path: &'a Path,
    pinned: bool,
    /// `None` until it is known, then the time of the last change or `None` for a file that is
    /// not there.
    time: Option<Option<SystemTime>>,
}

/// A recent document: its name over its folder, and when it changed at the end. The pointer or the
/// focus on the row brings two buttons in the place of the time: pin and take off the list.
fn document_row(
    ui: &mut Ui,
    document: &Document<'_>,
    now: SystemTime,
    input: &StartInput<'_>,
) -> Option<Action> {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let (path, localize) = (document.path, input.localize);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), m.row_height * 1.75),
        egui::Sense::click(),
    );
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.as_str()));
    let inner = rect.shrink2(egui::vec2(m.padding_x, 0.0));
    let square = |n: f32| {
        egui::Rect::from_center_size(
            egui::pos2(inner.right() - m.row_height * (n + 0.5), rect.center().y),
            egui::Vec2::splat(m.row_height),
        )
    };
    let (pin_name, pin_icon) = if document.pinned {
        (UNPIN.text(localize), "unpin")
    } else {
        (PIN.text(localize), "pin")
    };
    let forget_name = FORGET.text(localize);
    let button = |place: egui::Rect, text: &str| {
        let r = ui.interact(place, response.id.with(text), egui::Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{text}: {name}"))
        });
        r
    };
    let (pin, forget) = (
        button(square(1.0), &pin_name),
        button(square(0.0), &forget_name),
    );
    let hot =
        ui.rect_contains_pointer(rect) || [&response, &pin, &forget].iter().any(|r| r.has_focus());
    let mut cut = false;
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if ui.rect_contains_pointer(rect) {
            painter.rect_filled(rect, m.radius_control, c.hover);
        }
        let icon = |name: &str, place: egui::Rect, color| {
            let size = egui::Vec2::splat(m.icon);
            if let Some(image) = input.icons.and_then(|i| i.image(name, size, color)) {
                image.paint_at(ui, egui::Rect::from_center_size(place.center(), size));
            }
        };
        let end = if hot {
            for (button, name) in [(&pin, pin_icon), (&forget, "close")] {
                if button.hovered() {
                    painter.rect_filled(button.rect, m.radius_control, c.control_hover);
                }
                let color = if button.hovered() {
                    c.text
                } else {
                    c.text_muted
                };
                icon(name, button.rect, color);
                controls::focus_ring(painter, button, button.rect, &t);
            }
            square(1.0).left()
        } else {
            row_end(ui, inner, document, now, input)
        };
        let color = if document.time == Some(None) {
            c.text_muted
        } else {
            c.text
        };
        let folder = path.parent().map(|p| p.display().to_string());
        let room = egui::Rect::from_min_max(inner.min, egui::pos2(end - m.margin, inner.bottom()));
        cut = two_lines(ui, room, &name, &folder.unwrap_or_default(), color);
        controls::focus_ring(painter, &response, rect, &t);
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let action = if pin.clicked() {
        Some(ShellAction::PinRecent(path.to_owned(), !document.pinned))
    } else if forget.clicked() {
        Some(ShellAction::ForgetRecent(path.to_owned()))
    } else {
        None
    };
    pin.on_hover_text(pin_name);
    forget.on_hover_text(forget_name);
    if let Some(action) = action {
        return Some(Action::Shell(action));
    }
    let open = response.clicked();
    if cut {
        response.on_hover_text(path.display().to_string());
    }
    open.then(|| {
        let path = path.to_string_lossy().into_owned();
        Action::Start(Intent::new(commands::FILE_OPEN).with("path", path))
    })
}

/// Paints when a document changed at the end of `row`, a pin before it when it is pinned, and
/// returns where they begin.
fn row_end(
    ui: &Ui,
    row: egui::Rect,
    document: &Document<'_>,
    now: SystemTime,
    input: &StartInput<'_>,
) -> f32 {
    let t = tokens(ui);
    let (m, color) = (&t.metrics, t.colors.text_muted);
    let when = match document.time {
        Some(Some(time)) => changed(time, now, input.localize),
        Some(None) => MISSING.text(input.localize),
        None => String::new(),
    };
    let small = egui::TextStyle::Small.resolve(ui.style());
    let when = ui.painter().layout_no_wrap(when, small, color);
    let end = row.right() - when.size().x;
    let at = egui::pos2(end, row.center().y - when.size().y / 2.0);
    ui.painter().galley(at, when, color);
    if !document.pinned {
        return end;
    }
    let size = egui::Vec2::splat(m.icon);
    if let Some(image) = input.icons.and_then(|i| i.image("pin", size, color)) {
        let center = egui::pos2(end - m.margin - m.icon / 2.0, row.center().y);
        image.paint_at(ui, egui::Rect::from_center_size(center, size));
    }
    end - m.margin - m.icon
}

/// `title` in `color` over the small muted `note`, both cut to `room` and centered in its height.
/// Returns whether something was cut.
fn two_lines(ui: &Ui, room: egui::Rect, title: &str, note: &str, color: egui::Color32) -> bool {
    let t = tokens(ui);
    let line = |text: &str, style: egui::TextStyle, color| {
        let font = style.resolve(ui.style());
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.width().max(0.0));
        ui.painter().layout_job(job)
    };
    let title = line(title, egui::TextStyle::Body, color);
    let note = line(note, egui::TextStyle::Small, t.colors.text_muted);
    let top = room.center().y - (title.size().y + note.size().y) / 2.0;
    let below = top + title.size().y;
    let cut = title.elided || note.elided;
    let painter = ui.painter();
    painter.galley(egui::pos2(room.left(), top), title, color);
    painter.galley(egui::pos2(room.left(), below), note, t.colors.text_muted);
    cut
}

/// When a file changed: how long ago within the last month, else the date (year, month, day).
fn changed(time: SystemTime, now: SystemTime, localize: &dyn Localize) -> String {
    let minutes = now.duration_since(time).unwrap_or(Duration::ZERO).as_secs() / 60;
    let count = |message: Message, n: u64| {
        let n = i64::try_from(n).unwrap_or(i64::MAX);
        resolve(localize, message.message_id, &[("count", Value::Int(n))])
    };
    match minutes {
        0 => MODIFIED_NOW.text(localize),
        1..60 => count(MODIFIED_MINUTES, minutes),
        60..1440 => count(MODIFIED_HOURS, minutes / 60),
        1440..43_200 => count(MODIFIED_DAYS, minutes / 1440),
        _ => {
            let days = time
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                / 86_400;
            let (y, m, d) = civil(days);
            format!("{y:04}-{m:02}-{d:02}")
        }
    }
}

/// The Gregorian date of the day `days` after 1970-01-01 (UTC).
fn civil(days: u64) -> (u64, u64, u64) {
    // Counted from 0000-03-01, so that a leap day ends its year; an era is 400 years.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    (yoe + era * 400 + u64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(11_017), (2000, 3, 1));
        assert_eq!(civil(20_453), (2025, 12, 31));
    }

    #[test]
    fn a_recent_change_reads_as_an_age_and_an_old_one_as_a_date() {
        struct Ids;
        impl Localize for Ids {
            fn message(&self, id: &str, args: &[(&str, Value)]) -> Option<String> {
                Some(match args.first() {
                    Some((_, Value::Int(n))) => format!("{id} {n}"),
                    _ => id.to_owned(),
                })
            }
        }
        let now = UNIX_EPOCH + Duration::from_secs(20_453 * 86_400);
        let ago = |s: u64| changed(now - Duration::from_secs(s), now, &Ids);
        assert_eq!(ago(5), "app-start-modified-now");
        assert_eq!(ago(3_600), "app-start-modified-hours 1");
        assert_eq!(ago(3 * 86_400), "app-start-modified-days 3");
        assert_eq!(ago(20_453 * 86_400), "1970-01-01");
        // A file from the future (a clock that was set back) is not an error.
        assert_eq!(
            changed(now + Duration::from_secs(90), now, &Ids),
            "app-start-modified-now"
        );
    }
}
