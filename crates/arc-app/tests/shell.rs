//! Menus and dialogs of the windowed shell through fakes (CORE-APP-009): a menu activation
//! emits the command intent, the open, save and close flows go through the dialog trait into
//! the application model, and panel factories of the wrong type are reported.

#![cfg(feature = "window")]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    reason = "tests"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_app::application::{AppConfig, Application, CloseAnswer, Closed, TabId};
use arc_app::commands;
use arc_app::product::{
    Entry, Extractor, FileType, PathDialog, PathFilter, PathMode, ProductBuilder,
};
use arc_app::recent::RecentFiles;
use arc_app::shell::platform::{self, Done, FileDialogs, NativeMenu};
use arc_app::shell::{
    self, CommandLinePanel, CommandTab, ContextProbe, FrameInput, Request, Shell, ShellConfig,
    UserFiles, ViewportPanel,
};
use arc_base::error::Value;
use arc_base::math::Point3;
use arc_base::{IdGenerator, Limits};
use arc_command::prompt::{Accept, PointDims, Prompt};
use arc_command::{CommandSpec, FixedClock, LineStep, Permission, Session, Surface, UndoBehavior};
use arc_doc::package::{LockOwner, Metadata, Package};
use arc_gpu::scene::{LineItem, LinePath, LineStyle, LineWidth, RenderItem};
use arc_ui::egui::{self, accesskit};
use arc_ui::{
    Dock, DockLayout, DynamicEvent, Entry as MenuEntry, Intent, LineAction, LineStatus, Localize,
    OptionControl, PointerEvent, PointerKind, PromptControls,
};

/// The paths the test command `test.file.export` ran with.
static EXPORTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Names;
impl Localize for Names {
    fn message(&self, id: &str, args: &[(&str, Value)]) -> Option<String> {
        if id == "app-history-command" {
            let (_, Value::Text(text)) = args.iter().find(|(k, _)| *k == "text")? else {
                return None;
            };
            return Some(format!("Command: {text}"));
        }
        if let ("cmd-prompt-param", [("name", Value::Text(name))]) = (id, args) {
            return Some(format!("Enter {name}"));
        }
        Some(
            match id {
                "app-menu-view" => "View",
                "app-workspaces" => "Workspaces",
                "app-workspace-default" => "Default",
                "app-workspace-save-as" => "Save As…",
                "app-workspace-delete" => "Delete",
                "app-workspace-ok" => "OK",
                "app-workspace-import" => "Add from Text…",
                "app-close-save" => "Save",
                "app-close-discard" => "Discard",
                "app-close-cancel" => "Cancel",
                "app-assistant-send" => "Send",
                "app-assistant-stop" => "Stop",
                "app-assistant-settings" => "Model settings",
                "app-assistant-allow-document" => "Allow for This Document",
                "app-assistant-talk" => "Go to the Conversation",
                "app-assistant-message" => "Message",
                "app-assistant-address" => "Address",
                "app-assistant-model" => "Model",
                "app-assistant-save" => "Keep",
                "app-assistant-apply" => "Apply",
                "app-assistant-decline" => "Decline",
                "app-assistant-apply-run" => "Apply 50",
                "app-menu-file" => "File",
                "app-menu-edit" => "Edit",
                "app-command-file-new" => "New",
                "app-command-file-open" => "Open",
                _ => return None,
            }
            .to_owned(),
        )
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("arc-app-shell-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app(data: &Path, extra_panel: bool) -> Application {
    app_with(data, extra_panel, None)
}

/// The application, with a fake interaction controller that records into `seen` when given.
fn app_with(data: &Path, extra_panel: bool, seen: Option<Arc<Mutex<Seen>>>) -> Application {
    let mut b = ProductBuilder::new("arc-shell", "0.1.0")
        .with_types(arc_shell_sample::types().unwrap())
        .with_commands(arc_shell_sample::registry().unwrap());
    commands::register(b.commands_mut()).unwrap();
    b.commands_mut()
        .register(
            CommandSpec::new(
                "test.file.export",
                "test-export",
                "test-export-description",
                |_, p: commands::PathParams| {
                    EXPORTED.lock().unwrap().push(p.path.unwrap_or_default());
                    Ok(())
                },
            )
            .with_exposure([Surface::Ui, Surface::CommandLine])
            .with_undo(UndoBehavior::NotUndoable)
            .with_permissions([Permission::Read]),
        )
        .unwrap();
    b.path_dialog(
        "test.file.export",
        PathDialog {
            mode: PathMode::Save,
            title: "test-export-title".into(),
            filters: vec![PathFilter {
                message_id: "test-export-filter".into(),
                extensions: vec!["txt".into()],
            }],
            default_name: Some("{document}.txt".into()),
        },
    );
    b.file_type(FileType {
        extension: "arc".into(),
        message_id: "shell-file-arc".into(),
        open: true,
        save: true,
    })
    .unwrap();
    b.panel(Entry {
        id: "test.viewport".into(),
        message_id: "test-viewport".into(),
        factory: Arc::new(|| shell::panel(ViewportPanel::new())),
    })
    .unwrap();
    b.panel(Entry {
        id: "test.line".into(),
        message_id: "test-line".into(),
        factory: Arc::new(|| shell::panel(CommandLinePanel)),
    })
    .unwrap();
    b.extractor(Extractor {
        id: "test.point".into(),
        types: vec![arc_shell_sample::POINT.into()],
        factory: Arc::new(|| shell::extractor(|_, _, _| Ok(slow_line()))),
    })
    .unwrap();
    if extra_panel {
        b.panel(Entry {
            id: "test.wrong".into(),
            message_id: "test-wrong".into(),
            factory: Arc::new(|| 7_u32),
        })
        .unwrap();
    }
    if let Some(seen) = seen {
        b.interaction(move || Box::new(FakeController { seen: seen.clone() }));
    }
    application(b, data)
}

/// A line of 2 m at x = 100 that takes several frames to make.
fn slow_line() -> arc_gpu::Extraction {
    std::thread::sleep(Duration::from_millis(300));
    arc_gpu::Extraction {
        items: vec![RenderItem::Lines(LineItem {
            origin: Point3::new(100.0, 0.0, 0.0),
            paths: vec![LinePath {
                points: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
                closed: false,
            }],
            style: LineStyle::round(LineWidth::Screen(1.0)),
            color: arc_base::Color::from_srgb8([0, 0, 0, 255]),
        })],
        ..arc_gpu::Extraction::default()
    }
}

fn application(b: ProductBuilder, data: &Path) -> Application {
    let owner = LockOwner {
        user: "tester".into(),
        host: "test-host".into(),
        application: "arc-shell".into(),
        time_unix_ms: 0,
    };
    let product = b.build(Arc::new(FixedClock(0)), owner).unwrap();
    let next = AtomicU64::new(7 << 32);
    Application::new(
        product,
        AppConfig {
            data_dir: data.to_path_buf(),
            limits: Limits::DEFAULT,
            id_generators: Box::new(move || {
                IdGenerator::seeded(next.fetch_add(1, Ordering::Relaxed))
            }),
            recent: RecentFiles::new(20),
        },
    )
}

fn config() -> ShellConfig {
    let root = Dock::Split {
        axis: arc_ui::Axis::Vertical,
        fraction: 0.8,
        first: Box::new(Dock::Tabs {
            tabs: vec!["test.viewport".into()],
            active: 0,
        }),
        second: Box::new(Dock::Tabs {
            tabs: vec!["test.line".into()],
            active: 0,
        }),
    };
    ShellConfig {
        layout: DockLayout::new(root, Vec::new()).unwrap(),
        menu: shell::default_menu().unwrap(),
        bindings: Vec::new(),
        appearance: arc_ui::Appearance::default(),
        toolbar: Vec::new(),
        command_tabs: Vec::new(),
        offer_contextual_tabs: false,
        quick_access: Vec::new(),
        icons: Vec::new(),
        status: Vec::new(),
        status_text: None,
        display: None,
        overlays: None,
        work_plane: None,
        initial_view: None,
        start_title: None,
        start_items: Vec::new(),
        seed: 1,
    }
}

#[derive(Default)]
struct FakeDialogs {
    open: Option<PathBuf>,
    save: Option<PathBuf>,
    close: Vec<CloseAnswer>,
    asked: Vec<String>,
    /// The extensions and the name of the last save dialog.
    offered: (Vec<String>, Option<String>),
    path: Option<PathBuf>,
    /// The platform has no native question dialog.
    no_question: bool,
}

impl FileDialogs for FakeDialogs {
    fn pick_open(&mut self, types: &[FileType]) -> Option<PathBuf> {
        self.asked.push(format!("open {}", types.len()));
        self.open.clone()
    }

    fn pick_save(&mut self, types: &[FileType], name: Option<&str>) -> Option<PathBuf> {
        self.asked.push("save".into());
        let types = types.iter().map(|t| t.extension.clone()).collect();
        self.offered = (types, name.map(str::to_owned));
        self.save.clone()
    }

    fn pick_path(&mut self, _: &PathDialog, name: Option<&str>) -> Option<PathBuf> {
        self.asked
            .push(format!("path {}", name.unwrap_or_default()));
        self.path.clone()
    }

    fn can_ask(&self) -> bool {
        !self.no_question
    }

    fn ask_close(&mut self, _: &str) -> CloseAnswer {
        self.asked.push("close".into());
        if self.close.is_empty() {
            CloseAnswer::Cancel
        } else {
            self.close.remove(0)
        }
    }
}

/// A native menu that records what it shows and activates items on request.
#[derive(Default)]
struct FakeMenu {
    shown: Vec<String>,
    activated: Vec<String>,
}

fn ids(entries: &[MenuEntry], out: &mut Vec<String>) {
    for e in entries {
        match e {
            MenuEntry::Command(view) => out.push(view.id.clone()),
            MenuEntry::Submenu { entries, .. } => ids(entries, out),
            MenuEntry::Separator => {}
        }
    }
}

impl NativeMenu for FakeMenu {
    fn install(&mut self, entries: &[MenuEntry]) -> bool {
        ids(entries, &mut self.shown);
        true
    }

    fn poll(&mut self) -> Vec<Intent> {
        self.activated.drain(..).map(Intent::new).collect()
    }
}

struct Run {
    /// Whether the shell asked for another frame.
    busy: bool,
    requests: Vec<Request>,
    nodes: Vec<accesskit::Node>,
}

fn frame(
    shell: &mut Shell,
    app: &mut Application,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    menu_intents: Vec<Intent>,
    native_menu: bool,
) -> Run {
    let images = BTreeMap::new();
    let mut out = shell.frame(
        app,
        ctx,
        FrameInput {
            raw: egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..Default::default()
            },
            time: 1.0,
            localize: &Names,
            language: "en",
            images: &images,
            menu_intents,
            native_menu,
        },
    );
    out.full.textures_delta.clear();
    let nodes = out
        .full
        .platform_output
        .accesskit_update
        .map(|u| u.nodes.into_iter().map(|(_, n)| n).collect())
        .unwrap_or_default();
    Run {
        busy: out.busy,
        requests: out.requests,
        nodes,
    }
}

fn click(node: &accesskit::Node) -> Vec<egui::Event> {
    let b = node.bounds().unwrap();
    let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(at), button(true), button(false)]
}

fn button<'a>(nodes: &'a [accesskit::Node], name: &str) -> &'a accesskit::Node {
    nodes
        .iter()
        .find(|n| n.role() == accesskit::Role::Button && n.label() == Some(name))
        .unwrap_or_else(|| panic!("no button {name}"))
}

#[test]
fn native_menu_activation_emits_the_command_intent() {
    let dir = TempDir::new("native-menu");
    let mut app = app(&dir.0, false);
    let mut shell = Shell::new(&app, config(), None);
    let mut menu = FakeMenu::default();
    let entries = shell.menu_entries(&app, &Names);
    assert!(menu.install(&entries));
    assert!(menu.shown.contains(&commands::FILE_NEW.to_owned()));
    assert_eq!(menu.shown.len(), 9, "{:?}", menu.shown);

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    menu.activated.push(commands::FILE_NEW.into());
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), menu.poll(), true);
    assert_eq!(app.tabs().len(), 1);
    assert!(run.requests.is_empty());
    // With a native menu bar, the egui menu bar is not drawn.
    assert!(run.nodes.iter().all(|n| n.label() != Some("File")));
}

#[test]
fn egui_menu_bar_activation_emits_the_command_intent() {
    let dir = TempDir::new("egui-menu");
    let mut app = app(&dir.0, false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let file = button(&run.nodes, "File");
    frame(&mut shell, &mut app, &ctx, click(file), Vec::new(), false);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let new = button(&run.nodes, "New");
    frame(&mut shell, &mut app, &ctx, click(new), Vec::new(), false);
    assert_eq!(app.tabs().len(), 1);
}

#[test]
fn open_save_and_close_go_through_the_dialogs_into_the_application() {
    let dir = TempDir::new("dialogs");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    let mut dialogs = FakeDialogs::default();
    let step = |shell: &mut Shell, app: &mut Application, command: &str| {
        frame(
            shell,
            app,
            &ctx,
            Vec::new(),
            vec![Intent::new(command)],
            false,
        )
        .requests
    };

    // Open without a path asks the dialog; a cancelled dialog changes nothing.
    assert_eq!(
        step(&mut shell, &mut app, commands::FILE_OPEN),
        [Request::OpenDialog]
    );
    let done =
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::OpenDialog).unwrap();
    assert_eq!(done, Done::Cancelled);
    assert!(app.tabs().is_empty());

    // A new document saved through the save dialog, then opened through the open dialog.
    step(&mut shell, &mut app, commands::FILE_NEW);
    let tab = app.active().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let mut create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [1.0, 2.0, 3.0]}),
    );
    create.seed = 1;
    app.invoke(tab, &session, create).unwrap();
    let requests = step(&mut shell, &mut app, commands::FILE_SAVE);
    assert_eq!(requests, [Request::SaveDialog(tab)]);
    let file = dir.0.join("saved.arc");
    dialogs.save = Some(file.clone());
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &requests[0]).unwrap(),
        Done::Saved
    );
    assert_eq!(app.tab(tab).unwrap().path(), Some(file.as_path()));

    // Closing a clean tab asks nothing; the open dialog then opens the file.
    assert!(step(&mut shell, &mut app, commands::FILE_CLOSE).is_empty());
    assert!(app.tabs().is_empty());
    dialogs.open = Some(file.clone());
    let done =
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::OpenDialog).unwrap();
    let Done::Opened(opened) = done else {
        panic!("{done:?}")
    };
    assert_eq!(app.tab(opened).unwrap().document().snapshot().len(), 1);
    assert_eq!(dialogs.asked, ["open 1", "save", "open 1"]);

    // A dirty tab asks before closing: cancel keeps it, discard closes it.
    // Another seed: the reopened document starts at the revision the first point was made at.
    let mut second = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [0.0, 0.0, 0.0]}),
    );
    second.seed = 2;
    app.invoke(opened, &session, second).unwrap();
    let requests = step(&mut shell, &mut app, commands::FILE_CLOSE);
    assert_eq!(requests, [Request::AskClose(opened)]);
    dialogs.close = vec![CloseAnswer::Cancel];
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &requests[0]).unwrap(),
        Done::Closed(Closed::Cancelled)
    );
    assert_eq!(app.tabs().len(), 1);
    // Full screen is the window's matter: the shell only passes it on.
    assert_eq!(
        step(&mut shell, &mut app, commands::FULL_SCREEN),
        [Request::FullScreen]
    );
    // Quit asks for the dirty tab; discarding ends the application.
    assert_eq!(
        step(&mut shell, &mut app, commands::APP_QUIT),
        [Request::Quit]
    );
    dialogs.close = vec![CloseAnswer::Discard];
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::Quit).unwrap(),
        Done::Quit
    );
    assert!(app.tabs().is_empty());
    assert!(shell.errors().is_empty(), "{:?}", shell.errors());
}

#[test]
fn a_file_of_a_type_that_is_only_read_is_saved_as_another_type() {
    let dir = TempDir::new("read-only-type");
    let mut b = ProductBuilder::new("arc-shell", "0.1.0")
        .with_types(arc_shell_sample::types().unwrap())
        .with_commands(arc_shell_sample::registry().unwrap());
    commands::register(b.commands_mut()).unwrap();
    b.package_extension("arc");
    for (extension, save) in [("arc", true), ("old", false), ("own", true)] {
        b.file_type(FileType {
            extension: extension.into(),
            message_id: "shell-file-arc".into(),
            open: true,
            save,
        })
        .unwrap();
    }
    for extension in ["old", "own"] {
        let format = arc_app::product::NativeFormat::new(
            |_, config, _| {
                let document = arc_doc::Document::open(
                    arc_doc::Snapshot::empty(Arc::new(arc_shell_sample::types()?)),
                    Arc::new(arc_doc::graph::Evaluators::new()),
                    config,
                )?;
                Ok(arc_app::product::Opened {
                    document,
                    banners: vec![
                        arc_app::application::Banner::new("test-note").with("count", 2_i64),
                    ],
                })
            },
            |_, path, _| {
                std::fs::write(path, "own")
                    .map_err(|_| arc_base::Error::new(arc_app::codes::FILE_UNSUPPORTED_TYPE))
            },
        );
        b.opener(extension, format).unwrap();
    }
    let mut app = application(b, &dir.0.join("data"));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    let old = dir.0.join("plan.old");
    std::fs::write(&old, "old").unwrap();
    let own = dir.0.join("plan.own");
    let mut dialogs = FakeDialogs {
        save: Some(own.clone()),
        close: vec![CloseAnswer::Save],
        ..FakeDialogs::default()
    };

    // Save asks for a file, with the types this document can become and a name of the first.
    let tab = app.open(&old).unwrap();
    // What the reader has to say stands above the document until it is saved elsewhere.
    let notes = |app: &Application| {
        let banners = app.tab(tab).unwrap().banners();
        banners.iter().map(|b| b.message_id).collect::<Vec<_>>()
    };
    assert_eq!(notes(&app), ["app-document-unprotected", "test-note"]);
    let save = vec![Intent::new(commands::FILE_SAVE)];
    let requests = frame(&mut shell, &mut app, &ctx, Vec::new(), save, false).requests;
    assert_eq!(requests, [Request::SaveDialog(tab)]);
    let done = platform::carry_out(&mut shell, &mut app, &mut dialogs, &requests[0]).unwrap();
    assert_eq!(done, Done::Saved);
    let offered = (vec!["own".to_owned()], Some("plan.own".to_owned()));
    assert_eq!(dialogs.offered, offered);
    assert_eq!(app.tab(tab).unwrap().path(), Some(own.as_path()));
    assert!(!app.needs_target(tab).unwrap());
    assert_eq!(notes(&app), ["app-document-unprotected"]);
    platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::AskClose(tab)).unwrap();

    // Closing with changes asks for a file as well, and the file that was read stays as it was.
    let tab = app.open(&old).unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let layer = serde_json::json!({"name": "a"});
    let layer = arc_command::Invocation::new("shell.layer.create", layer);
    app.invoke(tab, &session, layer).unwrap();
    dialogs.offered = Default::default();
    dialogs.close = vec![CloseAnswer::Save];
    let close = Request::AskClose(tab);
    let done = platform::carry_out(&mut shell, &mut app, &mut dialogs, &close).unwrap();
    assert_eq!(done, Done::Closed(Closed::Closed));
    assert_eq!(dialogs.offered, offered);
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "old");
}

#[test]
fn save_of_a_new_document_on_close_asks_for_a_file() {
    let dir = TempDir::new("close-save");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let tab = app.new_document().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    app.invoke(
        tab,
        &session,
        arc_command::Invocation::new("shell.layer.create", serde_json::json!({"name": "a"})),
    )
    .unwrap();
    let mut dialogs = FakeDialogs {
        close: vec![CloseAnswer::Save],
        save: Some(dir.0.join("new.arc")),
        ..FakeDialogs::default()
    };
    let done =
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::AskClose(tab)).unwrap();
    assert_eq!(done, Done::Closed(Closed::Closed));
    assert!(dir.0.join("new.arc").exists());
    assert_eq!(dialogs.asked, ["close", "save"]);
}

#[test]
fn factories_of_the_wrong_type_are_reported() {
    let dir = TempDir::new("factory");
    let app = app(&dir.0, true);
    let shell = Shell::new(&app, config(), None);
    assert_eq!(
        shell
            .errors()
            .iter()
            .map(arc_base::Error::code)
            .collect::<Vec<_>>(),
        ["app.product.invalid_id"]
    );
}

/// What the fake controller saw.
#[derive(Default)]
struct Seen {
    lines: Vec<String>,
    clicks: usize,
    /// The `frame` calls the controller got.
    frames: usize,
    /// For each pointer event: whether the tab is read-only and whether the session has `edit`.
    access: Vec<(bool, bool)>,
    /// For each `closing` call: the tab and whether its document was still open.
    closings: Vec<(TabId, bool)>,
    /// The commands of `Invoke` actions.
    invoked: Vec<String>,
    /// The document path the controller read at each call.
    paths: Vec<Option<PathBuf>>,
    /// The language, the decimal separator and the session's `app.language` of the last line.
    context: Option<(String, char, Option<serde_json::Value>)>,
    /// An idle controller shows no prompt, no option and no history, and has no selection of its
    /// own.
    idle: bool,
    /// When set, the prompt asks to enter this value.
    asks: Option<String>,
    /// The controller leaves undo, redo and clearing the selection to the shell.
    leaves_edit_to_shell: bool,
    /// The controller's history and the sequence number of its first line, when set.
    history: Option<(u64, Vec<String>)>,
    /// The Escape actions (`Cancel`) the controller got.
    cancels: usize,
    /// The double clicks the controller was told of.
    doubles: usize,
    /// The keys and typed text the controller was offered.
    keys: Vec<(Option<egui::Key>, Option<String>)>,
    /// The labels of the context menu the controller offers; none opens no menu.
    menu: Vec<String>,
    /// The camera change the controller asks for next.
    view: Option<shell::ViewRequest>,
    /// The picture the controller asks for next.
    picture: Option<shell::PictureRequest>,
    /// The selection the controller reports as its own.
    selection: Option<Vec<arc_base::ObjectId>>,
    /// `InteractionOutput::plain`.
    plain: bool,
    /// The tab's selection at the last `frame` call.
    tab_selection: Vec<arc_base::ObjectId>,
    /// The pieces of work the controller has left.
    work: usize,
    /// The question of `Interaction::unfinished`.
    unfinished: Option<&'static str>,
}

/// A controller that keeps a prompt, one option and one history line, consumes viewport clicks
/// and records submitted lines.
struct FakeController {
    seen: Arc<Mutex<Seen>>,
}

impl shell::Interaction for FakeController {
    fn pointer(&mut self, cx: &shell::InteractionContext<'_>, event: &PointerEvent) -> bool {
        let mut seen = self.seen.lock().unwrap();
        let edit = cx.session().permissions.contains(&Permission::Edit);
        seen.access.push((cx.read_only(), edit));
        if event.kind == PointerKind::DoubleClick {
            seen.doubles += 1;
        }
        if event.kind == PointerKind::Click {
            seen.clicks += 1;
            return true;
        }
        false
    }

    fn frame(&mut self, cx: &shell::InteractionContext<'_>) {
        if cx.document().is_ok() {
            let mut seen = self.seen.lock().unwrap();
            seen.frames += 1;
            seen.tab_selection = cx.selection().to_vec();
        }
    }

    fn advance(&mut self, cx: &shell::InteractionContext<'_>) -> arc_base::Result<bool> {
        let mut seen = self.seen.lock().unwrap();
        if seen.work > 0 {
            seen.work -= 1;
            seen.lines.push("worked".into());
            if seen.work == 0 {
                cx.ask(Intent::new(commands::FILE_NEW));
            }
        }
        Ok(seen.work > 0)
    }

    fn dynamic(&mut self, _: &shell::InteractionContext<'_>, _: &DynamicEvent) {}

    fn key(
        &mut self,
        _: &shell::InteractionContext<'_>,
        input: &shell::KeyInput,
    ) -> shell::KeyReply {
        self.seen
            .lock()
            .unwrap()
            .keys
            .push((input.key, input.text.clone()));
        match (input.key, input.text.as_deref()) {
            (Some(egui::Key::Tab), _) | (None, Some("w")) => shell::KeyReply::Consumed,
            (None, Some("x")) => shell::KeyReply::Text("xy".into()),
            _ => shell::KeyReply::Pass,
        }
    }

    fn input_changed(
        &mut self,
        _: &shell::InteractionContext<'_>,
        text: &str,
    ) -> Option<LineAction> {
        (text == "q").then(|| LineAction::Submit("resolved".into()))
    }

    fn context_menu(&self, _: &shell::InteractionContext<'_>) -> Vec<shell::ContextEntry> {
        let menu = self.seen.lock().unwrap().menu.clone();
        menu.iter()
            .map(|label| shell::ContextEntry::command(label.clone(), "test.menu"))
            .collect()
    }

    fn unfinished(&self, _: &shell::InteractionContext<'_>) -> Option<&'static str> {
        self.seen.lock().unwrap().unfinished
    }

    fn take_view(&mut self) -> Option<shell::ViewRequest> {
        self.seen.lock().unwrap().view.take()
    }

    fn take_picture(&mut self) -> Option<shell::PictureRequest> {
        self.seen.lock().unwrap().picture.take()
    }

    fn handles(&self, command: &str) -> bool {
        !self.seen.lock().unwrap().leaves_edit_to_shell
            && matches!(
                command,
                commands::EDIT_UNDO | commands::EDIT_REDO | commands::SELECT_CLEAR
            )
    }

    fn closing(&mut self, cx: &shell::InteractionContext<'_>) {
        let open = cx.document().is_ok();
        self.seen.lock().unwrap().closings.push((cx.tab(), open));
    }

    fn line(
        &mut self,
        cx: &shell::InteractionContext<'_>,
        action: LineAction,
    ) -> arc_base::Result<()> {
        let mut seen = self.seen.lock().unwrap();
        seen.paths.push(cx.document_path().map(Path::to_path_buf));
        seen.context = Some((
            cx.language().to_owned(),
            cx.decimal_separator(),
            cx.session().setting(commands::LANGUAGE_SETTING),
        ));
        match action {
            LineAction::Submit(text) if text == "ask" => {
                cx.ask(Intent::new(commands::FILE_NEW));
            }
            LineAction::Submit(text) => seen.lines.push(text),
            LineAction::Invoke(intent) => {
                // `test.ends` stands for a command that ends what the controller asked.
                seen.idle |= intent.command == "test.ends";
                seen.invoked.push(intent.command);
            }
            LineAction::Cancel => {
                seen.cancels += 1;
                seen.idle = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn output(&self) -> shell::InteractionOutput {
        let (idle, history, selection, plain) = {
            let seen = self.seen.lock().unwrap();
            let (history, selection) = (seen.history.clone(), seen.selection.clone());
            (seen.idle, history, selection, seen.plain)
        };
        if idle {
            return shell::InteractionOutput {
                selection,
                plain,
                ..shell::InteractionOutput::default()
            };
        }
        shell::InteractionOutput {
            status: LineStatus {
                active: true,
                answers: 0,
                has_selection: false,
                has_last: false,
            },
            prompt: Some({
                let asks = self.seen.lock().unwrap().asks.clone();
                let id = if asks.is_some() {
                    "cmd-prompt-param"
                } else {
                    "test-prompt"
                };
                let dims = PointDims::Two;
                let prompt = Prompt::new("point", id, Accept::Point { dims });
                match asks {
                    Some(value) => prompt.with_arg("name", value),
                    None => prompt,
                }
            }),
            options: PromptControls {
                options: vec![OptionControl {
                    id: "yes".into(),
                    label: "test-option-yes".into(),
                    shortcut: Some('y'),
                    tooltip: None,
                    selected: false,
                }],
                parameters: Vec::new(),
            },
            history: history
                .clone()
                .map_or_else(|| vec!["test-history-line".into()], |h| h.1),
            history_first: history.map_or(0, |h| h.0),
            ..shell::InteractionOutput::default()
        }
    }
}

fn open_new_document(shell: &mut Shell, app: &mut Application, ctx: &egui::Context) {
    let run = frame(shell, app, ctx, Vec::new(), Vec::new(), false);
    let file = button(&run.nodes, "File");
    frame(shell, app, ctx, click(file), Vec::new(), false);
    let run = frame(shell, app, ctx, Vec::new(), Vec::new(), false);
    let new = button(&run.nodes, "New");
    frame(shell, app, ctx, click(new), Vec::new(), false);
}

fn text_input(nodes: &[accesskit::Node]) -> &accesskit::Node {
    nodes
        .iter()
        .find(|n| n.role() == accesskit::Role::TextInput)
        .unwrap_or_else(|| panic!("no text input"))
}

fn shows(nodes: &[accesskit::Node], text: &str) -> bool {
    nodes
        .iter()
        .any(|n| n.label() == Some(text) || n.value() == Some(text))
}

#[test]
fn a_controller_works_on_from_frame_to_frame_without_input() {
    let dir = TempDir::new("advance");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    let tab = app.active();

    seen.lock().unwrap().work = 2;
    let next = |shell: &mut Shell, app: &mut Application| {
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false).busy
    };
    // More is left after the first piece, so another frame is asked for.
    assert!(next(&mut shell, &mut app));
    assert_eq!(seen.lock().unwrap().lines, ["worked"]);
    assert_eq!(app.active(), tab);
    // What the controller asks for during the work is carried out.
    next(&mut shell, &mut app);
    assert_eq!(seen.lock().unwrap().lines, ["worked", "worked"]);
    assert_ne!(app.active(), tab);
}

#[test]
fn a_registered_controller_owns_the_command_panel_option_bar_and_viewport_clicks() {
    let dir = TempDir::new("controller");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);

    // The controller's prompt, history and option are what the panel and the option bar show. The
    // panel's input row is pinned to the bottom and measured by the first frame, so the buttons
    // are where a click lands from the second one on.
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(shows(&run.nodes, "test-prompt"));
    assert!(shows(&run.nodes, "test-history-line"));
    let option = button(&run.nodes, "test-option-yes (y)");
    // The options are in the strip under the tool rows, and the status line says the prompt.
    assert!(option.bounds().unwrap().y1 < 120.0, "{:?}", option.bounds());
    assert!(run.nodes.iter().any(|n| {
        let text = n.label().or_else(|| n.value());
        text.is_some_and(|t| t.starts_with("test-prompt \u{b7} "))
    }));

    // A click in the viewport goes to the controller, which consumes it.
    let at = egui::pos2(200.0, 200.0);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let click_viewport = vec![egui::Event::PointerMoved(at), press(true), press(false)];
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click_viewport,
        Vec::new(),
        false,
    );
    assert_eq!(seen.lock().unwrap().clicks, 1);
    // The status line follows the prompt when only one of its arguments changes.
    for value in ["<0>", "<5>"] {
        seen.lock().unwrap().asks = Some(value.to_owned());
        let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        assert!(run.nodes.iter().any(|n| {
            let text = n.label().or_else(|| n.value()).unwrap_or_default();
            text.starts_with(&format!("Enter {value} \u{b7} "))
        }));
    }
    seen.lock().unwrap().asks = None;
    // The controller was given every frame of the viewport, with the document open.
    assert!(seen.lock().unwrap().frames >= 3);

    // The option button submits its identifier to the controller.
    frame(&mut shell, &mut app, &ctx, click(option), Vec::new(), false);
    assert_eq!(seen.lock().unwrap().lines, ["yes"]);

    // A typed line is submitted by Enter, in the frame after the text was typed.
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click(text_input(&run.nodes)),
        Vec::new(),
        false,
    );
    let typed = vec![egui::Event::Text("hello".into())];
    frame(&mut shell, &mut app, &ctx, typed, Vec::new(), false);
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut shell, &mut app, &ctx, vec![enter], Vec::new(), false);
    assert_eq!(seen.lock().unwrap().lines, ["yes", "hello"]);
    assert_eq!(seen.lock().unwrap().clicks, 1);
}

/// Types `text` into the command line and presses Enter.
fn submit(shell: &mut Shell, app: &mut Application, ctx: &egui::Context, text: &str) {
    let run = frame(shell, app, ctx, Vec::new(), Vec::new(), false);
    frame(
        shell,
        app,
        ctx,
        click(text_input(&run.nodes)),
        Vec::new(),
        false,
    );
    let typed = vec![egui::Event::Text(text.into())];
    frame(shell, app, ctx, typed, Vec::new(), false);
    let enter = key(egui::Key::Enter, egui::Modifiers::NONE);
    frame(shell, app, ctx, vec![enter], Vec::new(), false);
}

#[test]
fn command_line_steps_do_not_repeat_identifier_streams() {
    let dir = TempDir::new("line-seeds");
    let mut app = app(&dir.0, false);
    let tab = app.new_document().unwrap();
    let mut shell_config = config();
    shell_config.seed = 0x8453_F605_A661_A24B;
    let mut shell = Shell::new(&app, shell_config, None);
    let mut requests = Vec::new();

    for _ in 0..7 {
        let preset = serde_json::json!({"position": [0.0, 0.0, 0.0]})
            .as_object()
            .unwrap()
            .clone();
        shell
            .line_step(
                &mut app,
                LineStep::Start {
                    command: "shell.point.create",
                    preset,
                },
                &mut requests,
            )
            .unwrap();
    }

    assert_eq!(app.tab(tab).unwrap().document().snapshot().len(), 7);
}

#[test]
fn the_shell_carries_out_its_commands_and_a_controller_gets_the_rest() {
    let dir = TempDir::new("shell-commands");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(app.tabs().len(), 1);

    // A shell command typed on the controlled line is the shell's.
    submit(&mut shell, &mut app, &ctx, commands::FILE_NEW);
    assert_eq!(app.tabs().len(), 2);
    assert!(seen.lock().unwrap().lines.is_empty());

    // Typed parameters reach the shell's command line too.
    let file = dir.0.join("typed.arc");
    submit(
        &mut shell,
        &mut app,
        &ctx,
        &format!("{} path={}", commands::FILE_SAVE_AS, file.display()),
    );
    assert!(file.exists());
    assert!(seen.lock().unwrap().lines.is_empty());

    // A controller asks for a shell command through its context.
    submit(&mut shell, &mut app, &ctx, "ask");
    assert_eq!(app.tabs().len(), 3);

    // A menu command is started the way a toolbar button's is: through the controller, with the
    // language and the decimal separator in its context; a shell command from the menu is not.
    let menu = vec![
        Intent::new("shell.layer.create"),
        Intent::new(commands::FILE_NEW),
    ];
    frame(&mut shell, &mut app, &ctx, Vec::new(), menu, false);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.invoked, ["shell.layer.create"]);
    assert_eq!(app.tabs().len(), 4);
    let (language, separator, setting) = seen.context.clone().unwrap();
    assert_eq!((language.as_str(), separator), ("en", '.'));
    assert_eq!(setting, Some(serde_json::json!("en")));
}

#[test]
fn undo_goes_to_the_controller_that_claims_it_and_to_the_shell_otherwise() {
    for leaves in [false, true] {
        let dir = TempDir::new("claims");
        let seen = Arc::new(Mutex::new(Seen {
            idle: true,
            leaves_edit_to_shell: leaves,
            ..Seen::default()
        }));
        let mut app = app_with(&dir.0, false, Some(seen.clone()));
        let mut shell = Shell::new(&app, config(), None);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        open_new_document(&mut shell, &mut app, &ctx);
        frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        let tab = app.active().unwrap();
        let session = Session::new(Surface::Ui, [Permission::Edit]);
        app.invoke(
            tab,
            &session,
            arc_command::Invocation::new(
                "shell.point.create",
                serde_json::json!({"position": [0.0, 0.0, 0.0]}),
            ),
        )
        .unwrap();
        let steps = |app: &Application| app.tab(tab).unwrap().document().undo_step_list(10).len();
        assert_eq!(steps(&app), 1);
        let undo = vec![Intent::new(commands::EDIT_UNDO)];
        frame(&mut shell, &mut app, &ctx, Vec::new(), undo, false);
        let invoked = seen.lock().unwrap().invoked.clone();
        if leaves {
            assert!(invoked.is_empty(), "the shell undoes it");
            assert_eq!(steps(&app), 0);
        } else {
            assert_eq!(invoked, [commands::EDIT_UNDO]);
            assert_eq!(steps(&app), 1, "the controller owns undo");
        }
    }
}

#[test]
fn escape_clears_the_selection_of_a_controlled_tab_at_once() {
    let dir = TempDir::new("escape");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        leaves_edit_to_shell: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let tab = app.active().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let created = app
        .invoke(
            tab,
            &session,
            arc_command::Invocation::new(
                "shell.point.create",
                serde_json::json!({"position": [0.0, 0.0, 0.0]}),
            ),
        )
        .unwrap();
    let point: arc_base::ObjectId = created.value["id"].as_str().unwrap().parse().unwrap();
    let mut requests = Vec::new();
    let select = Intent::new(commands::SELECT_SET)
        .with("objects", arc_ui::object_list(&[point]))
        .with("mode", "replace");
    shell.dispatch(&mut app, select, &mut requests).unwrap();
    assert_eq!(shell.view(tab).unwrap().selection(), [point]);

    // The controller reports no selection of its own: Escape sees the tab's and clears it.
    let escape = key(egui::Key::Escape, egui::Modifiers::NONE);
    frame(&mut shell, &mut app, &ctx, vec![escape], Vec::new(), false);
    assert!(shell.view(tab).unwrap().selection().is_empty());
}

#[test]
fn the_tab_selection_follows_the_controllers_own_and_a_selection_made_elsewhere_reaches_it() {
    let dir = TempDir::new("own-selection");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    let tab = app.active().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let point = || -> arc_base::ObjectId {
        let create = arc_command::Invocation::new(
            "shell.point.create",
            serde_json::json!({"position": [0.0, 0.0, 0.0]}),
        );
        let created = app.invoke(tab, &session, create).unwrap();
        created.value["id"].as_str().unwrap().parse().unwrap()
    };
    let (picked, listed) = (point(), point());
    seen.lock().unwrap().selection = Some(vec![picked]);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(shell.view(tab).unwrap().selection(), [picked]);

    let select = Intent::new(commands::SELECT_SET)
        .with("objects", arc_ui::object_list(&[listed]))
        .with("mode", "replace");
    shell.dispatch(&mut app, select, &mut Vec::new()).unwrap();
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(seen.lock().unwrap().tab_selection, [listed]);
}

#[test]
fn a_plain_output_takes_the_highlight_off_the_viewport_and_keeps_the_selection() {
    let gpu = arc_gpu::Gpu::new(&arc_gpu::GpuSettings::default()).unwrap();
    let dir = TempDir::new("plain");
    let picked = arc_base::IdGenerator::seeded(1).generate();
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        plain: true,
        selection: Some(vec![picked]),
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), Some(gpu));
    let ctx = egui::Context::default();
    let tab = app.new_document().unwrap();
    // Whether the viewport draws a frame because its highlight changed.
    let mut changes = |plain: bool| {
        seen.lock().unwrap().plain = plain;
        let highlighted = (0..100).any(|_| {
            frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
            shell.settle(&app, shell::WAIT);
            std::thread::sleep(std::time::Duration::from_millis(5));
            let frames = shell.viewport_frames();
            frames.iter().any(|(_, f)| f.reasons.highlight)
        });
        assert_eq!(shell.view(tab).unwrap().selection(), [picked]);
        highlighted
    };
    assert!(!changes(true), "highlighted although plain");
    assert!(changes(false), "not highlighted");
}

fn owner(user: &str) -> LockOwner {
    LockOwner {
        user: user.into(),
        host: "test-host".into(),
        application: "arc-shell".into(),
        time_unix_ms: 0,
    }
}

#[test]
fn a_controller_sees_the_read_only_state_of_its_tab_and_no_edit_permission_on_it() {
    let dir = TempDir::new("read-only-controller");
    let path = dir.0.join("shared.arc");
    drop(Package::create(&path, &Metadata::default(), &owner("holder")).unwrap());
    // The holder opens the package first, so the second application opens it read-only.
    let holder_seen = Arc::new(Mutex::new(Seen::default()));
    let mut holder = app_with(&dir.0.join("holder"), false, Some(holder_seen.clone()));
    holder.open(&path).unwrap();
    let reader_seen = Arc::new(Mutex::new(Seen::default()));
    let mut reader = app_with(&dir.0.join("reader"), false, Some(reader_seen.clone()));
    reader.open(&path).unwrap();
    assert!(
        reader
            .active()
            .is_some_and(|t| reader.tab(t).unwrap().is_read_only())
    );

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let at = egui::pos2(200.0, 200.0);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let click_viewport = || vec![egui::Event::PointerMoved(at), press(true), press(false)];

    let mut holder_shell = Shell::new(&holder, config(), None);
    frame(
        &mut holder_shell,
        &mut holder,
        &ctx,
        click_viewport(),
        Vec::new(),
        false,
    );
    let mut reader_shell = Shell::new(&reader, config(), None);
    frame(
        &mut reader_shell,
        &mut reader,
        &ctx,
        click_viewport(),
        Vec::new(),
        false,
    );

    let holder_access = holder_seen.lock().unwrap().access.clone();
    let reader_access = reader_seen.lock().unwrap().access.clone();
    assert!(!holder_access.is_empty() && !reader_access.is_empty());
    // An editable tab: not read-only, and the session keeps `edit`.
    assert!(holder_access.iter().all(|a| *a == (false, true)));
    // A read-only tab: read-only, and the session has no `edit`.
    assert!(reader_access.iter().all(|a| *a == (true, false)));
}

#[test]
fn without_a_controller_the_shell_shows_its_own_command_line() {
    let dir = TempDir::new("no-controller");
    let mut app = app(&dir.0, false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(!shows(&run.nodes, "test-prompt"));
    assert!(!shows(&run.nodes, "test-option-yes (y)"));
}

#[test]
fn closing_reaches_the_controller_once_while_its_document_is_open() {
    let dir = TempDir::new("closing");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0.join("data"), false, Some(Arc::clone(&seen)));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    let mut dialogs = FakeDialogs::default();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    // A command frame, then an idle frame: the view, and with it the controller, of a new tab
    // is made by the frame after the one that opened it.
    let run = |shell: &mut Shell, app: &mut Application, command: &str| {
        let requests = frame(
            shell,
            app,
            &ctx,
            Vec::new(),
            vec![Intent::new(command)],
            false,
        )
        .requests;
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
        requests
    };

    // A dirty tab asks first; a cancelled close does not reach the controller.
    run(&mut shell, &mut app, commands::FILE_NEW);
    let dirty = app.active().unwrap();
    let mut create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [1.0, 2.0, 3.0]}),
    );
    create.seed = 1;
    app.invoke(dirty, &session, create).unwrap();
    dialogs.close = vec![CloseAnswer::Cancel];
    let request = Request::AskClose(dirty);
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &request).unwrap(),
        Done::Closed(Closed::Cancelled)
    );
    assert!(seen.lock().unwrap().closings.is_empty());

    // Discarding closes it: the controller is told once, with the document still open.
    dialogs.close = vec![CloseAnswer::Discard];
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &request).unwrap(),
        Done::Closed(Closed::Closed)
    );
    assert_eq!(seen.lock().unwrap().closings, [(dirty, true)]);
    assert!(app.tab(dirty).is_err());

    // A clean tab closed by the close command, then quitting with a clean tab left.
    run(&mut shell, &mut app, commands::FILE_NEW);
    let clean = app.active().unwrap();
    assert!(run(&mut shell, &mut app, commands::FILE_CLOSE).is_empty());
    run(&mut shell, &mut app, commands::FILE_NEW);
    let quit = app.active().unwrap();
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &Request::Quit).unwrap(),
        Done::Quit
    );
    assert_eq!(
        seen.lock().unwrap().closings,
        [(dirty, true), (clean, true), (quit, true)]
    );
    assert!(app.tabs().is_empty());
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn a_key_the_product_binds_runs_once_and_the_command_line_does_not_run_it_again() {
    let dir = TempDir::new("one-key");
    let mut app = app(&dir.0, false);
    let mut config = config();
    config.bindings = vec![arc_ui::Binding {
        keys: "Ctrl+Z".into(),
        command: commands::EDIT_UNDO.into(),
    }];
    let mut shell = Shell::new(&app, config, None);
    let ctx = egui::Context::default();
    let tab = app.new_document().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    for seed in 1..=2 {
        let mut create = arc_command::Invocation::new(
            "shell.point.create",
            serde_json::json!({"position": [0.0, 0.0, 0.0]}),
        );
        create.seed = seed;
        app.invoke(tab, &session, create).unwrap();
    }
    assert_eq!(app.tab(tab).unwrap().document().undo_step_list(10).len(), 2);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..egui::Modifiers::NONE
    };
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![key(egui::Key::Z, ctrl)],
        Vec::new(),
        false,
    );
    let document = app.tab(tab).unwrap().document();
    assert_eq!(
        document.undo_step_list(10).len(),
        1,
        "one key press, one step"
    );
}

#[test]
fn the_keys_of_the_command_line_work_while_its_panel_is_hidden() {
    let dir = TempDir::new("hidden-line");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        leaves_edit_to_shell: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let tab = app.new_document().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [0.0, 0.0, 0.0]}),
    );
    let created = app.invoke(tab, &session, create).unwrap();
    let point: arc_base::ObjectId = created.value["id"].as_str().unwrap().parse().unwrap();
    // A line typed before leaves the field a cursor at its start.
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    submit(&mut shell, &mut app, &ctx, "first");
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    shell.layout_mut().close("test.line").unwrap();
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let select = Intent::new(commands::SELECT_SET)
        .with("objects", arc_ui::object_list(&[point]))
        .with("mode", "replace");
    shell.dispatch(&mut app, select, &mut Vec::new()).unwrap();
    let press = |shell: &mut Shell, app: &mut Application, event: egui::Event| {
        frame(shell, app, &ctx, vec![event], Vec::new(), false)
    };

    // Escape clears the selection and Ctrl+Z undoes, and the panel stays away.
    let none = egui::Modifiers::NONE;
    press(&mut shell, &mut app, key(egui::Key::Escape, none));
    assert!(shell.view(tab).unwrap().selection().is_empty());
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..none
    };
    press(&mut shell, &mut app, key(egui::Key::Z, ctrl));
    let steps = app.tab(tab).unwrap().document().undo_step_list(10).len();
    assert_eq!(steps, 0);
    assert!(!shell.layout().contains("test.line"));

    // Typed text brings the panel back with the text in it, and Enter submits it.
    press(&mut shell, &mut app, egui::Event::Text("h".into()));
    assert!(shell.layout().contains("test.line"));
    press(&mut shell, &mut app, egui::Event::Text("i".into()));
    press(&mut shell, &mut app, key(egui::Key::Enter, none));
    assert_eq!(seen.lock().unwrap().lines, ["first", "hi"]);
}

/// After a typed line the empty command field still has the keyboard: a bound Delete is for the
/// selection then, and for the text while there is some.
#[test]
fn delete_after_a_typed_line_runs_its_binding_and_not_while_text_is_in_the_line() {
    let dir = TempDir::new("delete-key");
    let mut app = app(&dir.0, false);
    let mut config = config();
    config.bindings = vec![arc_ui::Binding {
        keys: "Delete".into(),
        command: commands::EDIT_UNDO.into(),
    }];
    let mut shell = Shell::new(&app, config, None);
    let ctx = egui::Context::default();
    let tab = app.new_document().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let mut create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [0.0, 0.0, 0.0]}),
    );
    create.seed = 1;
    app.invoke(tab, &session, create).unwrap();
    let mut press = |events: Vec<egui::Event>| {
        frame(&mut shell, &mut app, &ctx, events, Vec::new(), false);
        frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        let document = app.tab(tab).unwrap().document();
        (document.undo_step_list(10).len(), ctx.text_edit_focused())
    };
    let none = egui::Modifiers::NONE;
    press(Vec::new());
    assert_eq!(press(vec![egui::Event::Text("nothing".into())]), (1, true));
    assert_eq!(press(vec![key(egui::Key::Delete, none)]), (1, true));
    assert_eq!(press(vec![key(egui::Key::Enter, none)]), (1, true));
    assert_eq!(press(vec![key(egui::Key::Delete, none)]).0, 0);
}

/// Starts the test command without a path, as a menu entry would, on a new document.
fn export_request(shell: &mut Shell, app: &mut Application, ctx: &egui::Context) -> Request {
    open_new_document(shell, app, ctx);
    let mut run = frame(
        shell,
        app,
        ctx,
        Vec::new(),
        vec![Intent::new("test.file.export")],
        false,
    );
    assert_eq!(run.requests.len(), 1);
    run.requests.remove(0)
}

#[test]
fn a_path_dialog_request_runs_the_command_with_the_chosen_path() {
    let dir = TempDir::new("path-dialog");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let request = export_request(&mut shell, &mut app, &ctx);
    let Request::PathDialog { dialog, then, .. } = &request else {
        panic!("{request:?}");
    };
    assert_eq!(then.command, "test.file.export");
    assert_eq!(dialog.mode, PathMode::Save);

    // A cancelled dialog runs nothing.
    let mut dialogs = FakeDialogs::default();
    let before = EXPORTED.lock().unwrap().len();
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &request).unwrap(),
        Done::Cancelled
    );
    assert_eq!(EXPORTED.lock().unwrap().len(), before);
    assert_eq!(dialogs.asked, ["path untitled.txt"]);

    // The chosen file becomes the command's `path`.
    let chosen = dir.0.join("out.txt");
    dialogs.path = Some(chosen.clone());
    assert_eq!(
        platform::carry_out(&mut shell, &mut app, &mut dialogs, &request).unwrap(),
        Done::Ran
    );
    assert!(
        EXPORTED
            .lock()
            .unwrap()
            .contains(&chosen.to_string_lossy().into_owned())
    );
}

#[test]
fn a_controller_reads_the_document_path_after_the_first_save() {
    let dir = TempDir::new("doc-path");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0.join("data"), false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    let tab = app.active().unwrap();
    let start = |shell: &mut Shell, app: &mut Application| {
        frame(
            shell,
            app,
            &ctx,
            Vec::new(),
            vec![Intent::new("test.other")],
            false,
        );
    };
    start(&mut shell, &mut app);
    let file = dir.0.join("doc.arc");
    app.save_as(tab, &file).unwrap();
    start(&mut shell, &mut app);
    assert_eq!(seen.lock().unwrap().paths, [None, Some(file)]);
}

#[test]
fn the_history_echoes_typed_lines_and_keeps_earlier_results() {
    let dir = TempDir::new("echo");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    submit(&mut shell, &mut app, &ctx, "no.such.command");
    submit(&mut shell, &mut app, &ctx, "also.missing");
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(shows(&run.nodes, "Command: no.such.command"));
    assert!(shows(&run.nodes, "Command: also.missing"));
}

/// Dirties the active document with a point.
fn dirty(app: &mut Application) -> TabId {
    let tab = app.active().unwrap();
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    let mut create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [1.0, 2.0, 3.0]}),
    );
    create.seed = 1;
    app.invoke(tab, &session, create).unwrap();
    tab
}

#[test]
fn the_window_asks_to_save_discard_or_keep_when_no_dialog_can() {
    let dir = TempDir::new("window-close");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut dialogs = FakeDialogs {
        no_question: true,
        ..FakeDialogs::default()
    };
    open_new_document(&mut shell, &mut app, &ctx);
    let file = dir.0.join("kept.arc");
    let tab = app.active().unwrap();
    app.save_as(tab, &file).unwrap();
    dirty(&mut app);
    let ask = |shell: &mut Shell, app: &mut Application, dialogs: &mut FakeDialogs| {
        let request = Request::AskClose(tab);
        assert_eq!(
            platform::carry_out(shell, app, dialogs, &request).unwrap(),
            Done::Asking
        );
        // The first frame measures the modal; the buttons are where a click lands from the next.
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false).nodes
    };

    // Cancel keeps the document, unsaved.
    let nodes = ask(&mut shell, &mut app, &mut dialogs);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click(button(&nodes, "Cancel")),
        Vec::new(),
        false,
    );
    assert!(app.tab(tab).unwrap().is_dirty());
    assert!(dialogs.asked.is_empty());

    // Save writes the file, then closes.
    let nodes = ask(&mut shell, &mut app, &mut dialogs);
    let before = std::fs::metadata(&file).unwrap().modified().unwrap();
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click(button(&nodes, "Save")),
        Vec::new(),
        false,
    );
    assert!(app.tab(tab).is_err());
    assert!(std::fs::metadata(&file).unwrap().modified().unwrap() >= before);

    // Discard closes without saving.
    open_new_document(&mut shell, &mut app, &ctx);
    let tab = dirty(&mut app);
    let request = Request::AskClose(tab);
    platform::carry_out(&mut shell, &mut app, &mut dialogs, &request).unwrap();
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let nodes = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false).nodes;
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click(button(&nodes, "Discard")),
        Vec::new(),
        false,
    );
    assert!(app.tab(tab).is_err());
}

/// The labels of a frame in drawing order.
fn labels(nodes: &[accesskit::Node]) -> Vec<&str> {
    nodes
        .iter()
        .filter_map(|n| n.label().or_else(|| n.value()))
        .collect()
}

#[test]
fn an_answer_completes_its_prompt_line_and_stays_in_place_when_the_controller_drops_lines() {
    let dir = TempDir::new("answer");
    let seen = Arc::new(Mutex::new(Seen {
        history: Some((0, vec!["h0".into(), "h1".into()])),
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0.join("data"), false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    submit(&mut shell, &mut app, &ctx, "x");
    // The controller drops its oldest line and adds one: the answer stays between h1 and h2.
    seen.lock().unwrap().history = Some((1, vec!["h1".into(), "h2".into()]));
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    // Lines are placed by their position in the panel.
    let top = |text: &str| {
        run.nodes
            .iter()
            .find(|n| n.label() == Some(text) || n.value() == Some(text))
            .and_then(accesskit::Node::bounds)
            .map(|b| b.y0)
            .unwrap_or_else(|| panic!("{text}"))
    };
    assert!(top("h1") < top("test-prompt: x"));
    assert!(top("test-prompt: x") < top("h2"));
}

#[test]
fn a_command_that_changed_the_document_says_it_is_done_and_escape_at_a_prompt_says_cancel() {
    let dir = TempDir::new("done");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    submit(
        &mut shell,
        &mut app,
        &ctx,
        r#"shell.point.create position=[1,2,3]"#,
    );
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(shows(
        &run.nodes,
        "Command: shell.point.create position=[1,2,3]"
    ));
    // The command's label is unresolved here, so only the message of the completion line shows.
    assert!(
        shows(&run.nodes, "app-history-ran"),
        "{:?}",
        labels(&run.nodes)
    );
}

#[test]
fn keys_over_the_viewport_go_to_the_controller() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("keys", &[]);
    // Away from the viewport (over the command line) nothing is offered.
    let typed = |text: &str| egui::Event::Text(text.into());
    let tab = key(egui::Key::Tab, egui::Modifiers::NONE);
    let low = egui::pos2(400.0, 590.0);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(low)],
        Vec::new(),
        false,
    );
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![tab.clone()],
        Vec::new(),
        false,
    );
    assert!(seen.lock().unwrap().keys.is_empty());

    // Over the viewport the controller is offered Tab and the typed text, in order.
    let over = egui::pos2(200.0, 200.0);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(over)],
        Vec::new(),
        false,
    );
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![tab, typed("w"), typed("x"), typed("q")],
        Vec::new(),
        false,
    );
    let keys = seen.lock().unwrap().keys.clone();
    assert_eq!(
        keys,
        [
            (Some(egui::Key::Tab), None),
            (None, Some("w".into())),
            (None, Some("x".into())),
            (None, Some("q".into())),
        ]
    );
}

#[test]
fn the_platforms_copy_and_paste_events_reach_the_controller_as_keys() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("copy", &[]);
    let over = egui::pos2(200.0, 200.0);
    let moved = vec![egui::Event::PointerMoved(over)];
    frame(&mut shell, &mut app, &ctx, moved, Vec::new(), false);
    let events = vec![egui::Event::Copy, egui::Event::Paste("x".into())];
    frame(&mut shell, &mut app, &ctx, events, Vec::new(), false);
    assert_eq!(
        seen.lock().unwrap().keys,
        [(Some(egui::Key::C), None), (Some(egui::Key::V), None)]
    );
}

/// A controlled shell with an open document, whose controller offers the context menu `menu`.
fn controlled(
    name: &str,
    menu: &[&str],
) -> (TempDir, Arc<Mutex<Seen>>, Application, Shell, egui::Context) {
    let dir = TempDir::new(name);
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        menu: menu.iter().map(|m| (*m).to_owned()).collect(),
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    (dir, seen, app, shell, ctx)
}

#[test]
fn closing_a_tab_with_unfinished_work_asks_although_the_document_is_unchanged() {
    let (_dir, seen, mut app, mut shell, _ctx) = controlled("unfinished", &[]);
    seen.lock().unwrap().unfinished = Some("app-dialog-unsaved");
    let tab = app.active().unwrap();
    assert!(!app.tab(tab).unwrap().is_dirty());
    let mut dialogs = FakeDialogs {
        close: vec![CloseAnswer::Cancel, CloseAnswer::Discard],
        ..FakeDialogs::default()
    };
    let close = Request::AskClose(tab);
    let done = platform::carry_out(&mut shell, &mut app, &mut dialogs, &close).unwrap();
    assert_eq!(done, Done::Closed(Closed::Cancelled));
    assert_eq!(app.tabs().len(), 1);
    let done = platform::carry_out(&mut shell, &mut app, &mut dialogs, &close).unwrap();
    assert_eq!(done, Done::Closed(Closed::Closed));
    assert!(app.tabs().is_empty());
}

#[test]
fn a_secondary_click_opens_the_controllers_menu_and_a_double_click_reaches_it() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("menu", &["test-enter", "test-cancel"]);
    let over = egui::pos2(200.0, 200.0);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(over)],
        Vec::new(),
        false,
    );
    // A secondary click opens the menu; choosing an entry reaches the controller as a command.
    let secondary = |pressed| egui::Event::PointerButton {
        pos: over,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![secondary(true), secondary(false)],
        Vec::new(),
        false,
    );
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(shows(&run.nodes, "test-cancel"));
    // Escape closes the menu and is nothing else: the controller gets no Cancel from it.
    let escape = key(egui::Key::Escape, egui::Modifiers::NONE);
    frame(&mut shell, &mut app, &ctx, vec![escape], Vec::new(), false);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(!shows(&run.nodes, "test-cancel"));
    assert_eq!(seen.lock().unwrap().cancels, 0);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![secondary(true), secondary(false)],
        Vec::new(),
        false,
    );
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let entry = button(&run.nodes, "test-enter");
    frame(&mut shell, &mut app, &ctx, click(entry), Vec::new(), false);
    assert_eq!(seen.lock().unwrap().invoked, ["test.menu"]);

    // Two quick primary clicks at one place are told as a double click after the second click.
    let elsewhere = egui::pos2(500.0, 300.0);
    let primary = |pressed| egui::Event::PointerButton {
        pos: elsewhere,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let events = vec![
        egui::Event::PointerMoved(elsewhere),
        primary(true),
        primary(false),
    ];
    frame(&mut shell, &mut app, &ctx, events, Vec::new(), false);
    assert_eq!(seen.lock().unwrap().doubles, 0);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![primary(true), primary(false)],
        Vec::new(),
        false,
    );
    assert_eq!(seen.lock().unwrap().doubles, 1);

    // A controller without entries opens no menu.
    seen.lock().unwrap().menu.clear();
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![secondary(true), secondary(false)],
        Vec::new(),
        false,
    );
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(!shows(&run.nodes, "test-cancel"));
}

#[test]
fn text_typed_in_the_command_line_can_be_resolved_at_once_by_the_controller() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("resolve", &[]);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    frame(
        &mut shell,
        &mut app,
        &ctx,
        click(text_input(&run.nodes)),
        Vec::new(),
        false,
    );
    frame(
        &mut shell,
        &mut app,
        &ctx,
        vec![egui::Event::Text("q".into())],
        Vec::new(),
        false,
    );
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(seen.lock().unwrap().lines, ["resolved"]);
    // The input was cleared: a later frame does not resolve it again.
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(seen.lock().unwrap().lines.len(), 1);
}

#[test]
fn a_shell_command_that_cancels_a_controller_prompt_says_cancel() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("cancel-by-shell", &[]);
    seen.lock().unwrap().idle = false;
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let first = app.active().unwrap();
    submit(&mut shell, &mut app, &ctx, commands::FILE_NEW);
    assert_eq!(seen.lock().unwrap().cancels, 1);
    app.activate(first).unwrap();
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(
        shows(&run.nodes, "app-history-cancel"),
        "{:?}",
        labels(&run.nodes)
    );
}

#[test]
fn a_menu_command_that_ends_a_controller_prompt_says_cancel_before_its_line() {
    let (_dir, seen, mut app, mut shell, ctx) = controlled("cancel-by-menu", &[]);
    seen.lock().unwrap().idle = false;
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    // A command that keeps the prompt says nothing.
    let keeps = vec![Intent::new("shell.layer.create")];
    frame(&mut shell, &mut app, &ctx, Vec::new(), keeps, false);
    let ends = vec![Intent::new("test.ends")];
    frame(&mut shell, &mut app, &ctx, Vec::new(), ends, false);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let labels = labels(&run.nodes);
    // A visible line is a label node and its text run: count the labels.
    let cancels: Vec<_> = run
        .nodes
        .iter()
        .filter(|n| n.role() == accesskit::Role::Label)
        .filter(|n| n.value().is_some_and(|v| v.contains("app-history-cancel")))
        .collect();
    assert_eq!(cancels.len(), 1, "{labels:?}");
    let at = |text: &str| labels.iter().position(|l| l.contains(text));
    assert!(at("app-history-cancel") < at("test.ends"), "{labels:?}");
}

/// A drag with Shift and the middle button over the viewport from `at` (an orbit), over three
/// frames. Two drags in a row start apart, so the second press is no double click (zoom extents).
fn orbit(shell: &mut Shell, app: &mut Application, ctx: &egui::Context, at: egui::Pos2) {
    let to = at + egui::vec2(60.0, 25.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Middle,
        pressed,
        modifiers: egui::Modifiers::SHIFT,
    };
    let moved = egui::Event::PointerMoved(to);
    frame(
        shell,
        app,
        ctx,
        vec![egui::Event::PointerMoved(at), button(at, true)],
        Vec::new(),
        false,
    );
    frame(shell, app, ctx, vec![moved], Vec::new(), false);
    frame(shell, app, ctx, vec![button(to, false)], Vec::new(), false);
}

#[test]
fn a_plan_request_looks_straight_down_and_locks_rotation_until_a_camera_request() {
    let dir = TempDir::new("plan-camera");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let tab = app.active().unwrap();
    let camera = |shell: &Shell| *shell.view(tab).unwrap().camera();
    // Without a lock an orbit turns the camera.
    let first = camera(&shell);
    orbit(&mut shell, &mut app, &ctx, egui::pos2(200.0, 200.0));
    let before = camera(&shell);
    assert!((before.forward() - first.forward()).norm() > 1e-3);

    seen.lock().unwrap().view = Some(shell::ViewRequest::Plan {
        a: [0.0, 0.0],
        b: [10.0, 4.0],
        z: 3.0,
    });
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let plan = camera(&shell);
    assert!((plan.forward() - arc_base::math::Vector3::new(0.0, 0.0, -1.0)).norm() < 1e-9);
    assert!((plan.up() - arc_base::math::Vector3::y()).norm() < 1e-9);
    let target = plan.target();
    assert!((target.x - 5.0).abs() < 1e-9 && (target.y - 2.0).abs() < 1e-9);
    assert!((target.z - 3.0).abs() < 1e-9);
    let arc_geom::view::Projection::Orthographic { height } = plan.projection() else {
        panic!("not orthographic");
    };
    // The rectangle fits, with a narrow margin: 4 m tall at least, never twice the larger side.
    assert!((4.0..20.0).contains(&height), "{height}");

    // The orientation is locked: an orbit leaves the camera as it was.
    orbit(&mut shell, &mut app, &ctx, egui::pos2(320.0, 260.0));
    assert_eq!(camera(&shell).forward(), plan.forward());
    assert_eq!(camera(&shell).up(), plan.up());

    // A camera request puts the earlier camera back and releases the lock.
    seen.lock().unwrap().view = Some(shell::ViewRequest::Camera(before));
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(camera(&shell), before);
    orbit(&mut shell, &mut app, &ctx, egui::pos2(200.0, 200.0));
    assert!((camera(&shell).forward() - before.forward()).norm() > 1e-3);
}

#[test]
fn a_facing_request_looks_along_its_direction_and_locks_rotation() {
    let dir = TempDir::new("facing-camera");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0, false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    open_new_document(&mut shell, &mut app, &ctx);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let tab = app.active().unwrap();
    let camera = |shell: &Shell| *shell.view(tab).unwrap().camera();
    // A section looking north at a 12 m wide, 6 m tall drawing around (5, 2, 3).
    seen.lock().unwrap().view = Some(shell::ViewRequest::Facing {
        center: [5.0, 2.0, 3.0],
        forward: [0.0, 2.0, 0.0],
        up: [0.0, 0.0, 1.0],
        size: [12.0, 6.0],
    });
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let facing = camera(&shell);
    assert!((facing.forward() - arc_base::math::Vector3::y()).norm() < 1e-9);
    assert!((facing.up() - arc_base::math::Vector3::z()).norm() < 1e-9);
    assert!((facing.target() - arc_base::math::Point3::new(5.0, 2.0, 3.0)).norm() < 1e-9);
    assert!(matches!(
        facing.projection(),
        arc_geom::view::Projection::Orthographic { .. }
    ));
    orbit(&mut shell, &mut app, &ctx, egui::pos2(320.0, 260.0));
    assert_eq!(camera(&shell).forward(), facing.forward());
}

#[test]
fn product_icons_are_checked_with_the_starter_set() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><rect width='8' height='8'/></svg>";
    let icon = |name: &str, source: &str| (name.to_owned(), source.to_owned());
    assert!(shell::check_icons(&[icon("wall", svg)]).is_ok());
    let code = |icons: &[(String, String)]| shell::check_icons(icons).unwrap_err().code();
    assert_eq!(code(&[icon("wall", "not svg")]), "ui.icon.invalid");
    assert_eq!(code(&[icon("Wall", svg)]), "ui.icon.invalid");
    assert_eq!(code(&[icon("check", svg)]), "ui.icon.duplicate");
    let many: Vec<(String, String)> = (0..=arc_ui::icons::MAX_ICONS)
        .map(|i| icon(&format!("i{i}"), svg))
        .collect();
    assert_eq!(code(&many), "ui.icon.too_many");
}

#[test]
fn an_error_with_no_document_open_is_posted_as_a_notification() {
    let dir = TempDir::new("no-tab-report");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    let open = Intent::new(commands::FILE_OPEN).with("path", "notes.unsupported");
    frame(&mut shell, &mut app, &ctx, Vec::new(), vec![open], false);
    assert!(app.tabs().is_empty());
    assert_eq!(shell.errors().len(), 1);
    let posted: Vec<_> = shell.notifications().active().collect();
    assert_eq!(posted.len(), 1, "{posted:?}");
    assert_eq!(posted[0].severity, arc_ui::Severity::Error);
}

#[test]
fn the_command_line_stays_with_no_document_and_runs_the_application_commands() {
    let dir = TempDir::new("idle-line");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(app.tabs().is_empty());
    text_input(&run.nodes);
    // A document command reports that no document is open and is echoed in the history.
    submit(&mut shell, &mut app, &ctx, "test.file.export path=a.txt");
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(shows(&run.nodes, "Command: test.file.export path=a.txt"));
    assert_eq!(shell.errors().len(), 1);
    assert_eq!(shell.errors()[0].code(), "app.document.unknown");
    // An application command runs from the same line.
    submit(&mut shell, &mut app, &ctx, "app.file.new");
    assert_eq!(app.tabs().len(), 1);
}

#[test]
fn an_application_command_typed_with_no_document_takes_its_inline_path() {
    let dir = TempDir::new("idle-open");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    submit(
        &mut shell,
        &mut app,
        &ctx,
        "app.file.open path=notes.unsupported",
    );
    // The path reached the open command (it is not a dialog request) and failed on its type.
    assert!(app.tabs().is_empty());
    assert_eq!(shell.errors().len(), 1, "{:?}", shell.errors());
    assert_ne!(shell.errors()[0].code(), "app.document.unknown");
}

#[test]
fn a_document_that_was_never_shown_does_not_keep_the_shell_busy() {
    // Needs a device: without one no viewport takes the extraction's results.
    let gpu = arc_gpu::Gpu::new(&arc_gpu::GpuSettings::default()).unwrap();
    let dir = TempDir::new("hidden-tab");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), Some(gpu));
    let ctx = egui::Context::default();
    app.new_document().unwrap();
    app.new_document().unwrap();
    let mut busy = true;
    for _ in 0..200 {
        frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        shell.settle(&app, Duration::from_millis(100));
        busy = shell.busy();
        if !busy {
            break;
        }
    }
    assert!(!busy, "the hidden document asks for frames for ever");
}

#[test]
fn a_request_for_the_extents_waits_for_the_first_object_to_be_drawn() {
    let gpu = arc_gpu::Gpu::new(&arc_gpu::GpuSettings::default()).unwrap();
    let dir = TempDir::new("late-extents");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0.join("data"), false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), Some(gpu));
    let ctx = egui::Context::default();
    let tab = app.new_document().unwrap();
    let mut step = |app: &mut Application| {
        frame(&mut shell, app, &ctx, Vec::new(), Vec::new(), false);
        std::thread::sleep(Duration::from_millis(10));
        (
            shell.busy(),
            shell.view(tab).unwrap().camera().target() - Point3::new(100.0, 0.0, 0.0),
        )
    };
    for _ in 0..200 {
        if !step(&mut app).0 {
            break;
        }
    }
    let create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [100.0, 0.0, 0.0]}),
    );
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    app.invoke(tab, &session, create).unwrap();
    seen.lock().unwrap().view = Some(shell::ViewRequest::Extents);
    let framed = (0..500).any(|_| step(&mut app).1.norm() < 1e-6);
    assert!(framed, "the request ended before the object was drawn");
}

#[test]
fn a_controller_gets_a_picture_of_the_view_in_its_own_size() {
    let gpu = arc_gpu::Gpu::new(&arc_gpu::GpuSettings::default()).unwrap();
    let dir = TempDir::new("picture");
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut app = app_with(&dir.0.join("data"), false, Some(seen.clone()));
    let mut shell = Shell::new(&app, config(), Some(gpu));
    let ctx = egui::Context::default();
    let tab = app.new_document().unwrap();
    let create = arc_command::Invocation::new(
        "shell.point.create",
        serde_json::json!({"position": [5.0, 0.0, 0.0]}),
    );
    let session = Session::new(Surface::Ui, [Permission::Edit]);
    app.invoke(tab, &session, create).unwrap();
    seen.lock().unwrap().view = Some(shell::ViewRequest::Extents);
    for _ in 0..200 {
        frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        shell.settle(&app, shell::WAIT);
        if !shell.busy() {
            break;
        }
    }
    let camera = *shell.view(tab).unwrap().camera();
    let (sender, receiver) = std::sync::mpsc::channel();
    seen.lock().unwrap().picture = Some(shell::PictureRequest {
        frame: camera,
        width: 90,
        height: 40,
        background: arc_base::Color::new(0.0, 0.0, 1.0, 1.0),
        done: Box::new(move |image| sender.send(image).unwrap()),
    });
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let image = receiver.recv_timeout(shell::WAIT).unwrap().unwrap();
    assert_eq!((image.width, image.height), (90, 40));
    assert_eq!(image.pixel(0, 0), Some([0, 0, 255, 255]));
    assert!(image.rgba8.chunks(4).any(|p| p != [0, 0, 255, 255]));
    // A camera that moves by itself leaves the one before it to return to.
    let moved = arc_gpu::navigation::zoom_at(&camera, 0.5, &camera.target()).unwrap();
    seen.lock().unwrap().view = Some(shell::ViewRequest::Follow(moved));
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert_eq!(*shell.view(tab).unwrap().camera(), moved);
}

#[test]
fn a_new_device_after_a_loss_draws_the_open_document_again() {
    let gpu = arc_gpu::Gpu::new(&arc_gpu::GpuSettings::default()).unwrap();
    let dir = TempDir::new("new-device");
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), Some(gpu.clone()));
    let ctx = egui::Context::default();
    app.new_document().unwrap();
    let settle = |shell: &mut Shell, app: &mut Application| {
        for _ in 0..200 {
            frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
            shell.settle(app, shell::WAIT);
            if !shell.busy() {
                break;
            }
        }
        shell.viewport_frames()
    };
    let before = settle(&mut shell, &mut app);
    assert_eq!(before.len(), 1);
    shell.replace_gpu(&app, gpu.recreate().unwrap());
    assert!(shell.viewport_frames().is_empty());
    let after = settle(&mut shell, &mut app);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].0, before[0].0);
    assert!(shell.errors().is_empty(), "{:?}", shell.errors());
}

#[test]
fn the_start_screen_starts_with_a_product_entry_and_edits_the_recent_list() {
    let dir = TempDir::new("start-screen");
    let seen = Arc::new(Mutex::new(Seen {
        idle: true,
        ..Seen::default()
    }));
    let mut app = app_with(&dir.0.join("data"), false, Some(seen.clone()));
    for name in ["one.arc", "two.arc"] {
        app.recent_mut().touch(&dir.0.join(name));
    }
    let mut config = config();
    config.start_items = vec![arc_app::shell::StartItem {
        label: "test-design".into(),
        description: "test-design-description".into(),
        icon: "plus".into(),
        intent: Intent::new("test.design"),
    }];
    let mut shell = Shell::new(&app, config, None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut press = |app: &mut Application, name: &str| {
        // The block takes its place once its height is known.
        for _ in 0..3 {
            frame(&mut shell, app, &ctx, Vec::new(), Vec::new(), false);
        }
        let run = frame(&mut shell, app, &ctx, Vec::new(), Vec::new(), false);
        let events = click(button(&run.nodes, name));
        frame(&mut shell, app, &ctx, events, Vec::new(), false);
        frame(&mut shell, app, &ctx, Vec::new(), Vec::new(), false);
    };
    press(&mut app, "app-start-pin: one.arc");
    let list = |app: &Application| -> Vec<(String, bool)> {
        let name = |e: &arc_app::recent::RecentEntry| e.path.file_name().unwrap().to_owned();
        app.recent()
            .iter()
            .map(|e| (name(e).into_string().unwrap(), e.pinned))
            .collect()
    };
    assert_eq!(
        list(&app),
        [("one.arc".into(), true), ("two.arc".into(), false)]
    );
    press(&mut app, "app-start-forget: two.arc");
    assert_eq!(list(&app), [("one.arc".into(), true)]);
    assert!(app.tabs().is_empty());
    press(&mut app, "test-design");
    assert_eq!(app.tabs().len(), 1);
    assert_eq!(seen.lock().unwrap().invoked, ["test.design"]);
}

/// Opens View, then Workspaces, then clicks the entry `name` (CORE-UI-002).
fn choose_workspace_entry(
    shell: &mut Shell,
    app: &mut Application,
    ctx: &egui::Context,
    name: &str,
) -> Run {
    let step = |shell: &mut Shell, app: &mut Application, events| {
        frame(shell, app, ctx, events, Vec::new(), false);
        // A dialog takes a frame to size itself before it can be used.
        frame(shell, app, ctx, Vec::new(), Vec::new(), false);
        frame(shell, app, ctx, Vec::new(), Vec::new(), false)
    };
    let shown = step(shell, app, Vec::new());
    let shown = step(shell, app, click(button(&shown.nodes, "View")));
    let submenu = shown
        .nodes
        .iter()
        .find(|n| n.label().is_some_and(|l| l.starts_with("Workspaces")))
        .unwrap();
    let shown = step(shell, app, click(submenu));
    let entry = shown
        .nodes
        .iter()
        .find(|n| n.label() == Some(name))
        .unwrap_or_else(|| panic!("no entry {name}"));
    step(shell, app, click(entry))
}

#[test]
fn a_workspace_is_saved_and_the_last_arrangement_returns_at_the_next_start() {
    let dir = TempDir::new("workspaces");
    let files = || UserFiles {
        settings: dir.0.join("user.toml"),
        recent: dir.0.join("recent.toml"),
    };
    let start = |app: &mut Application| {
        let mut shell = Shell::new(app, config(), None);
        shell.start(app, Some(files()));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        (shell, ctx)
    };
    let mut app = app(&dir.0.join("data"), false);
    let (mut shell, ctx) = start(&mut app);
    let delivered = shell.layout().clone();
    shell.layout_mut().close("test.line").unwrap();
    let changed = shell.layout().clone();

    choose_workspace_entry(&mut shell, &mut app, &ctx, "Save As…");
    let typed = vec![egui::Event::Text("Narrow".into())];
    frame(&mut shell, &mut app, &ctx, typed, Vec::new(), false);
    let enter = vec![key(egui::Key::Enter, egui::Modifiers::NONE)];
    frame(&mut shell, &mut app, &ctx, enter, Vec::new(), false);
    assert_eq!(shell.workspaces().unwrap().active().name(), "Narrow");

    // The built-in one is as delivered; the arrangement of the saved one comes back with it.
    choose_workspace_entry(&mut shell, &mut app, &ctx, "Default");
    assert_eq!(shell.layout(), &delivered);
    choose_workspace_entry(&mut shell, &mut app, &ctx, "Narrow");
    assert_eq!(shell.layout(), &changed);

    let (mut shell, ctx) = start(&mut app);
    assert_eq!(shell.layout(), &changed);
    assert_eq!(shell.workspaces().unwrap().names(), ["Default", "Narrow"]);

    // A dot marks an arrangement that differs from the saved one.
    shell.layout_mut().close("test.viewport").unwrap();
    choose_workspace_entry(&mut shell, &mut app, &ctx, "Narrow \u{2022}");
    assert_eq!(shell.layout(), &changed);

    // A name in use is refused and stays in the dialog; an import gets a number.
    let answer = |shell: &mut Shell, app: &mut Application, entry: &str, typed: egui::Event| {
        choose_workspace_entry(shell, app, &ctx, entry);
        frame(shell, app, &ctx, vec![typed], Vec::new(), false);
        // The dialog may have grown with what was typed.
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
        let dialog = frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
        let ok = click(button(&dialog.nodes, "OK"));
        frame(shell, app, &ctx, ok, Vec::new(), false);
        frame(shell, app, &ctx, Vec::new(), Vec::new(), false)
    };
    let taken = egui::Event::Text("Narrow".into());
    let run = answer(&mut shell, &mut app, "Save As\u{2026}", taken);
    assert_eq!(text_input(&run.nodes).value(), Some("Narrow"));
    let cancel = click(button(&run.nodes, "Cancel"));
    frame(&mut shell, &mut app, &ctx, cancel, Vec::new(), false);
    let text = shell.workspaces().unwrap().export("Narrow").unwrap();
    answer(
        &mut shell,
        &mut app,
        "Add from Text\u{2026}",
        egui::Event::Paste(text),
    );
    assert_eq!(
        shell.workspaces().unwrap().names(),
        ["Default", "Narrow", "Narrow 2"]
    );

    // A long text scrolls: the buttons stay in the window.
    choose_workspace_entry(&mut shell, &mut app, &ctx, "Add from Text\u{2026}");
    let long = vec![egui::Event::Paste("line\n".repeat(36))];
    frame(&mut shell, &mut app, &ctx, long, Vec::new(), false);
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let dialog = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let cancel = button(&dialog.nodes, "Cancel");
    assert!(
        cancel.bounds().unwrap().y1 <= 600.0,
        "{:?}",
        cancel.bounds()
    );
    let cancel = click(cancel);
    frame(&mut shell, &mut app, &ctx, cancel, Vec::new(), false);

    // Delete asks first.
    let dialog = choose_workspace_entry(&mut shell, &mut app, &ctx, "Delete");
    assert_eq!(shell.workspaces().unwrap().names().len(), 3);
    let ok = click(button(&dialog.nodes, "OK"));
    frame(&mut shell, &mut app, &ctx, ok, Vec::new(), false);
    assert_eq!(shell.workspaces().unwrap().names(), ["Default", "Narrow"]);
    assert_eq!(shell.layout(), &delivered);
}

#[test]
fn a_workspace_file_that_cannot_be_read_is_left_alone() {
    let dir = TempDir::new("workspaces-unreadable");
    // A folder where the file belongs: it exists and cannot be read.
    let kept = dir.0.join("workspaces.toml");
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("inside"), "x").unwrap();
    let mut app = app(&dir.0.join("data"), false);
    let mut shell = Shell::new(&app, config(), None);
    let files = UserFiles {
        settings: dir.0.join("user.toml"),
        recent: dir.0.join("recent.toml"),
    };
    shell.start(&mut app, Some(files));
    shell.layout_mut().close("test.line").unwrap();
    shell.save_recent(&app);
    assert!(kept.join("inside").is_file());
}

#[test]
fn a_floating_window_that_moved_keeps_its_place_in_the_arrangement() {
    let dir = TempDir::new("window-place");
    let app = app(&dir.0, false);
    let mut shell = Shell::new(&app, config(), None);
    let floated = [1.0, 2.0, 300.0, 200.0];
    shell.layout_mut().float("test.line", floated).unwrap();
    let id = shell.windows()[0].id.clone();
    shell.place_window(&id, Some([50.0, 60.0]), [320.0, 240.0]);
    let moved = [50.0, 60.0, 320.0, 240.0];
    assert_eq!(shell.layout().floating()[0].rect, moved);
    // A window system that does not say where the window is moves nothing.
    shell.place_window(&id, None, [320.0, 240.0]);
    assert_eq!(shell.layout().floating()[0].rect, moved);
}

#[test]
fn a_contextual_tab_takes_over_unless_the_shell_only_offers_it() {
    for offer in [false, true] {
        let tab = |label: &str, context| CommandTab {
            label: label.into(),
            groups: Vec::new(),
            context,
        };
        let shown = Arc::new(AtomicBool::new(false));
        let probe = Arc::clone(&shown);
        let mut config = config();
        config.command_tabs = vec![
            tab("Home", None),
            tab(
                "Picked",
                Some(ContextProbe(Arc::new(move |_, _| {
                    probe.load(Ordering::Relaxed)
                }))),
            ),
        ];
        config.offer_contextual_tabs = offer;
        let dir = TempDir::new(&format!("offered-{offer}"));
        let mut app = app(&dir.0, false);
        let mut shell = Shell::new(&app, config, None);
        app.new_document().unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let current = |shell: &mut Shell, app: &mut Application| {
            frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
            let run = frame(shell, app, &ctx, Vec::new(), Vec::new(), false);
            run.nodes
                .iter()
                .find(|n| {
                    n.role() == accesskit::Role::Tab
                        && n.toggled() == Some(accesskit::Toggled::True)
                        && matches!(n.label(), Some("Home" | "Picked"))
                })
                .and_then(|n| n.label().map(str::to_owned))
        };
        assert_eq!(current(&mut shell, &mut app).as_deref(), Some("Home"));
        shown.store(true, Ordering::Relaxed);
        let expected = if offer { "Home" } else { "Picked" };
        assert_eq!(current(&mut shell, &mut app).as_deref(), Some(expected));
    }
}

#[test]
#[cfg(unix)]
fn a_change_of_a_client_is_shown_and_answered_in_the_window() {
    use arc_app::automation::{Answer, Automation, AutomationRequest, AutomationView};
    use arc_command::protocol::Approver;

    let dir = TempDir::new("assistant");
    let mut app = app(&dir.0, false);
    app.new_document().unwrap();
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let automation = Automation::new();
    let document = app.tab(app.active().unwrap()).unwrap().document();
    let gone = "016f5e66-e800-7473-9059-ed1cc22e1422";
    let change = arc_command::protocol::ProposedChange {
        document: "active".into(),
        command: "test.file.export".into(),
        params: serde_json::json!({"path": "wall"}),
        summary: serde_json::json!({"created": ["a", "b"], "modified": [], "deleted": [gone],
            "counts": {"created": 2, "modified": 0, "deleted": 1}}),
    };
    let question = std::thread::scope(|scope| {
        let cancel = arc_base::Cancel::new();
        let asked = scope.spawn({
            let cancel = cancel.clone();
            let desk = automation.approvals();
            move || desk.approve(document, change, &cancel)
        });
        let question = loop {
            if let Some(q) = automation.approvals().question() {
                break q;
            }
            std::thread::yield_now();
        };
        cancel.cancel();
        assert!(!asked.join().unwrap());
        question
    });
    let number = question.number;
    assert_eq!(question.touched(), [gone.parse().unwrap()]);
    assert!(shell.set_automation(Some(AutomationView {
        question: Some(question),
        ..AutomationView::default()
    })));
    // The first frame measures the card, the second draws it in its place.
    frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(
        run.nodes
            .iter()
            .any(|n| n.value() == Some("path: \"wall\""))
    );
    // An object is deleted, so the card says that the view highlights it.
    assert!(
        run.nodes
            .iter()
            .any(|n| n.value() == Some("app-assistant-highlighted"))
    );
    for (name, answer) in [
        ("Apply", Answer::Apply),
        ("Decline", Answer::Decline),
        ("Apply 50", Answer::ApplyRun),
    ] {
        let events = click(button(&run.nodes, name));
        let clicked = frame(&mut shell, &mut app, &ctx, events, Vec::new(), false);
        assert_eq!(
            clicked.requests,
            [Request::Automation(AutomationRequest::Answer(
                number, answer
            ))]
        );
    }
    shell.set_automation(Some(AutomationView::default()));
    let run = frame(&mut shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
    assert!(run.nodes.iter().all(|n| n.label() != Some("Apply")));
}

/// The panel asks for an address of this computer first, then sends what is typed.
#[test]
fn the_assistant_panel_sets_the_model_sends_a_message_and_stops_it() {
    use arc_app::automation::{AutomationRequest, AutomationView, ChatView, assist::Turn};

    let dir = TempDir::new("chat");
    let mut b = ProductBuilder::new("arc-shell", "0.1.0")
        .with_types(arc_shell_sample::types().unwrap())
        .with_commands(arc_shell_sample::registry().unwrap());
    commands::register(b.commands_mut()).unwrap();
    b.panel(Entry {
        id: "test.viewport".into(),
        message_id: "test-viewport".into(),
        factory: Arc::new(|| shell::panel(shell::AssistantPanel::default())),
    })
    .unwrap();
    let mut app = application(b, &dir.0);
    app.new_document().unwrap();
    let mut shell = Shell::new(&app, config(), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    // What the events ask for, and what is shown after them.
    let mut run = |shell: &mut Shell, events: Vec<egui::Event>| {
        let asked = frame(shell, &mut app, &ctx, events, Vec::new(), false).requests;
        let shown = frame(shell, &mut app, &ctx, Vec::new(), Vec::new(), false);
        (asked, shown.nodes)
    };
    let text = |t: &str| vec![egui::Event::Text(t.into())];
    // The nodes come in no order: `at` counts from the top.
    let field = |nodes: &[accesskit::Node], role, at: usize| {
        let mut found: Vec<_> = nodes.iter().filter(|n| n.role() == role).collect();
        found.sort_by(|a, b| a.bounds().unwrap().y0.total_cmp(&b.bounds().unwrap().y0));
        click(found[at])
    };

    shell.set_automation(Some(AutomationView::default()));
    let (_, nodes) = run(&mut shell, Vec::new());
    assert!(button(&nodes, "Keep").is_disabled());
    for (at, typed) in ["http://localhost:1/v1", "small"].into_iter().enumerate() {
        run(&mut shell, field(&nodes, accesskit::Role::TextInput, at));
        run(&mut shell, text(typed));
    }
    let (_, nodes) = run(&mut shell, Vec::new());
    let (asked, _) = run(&mut shell, click(button(&nodes, "Keep")));
    let mut chat = ChatView {
        address: "http://localhost:1/v1".into(),
        model: "small".into(),
        ..ChatView::default()
    };
    let set = AutomationRequest::SetModel {
        address: chat.address.clone(),
        model: chat.model.clone(),
    };
    assert_eq!(asked, [Request::Automation(set)]);

    let show = |shell: &mut Shell, chat: &ChatView| {
        shell.set_automation(Some(AutomationView {
            chat: chat.clone(),
            ..AutomationView::default()
        }));
    };
    show(&mut shell, &chat);
    let (_, nodes) = run(&mut shell, Vec::new());
    assert!(button(&nodes, "Send").is_disabled());
    let message = accesskit::Role::MultilineTextInput;
    run(&mut shell, field(&nodes, message, 0));
    run(&mut shell, text("hi"));
    let enter = key(egui::Key::Enter, egui::Modifiers::NONE);
    let (asked, _) = run(&mut shell, vec![enter]);
    let sent = AutomationRequest::Send("hi".into());
    assert_eq!(asked, [Request::Automation(sent)]);

    chat.busy = true;
    chat.turns = Arc::new(vec![Turn::User("hi".into())]);
    show(&mut shell, &chat);
    let (_, nodes) = run(&mut shell, Vec::new());
    assert!(nodes.iter().any(|n| n.value() == Some("hi")));
    let (asked, _) = run(&mut shell, click(button(&nodes, "Stop")));
    assert_eq!(asked, [Request::Automation(AutomationRequest::StopModel)]);

    // A provider gets nothing before the user allows it for the document.
    chat.busy = false;
    chat.address = "https://example.com/v1".into();
    chat.hosted = true;
    show(&mut shell, &chat);
    let (_, nodes) = run(&mut shell, Vec::new());
    run(&mut shell, field(&nodes, message, 0));
    run(&mut shell, text("hi"));
    let enter = key(egui::Key::Enter, egui::Modifiers::NONE);
    let (asked, nodes) = run(&mut shell, vec![enter]);
    assert_eq!(asked, []);
    assert!(button(&nodes, "Send").is_disabled());
    let allow = button(&nodes, "Allow for This Document");
    let (asked, _) = run(&mut shell, click(allow));
    let expected = AutomationRequest::AllowDocument;
    assert_eq!(asked, [Request::Automation(expected)]);
    chat.allowed = true;
    show(&mut shell, &chat);
    let (_, nodes) = run(&mut shell, Vec::new());
    assert!(!button(&nodes, "Send").is_disabled());

    // Its key is entered in the settings, which stay open until the user goes on.
    run(&mut shell, click(button(&nodes, "Model settings")));
    let (_, nodes) = run(&mut shell, Vec::new());
    run(&mut shell, field(&nodes, accesskit::Role::PasswordInput, 0));
    run(&mut shell, text("s3cr3t"));
    let enter = key(egui::Key::Enter, egui::Modifiers::NONE);
    let (asked, nodes) = run(&mut shell, vec![enter]);
    let expected = AutomationRequest::SetKey(arc_app::secrets::Secret::new("s3cr3t"));
    assert_eq!(asked, [Request::Automation(expected)]);
    let (_, nodes) = run(&mut shell, click(button(&nodes, "Go to the Conversation")));
    button(&nodes, "Send");
}
