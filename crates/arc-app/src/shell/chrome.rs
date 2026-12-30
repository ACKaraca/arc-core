//! The window chrome around the dock: the View menu (which panels are shown, reopening a closed
//! panel, resetting the layout), the toolbar strip, the status bar, and the keyboard routing that
//! sends typing outside a text field to the command line. The decisions are pure functions so
//! tests run them without a window; the drawing is thin.

use std::path::PathBuf;
use std::sync::Arc;

use arc_base::error::Value;
use arc_ui::controls::{self, hairline};
use arc_ui::egui::{self, Ui};
use arc_ui::fonts;
use arc_ui::theme::tokens;
use arc_ui::{
    Axis, Colors, Dock, DockLayout, Icons, Intent, LineAction, Localize, Message, Side, Target,
    resolve,
};

use super::Action;
use super::workspaces::{self, WorkspaceAction, WorkspaceRows};

use crate::application::{Application, TabId};

/// A shell-side action of a toolbar item or of the View menu.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellAction {
    /// Frames the camera on everything drawn.
    ZoomExtents,
    /// Shows a panel that is not in the layout.
    ShowPanel(String),
    /// Hides a panel.
    HidePanel(String),
    /// Moves a panel into a window of its own at `[x, y, width, height]`; a panel that is not in
    /// the layout stays out.
    FloatPanel(String, [f32; 4]),
    /// Shows the main window on the whole screen, or gives it its frame back.
    FullScreen,
    /// Puts the product's default layout back.
    ResetLayout,
    /// Switches, saves or changes a workspace.
    Workspace(WorkspaceAction),
    /// Makes a document tab the active one.
    ActivateTab(TabId),
    /// Closes a document tab, asking about unsaved changes.
    CloseTab(TabId),
    /// Creates a document and carries out the intent on it once it is shown.
    NewWith(Intent),
    /// Pins a file of the recent list (`true`) or lets it go again.
    PinRecent(PathBuf, bool),
    /// Takes a file off the recent list; the file stays.
    ForgetRecent(PathBuf),
}

/// A command of the product on the start screen, beside New and Open: it creates a document and
/// carries out `intent` on it.
#[derive(Debug, Clone, PartialEq)]
pub struct StartItem {
    /// The label's message identifier.
    pub label: String,
    /// The message identifier of what it does.
    pub description: String,
    /// The icon name.
    pub icon: String,
    /// What the new document starts with.
    pub intent: Intent,
}

/// The options of a choice list of the toolbar and the entry shown as current.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChoiceState {
    /// The entries, in the order shown.
    pub options: Vec<String>,
    /// The current entry.
    pub current: Option<String>,
}

/// Reads the state of a toolbar choice list for the active tab.
pub type ChoiceProbe = Arc<dyn Fn(&Application, TabId) -> ChoiceState + Send + Sync>;
/// Turns a picked entry of a choice list into the intent that makes it current.
pub type ChoicePick = Arc<dyn Fn(&str) -> Intent + Send + Sync>;
/// Reads whether a status toggle is on for the active tab; `None` when it does not apply.
pub type TogglePerceive = Arc<dyn Fn(&Application, TabId) -> Option<bool> + Send + Sync>;
/// Turns the wanted state of a status toggle into the intent that sets it, from the state of the
/// application (a toggle may be one bit of a larger setting).
pub type ToggleSet = Arc<dyn Fn(&Application, TabId, bool) -> Option<Intent> + Send + Sync>;

/// An item of the toolbar strip.
#[derive(Clone)]
pub enum ToolItem {
    /// A button that submits `line` to the command line, as if the user typed it and pressed
    /// Enter. `label` is a message identifier; `hint` is another, shown as the tooltip.
    Button {
        /// The label's message identifier.
        label: String,
        /// The tooltip's message identifier.
        hint: Option<String>,
        /// The text submitted.
        line: String,
    },
    /// A button with an icon of the product's or the starter icon set; it submits `line` like
    /// [`ToolItem::Button`]. An unknown icon name, or an icon set that failed to build, shows
    /// the label as text.
    IconButton {
        /// The label's message identifier (also the accessible name).
        label: String,
        /// The tooltip's message identifier.
        hint: Option<String>,
        /// The text submitted.
        line: String,
        /// The icon name.
        icon: String,
        /// How the button is laid out.
        size: ButtonSize,
    },
    /// A list of choices with one current entry, such as the layer list.
    Choice {
        /// The tooltip's message identifier.
        hint: Option<String>,
        /// Reads the options and the current entry.
        probe: ChoiceProbe,
        /// The intent of picking an entry.
        pick: ChoicePick,
    },
    /// A button that frames the camera on the drawing.
    ZoomExtents {
        /// The label's message identifier.
        label: String,
    },
    /// [`ToolItem::ZoomExtents`] drawn like an [`ToolItem::IconButton`]; an unknown icon shows the
    /// label as text.
    ZoomExtentsIcon {
        /// The label's message identifier (also the accessible name).
        label: String,
        /// The tooltip's message identifier.
        hint: Option<String>,
        /// The icon name.
        icon: String,
        /// How the button is laid out.
        size: ButtonSize,
    },
    /// A gap between groups.
    Separator,
    /// Controls the product draws itself. A contextual command tab that holds one becomes
    /// current when it appears, also while contextual tabs are only offered.
    Custom(CustomItem),
}

/// The drawing function of a [`ToolItem::Custom`]: it gets the active tab and returns what the
/// user asked for, carried out like the reply of any other item.
#[derive(Clone)]
pub struct CustomItem {
    /// Draws the controls.
    pub draw: Arc<CustomFn>,
    /// Whether the controls stand for the options strip: it is not drawn while their tab is
    /// current and unfolded, and the tab takes its room.
    pub replaces_options: bool,
}

/// The function of a [`CustomItem`].
pub type CustomFn = dyn Fn(&mut Ui, Option<TabId>) -> Option<ToolReply> + Send + Sync;

impl std::fmt::Debug for ToolItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Custom(_) => f.write_str("Custom"),
            Self::Button { label, line, .. } => write!(f, "Button({label}, {line})"),
            Self::IconButton {
                label, line, icon, ..
            } => {
                write!(f, "IconButton({label}, {line}, {icon})")
            }
            Self::Choice { .. } => f.write_str("Choice"),
            Self::ZoomExtents { label } => write!(f, "ZoomExtents({label})"),
            Self::ZoomExtentsIcon { label, icon, .. } => {
                write!(f, "ZoomExtentsIcon({label}, {icon})")
            }
            Self::Separator => f.write_str("Separator"),
        }
    }
}

/// How an icon button is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    /// The large icon above a centered label (two lines at most).
    Large,
    /// The small icon left of the label; consecutive small buttons stack three to a column.
    Small,
}

/// A labeled set of items of a command tab.
#[derive(Debug, Clone)]
pub struct CommandGroup {
    /// The label's message identifier, shown below the items.
    pub label: String,
    /// The items, left to right.
    pub items: Vec<ToolItem>,
}

/// Decides whether a contextual command tab is shown for a document tab.
#[derive(Clone)]
pub struct ContextProbe(pub Arc<ContextFn>);

/// The function of a [`ContextProbe`].
pub type ContextFn = dyn Fn(&Application, TabId) -> bool + Send + Sync;

impl std::fmt::Debug for ContextProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContextProbe")
    }
}

/// A text of the status bar. With `choices` it is a control that opens them as a list.
#[derive(Clone)]
pub struct StatusItem {
    /// The text.
    pub text: String,
    /// What the control does, as the tooltip.
    pub hint: Option<String>,
    /// Reads the entries of the list when it opens.
    pub choices: Option<Arc<ChoicesFn>>,
}

/// The function that reads the entries of a [`StatusItem`].
pub type ChoicesFn = dyn Fn() -> Vec<StatusChoice> + Send + Sync;

/// An entry of the list a [`StatusItem`] opens.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusChoice {
    /// The label.
    pub label: String,
    /// It is the one in effect.
    pub current: bool,
    /// What choosing it does.
    pub intent: Intent,
}

impl From<String> for StatusItem {
    fn from(text: String) -> Self {
        Self {
            text,
            hint: None,
            choices: None,
        }
    }
}

impl std::fmt::Debug for StatusItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StatusItem({})", self.text)
    }
}

/// Reads status texts of the active tab, drawn right-aligned in the status bar.
#[derive(Clone)]
pub struct StatusProbe(pub Arc<StatusFn>);

/// The function of a [`StatusProbe`].
pub type StatusFn = dyn Fn(&Application, TabId, &dyn Localize) -> Vec<StatusItem> + Send + Sync;

impl std::fmt::Debug for StatusProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StatusProbe")
    }
}

/// One command tab: groups of items. With a `context`, the tab is shown only while the probe
/// is true for the active document tab.
#[derive(Debug, Clone)]
pub struct CommandTab {
    /// The label's message identifier.
    pub label: String,
    /// The groups, left to right.
    pub groups: Vec<CommandGroup>,
    /// Shows the tab only while true; `None` shows it always.
    pub context: Option<ContextProbe>,
}

/// Which command tabs are shown, given for each tab whether it is (always true without a probe).
#[must_use]
pub fn visible_tabs(shown: &[bool]) -> Vec<usize> {
    shown
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.then_some(i))
        .collect()
}

/// What the user chose among the command tabs, and what the frames before showed. Kept per
/// shell window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandTabsState {
    /// The last chosen tab that is not contextual.
    chosen: usize,
    /// The contextual tab that is current, while it is shown.
    contextual: Option<usize>,
    /// The tabs shown in the previous frame.
    previous: Vec<usize>,
    /// The panel is folded away; only the tab row shows.
    pub collapsed: bool,
}

impl CommandTabsState {
    /// Takes the tabs shown this frame (`visible`; `is_contextual` tells the contextual ones): a
    /// contextual tab that just appeared becomes current, and one that went away hands the
    /// current tab back to the tab chosen before.
    pub fn update(&mut self, visible: &[usize], is_contextual: &dyn Fn(usize) -> bool) {
        if let Some(new) = visible
            .iter()
            .rev()
            .find(|i| is_contextual(**i) && !self.previous.contains(i))
        {
            self.contextual = Some(*new);
        }
        if self.contextual.is_some_and(|c| !visible.contains(&c)) {
            self.contextual = None;
        }
        self.previous = visible.to_vec();
    }

    /// The current tab among the shown ones: the contextual one, else the chosen one, else the
    /// first shown.
    #[must_use]
    pub fn current(&self, visible: &[usize]) -> Option<usize> {
        self.contextual
            .filter(|c| visible.contains(c))
            .or_else(|| visible.contains(&self.chosen).then_some(self.chosen))
            .or_else(|| visible.first().copied())
    }

    /// The user picked tab `index`; a pick expands a collapsed panel.
    pub fn select(&mut self, index: usize, contextual: bool) {
        if contextual {
            self.contextual = Some(index);
        } else {
            self.chosen = index;
            self.contextual = None;
        }
        self.collapsed = false;
    }
}

/// Reads what the viewport of a tab draws besides the scene (grid, axes) from the document.
#[derive(Clone)]
pub struct DisplayProbe(pub Arc<DisplayFn>);

/// The function of a [`DisplayProbe`].
pub type DisplayFn = dyn Fn(&Application, TabId) -> arc_ui::ViewportDisplay + Send + Sync;

impl std::fmt::Debug for DisplayProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DisplayProbe")
    }
}

/// What each viewport draws over the scene in model coordinates (labels, markers), read from the
/// document for the active tab. The probe gets the active language tag, so a text it returns is
/// in the language and the number format the user reads. Overlays follow the camera; the shell
/// keeps labels that would cover each other apart (see [`arc_ui::ProductOverlay::Label`]).
#[derive(Clone)]
pub struct OverlayProbe(pub Arc<OverlayFn>);

/// The function of an [`OverlayProbe`].
pub type OverlayFn = dyn Fn(&Application, TabId, &str) -> Vec<arc_ui::ProductOverlay> + Send + Sync;

impl std::fmt::Debug for OverlayProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OverlayProbe")
    }
}

/// The plane the active tab's point input lands on, read from the document and the tab's
/// selection: a click that answers
/// a point prompt, and the model point of a pointer event the product's controller receives, meet
/// this plane (a storey's level plane, for example) instead of the plane through the camera
/// target. `None` from the probe keeps the camera plane.
#[derive(Clone)]
pub struct WorkPlaneProbe(pub Arc<WorkPlaneFn>);

/// The function of a [`WorkPlaneProbe`].
pub type WorkPlaneFn =
    dyn Fn(&Application, TabId, &[arc_base::ObjectId]) -> Option<arc_ui::WorkPlane> + Send + Sync;

impl std::fmt::Debug for WorkPlaneProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkPlaneProbe")
    }
}

/// The view a new tab's viewport starts in, framed on the drawing once its scene is known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InitialView {
    /// The direction from the drawing toward the camera, in model coordinates with z up. A
    /// direction along the z axis looks straight down with y up on the screen.
    pub toward_camera: [f64; 3],
}

/// A toggle button of the status bar: a precision mode the product has a setting for.
#[derive(Clone)]
pub struct StatusToggle {
    /// The label's message identifier.
    pub label: String,
    /// The tooltip's message identifier.
    pub hint: Option<String>,
    /// Reads the state.
    pub state: TogglePerceive,
    /// The intent that sets the state.
    pub set: ToggleSet,
    /// A function key that flips the toggle, when it has one.
    pub key: Option<egui::Key>,
}

impl std::fmt::Debug for StatusToggle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StatusToggle({})", self.label)
    }
}

/// True when the command line should take keyboard focus because the frame's `events` carry
/// typing and no text field has it. Text goes to the command line unless a text field is
/// focused. Enter and Escape go there only when no other widget holds focus (a focused button
/// keeps its Enter); the viewport does not count as such a widget. Keys with Ctrl, Alt or the
/// command key are shortcuts and stay where they are.
#[must_use]
pub fn wants_command_line(
    events: &[egui::Event],
    text_field_focused: bool,
    other_widget_focused: bool,
) -> bool {
    if text_field_focused {
        return false;
    }
    events.iter().any(|event| match event {
        egui::Event::Text(text) => !text.is_empty() && !text.chars().any(char::is_control),
        egui::Event::Key {
            key: egui::Key::Enter | egui::Key::Escape,
            pressed: true,
            modifiers,
            ..
        } => !modifiers.any() && !other_widget_focused,
        _ => false,
    })
}

/// The share of the window a panel gets that the default layout does not place: enough to work in
/// beside a view that stays usable.
const UNPLACED_SHARE: f32 = 0.3;

/// Where a closed panel comes back: with a group-mate that is shown, else beside the shown
/// part of the product's default layout it was next to, else on the right. Returns the target and
/// the share the panel's side of the new split gets, taken from the default layout.
#[must_use]
pub fn reopen_target(
    default: &DockLayout,
    present: &dyn Fn(&str) -> bool,
    panel: &str,
) -> (Target, Option<f32>) {
    match locate(default.root(), panel, present, true) {
        Some((Some(found), share)) => (found, share),
        _ => (Target::Root { side: Side::Right }, Some(UNPLACED_SHARE)),
    }
}

/// What [`locate`] found for a panel in a subtree: the target and the split share, or nothing
/// resolved.
type Located = Option<(Option<Target>, Option<f32>)>;

fn first_present(dock: &Dock, present: &dyn Fn(&str) -> bool) -> Option<String> {
    match dock {
        Dock::Tabs { tabs, .. } => tabs.iter().find(|t| present(t)).cloned(),
        Dock::Split { first, second, .. } => {
            first_present(first, present).or_else(|| first_present(second, present))
        }
    }
}

fn locate(dock: &Dock, panel: &str, present: &dyn Fn(&str) -> bool, at_root: bool) -> Located {
    match dock {
        Dock::Tabs { tabs, .. } => {
            if !tabs.iter().any(|t| t == panel) {
                return None;
            }
            let mate = tabs.iter().find(|t| *t != panel && present(t));
            Some((
                mate.map(|anchor| Target::Tab {
                    anchor: anchor.clone(),
                    index: None,
                }),
                None,
            ))
        }
        Dock::Split {
            axis,
            fraction,
            first,
            second,
        } => {
            let (in_first, child, sibling) = if locate(first, panel, present, false).is_some() {
                (true, first, second)
            } else if locate(second, panel, present, false).is_some() {
                (false, second, first)
            } else {
                return None;
            };
            let inner = locate(child, panel, present, false)?;
            if inner.0.is_some() {
                return Some(inner);
            }
            let Some(anchor) = first_present(sibling, present) else {
                return Some((None, None));
            };
            let side = match (axis, in_first) {
                (Axis::Horizontal, true) => Side::Left,
                (Axis::Horizontal, false) => Side::Right,
                (Axis::Vertical, true) => Side::Top,
                (Axis::Vertical, false) => Side::Bottom,
            };
            let share = if in_first { *fraction } else { 1.0 - *fraction };
            // A split at the root divides the whole main area; deeper ones divide one group.
            let target = if at_root {
                Target::Root { side }
            } else {
                Target::Split { anchor, side }
            };
            Some((Some(target), Some(share)))
        }
    }
}

/// Shows `panel` again: [`reopen_target`] places it and the new split gets the default share.
///
/// # Errors
/// `ui.dock.panel_duplicate` when it is shown already; the dock errors of the result.
pub fn show_panel(
    layout: &mut DockLayout,
    default: &DockLayout,
    panel: &str,
) -> arc_base::Result<()> {
    let present = |p: &str| layout.contains(p);
    let (target, share) = reopen_target(default, &present, panel);
    layout.add(panel, &target)?;
    if let Some(share) = share {
        let mut path = Vec::new();
        if find_group(layout.root(), panel, &mut path) {
            // The new group is one child of the split that now holds it: the path of that split
            // is the group's path without its last step.
            let last = path.pop();
            if let Some(second) = last {
                layout.set_fraction(&path, if second { 1.0 - share } else { share });
            }
        }
    }
    Ok(())
}

/// Finds the group that holds exactly `panel`, recording the steps to it.
fn find_group(dock: &Dock, panel: &str, path: &mut Vec<bool>) -> bool {
    match dock {
        Dock::Tabs { tabs, .. } => tabs.len() == 1 && tabs.first().is_some_and(|t| t == panel),
        Dock::Split { first, second, .. } => {
            path.push(false);
            if find_group(first, panel, path) {
                return true;
            }
            path.pop();
            path.push(true);
            if find_group(second, panel, path) {
                return true;
            }
            path.pop();
            false
        }
    }
}

/// One row of the View menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRow {
    /// The panel identifier.
    pub id: String,
    /// The title.
    pub title: String,
    /// Whether the layout shows it.
    pub shown: bool,
}

/// The View menu's panel rows: every registered panel with its state.
#[must_use]
pub fn panel_rows(layout: &DockLayout, panels: &[(String, String)]) -> Vec<PanelRow> {
    panels
        .iter()
        .map(|(id, title)| PanelRow {
            id: id.clone(),
            title: title.clone(),
            shown: layout.contains(id),
        })
        .collect()
}

const MENU_VIEW: Message = Message {
    message_id: "app-menu-view",
};
const MENU_RESET: Message = Message {
    message_id: "app-menu-view-reset-layout",
};
const MENU_FULL_SCREEN: Message = Message {
    message_id: "app-command-full-screen",
};
const MENU_ZOOM: Message = Message {
    message_id: "app-menu-view-zoom-extents",
};
const TAB_CLOSE: Message = Message {
    message_id: "app-tab-close",
};
const STATUS_CURSOR: Message = Message {
    message_id: "app-status-cursor",
};
const STATUS_NO_CURSOR: Message = Message {
    message_id: "app-status-no-cursor",
};
const STATUS_WORKING: Message = Message {
    message_id: "app-status-working",
};
const RIBBON_FOLD: Message = Message {
    message_id: "app-ribbon-fold",
};
const RIBBON_UNFOLD: Message = Message {
    message_id: "app-ribbon-unfold",
};

/// Draws the View menu into the menu bar `ui`: a check mark per panel (clicking toggles it),
/// zoom to the extents, full screen and the layout reset. Returns what the user chose.
pub fn view_menu(
    ui: &mut Ui,
    rows: &[PanelRow],
    workspaces: &WorkspaceRows,
    localize: &dyn Localize,
) -> Option<ShellAction> {
    let mut chosen = None;
    ui.menu_button(MENU_VIEW.text(localize), |ui| {
        for row in rows {
            let mut shown = row.shown;
            if ui.checkbox(&mut shown, row.title.as_str()).clicked() {
                chosen = Some(if shown {
                    ShellAction::ShowPanel(row.id.clone())
                } else {
                    ShellAction::HidePanel(row.id.clone())
                });
                ui.close();
            }
        }
        ui.separator();
        if ui.button(MENU_ZOOM.text(localize)).clicked() {
            chosen = Some(ShellAction::ZoomExtents);
            ui.close();
        }
        if ui.button(MENU_FULL_SCREEN.text(localize)).clicked() {
            chosen = Some(ShellAction::FullScreen);
            ui.close();
        }
        if ui.button(MENU_RESET.text(localize)).clicked() {
            chosen = Some(ShellAction::ResetLayout);
            ui.close();
        }
        if let Some(action) = workspaces::menu(ui, workspaces, localize) {
            chosen = Some(ShellAction::Workspace(action));
            ui.close();
        }
    });
    chosen
}

/// The intents of the toggles whose key was pressed in `events` (without modifiers), in order.
#[must_use]
pub fn toggle_key_intents(
    toggles: &[StatusToggle],
    views: &[ToggleView],
    events: &[egui::Event],
) -> Vec<Intent> {
    let mut out = Vec::new();
    for event in events {
        let egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if modifiers.any() {
            continue;
        }
        for (toggle, view) in toggles.iter().zip(views) {
            if toggle.key == Some(*key)
                && let Some(flip) = &view.flip
            {
                out.push(flip.clone());
            }
        }
    }
    out
}

/// One document tab of the tab strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabView {
    /// The tab.
    pub id: TabId,
    /// The name shown: the file name, or the shell's name for a document never saved.
    pub title: String,
    /// The document has unsaved changes.
    pub modified: bool,
    /// The tab is the active one.
    pub active: bool,
}

/// What the chrome of a frame shows: the menu bar, the toolbar strip, the document tabs and the
/// status bar.
pub struct ChromeFrame<'a> {
    /// The document tabs, in order.
    pub tabs: &'a [TabView],
    /// The resolved menu bar.
    pub entries: &'a [arc_ui::Entry],
    /// The rows of the View menu.
    pub rows: &'a [PanelRow],
    /// The workspaces of the View menu.
    pub workspaces: &'a WorkspaceRows,
    /// The toolbar items.
    pub tools: &'a [ToolView],
    /// The status toggles.
    pub toggles: &'a [ToggleView],
    /// The cursor text of the status bar.
    pub cursor: &'a str,
    /// The pointer is over a drawing, so `cursor` holds coordinates and no placeholder.
    pub pointing: bool,
    /// The status texts of the product, right-aligned in the status bar.
    pub status_text: &'a [StatusItem],
    /// The running command and its keys, shown in the middle of the status bar.
    pub hint: Option<&'a str>,
    /// Work goes on in the background: the status bar says so.
    pub working: bool,
    /// The command tabs; they replace the flat toolbar strip when present.
    pub commands: Option<&'a CommandBarView>,
    /// The quick access items, drawn in the menu bar row.
    pub quick: &'a [ToolView],
    /// The icons and the colors the command surface draws with.
    pub look: Look<'a>,
    /// The message source.
    pub localize: &'a dyn Localize,
}

/// The frame of a strip of the window chrome: the chrome level with a margin at both ends.
fn strip(ui: &Ui) -> egui::Frame {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.colors.chrome)
        .inner_margin(egui::vec2(t.metrics.margin, 0.0))
}

/// Draws the title row (menus, quick access and document tabs), the command tabs or the toolbar
/// strip, and the status bar around the dock; what the user chose becomes actions.
pub fn show_frame(ui: &mut Ui, frame: &ChromeFrame<'_>, actions: &mut Vec<Action>) {
    let t = tokens(ui);
    let title = strip(ui).inner_margin(egui::vec2(t.metrics.margin, t.metrics.spacing));
    egui::Panel::top("arc-app-menu")
        .frame(title)
        .show_separator_line(false)
        .show(ui, |ui| {
            let (intent, (chosen, quick, tab)) =
                arc_ui::menu::show_menu_bar_with(ui, frame.entries, |ui| {
                    let chosen = view_menu(ui, frame.rows, frame.workspaces, frame.localize);
                    let mut quick = None;
                    if !frame.quick.is_empty() {
                        gap_line(ui);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for view in frame.quick {
                            draw_view(ui, view, &frame.look, true, &mut quick);
                        }
                    }
                    let mut tab = None;
                    if !frame.tabs.is_empty() {
                        gap_line(ui);
                        tab = show_tabs(ui, frame.tabs, frame.localize);
                    }
                    (chosen, quick, tab)
                });
            actions.extend(intent.map(Action::Start));
            actions.extend(chosen.map(Action::Shell));
            actions.extend(tab.map(Action::Shell));
            push_reply(quick, actions);
        });
    if let Some(bar) = frame.commands {
        egui::Panel::top("arc-app-commands")
            .frame(egui::Frame::new().fill(t.colors.surface))
            .show_separator_line(false)
            .show(ui, |ui| {
                push_reply(show_commands(ui, bar, &frame.look, frame.localize), actions);
                bottom_line(ui);
            });
    } else if !frame.tools.is_empty() {
        egui::Panel::top("arc-app-tools")
            .frame(
                egui::Frame::new()
                    .fill(t.colors.surface)
                    .inner_margin(egui::Margin::from(t.metrics.spacing)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                push_reply(show_tools(ui, frame.tools, &frame.look), actions);
            });
    }
    let status = strip(ui);
    egui::Panel::bottom("arc-app-status")
        .frame(status)
        .show_separator_line(false)
        .show(ui, |ui| {
            let line = ui.max_rect().expand2(egui::vec2(t.metrics.margin, 0.0));
            ui.painter()
                .with_clip_rect(line)
                .hline(line.x_range(), line.top(), hairline(&t));
            if let Some(intent) = show_status(ui, frame) {
                actions.push(Action::Line(LineAction::Invoke(intent)));
            }
        });
}

/// A hairline along the bottom of what `ui` drew.
fn bottom_line(ui: &Ui) {
    controls::line_below(ui.painter(), ui.min_rect(), &tokens(ui));
}

/// A short vertical hairline between two sets of items of a strip, with room around it.
fn gap_line(ui: &mut Ui) {
    let t = tokens(ui);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(t.metrics.margin * 2.0, t.metrics.icon),
        egui::Sense::hover(),
    );
    ui.painter()
        .vline(rect.center().x, rect.y_range(), hairline(&t));
}

fn push_reply(reply: Option<ToolReply>, actions: &mut Vec<Action>) {
    match reply {
        Some(ToolReply::Line(line)) => actions.push(Action::Line(LineAction::Submit(line))),
        // Through the line: a product's controller runs it with the parameters given,
        // without prompting for them.
        Some(ToolReply::Intent(intent)) => actions.push(Action::Line(LineAction::Invoke(intent))),
        Some(ToolReply::Shell(action)) => actions.push(Action::Shell(action)),
        None => {}
    }
}

/// The modified mark of a document, shown after its name in the document tabs.
pub const MODIFIED_MARK: &str = " \u{2022}";

/// The label of a tab: the name, then the modified mark.
#[must_use]
pub fn tab_label(tab: &TabView) -> String {
    if tab.modified {
        format!("{}{MODIFIED_MARK}", tab.title)
    } else {
        tab.title.clone()
    }
}

/// Draws one tab per open document: its name with the modified mark (a click activates it) and a
/// close control. The row scrolls sideways when the tabs do not fit. Returns what the user chose.
pub fn show_tabs(ui: &mut Ui, tabs: &[TabView], localize: &dyn Localize) -> Option<ShellAction> {
    let mut chosen = None;
    let close_name = TAB_CLOSE.text(localize);
    // A tab that became the active one is brought into the row.
    let shown = ui.make_persistent_id("arc-app-active-tab");
    let active = tabs.iter().find(|t| t.active).map(|t| t.id);
    let fresh = ui.data(|d| d.get_temp::<Option<TabId>>(shown)) != Some(active);
    ui.data_mut(|d| d.insert_temp(shown, active));
    ui.style_mut().always_scroll_the_only_direction = true;
    egui::ScrollArea::horizontal()
        .id_salt("arc-app-tabs")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for tab in tabs {
                    let (tabr, x) = document_tab(ui, tab, &close_name);
                    if x.clicked() || tabr.middle_clicked() {
                        chosen = Some(ShellAction::CloseTab(tab.id));
                    } else if tabr.clicked() && !tab.active {
                        chosen = Some(ShellAction::ActivateTab(tab.id));
                    }
                    if tab.active && fresh || tabr.gained_focus() || x.gained_focus() {
                        ui.scroll_to_rect(tabr.rect.union(x.rect), None);
                    }
                }
            });
        });
    chosen
}

/// One document tab: the active one is filled like the surfaces below it. Returns the tab and its
/// close control, which shows on the active and on a hovered tab.
fn document_tab(ui: &mut Ui, tab: &TabView, close: &str) -> (egui::Response, egui::Response) {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let color = if tab.active { c.text } else { c.text_muted };
    let label = tab_label(tab);
    let galley = |family: egui::FontFamily| {
        let mut job = egui::text::LayoutJob::default();
        let format =
            |color| egui::TextFormat::simple(egui::FontId::new(m.text_body, family.clone()), color);
        job.append(&tab.title, 0.0, format(color));
        if tab.modified {
            job.append(MODIFIED_MARK, 0.0, format(c.accent));
        }
        job.wrap.max_width = m.row_height * 12.0;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        ui.painter().layout_job(job)
    };
    let (regular, strong) = (
        galley(egui::FontFamily::Proportional),
        galley(fonts::semibold()),
    );
    // As wide in both weights, so activating a tab does not move the others.
    let width = regular.size().x.max(strong.size().x);
    let text = if tab.active { strong } else { regular };
    let (pad, side) = (m.padding_x * 1.25, m.icon + m.spacing);
    let size = egui::vec2(pad + width + m.spacing + side + m.spacing, m.row_height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let split = rect.right() - side - m.spacing;
    let body = ui.interact(
        egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom())),
        ui.scope_id().with(("document-tab", tab.id)),
        egui::Sense::click(),
    );
    let x = ui.interact(
        egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max),
        body.id.with("close"),
        egui::Sense::click(),
    );
    body.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, tab.active, label.as_str())
    });
    x.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{close} {}", tab.title))
    });
    let hot = ui.rect_contains_pointer(rect) || body.has_focus() || x.has_focus();
    let painter = ui.painter();
    if tab.active {
        painter.rect(
            rect,
            m.radius_control,
            c.surface,
            hairline(&t),
            egui::StrokeKind::Inside,
        );
    } else if hot {
        painter.rect_filled(rect, m.radius_control, c.hover);
    }
    let at = egui::pos2(rect.left() + pad, rect.center().y - text.size().y / 2.0);
    painter.galley(at, text, color);
    if tab.active || hot {
        let mark = egui::Rect::from_center_size(
            egui::pos2(split + side / 2.0, rect.center().y),
            egui::Vec2::splat(side),
        );
        if x.hovered() {
            painter.rect_filled(mark, m.radius_control, c.control_hover);
        }
        let color = if x.hovered() { c.text } else { c.text_muted };
        controls::cross(painter, mark, color);
        controls::focus_ring(painter, &x, mark, &t);
    }
    controls::focus_ring(painter, &body, body.rect, &t);
    (body.on_hover_text(label), x)
}

/// What the toolbar strip does after a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolReply {
    /// Submit this text to the command line.
    Line(String),
    /// Carry out this intent.
    Intent(Intent),
    /// A shell action.
    Shell(ShellAction),
}

/// A toolbar item with its state read for this frame.
pub enum ToolView {
    /// A button.
    Button {
        /// The label.
        label: String,
        /// The tooltip.
        hint: Option<String>,
        /// The text it submits.
        line: String,
    },
    /// An icon button.
    Icon {
        /// The label.
        label: String,
        /// The tooltip.
        hint: Option<String>,
        /// The text it submits.
        line: String,
        /// The icon name.
        icon: String,
        /// The layout.
        size: ButtonSize,
        /// The command it starts is running.
        active: bool,
    },
    /// A choice list.
    Choice {
        /// The tooltip.
        hint: Option<String>,
        /// The options and the current one.
        state: ChoiceState,
        /// Picking an entry.
        pick: ChoicePick,
    },
    /// Zoom to the extents.
    Zoom {
        /// The label.
        label: String,
    },
    /// Zoom to the extents, drawn as an icon button.
    ZoomIcon {
        /// The label.
        label: String,
        /// The tooltip.
        hint: Option<String>,
        /// The icon name.
        icon: String,
        /// The layout.
        size: ButtonSize,
    },
    /// A gap.
    Separator,
    /// Controls the product draws itself.
    Custom {
        /// The drawing function.
        item: CustomItem,
        /// The active tab.
        tab: Option<TabId>,
    },
}

/// Reads the toolbar items for the active tab and localizes their labels; the button whose line is
/// the `running` command is active.
#[must_use]
pub fn tool_views(
    items: &[ToolItem],
    app: &Application,
    tab: Option<TabId>,
    running: Option<&str>,
    localize: &dyn Localize,
) -> Vec<ToolView> {
    let text = |id: &str| resolve(localize, id, &[]);
    items
        .iter()
        .map(|item| match item {
            ToolItem::Button { label, hint, line } => ToolView::Button {
                label: text(label),
                hint: hint.as_deref().map(text),
                line: line.clone(),
            },
            ToolItem::IconButton {
                label,
                hint,
                line,
                icon,
                size,
            } => ToolView::Icon {
                label: text(label),
                hint: hint.as_deref().map(text),
                line: line.clone(),
                icon: icon.clone(),
                size: *size,
                active: running == Some(line.as_str()),
            },
            ToolItem::Choice { hint, probe, pick } => ToolView::Choice {
                hint: hint.as_deref().map(text),
                state: tab.map(|t| probe(app, t)).unwrap_or_default(),
                pick: Arc::clone(pick),
            },
            ToolItem::ZoomExtents { label } => ToolView::Zoom { label: text(label) },
            ToolItem::ZoomExtentsIcon {
                label,
                hint,
                icon,
                size,
            } => ToolView::ZoomIcon {
                label: text(label),
                hint: hint.as_deref().map(text),
                icon: icon.clone(),
                size: *size,
            },
            ToolItem::Separator => ToolView::Separator,
            ToolItem::Custom(item) => ToolView::Custom {
                item: item.clone(),
                tab,
            },
        })
        .collect()
}

/// What the command surface draws with: the uploaded icons (`None` shows labels as text) and
/// the theme's colors.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    /// The icon atlas, when it built.
    pub icons: Option<&'a Icons>,
    /// The theme colors.
    pub colors: &'a Colors,
}

/// The most small buttons in one column.
const STACK: usize = 3;

/// The sizes of the command surface, from the tokens at the current density and scale.
#[derive(Clone, Copy)]
struct Sizes {
    /// The smallest width of a large button.
    large: f32,
    /// The height of the items of a group: three small buttons, or a large one with two lines.
    row: f32,
    /// The height of one small button in a column of three.
    small: f32,
    /// The height of a group's label.
    label: f32,
    /// The padding of a button and the room beside a group's separator.
    pad: f32,
}

impl Sizes {
    fn of(ui: &Ui) -> Self {
        let m = tokens(ui).metrics;
        let line = ui.text_style_height(&egui::TextStyle::Button);
        let large = m.spacing * 2.0 + m.icon_large + 2.0 * line;
        let row = large.max(m.row_height * 3.0).ceil();
        Self {
            large: m.icon_large * 1.75,
            row,
            small: row / 3.0,
            label: ui.text_style_height(&egui::TextStyle::Small) + m.spacing,
            pad: m.padding_x * 0.75,
        }
    }

    /// The height of a group: its items and its label.
    fn group(&self) -> f32 {
        self.row + self.label
    }
}

/// How an icon button is drawn: [`ButtonSize`] or icon-only for the quick access row.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Large,
    /// At least this wide, so the buttons of a column are equally wide.
    Small(f32),
    Quick,
}

/// The width a small button needs for `label`.
fn small_width(ui: &Ui, label: &str) -> f32 {
    let (s, m) = (Sizes::of(ui), tokens(ui).metrics);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER);
    s.pad * 2.0 + m.icon + m.spacing * 1.5 + text.size().x
}

/// The width a large button needs for `label`: its longest word, so wrapping splits no word, and
/// at least the standard width.
fn large_width(ui: &Ui, label: &str) -> f32 {
    let s = Sizes::of(ui);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = label
        .split_whitespace()
        .map(|word| {
            ui.painter()
                .layout_no_wrap(word.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0_f32, f32::max);
    s.large.max(widest + s.pad * 2.0)
}

/// Paints a large button's content: the icon above the label, or the label alone without an icon.
fn paint_large(ui: &Ui, rect: egui::Rect, image: Option<egui::Image<'_>>, label: &str) {
    let t = tokens(ui);
    let (s, m) = (Sizes::of(ui), &t.metrics);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job =
        egui::text::LayoutJob::simple(label.to_owned(), font, t.colors.text, rect.width() - s.pad);
    job.halign = egui::Align::Center;
    let top = image.map(|image| {
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + m.spacing + m.icon_large / 2.0),
            egui::Vec2::splat(m.icon_large),
        );
        image.paint_at(ui, icon);
        icon.bottom() + m.spacing * 0.5
    });
    job.wrap.max_rows = if top.is_some() { 2 } else { 3 };
    let galley = ui.painter().layout_job(job);
    let top = top.unwrap_or(rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .galley(egui::pos2(rect.center().x, top), galley, t.colors.text);
}

/// Draws one icon button: hover, pressed and active states, the icon (or the label as text when
/// there is no such icon), the label as accessible name and the tooltip.
fn icon_button(
    ui: &mut Ui,
    look: &Look<'_>,
    label: &str,
    hint: Option<&str>,
    icon: &str,
    form: Form,
    active: bool,
) -> egui::Response {
    let t = tokens(ui);
    let (c, m, s) = (&t.colors, &t.metrics, Sizes::of(ui));
    let edge = if form == Form::Large {
        m.icon_large
    } else {
        m.icon
    };
    let tint = if active { c.accent } else { c.text };
    let image = look
        .icons
        .and_then(|icons| icons.image(icon, egui::Vec2::splat(edge), tint));
    let size = match (form, &image) {
        (Form::Large, _) => egui::vec2(large_width(ui, label), s.row),
        (Form::Quick, Some(_)) => egui::Vec2::splat(m.row_height),
        (Form::Quick, None) => egui::vec2(small_width(ui, label), m.row_height),
        (Form::Small(least), _) => egui::vec2(small_width(ui, label).max(least), s.small),
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        if active {
            egui::WidgetInfo::selected(egui::Role::Button, true, true, label)
        } else {
            egui::WidgetInfo::labeled(egui::Role::Button, true, label)
        }
    });
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.is_pointer_button_down_on() {
            Some(c.control_active)
        } else if active {
            Some(c.accent_subtle)
        } else if response.hovered() {
            Some(c.hover)
        } else {
            None
        };
        if let Some(fill) = fill {
            painter.rect_filled(rect, m.radius_control, fill);
        }
        if active {
            let mark = egui::Rect::from_min_max(
                egui::pos2(rect.left() + s.pad, rect.bottom() - m.indicator),
                egui::pos2(rect.right() - s.pad, rect.bottom()),
            );
            painter.rect_filled(mark, 0.0, c.accent);
        }
        controls::focus_ring(painter, &response, rect, &t);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        match (form, image) {
            (Form::Large, image) => paint_large(ui, rect, image, label),
            (Form::Quick, Some(image)) => image.paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(edge)),
            ),
            (_, image) => {
                let mut x = rect.left() + s.pad;
                if let Some(image) = image {
                    let at = egui::pos2(x + edge / 2.0, rect.center().y);
                    image.paint_at(
                        ui,
                        egui::Rect::from_center_size(at, egui::Vec2::splat(edge)),
                    );
                    x += edge + m.spacing * 1.5;
                }
                ui.painter().text(
                    egui::pos2(x, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    egui::TextStyle::Button.resolve(ui.style()),
                    c.text,
                );
            }
        }
    }
    let tip = match (form, hint) {
        (_, Some(hint)) => Some(hint.to_owned()),
        (Form::Quick, None) => Some(String::new()),
        (_, None) => None,
    };
    match tip {
        Some(hint) => response.on_hover_ui(|ui| {
            ui.label(fonts::title(label));
            if !hint.is_empty() {
                ui.label(egui::RichText::new(hint).color(c.text_muted));
            }
        }),
        None => response,
    }
}

fn form_of(quick: bool, size: ButtonSize, width: f32) -> Form {
    match (quick, size) {
        (true, _) => Form::Quick,
        (false, ButtonSize::Large) => Form::Large,
        (false, ButtonSize::Small) => Form::Small(width),
    }
}

/// Draws one toolbar item; a click becomes the reply. `quick` draws icon buttons icon-only.
fn draw_view(
    ui: &mut Ui,
    view: &ToolView,
    look: &Look<'_>,
    quick: bool,
    reply: &mut Option<ToolReply>,
) {
    draw_wide(ui, view, look, quick, 0.0, reply);
}

/// [`draw_view`] with a small icon button at least `width` wide.
fn draw_wide(
    ui: &mut Ui,
    view: &ToolView,
    look: &Look<'_>,
    quick: bool,
    width: f32,
    reply: &mut Option<ToolReply>,
) {
    match view {
        ToolView::Button { label, hint, line } => {
            let mut response = ui.button(label.as_str());
            if let Some(hint) = hint {
                response = response.on_hover_text(hint.as_str());
            }
            if response.clicked() {
                *reply = Some(ToolReply::Line(line.clone()));
            }
        }
        ToolView::Icon {
            label,
            hint,
            line,
            icon,
            size,
            active,
        } => {
            let form = form_of(quick, *size, width);
            let hint = hint.as_deref();
            if icon_button(ui, look, label, hint, icon, form, *active).clicked() {
                *reply = Some(ToolReply::Line(line.clone()));
            }
        }
        ToolView::Zoom { label } => {
            if ui.button(label.as_str()).clicked() {
                *reply = Some(ToolReply::Shell(ShellAction::ZoomExtents));
            }
        }
        ToolView::ZoomIcon {
            label,
            hint,
            icon,
            size,
        } => {
            let form = form_of(quick, *size, width);
            if icon_button(ui, look, label, hint.as_deref(), icon, form, false).clicked() {
                *reply = Some(ToolReply::Shell(ShellAction::ZoomExtents));
            }
        }
        ToolView::Choice { hint, state, pick } => {
            let current = state.current.clone().unwrap_or_default();
            // Without choices the list is there but inactive.
            let combo = ui
                .add_enabled_ui(!state.options.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt("arc-toolbar-choice")
                        .icon(controls::combo_mark)
                        .selected_text(current.as_str())
                        .show_ui(ui, |ui| {
                            for option in &state.options {
                                let selected = state.current.as_deref() == Some(option.as_str());
                                let entry = ui.selectable_label(selected, option.as_str());
                                if entry.clicked() && !selected {
                                    *reply = Some(ToolReply::Intent(pick(option)));
                                }
                            }
                        })
                })
                .inner;
            if let Some(hint) = hint {
                combo.response.on_hover_text(hint.as_str());
            }
        }
        ToolView::Separator => {
            ui.separator();
        }
        ToolView::Custom { item, tab } => {
            if let Some(asked) = (item.draw)(ui, *tab) {
                *reply = Some(asked);
            }
        }
    }
}

/// Draws the flat toolbar strip and returns what the user clicked.
pub fn show_tools(ui: &mut Ui, views: &[ToolView], look: &Look<'_>) -> Option<ToolReply> {
    let mut reply = None;
    ui.horizontal_wrapped(|ui| {
        for view in views {
            draw_view(ui, view, look, false, &mut reply);
        }
    });
    reply
}

/// One tab of the command tab row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabHead {
    /// The tab's index in the configuration.
    pub index: usize,
    /// The label.
    pub label: String,
    /// The tab is contextual.
    pub contextual: bool,
}

/// A group of the current command tab with its items read.
pub struct GroupView {
    /// The label.
    pub label: String,
    /// The items.
    pub items: Vec<ToolView>,
}

/// The command tabs of a frame: the shown tabs and the groups of the current one.
pub struct CommandBarView {
    /// Whether the current tab stands for the options strip.
    pub replaces_options: bool,
    /// Where the per-window state is kept.
    pub state_id: egui::Id,
    /// The shown tabs, in order.
    pub heads: Vec<TabHead>,
    /// The configuration index of the current tab.
    pub current: usize,
    /// The panel is folded away.
    pub collapsed: bool,
    /// The groups of the current tab.
    pub groups: Vec<GroupView>,
}

/// Whether the flat toolbar strip is drawn: command tabs replace it in the main window, also while
/// every tab is contextual and none is shown (the panel is then empty, not the toolbar).
#[must_use]
pub fn flat_toolbar_shown(tabs_configured: bool, main: bool) -> bool {
    !(tabs_configured && main)
}

/// Reads the command tabs for the active tab: which are shown (probes), which is current (the
/// per-window state kept in `ctx` under `state_id`) and the items of the current one. `None`
/// when no tab is shown.
#[must_use]
#[allow(clippy::too_many_arguments, reason = "the parts of one frame's ribbon")]
pub fn command_bar(
    ctx: &egui::Context,
    state_id: egui::Id,
    tabs: &[CommandTab],
    offer_contextual: bool,
    app: &Application,
    active: Option<TabId>,
    running: Option<&str>,
    localize: &dyn Localize,
) -> Option<CommandBarView> {
    let shown: Vec<bool> = tabs
        .iter()
        .map(|t| match &t.context {
            None => true,
            Some(probe) => active.is_some_and(|tab| (probe.0)(app, tab)),
        })
        .collect();
    let visible = visible_tabs(&shown);
    let mut state: CommandTabsState = ctx.data_mut(|d| d.get_temp(state_id)).unwrap_or_default();
    // An offered tab is not one that takes over when it appears.
    state.update(&visible, &|i| {
        tabs.get(i)
            .is_some_and(|t| t.context.is_some() && (!offer_contextual || draws_itself(t)))
    });
    let current = state.current(&visible)?;
    let collapsed = state.collapsed;
    ctx.data_mut(|d| d.insert_temp(state_id, state));
    let heads = visible
        .iter()
        .filter_map(|&i| {
            let tab = tabs.get(i)?;
            Some(TabHead {
                index: i,
                label: resolve(localize, &tab.label, &[]),
                contextual: tab.context.is_some(),
            })
        })
        .collect();
    let groups = tabs.get(current).map_or_else(Vec::new, |tab| {
        tab.groups
            .iter()
            .map(|g| GroupView {
                label: resolve(localize, &g.label, &[]),
                items: tool_views(&g.items, app, active, running, localize),
            })
            .collect()
    });
    let replaces_options = !collapsed && tabs.get(current).is_some_and(replaces_options);
    Some(CommandBarView {
        replaces_options,
        state_id,
        heads,
        current,
        collapsed,
        groups,
    })
}

/// Whether the tab holds controls the product draws itself.
fn draws_itself(tab: &CommandTab) -> bool {
    tab.groups
        .iter()
        .flat_map(|g| &g.items)
        .any(|i| matches!(i, ToolItem::Custom(_)))
}

/// Whether the tab holds controls that stand for the options strip.
fn replaces_options(tab: &CommandTab) -> bool {
    tab.groups
        .iter()
        .flat_map(|g| &g.items)
        .any(|i| matches!(i, ToolItem::Custom(c) if c.replaces_options))
}

fn edit_state(ctx: &egui::Context, id: egui::Id, edit: impl FnOnce(&mut CommandTabsState)) {
    let mut state: CommandTabsState = ctx.data_mut(|d| d.get_temp(id)).unwrap_or_default();
    edit(&mut state);
    ctx.data_mut(|d| d.insert_temp(id, state));
    ctx.request_repaint();
}

/// Draws the command tab row and, unless collapsed, the panel with the groups of the current
/// tab. Returns what the user clicked.
pub fn show_commands(
    ui: &mut Ui,
    bar: &CommandBarView,
    look: &Look<'_>,
    localize: &dyn Localize,
) -> Option<ToolReply> {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let mut reply = None;
    // Ctrl+F1 folds and unfolds the panel from anywhere.
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F1)) {
        edit_state(ui.ctx(), bar.state_id, |s| s.collapsed = !s.collapsed);
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let heads = strip(ui).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 0.0;
            for head in &bar.heads {
                command_tab(ui, bar, head);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                fold_button(ui, bar, look, localize);
            });
        });
    });
    controls::line_below(ui.painter(), heads.response.rect, &t);
    if bar.collapsed {
        return reply;
    }
    egui::Frame::new()
        .fill(c.surface)
        .inner_margin(egui::Margin::from(m.spacing))
        .show(ui, |ui| show_ribbon(ui, bar, look, &mut reply));
    reply
}

/// One tab of the command tab row, with the accent line under the current one.
fn command_tab(ui: &mut Ui, bar: &CommandBarView, head: &TabHead) {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let current = head.index == bar.current;
    let color = match (head.contextual, current) {
        (true, _) => c.accent,
        (false, true) => c.text,
        (false, false) => c.text_muted,
    };
    let galley = |family: egui::FontFamily| {
        ui.painter().layout_no_wrap(
            head.label.clone(),
            egui::FontId::new(m.text_body, family),
            color,
        )
    };
    let (regular, strong) = (
        galley(egui::FontFamily::Proportional),
        galley(fonts::semibold()),
    );
    let width = regular.size().x.max(strong.size().x);
    let pad = m.padding_x * 1.5;
    let size = egui::vec2(width + 2.0 * pad, m.tab_height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Tab, true, current, head.label.as_str())
    });
    let painter = ui.painter();
    if response.hovered() && !current {
        let fill = rect.shrink2(egui::vec2(0.0, m.spacing * 0.5));
        painter.rect_filled(fill, m.radius_control, c.hover);
    }
    let text = if current { strong } else { regular };
    let at = rect.center() - text.size() / 2.0;
    painter.galley(at, text, color);
    if current && !bar.collapsed {
        controls::tab_indicator(painter, rect.shrink2(egui::vec2(pad, 0.0)), &t);
    }
    controls::focus_ring(painter, &response, rect, &t);
    // A double click, or Enter or Space on the focused current tab, folds the panel.
    let key = current
        && response.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
    if (response.double_clicked() && current) || key {
        edit_state(ui.ctx(), bar.state_id, |s| s.collapsed = !s.collapsed);
    } else if response.clicked() && (!current || bar.collapsed) {
        edit_state(ui.ctx(), bar.state_id, |s| {
            s.select(head.index, head.contextual)
        });
    }
}

/// The button at the end of the command tab row that folds the panel away or opens it.
fn fold_button(ui: &mut Ui, bar: &CommandBarView, look: &Look<'_>, localize: &dyn Localize) {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let message = if bar.collapsed {
        RIBBON_UNFOLD
    } else {
        RIBBON_FOLD
    };
    let name = message.text(localize);
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(m.row_height), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.as_str()));
    if response.hovered() {
        ui.painter().rect_filled(rect, m.radius_control, c.hover);
    }
    let mark = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(m.icon));
    let icon = if bar.collapsed {
        "chevron-down"
    } else {
        "chevron-up"
    };
    match look
        .icons
        .and_then(|i| i.image(icon, mark.size(), c.text_muted))
    {
        Some(image) => image.paint_at(ui, mark),
        None => controls::chevron(ui.painter(), mark, bar.collapsed, false, c.text_muted),
    }
    controls::focus_ring(ui.painter(), &response, rect, &t);
    if response.on_hover_text(name).clicked() {
        edit_state(ui.ctx(), bar.state_id, |s| s.collapsed = !s.collapsed);
    }
}

/// The width of an arrow beside groups that overflow.
fn arrow_width(ui: &Ui) -> f32 {
    tokens(ui).metrics.icon * 1.25
}

/// The arrow at one end of an overflowing command panel, which scrolls the groups that way.
/// Returns whether it was clicked.
fn ribbon_arrow(ui: &mut Ui, look: &Look<'_>, right: bool) -> bool {
    let t = tokens(ui);
    let size = egui::vec2(arrow_width(ui), Sizes::of(ui).group());
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    // The sign is its own name: it reads the same in every language.
    let sign = if right { "\u{203a}" } else { "\u{2039}" };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, sign));
    let (c, m) = (&t.colors, &t.metrics);
    let hot = response.hovered();
    if hot {
        ui.painter().rect_filled(rect, m.radius_control, c.hover);
    }
    // The line tells a tool that is cut off from the arrow beside it.
    let edge = if right { rect.left() } else { rect.right() };
    ui.painter().vline(edge, rect.y_range(), hairline(&t));
    let mark = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(m.icon));
    let color = if hot { c.text } else { c.text_muted };
    let name = if right {
        "chevron-right"
    } else {
        "chevron-left"
    };
    match look.icons.and_then(|i| i.image(name, mark.size(), color)) {
        Some(image) => image.paint_at(ui, mark),
        None => controls::chevron(ui.painter(), mark, false, !right, color),
    }
    controls::focus_ring(ui.painter(), &response, rect, &t);
    response.clicked()
}

/// The groups of the current command tab in a horizontal scroll area. An arrow stands at each end
/// beyond which there are more.
fn show_ribbon(ui: &mut Ui, bar: &CommandBarView, look: &Look<'_>, reply: &mut Option<ToolReply>) {
    ui.scope(|ui| {
        // The vertical wheel over the bar scrolls it sideways; the setting is local to this scope,
        // so the viewport and vertical scroll areas keep their wheel.
        ui.style_mut().always_scroll_the_only_direction = true;
        // Each tab keeps its own place: the offset of one says nothing about another.
        let place = bar.state_id.with(("overflow", bar.current));
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let arrow = arrow_width(ui);
            let step = (ui.available_width() * 0.6).max(arrow);
            // The offset and the width of the groups in the last frame.
            let [offset, content]: [f32; 2] = ui.data(|d| d.get_temp(place)).unwrap_or_default();
            let mut moved = None;
            let before = offset > 0.5;
            if before && ribbon_arrow(ui, look, false) {
                moved = Some((offset - step).max(0.0));
            }
            let room = ui.available_width();
            let after = content - offset > room + 0.5;
            let mut area = egui::ScrollArea::horizontal()
                .id_salt(("arc-command-panel", bar.current))
                .max_width(if after { room - arrow } else { room })
                // The arrows show that there is more; a bar would lie on the lowest tools and take
                // their clicks.
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true]);
            if let Some(to) = ui.data_mut(|d| d.remove_temp::<f32>(place.with("go"))) {
                area = area.horizontal_scroll_offset(to);
            }
            let shown = area.show(ui, |ui| {
                ui.horizontal(|ui| {
                    // The same height for every tab: a group is a row and its label. A tab that
                    // stands for the options strip takes its room too, so the drawing under it
                    // does not move.
                    let strip = if bar.replaces_options {
                        let m = tokens(ui).metrics;
                        m.row_height + m.spacing * 2.0
                    } else {
                        0.0
                    };
                    ui.set_min_height(Sizes::of(ui).group() + strip);
                    for (n, group) in bar.groups.iter().enumerate() {
                        if n > 0 {
                            group_line(ui);
                        }
                        show_group(ui, group, look, reply);
                    }
                });
            });
            let width = shown.content_size.x;
            let at = shown.state.clamped_offset().x;
            if after && ribbon_arrow(ui, look, true) {
                moved = Some(at + step);
            }
            let changed = (at > 0.5) != before || (width - at > room + 0.5) != after;
            ui.data_mut(|d| {
                d.insert_temp(place, [at, width]);
                if let Some(to) = moved {
                    d.insert_temp(place.with("go"), to);
                }
            });
            if changed || moved.is_some() {
                ui.ctx().request_repaint();
            }
        });
    });
}

/// The hairline between two groups, with the same room on both sides.
fn group_line(ui: &mut Ui) {
    let (t, s) = (tokens(ui), Sizes::of(ui));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(s.pad, s.group()), egui::Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), hairline(&t));
}

/// One group: the items (consecutive small buttons in columns of three), then the label.
fn show_group(ui: &mut Ui, group: &GroupView, look: &Look<'_>, reply: &mut Option<ToolReply>) {
    // The label of a small icon button; such items stack.
    let small = |v: &ToolView| match v {
        ToolView::Icon {
            size: ButtonSize::Small,
            label,
            ..
        }
        | ToolView::ZoomIcon {
            size: ButtonSize::Small,
            label,
            ..
        } => Some(label.clone()),
        _ => None,
    };
    let s = Sizes::of(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let row = ui.horizontal(|ui| {
            ui.set_min_height(s.row);
            let mut items = group.items.as_slice();
            while let Some((item, rest)) = items.split_first() {
                let stack: Vec<String> = items.iter().take(STACK).map_while(small).collect();
                if stack.is_empty() {
                    draw_view(ui, item, look, false, reply);
                    items = rest;
                    continue;
                }
                let (column, rest) = items.split_at(stack.len());
                items = rest;
                let width = stack
                    .iter()
                    .map(|label| small_width(ui, label))
                    .fold(0.0, f32::max);
                ui.vertical(|ui| {
                    for item in column {
                        draw_wide(ui, item, look, false, width, reply);
                    }
                });
            }
        });
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(row.response.rect.width(), s.label),
            egui::Sense::hover(),
        );
        ui.painter().text(
            egui::pos2(rect.center().x, rect.bottom()),
            egui::Align2::CENTER_BOTTOM,
            &group.label,
            egui::TextStyle::Small.resolve(ui.style()),
            tokens(ui).colors.text_muted,
        );
    });
}

/// A status toggle with its state read for this frame.
pub struct ToggleView {
    /// The label.
    pub label: String,
    /// The tooltip.
    pub hint: Option<String>,
    /// The state; `None` shows the toggle disabled.
    pub on: Option<bool>,
    /// The intent that flips the state.
    pub flip: Option<Intent>,
}

/// Reads the status toggles for the active tab.
#[must_use]
pub fn toggle_views(
    toggles: &[StatusToggle],
    app: &Application,
    tab: Option<TabId>,
    localize: &dyn Localize,
) -> Vec<ToggleView> {
    toggles
        .iter()
        .map(|t| {
            let on = tab.and_then(|tab| (t.state)(app, tab));
            ToggleView {
                label: resolve(localize, &t.label, &[]),
                hint: t.hint.as_deref().map(|h| resolve(localize, h, &[])),
                on,
                flip: tab.zip(on).and_then(|(tab, on)| (t.set)(app, tab, !on)),
            }
        })
        .collect()
}

/// The cursor text of the status bar: the drawing coordinates, or a placeholder.
#[must_use]
pub fn cursor_text(cursor: Option<[f64; 2]>, digits: usize, localize: &dyn Localize) -> String {
    match cursor {
        Some([x, y]) => resolve(
            localize,
            STATUS_CURSOR.message_id,
            &[
                ("x", Value::Text(format!("{x:.digits$}"))),
                ("y", Value::Text(format!("{y:.digits$}"))),
            ],
        ),
        None => STATUS_NO_CURSOR.text(localize),
    }
}

/// Draws the status bar content: the cursor coordinates, the toggles, what the running command
/// asks for, and the product's status texts at the end. Returns the intent of a toggled mode.
pub fn show_status(ui: &mut Ui, frame: &ChromeFrame<'_>) -> Option<Intent> {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let mut intent = None;
    ui.horizontal(|ui| {
        ui.set_min_height(m.row_height + m.stroke);
        ui.spacing_mut().item_spacing.x = m.spacing;
        // Wide enough for site coordinates, so the toggles do not move with their length.
        // Without a document there is no drawing to point into or to snap in.
        let toggles = if frame.tabs.is_empty() {
            &[]
        } else {
            frame.toggles
        };
        if !frame.tabs.is_empty() {
            let digit = ui.text_style_height(&egui::TextStyle::Monospace) * 0.5;
            let text = egui::RichText::new(frame.cursor).monospace();
            let color = if frame.pointing {
                c.text
            } else {
                c.text_disabled
            };
            let used = ui.label(text.color(color)).rect.width();
            ui.add_space((digit * 24.0 - used).max(0.0));
            gap_line(ui);
        }
        for toggle in toggles {
            if status_toggle(ui, toggle).clicked() {
                intent = toggle.flip.clone();
            }
        }
        // Right to left: the last text is added first, so they read in order.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (n, item) in frame.status_text.iter().enumerate().rev() {
                if let Some(chosen) = status_item(ui, item, n, &frame.look) {
                    intent = Some(chosen);
                }
                if n > 0 {
                    gap_line(ui);
                }
            }
            if frame.working {
                if !frame.status_text.is_empty() {
                    gap_line(ui);
                }
                let text = egui::RichText::new(STATUS_WORKING.text(frame.localize)).small();
                ui.label(text.color(c.text_muted));
                ui.add(egui::Spinner::new().size(m.icon * 0.75).color(c.accent));
            }
            if let Some(hint) = frame.hint {
                gap_line(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    gap_line(ui);
                    let text = egui::RichText::new(hint).small().color(c.text_muted);
                    ui.add(egui::Label::new(text).truncate());
                });
            }
        });
    });
    intent
}

/// One text of the status bar; one with choices opens them as a menu. Returns the intent of a
/// chosen entry.
fn status_item(ui: &mut Ui, item: &StatusItem, at: usize, look: &Look<'_>) -> Option<Intent> {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let text = egui::RichText::new(&item.text).small();
    let Some(choices) = &item.choices else {
        let label = ui.label(text);
        if let Some(hint) = &item.hint {
            label.on_hover_text(hint.as_str());
        }
        return None;
    };
    let mut chosen = None;
    let shown = ui
        .push_id(("arc-app-status-item", at), |ui| {
            let mark = look.icons.and_then(|i| {
                i.image("chevron-up", egui::Vec2::splat(m.icon * 0.75), c.text_muted)
            });
            let button = match mark {
                Some(mark) => egui::Button::new((text, mark)),
                None => egui::Button::new(text),
            };
            let button = button
                .frame_when_inactive(false)
                .min_size(egui::vec2(0.0, m.row_height - m.spacing));
            let response = ui.add(button);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, item.text.as_str())
            });
            egui::Popup::menu(&response).show(|ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for choice in choices() {
                        let entry = egui::Button::selectable(choice.current, &choice.label);
                        if ui.add(entry).clicked() {
                            if !choice.current {
                                chosen = Some(choice.intent);
                            }
                            ui.close();
                        }
                    }
                });
            });
            response
        })
        .inner;
    if let Some(hint) = &item.hint {
        shown.on_hover_text(hint.as_str());
    }
    chosen
}

/// One toggle of the status bar: a lamp that is filled while the mode is on, and its name.
fn status_toggle(ui: &mut Ui, toggle: &ToggleView) -> egui::Response {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let (on, enabled) = (toggle.on.unwrap_or(false), toggle.on.is_some());
    let color = match (enabled, on) {
        (false, _) => c.text_disabled,
        (true, true) => c.text,
        (true, false) => c.text_muted,
    };
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(toggle.label.clone(), font, color);
    let lamp = m.icon * 0.25;
    let size = egui::vec2(
        m.padding_x * 2.0 + lamp * 2.0 + m.spacing + text.size().x,
        m.row_height - m.spacing,
    );
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, enabled, on, toggle.label.as_str())
    });
    let painter = ui.painter();
    if enabled && response.is_pointer_button_down_on() {
        painter.rect_filled(rect, m.radius_control, c.control_active);
    } else if on {
        painter.rect_filled(rect, m.radius_control, c.accent_subtle);
    } else if enabled && response.hovered() {
        painter.rect_filled(rect, m.radius_control, c.hover);
    }
    let center = egui::pos2(rect.left() + m.padding_x + lamp, rect.center().y);
    if on {
        painter.circle_filled(center, lamp * 0.75, c.accent);
    } else {
        painter.circle_stroke(center, lamp * 0.75, egui::Stroke::new(m.stroke, color));
    }
    let at = egui::pos2(
        center.x + lamp + m.spacing,
        rect.center().y - text.size().y / 2.0,
    );
    painter.galley(at, text, color);
    controls::focus_ring(painter, &response, rect, &t);
    match &toggle.hint {
        Some(hint) => response.on_hover_text(hint.as_str()),
        None => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Messages are their identifiers.
    struct Names;

    impl Localize for Names {
        fn message(&self, _: &str, _: &[(&str, Value)]) -> Option<String> {
            None
        }
    }

    /// Default sizes: the tab row, a group and an arrow of the command surface.
    const TAB_H: f32 = 28.0;
    const GROUP_H: f32 = 90.0;
    const ARROW_W: f32 = 20.0;
    const LARGE_W: f32 = 56.0;

    fn ribbon_bar() -> CommandBarView {
        CommandBarView {
            replaces_options: false,
            state_id: egui::Id::unique("ribbon-test"),
            heads: vec![TabHead {
                index: 0,
                label: "Home".to_owned(),
                contextual: false,
            }],
            current: 0,
            collapsed: false,
            groups: vec![GroupView {
                label: "Tools".to_owned(),
                items: (0..30)
                    .map(|n| ToolView::Button {
                        label: format!("Tool {n}"),
                        hint: None,
                        line: format!("tool.{n}"),
                    })
                    .collect(),
            }],
        }
    }

    /// The left edge of the last tool of the ribbon after the frames with `events` each.
    fn last_tool_x(ctx: &egui::Context, frames: Vec<Vec<egui::Event>>) -> f64 {
        last_tool(ctx, 400.0, frames)[0]
    }

    /// The left and top edge of the last tool on a screen of `width` after `frames`.
    fn last_tool(ctx: &egui::Context, width: f32, frames: Vec<Vec<egui::Event>>) -> [f64; 2] {
        let colors = arc_ui::Appearance::default().tokens().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let bar = ribbon_bar();
        let mut at = [0.0; 2];
        for events in frames {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show_commands(ui, &bar, &look, &Names);
                },
            );
            out.textures_delta.clear();
            at = out
                .platform_output
                .accesskit_update
                .and_then(|u| {
                    u.nodes
                        .into_iter()
                        .filter(|(_, n)| n.label() == Some("Tool 29"))
                        .find_map(|(_, n)| n.bounds())
                })
                .map_or(at, |b| [b.x0, b.y0]);
        }
        at
    }

    /// The height the ribbon takes for a bar of `tools` buttons after a few frames.
    fn ribbon_height(tools: usize) -> f32 {
        let ctx = egui::Context::default();
        let colors = arc_ui::Appearance::default().tokens().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let mut bar = ribbon_bar();
        bar.groups[0].items.truncate(tools);
        let mut height = 0.0;
        for n in 0..30 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    // Time moves, so the scroll bar's fade ends.
                    time: Some(f64::from(n) * 0.2),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 300.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    show_commands(ui, &bar, &look, &Names);
                    height = ui.min_rect().height();
                },
            );
            out.textures_delta.clear();
        }
        height
    }

    #[test]
    fn the_ribbon_keeps_its_height_whether_or_not_its_tools_overflow() {
        let (few, many) = (ribbon_height(2), ribbon_height(30));
        assert!((few - many).abs() < 0.5, "{few} vs {many}");
    }

    #[test]
    fn the_arrow_beside_an_overflowing_ribbon_scrolls_it_to_its_last_tool() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = last_tool_x(&ctx, vec![Vec::new(); 3]);
        assert!(before > 400.0, "the tools do not overflow: {before}");
        let at = egui::pos2(400.0 - ARROW_W / 2.0, TAB_H + 20.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let mut x = before;
        for _ in 0..20 {
            x = last_tool_x(
                &ctx,
                vec![
                    vec![egui::Event::PointerMoved(at)],
                    vec![button(true)],
                    vec![button(false)],
                    Vec::new(),
                    Vec::new(),
                ],
            );
        }
        assert!(x < 400.0, "{before} {x}");
    }

    #[test]
    fn a_click_low_on_an_overflowing_ribbon_does_not_scroll_it() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let before = last_tool_x(&ctx, vec![Vec::new(); 6]);
        let mut y = TAB_H + 4.0;
        while y < TAB_H + GROUP_H + 24.0 {
            let pos = egui::pos2(330.0, y);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let frames = vec![
                vec![egui::Event::PointerMoved(pos)],
                vec![button(true)],
                vec![button(false)],
                Vec::new(),
            ];
            let after = last_tool_x(&ctx, frames);
            assert!((after - before).abs() < 0.5, "at {y}: {before} {after}");
            y += 2.0;
        }
    }

    #[test]
    fn the_tools_of_an_overflowing_ribbon_stay_at_the_height_of_one_that_fits() {
        let top = |width| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            last_tool(&ctx, width, vec![Vec::new(); 6])[1]
        };
        let (narrow, wide) = (top(400.0), top(6000.0));
        assert!((narrow - wide).abs() < 0.5, "{narrow} {wide}");
    }

    #[test]
    fn the_vertical_wheel_over_the_ribbon_scrolls_it_sideways() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let over = egui::pos2(100.0, 60.0);
        let wheel = |dy: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        let before = last_tool_x(&ctx, vec![vec![egui::Event::PointerMoved(over)], vec![]]);
        let mut frames = vec![vec![wheel(-80.0)]];
        frames.extend((0..10).map(|_| vec![]));
        let after = last_tool_x(&ctx, frames);
        assert!(after < before - 20.0, "{before} -> {after}");
    }

    fn text(t: &str) -> egui::Event {
        egui::Event::Text(t.to_owned())
    }

    fn key(k: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn typing_outside_a_text_field_goes_to_the_command_line() {
        assert!(wants_command_line(&[text("L")], false, false));
        assert!(wants_command_line(&[text("L")], false, true));
        let enter = key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(wants_command_line(
            std::slice::from_ref(&enter),
            false,
            false
        ));
        assert!(wants_command_line(
            &[key(egui::Key::Escape, egui::Modifiers::NONE)],
            false,
            false
        ));
        // A focused button keeps its Enter.
        assert!(!wants_command_line(&[enter], false, true));
        // A text field that has focus keeps its keys; shortcuts and control text stay put.
        assert!(!wants_command_line(&[text("L")], true, false));
        assert!(!wants_command_line(
            &[key(egui::Key::Enter, egui::Modifiers::CTRL)],
            false,
            false
        ));
        assert!(!wants_command_line(&[text("\u{7f}")], false, false));
        assert!(!wants_command_line(
            &[egui::Event::PointerGone],
            false,
            false
        ));
    }

    fn layout() -> DockLayout {
        let tabs = |p: &str| Dock::Tabs {
            tabs: vec![p.to_owned()],
            active: 0,
        };
        let right = Dock::Split {
            axis: Axis::Vertical,
            fraction: 0.4,
            first: Box::new(tabs("outliner")),
            second: Box::new(tabs("properties")),
        };
        let top = Dock::Split {
            axis: Axis::Horizontal,
            fraction: 0.7,
            first: Box::new(tabs("viewport")),
            second: Box::new(right),
        };
        let root = Dock::Split {
            axis: Axis::Vertical,
            fraction: 0.8,
            first: Box::new(top),
            second: Box::new(tabs("line")),
        };
        DockLayout::new(root, Vec::new()).unwrap()
    }

    #[test]
    fn a_closed_panel_can_be_shown_again_in_its_place() {
        let default = layout();
        for panel in ["viewport", "outliner", "properties", "line"] {
            let mut current = default.clone();
            current.close(panel).unwrap();
            assert!(!current.contains(panel));
            show_panel(&mut current, &default, panel).unwrap();
            assert!(current.contains(panel), "{panel}");
        }
        // The command line comes back below the whole area at its share, not at half.
        let mut current = default.clone();
        current.close("line").unwrap();
        show_panel(&mut current, &default, "line").unwrap();
        assert_eq!(current, default);
        // Every panel closed: the first one shown fills the main area.
        let mut empty = default.clone();
        for panel in default.panels() {
            empty.close(&panel).unwrap();
        }
        assert!(empty.panels().is_empty());
        show_panel(&mut empty, &default, "viewport").unwrap();
        show_panel(&mut empty, &default, "line").unwrap();
        assert_eq!(empty.panels().len(), 2);
    }

    #[test]
    fn an_unknown_panel_opens_on_the_right() {
        let default = layout();
        let mut current = default.clone();
        show_panel(&mut current, &default, "log").unwrap();
        // What was there keeps most of the window.
        let Dock::Split {
            axis,
            fraction,
            second,
            ..
        } = current.root()
        else {
            panic!("not beside the rest");
        };
        assert_eq!(*axis, Axis::Horizontal);
        assert!((fraction - (1.0 - UNPLACED_SHARE)).abs() < 1e-6);
        assert!(first_present(second, &|p| p == "log").is_some());
    }

    #[test]
    fn a_tab_with_its_own_controls_is_told_apart() {
        let item = CustomItem {
            draw: Arc::new(|_, _| None),
            replaces_options: true,
        };
        let tab = |items| CommandTab {
            label: "t".to_owned(),
            groups: vec![CommandGroup {
                label: "g".to_owned(),
                items,
            }],
            context: None,
        };
        assert!(draws_itself(&tab(vec![ToolItem::Custom(item)])));
        assert!(!draws_itself(&tab(vec![ToolItem::Separator])));
    }

    #[test]
    fn command_tabs_follow_the_probes() {
        assert_eq!(visible_tabs(&[true, false, true]), [0, 2]);
        // Tab 2 is contextual.
        let contextual = |i: usize| i == 2;
        let mut state = CommandTabsState::default();
        state.update(&[0, 1], &contextual);
        assert_eq!(state.current(&[0, 1]), Some(0));
        state.select(1, false);
        assert_eq!(state.current(&[0, 1]), Some(1));
        // The contextual tab appears: it becomes current by itself.
        state.update(&[0, 1, 2], &contextual);
        assert_eq!(state.current(&[0, 1, 2]), Some(2));
        // The user may go to another tab while it stays shown; it does not take over again.
        state.select(0, false);
        state.update(&[0, 1, 2], &contextual);
        assert_eq!(state.current(&[0, 1, 2]), Some(0));
        // It goes away while current: the tab chosen before comes back.
        state.select(2, true);
        state.update(&[0, 1], &contextual);
        assert_eq!(state.current(&[0, 1]), Some(0));
        // A chosen tab that is no longer shown falls back to the first one.
        assert_eq!(state.current(&[1]), Some(1));
        assert_eq!(state.current(&[]), None);
    }

    #[test]
    fn command_tabs_tell_assistive_technology_which_is_current() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let head = |index: usize, label: &str| TabHead {
            index,
            label: label.into(),
            contextual: false,
        };
        let bar = CommandBarView {
            replaces_options: false,
            state_id: egui::Id::NULL.with("tabs"),
            heads: vec![head(0, "Home"), head(1, "Draw")],
            current: 1,
            collapsed: true,
            groups: Vec::new(),
        };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            show_commands(ui, &bar, &look, &Names);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.unwrap();
        let toggled = |label: &str| {
            update
                .nodes
                .iter()
                .find(|(_, n)| n.role() == egui::accesskit::Role::Tab && n.label() == Some(label))
                .and_then(|(_, n)| n.toggled())
        };
        assert_eq!(toggled("Home"), Some(egui::accesskit::Toggled::False));
        assert_eq!(toggled("Draw"), Some(egui::accesskit::Toggled::True));
    }

    #[test]
    fn the_flat_toolbar_does_not_replace_hidden_command_tabs() {
        // Every tab is contextual and none is shown: no command bar, and still no toolbar.
        assert!(!flat_toolbar_shown(true, true));
        assert!(flat_toolbar_shown(false, true));
        assert!(flat_toolbar_shown(true, false));
    }

    fn collapsed_after(events: Vec<Vec<egui::Event>>) -> bool {
        let ctx = egui::Context::default();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let id = egui::Id::NULL.with("tabs");
        for events in events {
            let bar = CommandBarView {
                replaces_options: false,
                state_id: id,
                heads: ["Home", "Draw"]
                    .iter()
                    .enumerate()
                    .map(|(index, l)| TabHead {
                        index,
                        label: (*l).into(),
                        contextual: false,
                    })
                    .collect(),
                current: 0,
                collapsed: false,
                groups: Vec::new(),
            };
            let raw = egui::RawInput {
                events,
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                show_commands(ui, &bar, &look, &Names);
            });
            out.textures_delta.clear();
        }
        let state: CommandTabsState = ctx.data_mut(|d| d.get_temp(id)).unwrap_or_default();
        state.collapsed
    }

    #[test]
    fn the_panel_folds_from_the_keyboard() {
        let none = egui::Modifiers::NONE;
        assert!(collapsed_after(vec![vec![key(
            egui::Key::F1,
            egui::Modifiers::COMMAND
        )]]));
        // Tab focuses the first tab (the current one), Enter folds.
        assert!(collapsed_after(vec![
            vec![],
            vec![key(egui::Key::Tab, none)],
            vec![key(egui::Key::Enter, none)],
        ]));
        assert!(!collapsed_after(vec![
            vec![],
            vec![key(egui::Key::Enter, none)]
        ]));
    }

    #[test]
    fn selecting_a_tab_expands_a_collapsed_panel() {
        let mut state = CommandTabsState {
            collapsed: true,
            ..CommandTabsState::default()
        };
        state.select(1, false);
        assert!(!state.collapsed);
    }

    fn icon_view(icon: &str, size: ButtonSize) -> ToolView {
        ToolView::Icon {
            label: "Line".into(),
            hint: Some("Draws a line".into()),
            line: "LINE".into(),
            icon: icon.into(),
            size,
            active: false,
        }
    }

    /// Clicks the first widget `draw` adds: moves the pointer over it, presses and releases.
    fn click_first(ctx: &egui::Context, mut draw: impl FnMut(&mut Ui)) {
        let rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let run = |events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut Ui)| {
            let raw = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                draw(ui);
                if rect.get() == egui::Rect::NOTHING {
                    rect.set(ui.min_rect());
                }
            });
            out.textures_delta.clear();
        };
        run(Vec::new(), &mut draw);
        let at = rect.get().center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(at)], &mut draw);
        run(vec![button(true)], &mut draw);
        run(vec![button(false)], &mut draw);
    }

    #[test]
    fn an_icon_button_submits_its_line_with_or_without_the_icon() {
        let ctx = egui::Context::default();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let icons = arc_ui::IconAtlas::build(arc_ui::icons::STARTER, 32)
            .unwrap()
            .upload(&ctx);
        for (name, icons) in [
            ("plus", Some(&icons)),
            ("nonexistent", Some(&icons)),
            ("plus", None),
        ] {
            for size in [ButtonSize::Large, ButtonSize::Small] {
                for quick in [false, true] {
                    let look = Look {
                        icons,
                        colors: &colors,
                    };
                    let view = icon_view(name, size);
                    let mut reply = None;
                    click_first(&ctx, |ui| draw_view(ui, &view, &look, quick, &mut reply));
                    assert_eq!(
                        reply,
                        Some(ToolReply::Line("LINE".into())),
                        "{name} {size:?} {quick}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_large_button_is_wide_enough_for_its_longest_word() {
        let ctx = egui::Context::default();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let width = |label: &str| {
            let view = ToolView::Icon {
                label: label.into(),
                hint: None,
                line: "LINE".into(),
                icon: "plus".into(),
                size: ButtonSize::Large,
                active: false,
            };
            let mut used = 0.0;
            let raw = egui::RawInput::default();
            let mut out = ctx.run_ui(raw, |ui| {
                let mut reply = None;
                ui.horizontal(|ui| draw_view(ui, &view, &look, false, &mut reply));
                used = ui.min_rect().width();
            });
            out.textures_delta.clear();
            used
        };
        assert!((width("Wall") - LARGE_W).abs() < 0.5);
        assert!(width("Uncharacteristically long") > LARGE_W + 20.0);
    }

    #[test]
    fn a_zoom_extents_icon_button_requests_the_zoom() {
        let ctx = egui::Context::default();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let icons = arc_ui::IconAtlas::build(arc_ui::icons::STARTER, 32)
            .unwrap()
            .upload(&ctx);
        let look = Look {
            icons: Some(&icons),
            colors: &colors,
        };
        let view = ToolView::ZoomIcon {
            label: "Zoom".into(),
            hint: None,
            icon: "plus".into(),
            size: ButtonSize::Small,
        };
        let mut reply = None;
        click_first(&ctx, |ui| draw_view(ui, &view, &look, false, &mut reply));
        assert_eq!(reply, Some(ToolReply::Shell(ShellAction::ZoomExtents)));
    }

    #[test]
    fn an_icon_button_is_a_labeled_button_for_assistive_technology() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let colors = arc_ui::ThemeId::Dark.theme().colors;
        let look = Look {
            icons: None,
            colors: &colors,
        };
        let view = icon_view("plus", ButtonSize::Large);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_view(ui, &view, &look, false, &mut None);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.unwrap();
        assert!(update.nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::Button && node.label() == Some("Line")
        }));
    }

    #[test]
    fn view_menu_rows_follow_the_layout() {
        let default = layout();
        let mut current = default.clone();
        current.close("properties").unwrap();
        let panels: Vec<(String, String)> = ["viewport", "properties"]
            .iter()
            .map(|p| ((*p).to_owned(), p.to_uppercase()))
            .collect();
        let rows = panel_rows(&current, &panels);
        assert_eq!(
            rows.iter().map(|r| r.shown).collect::<Vec<_>>(),
            [true, false]
        );
    }
}
