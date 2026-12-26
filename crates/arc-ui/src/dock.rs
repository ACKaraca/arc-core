//! Docking (CORE-UI-001): a layout of tab groups and splits as validated data, operations on it,
//! and a widget that draws it.
//!
//! A [`DockLayout`] has a main tree and up to [`MAX_FLOATING`] floating trees. A tree is a
//! [`Dock`]: a tab group of panel identifiers, or a split of two trees along an axis. The
//! serialized form is a flat node list with indices (no recursion while decoding); converting it
//! checks that the nodes form trees within [`MAX_DEPTH`] levels, [`MAX_PANELS`] panels and
//! [`MAX_FLOATING`] floating trees, with each panel at most once. Operations work on a copy,
//! normalize it (empty groups are removed, a split with one child is replaced by that child) and
//! check it again, so a failed operation leaves the layout unchanged.
//!
//! Floating trees are data only here; native windows for them come with the application shell.
//! [`DockArea`] draws the main tree: tab bars, panel content, separators that pointer drag or
//! arrow keys move, a close button per tab, and moving a tab. A dragged tab joins a group at a
//! tab position or at its center, splits a group at one of its edges, docks at an outer edge of
//! the area, or, outside the window or with Ctrl (Command on macOS) held, floats. Before the
//! release, the area the panel will take is shaded: it comes from the layout function run on a
//! copy of the layout with the move applied. A translucent copy of the panel follows the pointer
//! and Escape ends the drag. The same moves are in each tab's context menu (also Shift+F10).

use arc_base::error::Value;
use arc_base::{Error, Result};
use egui::{
    CursorIcon, FontFamily, FontId, Key, Modifiers, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo,
    vec2,
};
use serde::{Deserialize, Serialize};

use crate::error::codes;
use crate::text::{Direction, Localize, messages, resolve};
use crate::theme::{Theme, tokens};
use crate::{controls, fonts};

/// The most panels in one layout, over all trees.
pub const MAX_PANELS: usize = 256;
/// The deepest nesting of splits in one tree; a lone tab group has depth 0.
pub const MAX_DEPTH: usize = 16;
/// The most floating trees.
pub const MAX_FLOATING: usize = 32;
/// The most nodes in the serialized form.
pub const MAX_NODES: usize = 2 * MAX_PANELS + MAX_FLOATING + 1;
/// The longest panel identifier, in bytes.
pub const MAX_PANEL_ID_BYTES: usize = 128;
/// The smallest share of a split's first part; the largest is `1 - MIN_FRACTION`.
pub const MIN_FRACTION: f32 = 0.05;
/// The least size of a tab group in points while the area has room for every group's least size.
pub const MIN_PANE: egui::Vec2 = vec2(180.0, 120.0);
/// The distance in points from an outer edge of the area within which a dragged tab docks there.
const OUTER_EDGE: f32 = 16.0;
/// The part of the top edge that still splits the window over a tab row.
const OUTER_EDGE_OVER_TABS: f32 = 4.0;
/// The most the translucent copy of a dragged panel measures, in points.
const GHOST: egui::Vec2 = vec2(240.0, 160.0);
/// The largest coordinate of a floating window, in logical points.
pub const MAX_COORDINATE: f32 = 1.0e6;

/// The direction a split divides its area in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// Side by side: the first part on the left (the logical start).
    Horizontal,
    /// Stacked: the first part on top.
    Vertical,
}

/// A side of a group or of the main area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The left (logical start).
    Left,
    /// The right (logical end).
    Right,
    /// The top.
    Top,
    /// The bottom.
    Bottom,
}

/// A tree of tab groups and splits.
#[derive(Debug, Clone, PartialEq)]
pub enum Dock {
    /// A tab group.
    Tabs {
        /// Panel identifiers in tab order; only the main tree's root may be empty.
        tabs: Vec<String>,
        /// The index of the shown tab.
        active: usize,
    },
    /// Two trees side by side or stacked.
    Split {
        /// The direction.
        axis: Axis,
        /// The first part's share, in `[MIN_FRACTION, 1 - MIN_FRACTION]`.
        fraction: f32,
        /// The left or top part.
        first: Box<Dock>,
        /// The right or bottom part.
        second: Box<Dock>,
    },
}

/// A floating tree with its window rectangle `[x, y, width, height]` in logical points.
#[derive(Debug, Clone, PartialEq)]
pub struct Floating {
    /// The tree.
    pub dock: Dock,
    /// The window rectangle.
    pub rect: [f32; 4],
}

/// Where an operation puts a panel.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Into the group that holds `anchor`, at `index` (clamped; `None` appends).
    Tab {
        /// A panel of the group.
        anchor: String,
        /// The tab position.
        index: Option<usize>,
    },
    /// Into a new group on `side` of the group that holds `anchor`.
    Split {
        /// A panel of the group.
        anchor: String,
        /// The side.
        side: Side,
    },
    /// Into a new group on `side` of the whole main tree, or into the main group when it is
    /// empty.
    Root {
        /// The side.
        side: Side,
    },
    /// Into a new floating tree.
    Float {
        /// The window rectangle `[x, y, width, height]`.
        rect: [f32; 4],
    },
}

/// A validated dock layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LayoutRaw", into = "LayoutRaw")]
pub struct DockLayout {
    root: Dock,
    floating: Vec<Floating>,
}

impl Default for DockLayout {
    fn default() -> Self {
        Self {
            root: Dock::Tabs {
                tabs: Vec::new(),
                active: 0,
            },
            floating: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum NodeRaw {
    Tabs {
        tabs: Vec<String>,
        #[serde(default)]
        active: usize,
    },
    Split {
        axis: Axis,
        fraction: f32,
        first: usize,
        second: usize,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloatingRaw {
    root: usize,
    rect: [f32; 4],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayoutRaw {
    root: usize,
    nodes: Vec<NodeRaw>,
    #[serde(default)]
    floating: Vec<FloatingRaw>,
}

fn invalid(reason: &'static str) -> Error {
    Error::new(codes::DOCK_INVALID).with_detail("reason", reason)
}

fn too_large(what: &'static str) -> Error {
    Error::new(codes::DOCK_TOO_LARGE).with_detail("limit", what)
}

/// True when `id` is a panel identifier: 1 to [`MAX_PANEL_ID_BYTES`] bytes of ASCII letters,
/// digits, `.`, `-` and `_`, starting with a letter.
#[must_use]
pub fn is_panel_id(id: &str) -> bool {
    id.len() <= MAX_PANEL_ID_BYTES
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn check_rect(rect: [f32; 4]) -> Result<()> {
    let finite = rect
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORDINATE);
    if finite && rect[2] > 0.0 && rect[3] > 0.0 {
        Ok(())
    } else {
        Err(invalid("rect"))
    }
}

fn fraction_ok(fraction: f32) -> bool {
    (MIN_FRACTION..=1.0 - MIN_FRACTION).contains(&fraction)
}

/// Checks one tree; `panels` collects its panel identifiers. Recursion is bounded by
/// [`MAX_DEPTH`] + 1 levels.
fn check_tree(
    dock: &Dock,
    depth: usize,
    may_be_empty: bool,
    panels: &mut std::collections::BTreeSet<String>,
) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::new(codes::DOCK_TOO_DEEP));
    }
    match dock {
        Dock::Tabs { tabs, active } => {
            if tabs.is_empty() && !(may_be_empty && depth == 0) {
                return Err(invalid("empty_group"));
            }
            if *active >= tabs.len().max(1) {
                return Err(invalid("active"));
            }
            for tab in tabs {
                if !is_panel_id(tab) {
                    return Err(invalid("panel_id"));
                }
                if panels.len() >= MAX_PANELS {
                    return Err(too_large("panels"));
                }
                if !panels.insert(tab.clone()) {
                    return Err(
                        Error::new(codes::DOCK_PANEL_DUPLICATE).with_arg("panel", tab.as_str())
                    );
                }
            }
            Ok(())
        }
        Dock::Split {
            fraction,
            first,
            second,
            ..
        } => {
            if !fraction_ok(*fraction) {
                return Err(invalid("fraction"));
            }
            check_tree(first, depth + 1, false, panels)?;
            check_tree(second, depth + 1, false, panels)
        }
    }
}

/// Removes empty groups and splits with one child; `None` when nothing is left.
fn normalize(dock: Dock) -> Option<Dock> {
    match dock {
        Dock::Tabs { tabs, active } if !tabs.is_empty() => {
            let active = active.min(tabs.len() - 1);
            Some(Dock::Tabs { tabs, active })
        }
        Dock::Tabs { .. } => None,
        Dock::Split {
            axis,
            fraction,
            first,
            second,
        } => match (normalize(*first), normalize(*second)) {
            (Some(first), Some(second)) => Some(Dock::Split {
                axis,
                fraction,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (Some(only), None) | (None, Some(only)) => Some(only),
            (None, None) => None,
        },
    }
}

/// The group holding `panel`, mutably.
fn group_of<'a>(dock: &'a mut Dock, panel: &str) -> Option<&'a mut Dock> {
    match dock {
        Dock::Tabs { tabs, .. } => tabs.iter().any(|t| t == panel).then_some(dock),
        Dock::Split { first, second, .. } => {
            if contains(first, panel) {
                group_of(first, panel)
            } else {
                group_of(second, panel)
            }
        }
    }
}

fn contains(dock: &Dock, panel: &str) -> bool {
    match dock {
        Dock::Tabs { tabs, .. } => tabs.iter().any(|t| t == panel),
        Dock::Split { first, second, .. } => contains(first, panel) || contains(second, panel),
    }
}

fn collect(dock: &Dock, out: &mut Vec<String>) {
    match dock {
        Dock::Tabs { tabs, .. } => out.extend(tabs.iter().cloned()),
        Dock::Split { first, second, .. } => {
            collect(first, out);
            collect(second, out);
        }
    }
}

fn single(panel: &str) -> Dock {
    Dock::Tabs {
        tabs: vec![panel.to_owned()],
        active: 0,
    }
}

/// The share of the window a panel docked at an edge of it gets: what was there stays usable.
const EDGE_SHARE: f32 = 0.25;

/// Puts `new` on `side` of `old`, with `share` of the room of both.
fn split_beside(old: Dock, new: Dock, side: Side, share: f32) -> Dock {
    let (axis, new_first) = match side {
        Side::Left => (Axis::Horizontal, true),
        Side::Right => (Axis::Horizontal, false),
        Side::Top => (Axis::Vertical, true),
        Side::Bottom => (Axis::Vertical, false),
    };
    let (first, second, fraction) = if new_first {
        (new, old, share)
    } else {
        (old, new, 1.0 - share)
    };
    Dock::Split {
        axis,
        fraction,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// A name no panel can have, marking a panel's old place while it moves.
const MOVING: &str = "";

fn rename(dock: &mut Dock, from: &str, to: &str) {
    if let Some(Dock::Tabs { tabs, .. }) = group_of(dock, from) {
        for tab in tabs.iter_mut().filter(|t| *t == from) {
            *tab = to.to_owned();
        }
    }
}

fn remove(dock: &mut Dock, panel: &str) {
    if let Some(Dock::Tabs { tabs, active }) = group_of(dock, panel)
        && let Some(at) = tabs.iter().position(|t| t == panel)
    {
        tabs.remove(at);
        if at < *active || *active >= tabs.len() {
            *active = active.saturating_sub(1);
        }
    }
}

impl DockLayout {
    /// A layout of a main tree and floating trees.
    ///
    /// # Errors
    ///
    /// `ui.dock.invalid` for an empty group other than the main root, an active index out of
    /// range, a malformed panel identifier, a fraction outside the range or a malformed window
    /// rectangle; `ui.dock.too_deep` beyond [`MAX_DEPTH`]; `ui.dock.too_large` beyond
    /// [`MAX_PANELS`] or [`MAX_FLOATING`]; `ui.dock.panel_duplicate` for a panel shown twice.
    pub fn new(root: Dock, floating: Vec<Floating>) -> Result<Self> {
        let layout = Self { root, floating };
        layout.check()?;
        Ok(layout)
    }

    fn check(&self) -> Result<()> {
        if self.floating.len() > MAX_FLOATING {
            return Err(too_large("floating"));
        }
        let mut panels = std::collections::BTreeSet::new();
        check_tree(&self.root, 0, true, &mut panels)?;
        for window in &self.floating {
            check_rect(window.rect)?;
            check_tree(&window.dock, 0, false, &mut panels)?;
        }
        Ok(())
    }

    /// The main tree.
    #[must_use]
    pub fn root(&self) -> &Dock {
        &self.root
    }

    /// The floating trees.
    #[must_use]
    pub fn floating(&self) -> &[Floating] {
        &self.floating
    }

    /// Every panel, the main tree first, each tree from left and top to right and bottom.
    #[must_use]
    pub fn panels(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        for window in &self.floating {
            collect(&window.dock, &mut out);
        }
        out
    }

    /// True when the layout shows `panel`.
    #[must_use]
    pub fn contains(&self, panel: &str) -> bool {
        contains(&self.root, panel) || self.floating.iter().any(|w| contains(&w.dock, panel))
    }

    fn tree_of(&mut self, panel: &str) -> Option<&mut Dock> {
        if contains(&self.root, panel) {
            return Some(&mut self.root);
        }
        self.floating
            .iter_mut()
            .map(|w| &mut w.dock)
            .find(|d| contains(d, panel))
    }

    /// Applies `change` to a copy, normalizes and checks it, and keeps it only when valid.
    fn apply(&mut self, change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let mut next = self.clone();
        change(&mut next)?;
        let root = std::mem::replace(&mut next.root, single(MOVING));
        next.root = normalize(root).unwrap_or(Dock::Tabs {
            tabs: Vec::new(),
            active: 0,
        });
        next.floating = std::mem::take(&mut next.floating)
            .into_iter()
            .filter_map(|w| normalize(w.dock).map(|dock| Floating { dock, rect: w.rect }))
            .collect();
        next.check()?;
        *self = next;
        Ok(())
    }

    fn insert(&mut self, panel: &str, target: &Target) -> Result<()> {
        let unknown = |anchor: &str| {
            Error::new(codes::DOCK_PANEL_UNKNOWN).with_arg("panel", anchor.to_owned())
        };
        match target {
            Target::Tab { anchor, index } => {
                let anchor = if anchor == panel { MOVING } else { anchor };
                let tree = self.tree_of(anchor).ok_or_else(|| unknown(anchor))?;
                if let Some(Dock::Tabs { tabs, active }) = group_of(tree, anchor) {
                    let at = index.unwrap_or(tabs.len()).min(tabs.len());
                    tabs.insert(at, panel.to_owned());
                    *active = at;
                }
            }
            Target::Split { anchor, side } => {
                let anchor = if anchor == panel { MOVING } else { anchor };
                let tree = self.tree_of(anchor).ok_or_else(|| unknown(anchor))?;
                if let Some(group) = group_of(tree, anchor) {
                    let old = std::mem::replace(group, single(MOVING));
                    *group = split_beside(old, single(panel), *side, 0.5);
                }
            }
            Target::Root { side } => {
                if let Dock::Tabs { tabs, .. } = &mut self.root
                    && tabs.is_empty()
                {
                    tabs.push(panel.to_owned());
                } else {
                    let old = std::mem::replace(&mut self.root, single(MOVING));
                    self.root = split_beside(old, single(panel), *side, EDGE_SHARE);
                }
            }
            Target::Float { rect } => {
                check_rect(*rect)?;
                self.floating.push(Floating {
                    dock: single(panel),
                    rect: *rect,
                });
            }
        }
        Ok(())
    }

    /// Adds `panel` at `target`.
    ///
    /// # Errors
    ///
    /// `ui.dock.panel_duplicate` when the layout already shows it, `ui.dock.panel_unknown` for
    /// an anchor it does not show, and the errors of [`DockLayout::new`] for the result.
    pub fn add(&mut self, panel: &str, target: &Target) -> Result<()> {
        if self.contains(panel) {
            return Err(Error::new(codes::DOCK_PANEL_DUPLICATE).with_arg("panel", panel.to_owned()));
        }
        self.apply(|next| next.insert(panel, target))
    }

    /// Moves `panel` to `target`; the anchor may be the panel itself, meaning its current group.
    ///
    /// # Errors
    ///
    /// `ui.dock.panel_unknown` for a panel or anchor the layout does not show, and the errors of
    /// [`DockLayout::new`] for the result.
    pub fn move_panel(&mut self, panel: &str, target: &Target) -> Result<()> {
        self.known(panel)?;
        self.apply(|next| {
            let tree = next.tree_of(panel).ok_or_else(|| invalid("missing"))?;
            rename(tree, panel, MOVING);
            next.insert(panel, target)?;
            let tree = next.tree_of(MOVING).ok_or_else(|| invalid("missing"))?;
            remove(tree, MOVING);
            Ok(())
        })
    }

    fn known(&self, panel: &str) -> Result<()> {
        if self.contains(panel) {
            Ok(())
        } else {
            Err(Error::new(codes::DOCK_PANEL_UNKNOWN).with_arg("panel", panel.to_owned()))
        }
    }

    /// Removes `panel`; an emptied group or floating tree goes away.
    ///
    /// # Errors
    ///
    /// `ui.dock.panel_unknown` when the layout does not show it.
    pub fn close(&mut self, panel: &str) -> Result<()> {
        self.known(panel)?;
        self.apply(|next| {
            if let Some(tree) = next.tree_of(panel) {
                remove(tree, panel);
            }
            Ok(())
        })
    }

    /// Makes `panel` the shown tab of its group.
    ///
    /// # Errors
    ///
    /// `ui.dock.panel_unknown` when the layout does not show it.
    pub fn activate(&mut self, panel: &str) -> Result<()> {
        self.known(panel)?;
        if let Some(Dock::Tabs { tabs, active }) =
            self.tree_of(panel).and_then(|t| group_of(t, panel))
            && let Some(at) = tabs.iter().position(|t| t == panel)
        {
            *active = at;
        }
        Ok(())
    }

    /// Moves `panel` into a new floating tree.
    ///
    /// # Errors
    ///
    /// Those of [`DockLayout::move_panel`].
    pub fn float(&mut self, panel: &str, rect: [f32; 4]) -> Result<()> {
        self.move_panel(panel, &Target::Float { rect })
    }

    /// Moves `panel` from wherever it is into the main tree, on the right of it.
    ///
    /// # Errors
    ///
    /// Those of [`DockLayout::move_panel`].
    pub fn unfloat(&mut self, panel: &str) -> Result<()> {
        self.move_panel(panel, &Target::Root { side: Side::Right })
    }

    /// Records where the window of floating tree `index` is; an unusable rectangle or an
    /// unknown tree changes nothing.
    pub fn set_floating_rect(&mut self, index: usize, rect: [f32; 4]) {
        if check_rect(rect).is_ok()
            && let Some(window) = self.floating.get_mut(index)
        {
            window.rect = rect;
        }
    }

    /// Sets the fraction of the split of the main tree reached by `path` (`false` steps into the
    /// first part, `true` into the second), clamped into the valid range. A path that does not
    /// end at a split changes nothing.
    pub fn set_fraction(&mut self, path: &[bool], fraction: f32) {
        let mut dock = &mut self.root;
        for &second in path {
            match dock {
                Dock::Split {
                    first, second: s, ..
                } => dock = if second { s } else { first },
                Dock::Tabs { .. } => return,
            }
        }
        if let Dock::Split { fraction: f, .. } = dock
            && fraction.is_finite()
        {
            *f = fraction.clamp(MIN_FRACTION, 1.0 - MIN_FRACTION);
        }
    }
}

/// Appends `dock`'s nodes after converting its children; recursion is bounded by the checked
/// depth.
fn flatten(dock: &Dock, nodes: &mut Vec<NodeRaw>) -> usize {
    match dock {
        Dock::Tabs { tabs, active } => {
            nodes.push(NodeRaw::Tabs {
                tabs: tabs.clone(),
                active: *active,
            });
        }
        Dock::Split {
            axis,
            fraction,
            first,
            second,
        } => {
            let first = flatten(first, nodes);
            let second = flatten(second, nodes);
            nodes.push(NodeRaw::Split {
                axis: *axis,
                fraction: *fraction,
                first,
                second,
            });
        }
    }
    nodes.len() - 1
}

impl From<DockLayout> for LayoutRaw {
    fn from(layout: DockLayout) -> Self {
        let mut nodes = Vec::new();
        let root = flatten(&layout.root, &mut nodes);
        let floating = layout
            .floating
            .iter()
            .map(|w| FloatingRaw {
                root: flatten(&w.dock, &mut nodes),
                rect: w.rect,
            })
            .collect();
        Self {
            root,
            nodes,
            floating,
        }
    }
}

/// Builds the tree at `index`; called only after the node graph is known to be a forest within
/// the depth limit.
fn build(nodes: &mut [Option<NodeRaw>], index: usize) -> Result<Dock> {
    match nodes.get_mut(index).and_then(Option::take) {
        Some(NodeRaw::Tabs { tabs, active }) => Ok(Dock::Tabs { tabs, active }),
        Some(NodeRaw::Split {
            axis,
            fraction,
            first,
            second,
        }) => Ok(Dock::Split {
            axis,
            fraction,
            first: Box::new(build(nodes, first)?),
            second: Box::new(build(nodes, second)?),
        }),
        None => Err(invalid("reference")),
    }
}

impl TryFrom<LayoutRaw> for DockLayout {
    type Error = Error;

    fn try_from(raw: LayoutRaw) -> Result<Self> {
        if raw.nodes.len() > MAX_NODES {
            return Err(too_large("nodes"));
        }
        if raw.floating.len() > MAX_FLOATING {
            return Err(too_large("floating"));
        }
        // Every node is referenced exactly once (as a root or a child) and reached from a root
        // within the depth limit: then the nodes form trees and building cannot loop.
        let mut seen = vec![false; raw.nodes.len()];
        let roots = std::iter::once(raw.root).chain(raw.floating.iter().map(|w| w.root));
        let mut stack: Vec<(usize, usize)> = roots.map(|r| (r, 0)).collect();
        while let Some((index, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Err(Error::new(codes::DOCK_TOO_DEEP));
            }
            match seen.get_mut(index) {
                Some(slot) if !*slot => *slot = true,
                _ => return Err(invalid("reference")),
            }
            if let Some(NodeRaw::Split { first, second, .. }) = raw.nodes.get(index) {
                stack.push((*second, depth + 1));
                stack.push((*first, depth + 1));
            }
        }
        if seen.iter().any(|s| !s) {
            return Err(invalid("unreachable"));
        }
        let mut nodes: Vec<Option<NodeRaw>> = raw.nodes.into_iter().map(Some).collect();
        let root = build(&mut nodes, raw.root)?;
        let floating = raw
            .floating
            .iter()
            .map(|w| {
                Ok(Floating {
                    dock: build(&mut nodes, w.root)?,
                    rect: w.rect,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Self::new(root, floating)
    }
}

/// The panel a tab drag carries.
#[derive(Debug, Clone)]
struct TabDrag(String);

/// Draws the main tree of a [`DockLayout`].
#[derive(Debug, Clone, Copy)]
pub struct DockArea {
    /// The width of the separators between split parts, in logical points; a hairline runs in
    /// the middle. egui's interaction radius lets the pointer grab one from a few points beside it.
    pub separator: f32,
    /// The layout direction. Right to left puts the first part of a horizontal split at the
    /// right and orders the tabs of a group from the right (CORE-UI-025).
    pub direction: Direction,
    /// Whether tabs can be moved. A strip that does not keep a moved panel turns this off.
    pub movable: bool,
}

impl Default for DockArea {
    fn default() -> Self {
        Self {
            separator: 3.0,
            direction: Direction::LeftToRight,
            movable: true,
        }
    }
}

/// The step a focused separator moves by per arrow key, as a fraction.
const KEY_STEP: f32 = 0.05;

impl DockArea {
    /// Draws `layout` into the available rectangle. `title` gives a panel's localized title and
    /// `content` draws a panel's content. Tab clicks, close buttons, separator drags and arrow
    /// keys, and tab drops change `layout` directly: the layout is user interface state, not
    /// document data.
    pub fn show(
        self,
        ui: &mut Ui,
        layout: &mut DockLayout,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        content: &mut dyn FnMut(&mut Ui, &str),
    ) {
        let rect = ui.available_rect_before_wrap();
        // The root `Ui` of a pass paints no background, so the dock fills its own area.
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
        let mut frame = Frame {
            floating: layout.floating.iter().map(|w| w.rect).collect(),
            ..Frame::default()
        };
        let root = layout.root.clone();
        if self.movable {
            groups(&root, &mut frame.groups);
        }
        let mut path = Vec::new();
        self.draw(
            ui, &root, rect, &mut path, localize, title, content, &mut frame,
        );
        ui.allocate_rect(rect, Sense::hover());
        self.drag(ui, layout, rect, localize, title, &mut frame);
        for change in frame.changes {
            // A change that no longer applies (the panel moved meanwhile) is dropped.
            let _ = match change {
                Change::Activate(panel) => layout.activate(&panel),
                Change::Close(panel) => layout.close(&panel),
                Change::Move(panel, target) => layout.move_panel(&panel, &target),
                Change::Fraction(path, f) => {
                    layout.set_fraction(&path, f);
                    Ok(())
                }
            };
        }
    }

    #[allow(clippy::too_many_arguments, reason = "one recursive drawing step")]
    fn draw(
        self,
        ui: &mut Ui,
        dock: &Dock,
        rect: Rect,
        path: &mut Vec<bool>,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        content: &mut dyn FnMut(&mut Ui, &str),
        frame: &mut Frame,
    ) {
        match dock {
            Dock::Split {
                axis,
                fraction,
                first,
                second,
            } => {
                let reversed = self.direction.is_right_to_left() && *axis == Axis::Horizontal;
                let (lo, hi) = fraction_bounds(rect, *axis, first, second, self.separator);
                let fraction = &fraction.clamp(lo, hi);
                let (a, sep, b) = divide(rect, *axis, *fraction, self.separator, reversed);
                self.draw_child(ui, first, a, path, false, localize, title, content, frame);
                let id = ui.make_persistent_id(("arc-dock-separator", path.clone()));
                let cursor = match axis {
                    Axis::Horizontal => CursorIcon::ResizeHorizontal,
                    Axis::Vertical => CursorIcon::ResizeVertical,
                };
                let response = ui
                    .interact(sep, id, Sense::drag())
                    .on_hover_and_drag_cursor(cursor);
                response.widget_info(|| {
                    WidgetInfo::labeled(
                        Role::Splitter,
                        true,
                        messages::DOCK_SEPARATOR.text(localize),
                    )
                });
                let length = match axis {
                    Axis::Horizontal => rect.width(),
                    Axis::Vertical => rect.height(),
                };
                let mut next = None;
                if response.dragged() && length > 0.0 {
                    let delta = response.drag_delta();
                    let moved = match axis {
                        // In a reversed split the first part is at the right: dragging right
                        // shrinks it.
                        Axis::Horizontal if reversed => -delta.x,
                        Axis::Horizontal => delta.x,
                        Axis::Vertical => delta.y,
                    };
                    next = Some(fraction + moved / length);
                }
                if response.has_focus() {
                    let (back, forward) = match axis {
                        Axis::Horizontal if reversed => (Key::ArrowRight, Key::ArrowLeft),
                        Axis::Horizontal => (Key::ArrowLeft, Key::ArrowRight),
                        Axis::Vertical => (Key::ArrowUp, Key::ArrowDown),
                    };
                    let (minus, plus) = ui.input_mut(|i| {
                        (
                            i.consume_key(Modifiers::NONE, back),
                            i.consume_key(Modifiers::NONE, forward),
                        )
                    });
                    if minus {
                        next = Some(fraction - KEY_STEP);
                    } else if plus {
                        next = Some(fraction + KEY_STEP);
                    }
                }
                let t = tokens(ui);
                let (color, width) = if response.has_focus() {
                    (t.colors.focus, sep.width().min(sep.height()))
                } else if response.dragged() || response.hovered() {
                    (t.colors.accent, t.metrics.indicator)
                } else {
                    (t.colors.separator, t.metrics.stroke)
                };
                let line = egui::Stroke::new(width, color);
                match axis {
                    Axis::Horizontal => {
                        ui.painter().vline(sep.center().x, sep.y_range(), line);
                    }
                    Axis::Vertical => {
                        ui.painter().hline(sep.x_range(), sep.center().y, line);
                    }
                }
                if let Some(f) = next {
                    // Past a least size the separator stays, so the fraction does too.
                    frame
                        .changes
                        .push(Change::Fraction(path.clone(), f.clamp(lo, hi)));
                }
                self.draw_child(ui, second, b, path, true, localize, title, content, frame);
            }
            Dock::Tabs { tabs, active } => {
                self.draw_group(ui, tabs, *active, rect, localize, title, content, frame);
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "one recursive drawing step")]
    fn draw_child(
        self,
        ui: &mut Ui,
        dock: &Dock,
        rect: Rect,
        path: &mut Vec<bool>,
        second: bool,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        content: &mut dyn FnMut(&mut Ui, &str),
        frame: &mut Frame,
    ) {
        path.push(second);
        self.draw(ui, dock, rect, path, localize, title, content, frame);
        path.pop();
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "one drawing step"
    )]
    fn draw_group(
        self,
        ui: &mut Ui,
        tabs: &[String],
        active: usize,
        rect: Rect,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        content: &mut dyn FnMut(&mut Ui, &str),
        frame: &mut Frame,
    ) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let t = tokens(&child);
        child.painter().rect_filled(rect, 0.0, t.colors.surface);
        // The tabs sit on the panel's own surface, set off from its content by a hairline.
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), t.metrics.tab_height));
        // It reaches over the gap of the separators beside, so the lines meet.
        let line = header.expand2(vec2(self.separator, 0.0));
        controls::line_below(ui.painter(), line, &t);
        let names: Vec<String> = tabs.iter().map(|p| title(p)).collect();
        let widths: Vec<f32> = names.iter().map(|n| tab_width(&child, n, true)).collect();
        let shown = fitting(&widths, active, header.width(), t.metrics.tab_height);
        // The control for the tabs without room keeps the end of the strip, whatever is in front.
        let (room, more) = if shown.len() == tabs.len() {
            (header, None)
        } else if self.direction.is_right_to_left() {
            let (more, room) = header.split_left_right_at_x(header.left() + t.metrics.tab_height);
            (room, Some(more))
        } else {
            let (room, more) = header.split_left_right_at_x(header.right() - t.metrics.tab_height);
            (room, Some(more))
        };
        let body = Rect::from_min_max(egui::pos2(rect.left(), header.bottom()), rect.max);
        let mut spot = Spot {
            tabs: tabs.to_vec(),
            rect,
            header,
            body,
            tab_rects: Vec::new(),
        };
        let mut strip = child.new_child(UiBuilder::new().max_rect(room));
        strip.shrink_clip_rect(room);
        self.direction.row(&mut strip, false, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (index, (panel, name)) in tabs.iter().zip(&names).enumerate() {
                if !shown.contains(&index) {
                    continue;
                }
                let close = messages::DOCK_CLOSE.text(localize);
                let (tab, x) = flat_tab(ui, name, name, active == index, &close, true);
                spot.tab_rects.push((index, tab.rect.union(x.rect)));
                if self.movable {
                    self.tab_menu(&tab, panel, tabs, rect, localize, title, frame);
                }
                if tab.clicked() {
                    frame.changes.push(Change::Activate(panel.clone()));
                }
                if self.movable && tab.drag_started() {
                    tab.dnd_set_drag_payload(TabDrag(panel.clone()));
                }
                if x.clicked() {
                    frame.changes.push(Change::Close(panel.clone()));
                }
            }
        });
        if let Some(rect) = more {
            let label = messages::DOCK_MORE.text(localize);
            let hidden = (0..tabs.len()).filter(|i| !shown.contains(i));
            if let Some(index) = more_tabs(&mut child, rect, &label, hidden, &names)
                && let Some(panel) = tabs.get(index)
            {
                frame.changes.push(Change::Activate(panel.clone()));
            }
        }
        frame.spots.push(spot);
        if let Some(panel) = tabs.get(active) {
            let mut inner = child.new_child(UiBuilder::new().max_rect(body));
            inner.set_clip_rect(body.intersect(child.clip_rect()));
            content(&mut inner, panel);
        }
    }

    /// The tab's menu: the moves a drag makes, for the keyboard and for those who do not drag.
    #[allow(clippy::too_many_arguments, reason = "one tab's surroundings")]
    fn tab_menu(
        self,
        tab: &egui::Response,
        panel: &str,
        tabs: &[String],
        rect: Rect,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        frame: &mut Frame,
    ) {
        if tab.has_focus()
            && tab
                .ctx
                .input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10))
        {
            egui::Popup::open_id(&tab.ctx, egui::Popup::default_response_id(tab));
        }
        let mut chosen = None;
        egui::Popup::context_menu(tab).show(|ui| {
            if ui.button(messages::DOCK_FLOAT.text(localize)).clicked() {
                let mut at = window_rect(ui.ctx(), rect);
                // Each window from the menu stands a step off the ones already there.
                let step = tokens(ui).metrics.tab_height;
                let taken = |a: [f32; 4], w: &[f32; 4]| {
                    (w[0] - a[0]).abs() < 1.0 && (w[1] - a[1]).abs() < 1.0
                };
                while frame.floating.iter().any(|w| taken(at, w)) {
                    (at[0], at[1]) = (at[0] + step, at[1] + step);
                }
                chosen = Some(Target::Float { rect: at });
            }
            for (message, side) in [
                (messages::DOCK_TO_LEFT, Side::Left),
                (messages::DOCK_TO_RIGHT, Side::Right),
                (messages::DOCK_TO_TOP, Side::Top),
                (messages::DOCK_TO_BOTTOM, Side::Bottom),
            ] {
                if ui.button(message.text(localize)).clicked() {
                    chosen = Some(Target::Root {
                        side: self.logical(side),
                    });
                }
            }
            if tabs.len() > 1 {
                for (message, side) in [
                    (messages::DOCK_SPLIT_RIGHT, Side::Right),
                    (messages::DOCK_SPLIT_DOWN, Side::Bottom),
                ] {
                    if ui.button(message.text(localize)).clicked() {
                        chosen = Some(Target::Split {
                            anchor: panel.to_owned(),
                            side: self.logical(side),
                        });
                    }
                }
            }
            for other in &frame.groups {
                let Some(anchor) = other.iter().find(|p| *p != panel) else {
                    continue;
                };
                if other.iter().any(|p| p == panel) {
                    continue;
                }
                let name = title(anchor);
                let label = resolve(
                    localize,
                    messages::DOCK_JOIN.message_id,
                    &[("panel", Value::Text(name))],
                );
                if ui.button(label).clicked() {
                    chosen = Some(Target::Tab {
                        anchor: anchor.clone(),
                        index: None,
                    });
                }
            }
        });
        if let Some(target) = chosen {
            frame.changes.push(Change::Move(panel.to_owned(), target));
        }
    }

    /// The side of the layout that shows at `side` of the screen.
    fn logical(self, side: Side) -> Side {
        match side {
            Side::Left if self.direction.is_right_to_left() => Side::Right,
            Side::Right if self.direction.is_right_to_left() => Side::Left,
            _ => side,
        }
    }

    /// Where a tab released at `pos` goes, or `None` for a place that takes no panel.
    fn target_at(self, area: Rect, spots: &[Spot], pos: egui::Pos2) -> Option<Target> {
        if !area.contains(pos) {
            return None;
        }
        // Over a tab row only the outermost points of the top edge split the window: the rest
        // of the row orders its tabs.
        let on_tabs = spots.iter().any(|s| s.header.contains(pos));
        let edges = [
            (pos.x - area.left(), Side::Left),
            (area.right() - pos.x, Side::Right),
            (area.bottom() - pos.y, Side::Bottom),
            (pos.y - area.top(), Side::Top),
        ];
        if let Some((_, side)) = edges
            .into_iter()
            .filter(|(d, side)| {
                let over_tabs = on_tabs && *side == Side::Top;
                *d < if over_tabs {
                    OUTER_EDGE_OVER_TABS
                } else {
                    OUTER_EDGE
                }
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            return Some(Target::Root {
                side: self.logical(side),
            });
        }
        let spot = spots.iter().find(|s| s.rect.contains(pos))?;
        let anchor = spot.tabs.first()?.clone();
        if spot.header.contains(pos) {
            let before = |r: &Rect| {
                if self.direction.is_right_to_left() {
                    r.center().x > pos.x
                } else {
                    r.center().x < pos.x
                }
            };
            let index = spot
                .tab_rects
                .iter()
                .filter(|(_, r)| before(r))
                .map(|(i, _)| i + 1)
                .max()
                .unwrap_or(0);
            return Some(Target::Tab {
                anchor,
                index: Some(index),
            });
        }
        Some(match drop_zone(spot.body, pos) {
            None => Target::Tab {
                anchor,
                index: None,
            },
            Some(side) => Target::Split {
                anchor,
                side: self.logical(side),
            },
        })
    }

    /// The groups of `dock` laid out in `rect` and where each comes to lie.
    fn group_rects<'a>(self, dock: &'a Dock, rect: Rect, out: &mut Vec<(&'a [String], Rect)>) {
        match dock {
            Dock::Tabs { tabs, .. } => out.push((tabs, rect)),
            Dock::Split {
                axis,
                fraction,
                first,
                second,
            } => {
                let reversed = self.direction.is_right_to_left() && *axis == Axis::Horizontal;
                let (lo, hi) = fraction_bounds(rect, *axis, first, second, self.separator);
                let (a, _, b) = divide(
                    rect,
                    *axis,
                    fraction.clamp(lo, hi),
                    self.separator,
                    reversed,
                );
                self.group_rects(first, a, out);
                self.group_rects(second, b, out);
            }
        }
    }

    /// The area `panel` takes when it moves to `target`: the layout function run on a copy.
    fn preview(
        self,
        layout: &DockLayout,
        area: Rect,
        panel: &str,
        target: &Target,
    ) -> Option<Rect> {
        let mut next = layout.clone();
        next.move_panel(panel, target).ok()?;
        let mut rects = Vec::new();
        self.group_rects(&next.root, area, &mut rects);
        rects
            .into_iter()
            .find(|(tabs, _)| tabs.iter().any(|t| t == panel))
            .map(|(_, rect)| rect)
    }

    /// What a release at `target` does, in the words of the tab menu.
    fn action(
        self,
        target: &Target,
        panel: &str,
        spots: &[Spot],
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
    ) -> String {
        let message = match target {
            Target::Float { .. } => messages::DOCK_FLOAT,
            Target::Root { side } => match self.logical(*side) {
                Side::Left => messages::DOCK_TO_LEFT,
                Side::Right => messages::DOCK_TO_RIGHT,
                Side::Top => messages::DOCK_TO_TOP,
                Side::Bottom => messages::DOCK_TO_BOTTOM,
            },
            Target::Split { side, .. } => match self.logical(*side) {
                Side::Left => messages::DOCK_SPLIT_LEFT,
                Side::Right => messages::DOCK_SPLIT_RIGHT,
                Side::Top => messages::DOCK_SPLIT_UP,
                Side::Bottom => messages::DOCK_SPLIT_DOWN,
            },
            Target::Tab { anchor, .. } => {
                let group = spots.iter().find(|s| s.tabs.first() == Some(anchor));
                let other = group.and_then(|s| s.tabs.iter().find(|p| *p != panel));
                let name = title(other.map_or(panel, String::as_str));
                let args = [("panel", Value::Text(name))];
                return resolve(localize, messages::DOCK_JOIN.message_id, &args);
            }
        };
        message.text(localize)
    }

    /// While a tab of this area is dragged: shows where it goes, and moves it on release.
    #[allow(clippy::too_many_lines, reason = "one frame of the drag")]
    fn drag(
        self,
        ui: &Ui,
        layout: &DockLayout,
        area: Rect,
        localize: &dyn Localize,
        title: &dyn Fn(&str) -> String,
        frame: &mut Frame,
    ) {
        let ctx = ui.ctx();
        let Some(dragged) = egui::DragAndDrop::payload::<TabDrag>(ctx) else {
            return;
        };
        let panel = dragged.0.as_str();
        let (pos, released, float) = ui.input(|i| {
            (
                i.pointer.latest_pos().or_else(|| i.pointer.interact_pos()),
                i.pointer.primary_released(),
                i.modifiers.command || i.modifiers.ctrl,
            )
        });
        let (Some(pos), true) = (pos, self.movable && layout.contains(panel)) else {
            return;
        };
        let t = tokens(ui);
        let size = frame
            .spots
            .iter()
            .find(|s| s.tabs.iter().any(|p| p == panel))
            .map_or(GHOST, |s| s.rect.size().max(MIN_PANE));
        // Outside the window, or with Ctrl held, the panel gets a window of its own.
        let float = float || !ctx.content_rect().contains(pos);
        let (target, shade) = if float {
            let at = pos - vec2(size.x.min(GHOST.x) / 2.0, t.metrics.tab_height / 2.0);
            let local = Rect::from_min_size(at, size);
            let target = Target::Float {
                rect: window_rect(ctx, local),
            };
            (Some(target), Some(local))
        } else {
            let target = self.target_at(area, &frame.spots, pos);
            let shade = target
                .as_ref()
                .and_then(|target| self.preview(layout, area, panel, target));
            (target, shade)
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            ui.scope_id().with("drop"),
        ));
        let (accent, radius) = (t.colors.accent, t.metrics.radius_control);
        if let (Some(shade), Some(target)) = (shade, &target) {
            painter.rect(
                shade,
                radius,
                accent.gamma_multiply(0.2),
                egui::Stroke::new(t.metrics.indicator, accent),
                egui::StrokeKind::Inside,
            );
            // The words of the action, on a ground of their own in the middle of the area.
            let words = self.action(target, panel, &frame.spots, localize, title);
            let font = egui::TextStyle::Button.resolve(ui.style());
            let text = painter.layout_no_wrap(words, font, t.colors.text);
            let pad = vec2(t.metrics.padding_x, t.metrics.spacing);
            let ground = Rect::from_center_size(shade.center(), text.size() + pad * 2.0);
            painter.rect_filled(ground, radius, t.colors.surface_raised);
            painter.galley(ground.min + pad, text, t.colors.text);
        }
        // Between which tabs it goes.
        if let Some(Target::Tab {
            anchor,
            index: Some(index),
        }) = &target
            && let Some(spot) = frame.spots.iter().find(|s| s.tabs.first() == Some(anchor))
        {
            let rtl = self.direction.is_right_to_left();
            let after = spot
                .tab_rects
                .iter()
                .find(|(i, _)| i + 1 == *index)
                .map(|(_, r)| if rtl { r.left() } else { r.right() });
            let x = after.unwrap_or(if rtl {
                spot.header.right()
            } else {
                spot.header.left()
            });
            painter.vline(
                x,
                spot.header.y_range(),
                egui::Stroke::new(t.metrics.indicator * 2.0, accent),
            );
        }
        // The translucent copy of the panel travels with the pointer.
        let scale = (GHOST.x / size.x).min(GHOST.y / size.y).min(1.0);
        let (size, off) = (size * scale, t.metrics.icon);
        // Beside the pointer, on the other side of it where the window ends.
        let screen = ctx.content_rect();
        let beside = |p: f32, length: f32, end: f32| {
            if p + off + length > end {
                p - off - length
            } else {
                p + off
            }
        };
        let at = egui::pos2(
            beside(pos.x, size.x, screen.right()),
            beside(pos.y, size.y, screen.bottom()),
        );
        let ghost = Rect::from_min_size(at, size);
        painter.rect(
            ghost,
            radius,
            t.colors.surface_raised.gamma_multiply(0.75),
            controls::hairline(&t),
            egui::StrokeKind::Inside,
        );
        let header = ghost.with_max_y((ghost.top() + t.metrics.tab_height).min(ghost.bottom()));
        painter.hline(header.x_range(), header.bottom(), controls::hairline(&t));
        let font = egui::TextStyle::Button.resolve(ui.style());
        painter.with_clip_rect(header).text(
            header.left_center() + vec2(t.metrics.padding_x, 0.0),
            egui::Align2::LEFT_CENTER,
            title(panel),
            font,
            t.colors.text,
        );
        if released && let Some(target) = target {
            frame.changes.push(Change::Move(panel.to_owned(), target));
        }
    }
}

/// `local`, a rectangle of this window, as a window rectangle on the screen in logical pixels.
fn window_rect(ctx: &egui::Context, local: Rect) -> [f32; 4] {
    let origin = ctx
        .input(|i| i.viewport().inner_rect)
        .map_or(egui::Vec2::ZERO, |r| r.min.to_vec2());
    let zoom = ctx.zoom_factor();
    let at = (local.min + origin) * zoom;
    let size = local.size() * zoom;
    [at.x, at.y, size.x, size.y]
}

/// The tab lists of the groups of `dock`.
fn groups(dock: &Dock, out: &mut Vec<Vec<String>>) {
    match dock {
        Dock::Tabs { tabs, .. } => out.push(tabs.clone()),
        Dock::Split { first, second, .. } => {
            groups(first, out);
            groups(second, out);
        }
    }
}

/// The least size of `dock` with every group at [`MIN_PANE`].
fn min_size(dock: &Dock, separator: f32) -> egui::Vec2 {
    match dock {
        Dock::Tabs { .. } => MIN_PANE,
        Dock::Split {
            axis,
            first,
            second,
            ..
        } => {
            let (a, b) = (min_size(first, separator), min_size(second, separator));
            match axis {
                Axis::Horizontal => vec2(a.x + b.x + separator, a.y.max(b.y)),
                Axis::Vertical => vec2(a.x.max(b.x), a.y + b.y + separator),
            }
        }
    }
}

/// The range a split's fraction keeps in `rect` so that both parts have their least size; a
/// rectangle too small for that divides in proportion to the least sizes.
fn fraction_bounds(
    rect: Rect,
    axis: Axis,
    first: &Dock,
    second: &Dock,
    separator: f32,
) -> (f32, f32) {
    let along = |v: egui::Vec2| match axis {
        Axis::Horizontal => v.x,
        Axis::Vertical => v.y,
    };
    let length = along(rect.size()) - separator;
    let (a, b) = (
        along(min_size(first, separator)),
        along(min_size(second, separator)),
    );
    let clamp = |f: f32| f.clamp(MIN_FRACTION, 1.0 - MIN_FRACTION);
    if length <= a + b {
        let f = clamp(a / (a + b));
        return (f, f);
    }
    let lo = clamp(a / length);
    (lo, clamp(1.0 - b / length).max(lo))
}

/// The tabs of `widths` a strip `room` wide shows: all when they fit, else as many from the start
/// as fit beside the active one and a control of width `more` for the rest.
fn fitting(widths: &[f32], active: usize, room: f32, more: f32) -> Vec<usize> {
    if widths.iter().sum::<f32>() <= room {
        return (0..widths.len()).collect();
    }
    let mut left = room - more - widths.get(active).copied().unwrap_or(0.0);
    let mut full = false;
    (0..widths.len())
        .filter(|&i| {
            if i == active {
                return true;
            }
            left -= widths.get(i).copied().unwrap_or(0.0);
            full |= left < 0.0;
            !full
        })
        .collect()
}

/// The control in `rect` at the end of a strip that lists the `hidden` tabs of `names`; returns the one
/// chosen.
fn more_tabs(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    hidden: impl Iterator<Item = usize>,
    names: &[String],
) -> Option<usize> {
    let t = tokens(ui);
    let id = ui.next_auto_id().with("more-tabs");
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let open = egui::Popup::is_id_open(ui, egui::Popup::default_response_id(&response));
    if response.hovered() || open {
        ui.painter().rect_filled(rect, 0.0, t.colors.hover);
    }
    let color = if response.hovered() || open {
        t.colors.text
    } else {
        t.colors.text_muted
    };
    let mark = Rect::from_center_size(rect.center(), vec2(t.metrics.icon, t.metrics.icon));
    controls::chevron(ui.painter(), mark, true, false, color);
    controls::focus_ring(ui.painter(), &response, rect, &t);
    let mut chosen = None;
    egui::Popup::menu(&response).show(|ui| {
        for index in hidden {
            if let Some(name) = names.get(index)
                && ui.button(name).clicked()
            {
                chosen = Some(index);
            }
        }
    });
    if !open {
        response.on_hover_text(label);
    }
    chosen
}

/// What one frame of the area gathers while it draws.
#[derive(Default)]
struct Frame {
    changes: Vec<Change>,
    /// The groups as drawn, for a drag over them.
    spots: Vec<Spot>,
    /// The tab lists of the main tree, for the tab menus.
    groups: Vec<Vec<String>>,
    /// The rectangles of the floating windows.
    floating: Vec<[f32; 4]>,
}

/// A drawn group.
struct Spot {
    tabs: Vec<String>,
    rect: Rect,
    header: Rect,
    body: Rect,
    /// The drawn tabs: their position in the group and their rectangle.
    tab_rects: Vec<(usize, Rect)>,
}

enum Change {
    Activate(String),
    Close(String),
    Move(String, Target),
    Fraction(Vec<bool>, f32),
}

/// The two parts and the separator of a split rectangle. The first part is the left one, or the
/// right one when `reversed` (a horizontal split in a right-to-left layout).
fn divide(
    rect: Rect,
    axis: Axis,
    fraction: f32,
    separator: f32,
    reversed: bool,
) -> (Rect, Rect, Rect) {
    let fraction = fraction.clamp(MIN_FRACTION, 1.0 - MIN_FRACTION);
    match axis {
        Axis::Horizontal if reversed => {
            let at = rect.left() + (rect.width() - separator).max(0.0) * (1.0 - fraction);
            (
                Rect::from_min_max(egui::pos2(at + separator, rect.top()), rect.max),
                Rect::from_min_size(egui::pos2(at, rect.top()), vec2(separator, rect.height())),
                Rect::from_min_max(rect.min, egui::pos2(at, rect.bottom())),
            )
        }
        Axis::Horizontal => {
            let at = rect.left() + (rect.width() - separator).max(0.0) * fraction;
            (
                Rect::from_min_max(rect.min, egui::pos2(at, rect.bottom())),
                Rect::from_min_size(egui::pos2(at, rect.top()), vec2(separator, rect.height())),
                Rect::from_min_max(egui::pos2(at + separator, rect.top()), rect.max),
            )
        }
        Axis::Vertical => {
            let at = rect.top() + (rect.height() - separator).max(0.0) * fraction;
            (
                Rect::from_min_max(rect.min, egui::pos2(rect.right(), at)),
                Rect::from_min_size(egui::pos2(rect.left(), at), vec2(rect.width(), separator)),
                Rect::from_min_max(egui::pos2(rect.left(), at + separator), rect.max),
            )
        }
    }
}

/// The edge of `body` a drop at `pos` splits, or `None` for its center (join the group): a band
/// on each side, a quarter of the body wide but 32 to 160 points.
fn drop_zone(body: Rect, pos: egui::Pos2) -> Option<Side> {
    let band = |length: f32| (length * 0.25).clamp(32.0, 160.0);
    let (w, h) = (band(body.width()), band(body.height()));
    // How deep into its band the pointer is, 0 at the edge and 1 at the inner border.
    let edges = [
        ((pos.x - body.left()) / w, Side::Left),
        ((body.right() - pos.x) / w, Side::Right),
        ((pos.y - body.top()) / h, Side::Top),
        ((body.bottom() - pos.y) / h, Side::Bottom),
    ];
    edges
        .into_iter()
        .filter(|(d, _)| *d < 1.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, side)| side)
}

fn tab_padding(t: &Theme) -> f32 {
    t.metrics.padding_x * 1.25
}

fn close_side(t: &Theme) -> f32 {
    (t.metrics.icon + t.metrics.spacing).min(t.metrics.tab_height)
}

/// The width of a [`flat_tab`] with `label`: that of the label in its wider weight, so a tab does
/// not change when it becomes active, and of the close control.
#[must_use]
pub fn tab_width(ui: &Ui, label: &str, closable: bool) -> f32 {
    let t = tokens(ui);
    let text = [FontFamily::Proportional, fonts::semibold()]
        .map(|family| {
            let font = FontId::new(t.metrics.text_body, family);
            let color = egui::Color32::PLACEHOLDER;
            let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
            galley.size().x
        })
        .into_iter()
        .fold(0.0, f32::max);
    let end = if closable {
        t.metrics.spacing + close_side(&t)
    } else {
        tab_padding(&t)
    };
    tab_padding(&t) + text + end
}

/// Draws one flat tab of the token tab height: `label` (the tab's name, its modified mark
/// included), when `active` in the semibold weight over an accent line, and, when `closable`, an
/// unboxed close mark inside the tab that shows only while the tab is active or hovered. The
/// space of the mark and of the semibold label is always reserved, so nothing shifts. The tab has
/// no fill of its own at rest and sits on any surface. Returns the tab and the close control;
/// `close` and `name` give the close button its accessible name. Without `closable` the second
/// response never clicks.
pub fn flat_tab(
    ui: &mut Ui,
    label: &str,
    name: &str,
    active: bool,
    close: &str,
    closable: bool,
) -> (egui::Response, egui::Response) {
    let t = tokens(ui);
    let (c, m) = (&t.colors, &t.metrics);
    let pad = tab_padding(&t);
    let color = if active { c.text } else { c.text_muted };
    let galley = |ui: &Ui, family: FontFamily| {
        let font = FontId::new(m.text_body, family);
        ui.painter().layout_no_wrap(label.to_owned(), font, color)
    };
    let shown = if active {
        galley(ui, fonts::semibold())
    } else {
        galley(ui, FontFamily::Proportional)
    };
    // The close control is as tall as the tab; its mark and hover fill are a square in it, which
    // stands in the padding at the end.
    let side = close_side(&t);
    let close_space = if closable { side } else { 0.0 };
    let size = vec2(tab_width(ui, label, closable), m.tab_height);
    let text_width = size.x - pad - close_space - if closable { m.spacing } else { pad };
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let tab_rect = Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right() - close_space, rect.bottom()),
    );
    let tab = ui.interact(
        tab_rect,
        ui.next_auto_id().with(("tab", name)),
        Sense::click_and_drag(),
    );
    let x_rect = Rect::from_center_size(
        egui::pos2(rect.right() - side * 0.5, rect.center().y),
        vec2(side, side),
    );
    let x = ui.interact(
        Rect::from_min_max(egui::pos2(tab_rect.right(), rect.top()), rect.max),
        tab.id.with("close"),
        if closable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if closable {
        x.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{close} {name}")));
    }
    tab.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
    // A focused tab or close control shows like a hovered one, so keyboard focus is visible.
    let hot = tab.hovered()
        || x.hovered()
        || tab.has_focus()
        || x.has_focus()
        || ui.rect_contains_pointer(rect);
    let painter = ui.painter();
    if hot && !active {
        painter.rect_filled(rect, 0.0, c.hover);
    }
    let text = Rect::from_min_size(
        egui::pos2(rect.left() + pad, rect.center().y - shown.size().y * 0.5),
        shown.size(),
    );
    if active {
        controls::tab_indicator(
            painter,
            Rect::from_x_y_ranges(
                rect.left() + pad..=rect.left() + pad + text_width,
                rect.y_range(),
            ),
            &t,
        );
    }
    painter.galley(text.min, shown, color);
    if closable && (active || hot) {
        if x.hovered() {
            painter.rect_filled(x_rect, m.radius_control, c.control_hover);
        }
        let mark = if x.hovered() { c.text } else { c.text_muted };
        controls::cross(painter, x_rect, mark);
    }
    controls::focus_ring(painter, &tab, tab_rect, &t);
    controls::focus_ring(painter, &x, x_rect, &t);
    (tab, x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_strip_without_room_keeps_the_active_tab_and_lists_the_rest() {
        let widths = [50.0, 60.0, 70.0, 80.0];
        assert_eq!(fitting(&widths, 3, 260.0, 20.0), [0, 1, 2, 3]);
        assert_eq!(fitting(&widths, 0, 200.0, 20.0), [0, 1, 2]);
        assert_eq!(fitting(&widths, 3, 200.0, 20.0), [0, 3]);
        assert_eq!(fitting(&widths, 2, 10.0, 20.0), [2]);
    }

    #[test]
    fn a_focused_close_control_of_an_inactive_tab_is_drawn() {
        let ctx = egui::Context::default();
        let x_id = std::cell::Cell::new(None);
        let frame = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let (_, x) = flat_tab(ui, "Layers", "Layers", false, "Close", true);
                x_id.set(Some(x.id));
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::Shape::LineSegment { .. }))
                .count()
        };
        // Neither active nor hovered: the close control is hidden.
        assert_eq!(frame(), 0);
        if let Some(id) = x_id.get() {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        frame();
        assert!(frame() >= 2, "the focused close control is not drawn");
    }

    struct Ids;

    impl Localize for Ids {
        fn message(&self, _: &str, _: &[(&str, Value)]) -> Option<String> {
            None
        }
    }

    /// One area of 800 by 600 points: groups "a, b" on the left and "c" on the right.
    struct Rig {
        ctx: egui::Context,
        layout: DockLayout,
        /// The body of each shown panel in the last frame.
        bodies: std::collections::BTreeMap<String, Rect>,
        /// The shapes of the drag layer in the last frame.
        shaded: Vec<Rect>,
        /// The height of a tab strip.
        header: f32,
    }

    impl Rig {
        fn new() -> Self {
            let root = split_beside(tabs(&["a", "b"]), tabs(&["c"]), Side::Right, 0.5);
            let mut rig = Self {
                ctx: egui::Context::default(),
                layout: DockLayout::new(root, Vec::new()).unwrap(),
                bodies: std::collections::BTreeMap::new(),
                shaded: Vec::new(),
                header: 0.0,
            };
            rig.frame(vec![]);
            rig.frame(vec![]);
            rig
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let (layout, bodies) = (&mut self.layout, &mut self.bodies);
            bodies.clear();
            let mut accent = None;
            let header = &mut self.header;
            let mut full = self.ctx.run_ui(input, |ui| {
                let title = |p: &str| p.to_uppercase();
                accent = Some(tokens(ui).colors.accent.gamma_multiply(0.2));
                *header = tokens(ui).metrics.tab_height;
                DockArea::default().show(ui, layout, &Ids, &title, &mut |ui, panel| {
                    bodies.insert(panel.to_owned(), ui.max_rect());
                });
            });
            full.textures_delta.clear();
            self.shaded = full
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if Some(r.fill) == accent => Some(r.rect),
                    _ => None,
                })
                .collect();
        }

        /// The middle of the tab of `panel`, the first or second of its group.
        fn tab(&self, shown: &str, second: bool) -> egui::Pos2 {
            let body = self.bodies[shown];
            let x = if second { 45.0 } else { 12.0 };
            egui::pos2(body.left() + x, body.top() - 12.0)
        }

        /// Presses at `from` and holds the pointer at `to`.
        fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true, Modifiers::NONE)]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![]);
        }

        fn release(&mut self, at: egui::Pos2, modifiers: Modifiers) {
            self.frame(vec![
                egui::Event::ModifiersChanged(modifiers),
                button(at, false, modifiers),
            ]);
            self.frame(vec![]);
        }
    }

    fn button(pos: egui::Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    #[test]
    fn the_shaded_area_is_where_the_dragged_panel_lands() {
        // Right edge of the area, the bottom of the other group and its center.
        for to in [(797.0, 300.0), (600.0, 580.0), (600.0, 300.0)] {
            let to = egui::pos2(to.0, to.1);
            let mut rig = Rig::new();
            let from = rig.tab("a", false);
            rig.drag(from, to);
            let shaded = rig.shaded.clone();
            assert_eq!(shaded.len(), 1, "one area at {to:?}");
            rig.release(to, Modifiers::NONE);
            let body = rig.bodies["a"];
            // The shade is the group as it comes to lie, its tabs included, to the point.
            let group = body.with_min_y(body.top() - rig.header);
            let shade = shaded[0];
            let off = (shade.min - group.min).abs() + (shade.max - group.max).abs();
            assert!(off.max_elem() < 0.5, "{shade:?} {group:?}");
        }
    }

    #[test]
    fn a_top_tab_row_orders_tabs_except_in_its_first_points() {
        for height in [2.0, 6.0, 10.0, 14.0, 17.0, 22.0, 27.0] {
            let mut rig = Rig::new();
            let from = rig.tab("a", false);
            let top = rig.bodies["c"].top() - rig.header;
            let to = egui::pos2(rig.tab("c", false).x, top + height);
            rig.drag(from, to);
            let shade = rig.shaded[0];
            rig.release(to, Modifiers::NONE);
            let body = rig.bodies["a"];
            let group = body.with_min_y(body.top() - rig.header);
            let off = (shade.min - group.min).abs() + (shade.max - group.max).abs();
            assert!(off.max_elem() < 0.5, "{height}: {shade:?} {group:?}");
            let mut after = Vec::new();
            groups(rig.layout.root(), &mut after);
            let joined = after.iter().any(|g| g.len() == 2 && g[1] == "c");
            assert_eq!(
                joined,
                height >= OUTER_EDGE_OVER_TABS,
                "{height}: {after:?}"
            );
        }
    }

    #[test]
    fn a_split_band_is_a_quarter_of_the_group_within_its_limits() {
        let side = |size, x, y| {
            let body = Rect::from_min_size(egui::Pos2::ZERO, size);
            drop_zone(body, egui::pos2(x, y))
        };
        let large = vec2(1200.0, 900.0);
        assert_eq!(side(large, 159.0, 450.0), Some(Side::Left));
        assert_eq!(side(large, 161.0, 450.0), None);
        let small = vec2(100.0, 100.0);
        assert_eq!(side(small, 31.0, 50.0), Some(Side::Left));
        assert_eq!(side(small, 50.0, 50.0), None);
    }

    #[test]
    fn a_tab_drops_at_a_position_floats_with_ctrl_and_stays_after_escape() {
        let mut rig = Rig::new();
        let before = rig.layout.clone();
        let from = rig.tab("a", false);
        let right = rig.tab("c", false);
        rig.drag(from, right);
        rig.frame(vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        rig.release(right, Modifiers::NONE);
        assert_eq!(rig.layout, before);
        // In front of the first tab of the other group.
        rig.drag(from, right - vec2(8.0, 0.0));
        rig.release(right - vec2(8.0, 0.0), Modifiers::NONE);
        let mut groups_after = Vec::new();
        groups(rig.layout.root(), &mut groups_after);
        assert_eq!(
            groups_after,
            [vec!["b".to_owned()], vec!["a".to_owned(), "c".to_owned()]]
        );
        // With Ctrl held the panel gets a window, wherever it is released.
        let from = rig.tab("b", false);
        let middle = egui::pos2(600.0, 300.0);
        rig.drag(from, middle);
        rig.release(middle, Modifiers::CTRL);
        assert_eq!(rig.layout.floating().len(), 1);
        assert_eq!(rig.layout.floating()[0].dock, tabs(&["b"]));
    }

    #[test]
    fn a_split_keeps_the_least_size_of_both_parts() {
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(1003.0, 600.0));
        let (a, b) = (tabs(&["a"]), tabs(&["b"]));
        let (lo, hi) = fraction_bounds(rect, Axis::Horizontal, &a, &b, 3.0);
        assert!(
            (lo - 0.18).abs() < 1e-6 && (hi - 0.82).abs() < 1e-6,
            "{lo} {hi}"
        );
        // Too small for both: in proportion to what each needs.
        let narrow = rect.with_max_x(100.0);
        let (lo, hi) = fraction_bounds(narrow, Axis::Horizontal, &a, &b, 3.0);
        assert!(
            (lo - 0.5).abs() < 1e-6 && (hi - 0.5).abs() < 1e-6,
            "{lo} {hi}"
        );
    }

    fn tabs(names: &[&str]) -> Dock {
        Dock::Tabs {
            tabs: names.iter().map(|s| (*s).to_owned()).collect(),
            active: 0,
        }
    }

    fn sample() -> DockLayout {
        let root = split_beside(
            tabs(&["tree", "layers"]),
            tabs(&["props"]),
            Side::Right,
            0.5,
        );
        DockLayout::new(root, Vec::new()).unwrap()
    }

    #[test]
    fn operations_keep_the_layout_valid() {
        let mut l = sample();
        l.move_panel(
            "props",
            &Target::Tab {
                anchor: "tree".into(),
                index: Some(0),
            },
        )
        .unwrap();
        assert_eq!(
            l.root(),
            &Dock::Tabs {
                tabs: vec!["props".into(), "tree".into(), "layers".into()],
                active: 0
            }
        );
        l.move_panel(
            "layers",
            &Target::Split {
                anchor: "layers".into(),
                side: Side::Bottom,
            },
        )
        .unwrap();
        assert_eq!(l.panels(), ["props", "tree", "layers"]);
        assert!(matches!(
            l.root(),
            Dock::Split {
                axis: Axis::Vertical,
                ..
            }
        ));
        l.float("tree", [10.0, 10.0, 200.0, 100.0]).unwrap();
        assert_eq!(l.floating().len(), 1);
        l.unfloat("tree").unwrap();
        assert!(l.floating().is_empty());
        l.activate("tree").unwrap();
        l.set_fraction(&[], 2.0);
        if let Dock::Split { fraction, .. } = l.root() {
            assert!((fraction - (1.0 - MIN_FRACTION)).abs() < 1e-6);
        }
        for p in ["props", "tree", "layers"] {
            l.close(p).unwrap();
        }
        assert_eq!(l, DockLayout::default());
        l.add("props", &Target::Root { side: Side::Left }).unwrap();
        assert_eq!(l.panels(), ["props"]);
    }

    #[test]
    fn a_panel_docked_at_an_edge_of_the_window_leaves_most_of_it() {
        for (side, wanted) in [(Side::Left, EDGE_SHARE), (Side::Right, 1.0 - EDGE_SHARE)] {
            let mut l = DockLayout::new(tabs(&["view"]), Vec::new()).unwrap();
            l.add("tree", &Target::Root { side }).unwrap();
            let Dock::Split { fraction, .. } = l.root() else {
                panic!("not split");
            };
            assert!((fraction - wanted).abs() < 1e-6);
        }
    }

    #[test]
    fn failed_operations_change_nothing() {
        let mut l = sample();
        let before = l.clone();
        assert_eq!(
            l.add("tree", &Target::Root { side: Side::Left })
                .unwrap_err()
                .code(),
            "ui.dock.panel_duplicate"
        );
        assert_eq!(l.close("nope").unwrap_err().code(), "ui.dock.panel_unknown");
        assert_eq!(
            l.add(
                "x",
                &Target::Split {
                    anchor: "nope".into(),
                    side: Side::Left
                }
            )
            .unwrap_err()
            .code(),
            "ui.dock.panel_unknown"
        );
        assert_eq!(
            l.add("bad id", &Target::Root { side: Side::Left })
                .unwrap_err()
                .code(),
            "ui.dock.invalid"
        );
        assert_eq!(
            l.float("tree", [0.0, 0.0, f32::NAN, 1.0])
                .unwrap_err()
                .code(),
            "ui.dock.invalid"
        );
        // Splitting deeper than the limit fails.
        for i in 0..MAX_DEPTH {
            let _ = l.add(
                &format!("p{i}"),
                &Target::Split {
                    anchor: "props".into(),
                    side: Side::Left,
                },
            );
        }
        let deep = l.clone();
        assert_eq!(
            l.add(
                "last",
                &Target::Split {
                    anchor: "props".into(),
                    side: Side::Left
                }
            )
            .unwrap_err()
            .code(),
            "ui.dock.too_deep"
        );
        assert_eq!(l, deep);
        assert_ne!(l, before);
    }

    #[test]
    fn hostile_node_graphs_are_rejected() {
        let bad = [
            r#"{"root":0,"nodes":[{"kind":"split","axis":"horizontal","fraction":0.5,"first":0,"second":1},{"kind":"tabs","tabs":["a"]}]}"#,
            r#"{"root":0,"nodes":[{"kind":"split","axis":"horizontal","fraction":0.5,"first":1,"second":1},{"kind":"tabs","tabs":["a"]}]}"#,
            r#"{"root":0,"nodes":[{"kind":"tabs","tabs":["a"]},{"kind":"tabs","tabs":["b"]}]}"#,
            r#"{"root":5,"nodes":[]}"#,
            r#"{"root":0,"nodes":[{"kind":"tabs","tabs":["a","a"]}]}"#,
            r#"{"root":0,"nodes":[{"kind":"tabs","tabs":["a"],"active":1}]}"#,
            r#"{"root":0,"nodes":[{"kind":"tabs","tabs":["a"]}],"extra":1}"#,
            r#"{"root":0,"nodes":[{"kind":"tabs","tabs":[]}],"floating":[{"root":0,"rect":[0,0,1,1]}]}"#,
        ];
        for json in bad {
            assert!(serde_json::from_str::<DockLayout>(json).is_err(), "{json}");
        }
        // A chain deeper than the limit.
        let mut nodes = Vec::new();
        for i in 0..=MAX_DEPTH {
            nodes.push(format!(
                r#"{{"kind":"split","axis":"vertical","fraction":0.5,"first":{},"second":{}}}"#,
                2 * i + 1,
                2 * i + 2
            ));
            nodes.push(format!(r#"{{"kind":"tabs","tabs":["p{i}"]}}"#));
        }
        nodes.push(r#"{"kind":"tabs","tabs":["end"]}"#.into());
        // Node 2i is a split whose first child 2i+1 is a group and second 2i+2 the next split.
        let json = format!(r#"{{"root":0,"nodes":[{}]}}"#, nodes.join(","));
        let error = serde_json::from_str::<DockLayout>(&json)
            .unwrap_err()
            .to_string();
        assert!(error.contains("ui.dock.too_deep"), "{error}");
    }

    fn arb_dock(depth: u32) -> impl Strategy<Value = Dock> {
        let leaf = proptest::collection::vec("[a-z][a-z0-9]{0,6}", 1..4)
            .prop_map(|tabs| Dock::Tabs { tabs, active: 0 });
        leaf.prop_recursive(depth, 64, 2, |inner| {
            (
                inner.clone(),
                inner,
                prop_oneof![Just(Axis::Horizontal), Just(Axis::Vertical)],
                0.05f32..0.95,
            )
                .prop_map(|(a, b, axis, fraction)| Dock::Split {
                    axis,
                    fraction,
                    first: Box::new(a),
                    second: Box::new(b),
                })
        })
    }

    #[derive(Debug, Clone, Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum HostileNode {
        Tabs {
            tabs: Vec<String>,
            active: usize,
        },
        Split {
            axis: Axis,
            fraction: f32,
            first: usize,
            second: usize,
        },
    }

    proptest! {
        #[test]
        fn layouts_round_trip(root in arb_dock(6), floats in proptest::collection::vec(arb_dock(2), 0..3)) {
            let floating = floats.into_iter().map(|dock| Floating { dock, rect: [1.0, 2.0, 300.0, 200.0] }).collect();
            if let Ok(layout) = DockLayout::new(root, floating) {
                let json = serde_json::to_string(&layout).unwrap();
                let back: DockLayout = serde_json::from_str(&json).unwrap();
                prop_assert_eq!(back, layout);
            }
        }

        #[test]
        fn hostile_layouts_are_rejected_within_limits(
            nodes in proptest::collection::vec(
                prop_oneof![
                    (proptest::collection::vec("[a-c ]{0,3}", 0..4), 0usize..5)
                        .prop_map(|(tabs, active)| HostileNode::Tabs { tabs, active }),
                    (prop_oneof![Just(Axis::Horizontal), Just(Axis::Vertical)],
                     prop_oneof![Just(f32::NAN), -1.0f32..2.0, Just(f32::MAX)], 0usize..40, 0usize..40)
                        .prop_map(|(axis, fraction, first, second)| HostileNode::Split { axis, fraction, first, second }),
                ],
                0..40,
            ),
            root in 0usize..40,
        ) {
            let json = serde_json::json!({ "root": root, "nodes": nodes });
            if let Ok(layout) = serde_json::from_value::<DockLayout>(json) {
                prop_assert!(layout.check().is_ok());
                prop_assert!(layout.panels().len() <= MAX_PANELS);
            }
        }

        #[test]
        fn random_operations_keep_invariants(ops in proptest::collection::vec((0u8..6, 0usize..6, 0usize..6, 0u8..4), 0..40)) {
            let names = ["a", "b", "c", "d", "e", "f"];
            let sides = [Side::Left, Side::Right, Side::Top, Side::Bottom];
            let mut l = DockLayout::default();
            for (op, p, q, s) in ops {
                let (p, q, side) = (names[p], names[q], sides[usize::from(s)]);
                let _ = match op {
                    0 => l.add(p, &Target::Split { anchor: q.into(), side }),
                    1 => l.add(p, &Target::Root { side }),
                    2 => l.move_panel(p, &Target::Tab { anchor: q.into(), index: Some(1) }),
                    3 => l.close(p),
                    4 => l.float(p, [0.0, 0.0, 10.0, 10.0]),
                    _ => l.unfloat(p),
                };
                prop_assert!(l.check().is_ok());
                let back: DockLayout = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
                prop_assert_eq!(&back, &l);
            }
        }
    }
}
