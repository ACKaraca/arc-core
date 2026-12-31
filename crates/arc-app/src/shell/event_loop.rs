//! The `winit` event loop of the windowed shell: a main window presenting [`Shell::frame`]
//! and one secondary window per floating dock tree presenting [`Shell::frame_window`], each
//! through `egui-winit` and `egui-wgpu` on the shared [`Gpu`] device, with viewport frames
//! registered as textures, native menus and dialogs, and every window's placement restored
//! from and saved to the window-state file. At start the shell loads the user files
//! ([`Shell::start`]) and the language setting is applied; a settings change applies it again.
//!
//! This module is compiled and linted on every platform but never runs in the tests: it needs
//! a display. Everything it calls besides `winit`, the surface and the egui renderer is tested
//! headless.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc_base::{Error, Result};
use arc_gpu::{Gpu, wgpu};
use arc_ui::{ViewportImage, egui};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

use super::platform::{self, Done, FileDialogs, NativeDialogs, NativeMenu};
use super::prompts::UNTITLED;
use super::start_log::StartLog;
use super::{FrameInput, Request, Shell, ShellConfig, UserFiles, WindowModel, prefs};
use crate::application::{Application, Closed, Tab, TabId};
use crate::automation::{self, Automation, AutomationRequest, AutomationView};
use crate::codes;
use crate::locale::Localizer;
use crate::secrets::Secrets;
use crate::settings::SettingValue;
use crate::single_instance::SingleInstance;
use crate::telemetry;

/// How often a running instance looks for the files other starts forward.
const FORWARD_POLL: Duration = Duration::from_millis(250);

/// How often a window whose automation socket listens looks for changes and questions of clients.
const AUTOMATION_POLL: Duration = Duration::from_millis(100);
/// The longest wait for a redraw that no input asks for.
const MAX_WAKE: Duration = Duration::from_secs(60);
/// The shortest time between two attempts to replace a lost graphics device.
const DEVICE_RETRY: Duration = Duration::from_secs(2);
use crate::window_state::{Monitor, Placement, WindowStates, clamp, rescale};

/// The identifier of the main window in the window-state file.
pub const MAIN_WINDOW: &str = "main";

/// What the event loop starts with.
pub struct Startup {
    /// The application, with its settings and recent files loaded.
    pub app: Application,
    /// The shell configuration of the product.
    pub config: ShellConfig,
    /// The message source.
    pub localizer: Localizer,
    /// The device viewports and the window render on.
    pub gpu: Gpu,
    /// The window title.
    pub title: String,
    /// The window-state file; `None` keeps placements in memory only.
    pub window_states: Option<PathBuf>,
    /// The user settings and recent-files files; `None` keeps both in memory only.
    pub files: Option<UserFiles>,
    /// The operating system's locale list, for `ui.language` = `system`.
    pub os_locales: Vec<String>,
    /// What went wrong before the window opened, such as a file named on the command line that did
    /// not open; the window tells it.
    pub problems: Vec<Error>,
    /// The log directory: the subscriber is installed from the log settings once the user
    /// settings are loaded. `None` installs none.
    pub log_dir: Option<PathBuf>,
    /// The single-instance listener of this process, polled for forwarded files.
    pub instance: Option<SingleInstance>,
    /// The directory of the automation socket; `None` keeps the automation switch unavailable.
    pub automation_dir: Option<PathBuf>,
    /// The start log: the first picture is noted there, and the window tells an early end of the
    /// last start.
    pub start_log: Option<StartLog>,
}

impl std::fmt::Debug for Startup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Startup")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

fn window_error(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::new(codes::WINDOW_FAILED).with_source(e)
}

/// Runs the shell until the user quits.
///
/// # Errors
/// `app.window.failed` when the event loop or the window cannot be created;
/// `app.window.surface_failed` when the device cannot present to the window.
pub fn run(startup: Startup) -> Result<()> {
    let event_loop = EventLoop::new().map_err(window_error)?;
    let (states, _) = match &startup.window_states {
        Some(path) => WindowStates::load(path)?,
        None => (WindowStates::new(), None),
    };
    let mut app = startup.app;
    let mut shell = Shell::new(&app, startup.config, Some(startup.gpu.clone()));
    shell.start(&mut app, startup.files);
    let early = startup.start_log.as_ref().and_then(StartLog::problem);
    for problem in early.into_iter().chain(startup.problems) {
        shell.report(&app, problem);
    }
    if let Some(dir) = startup.log_dir {
        match super::install_logging(&app, dir) {
            Ok(ring) => shell.set_log_ring(ring),
            // The shell runs without a log rather than not at all.
            Err(e) => shell.error(e),
        }
    }
    let mut localizer = startup.localizer;
    prefs::apply_language(&app, &mut localizer, &startup.os_locales);
    telemetry::fact("gpu", &startup.gpu.report().name);
    follow_usage(&app, &localizer);
    let setup = mcp_setup(&app);
    let secrets = Secrets::new(&app.product().headless().name);
    let automation = Automation::new().with_secrets(secrets);
    let mut handler = Handler {
        app,
        shell,
        localizer,
        os_locales: startup.os_locales,
        gpu: startup.gpu,
        title: startup.title,
        shown_title: String::new(),
        states,
        states_path: startup.window_states,
        menu: platform::native_menu(),
        native_menu: false,
        window: None,
        floating: Vec::new(),
        failure: None,
        started: Instant::now(),
        instance: startup.instance,
        automation,
        automation_dir: startup.automation_dir,
        automation_applied: None,
        automation_revision: None,
        automation_setup: setup,
        assisting: false,
        start_log: startup.start_log,
        reopen: false,
        replaced: None,
    };
    let ended = event_loop.run_app(&mut handler).map_err(window_error);
    telemetry::end();
    ended?;
    handler.failure.map_or(Ok(()), Err)
}

/// Tells the usage data what the interface is like, and which of it is allowed.
fn follow_usage(app: &Application, localizer: &Localizer) {
    let text = |key: &str| match app.settings().get(key).map(|e| e.value) {
        Ok(SettingValue::Text(text)) => text,
        Ok(SettingValue::Int(n)) => n.to_string(),
        _ => String::new(),
    };
    telemetry::fact("language", localizer.active().language.as_str());
    telemetry::fact("theme", &text(prefs::THEME));
    telemetry::fact("scale", &text(prefs::SCALE));
    let assisted = !text(automation::ADDRESS).is_empty();
    telemetry::fact("assistant", if assisted { "on" } else { "off" });
    telemetry::apply(app.settings());
}

/// The connection settings of the product for a Model Context Protocol client, in the form most
/// clients read; `None` when the product's command-line program is not beside the application.
fn mcp_setup(app: &Application) -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let stem = program.file_stem()?.to_str()?;
    let extension = std::env::consts::EXE_SUFFIX;
    let cli = program.with_file_name(format!("{stem}-cli{extension}"));
    if !cli.is_file() {
        return None;
    }
    let name = &app.product().headless().name;
    let setup = serde_json::json!({
        "mcpServers": { name: { "command": cli.to_str()?, "args": ["mcp", "--attach"] } }
    });
    serde_json::to_string_pretty(&setup).ok()
}

/// One viewport texture copied into the format the egui renderer samples.
struct Registered {
    number: u64,
    texture: wgpu::Texture,
    image: ViewportImage,
}

struct Open {
    /// The window identifier: [`MAIN_WINDOW`] or a [`WindowModel::id`].
    key: String,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    /// The last configuration the device accepted.
    config: wgpu::SurfaceConfiguration,
    /// The device refused the window's size, and that was reported.
    refused: bool,
    egui: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    textures: BTreeMap<TabId, Registered>,
    /// The scale factor before the latest change.
    scale: f64,
    /// When the window draws again without any input: a tooltip that is due, a blinking caret.
    wake: Option<Instant>,
}

struct Handler {
    app: Application,
    shell: Shell,
    localizer: Localizer,
    os_locales: Vec<String>,
    gpu: Gpu,
    title: String,
    /// The title the main window shows now.
    shown_title: String,
    states: WindowStates,
    states_path: Option<PathBuf>,
    menu: Box<dyn NativeMenu>,
    native_menu: bool,
    window: Option<Open>,
    /// The secondary windows of the floating dock trees.
    floating: Vec<Open>,
    failure: Option<Error>,
    started: Instant,
    /// The single-instance listener; files other starts forward are opened here.
    instance: Option<SingleInstance>,
    /// The automation socket and the directory it lives in.
    automation: Automation,
    automation_dir: Option<PathBuf>,
    /// The effective value of the automation switch the socket was last applied for.
    automation_applied: Option<bool>,
    /// The active tab and its revision when the window last looked for changes of clients.
    automation_revision: Option<(TabId, u64)>,
    /// What [`AutomationView::setup`] shows.
    automation_setup: Option<String>,
    /// The user's model worked on an answer at the last look.
    assisting: bool,
    /// Until the first picture is shown.
    start_log: Option<StartLog>,
    /// The windows of a lost device are gone and the new ones are not open yet.
    reopen: bool,
    /// When a lost device was last replaced.
    replaced: Option<Instant>,
}

/// Configures a surface with `wanted`. When the device refuses it, the surface is configured
/// with `good` again, which stays as it is; the refusal is returned the first time in a row.
fn keep_last_good<C>(
    good: &mut C,
    wanted: C,
    refused: &mut bool,
    mut configure: impl FnMut(&C) -> Result<()>,
) -> Option<Error> {
    match configure(&wanted) {
        Ok(()) => {
            *good = wanted;
            *refused = false;
            None
        }
        Err(e) => {
            // It worked before; if it does not now, the next frame tries again.
            let _ = configure(good);
            (!std::mem::replace(refused, true)).then_some(e)
        }
    }
}

fn monitors(event_loop: &ActiveEventLoop) -> (Vec<Monitor>, usize) {
    let primary = event_loop.primary_monitor();
    let list: Vec<_> = event_loop.available_monitors().collect();
    let at = primary
        .and_then(|p| list.iter().position(|m| *m == p))
        .unwrap_or(0);
    let monitors = list
        .iter()
        .map(|m| Monitor {
            position: [m.position().x, m.position().y],
            size: [m.size().width, m.size().height],
            scale: m.scale_factor(),
        })
        .collect();
    (monitors, at)
}

/// A window rectangle in logical points as physical pixels at `monitor`'s scale.
fn placement(rect: [f32; 4], monitor: &Monitor) -> Placement {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturating, and clamped to a screen afterwards"
    )]
    let [x, y, w, h] = rect.map(|v| (f64::from(v) * monitor.scale) as i64);
    let coordinate = |v: i64| i32::try_from(v).unwrap_or(0);
    let side = |v: i64| u32::try_from(v).unwrap_or(0);
    Placement {
        position: [coordinate(x), coordinate(y)],
        size: [side(w), side(h)],
        maximized: false,
    }
}

/// Physical pixels as logical points at `monitor`'s scale: what [`placement`] multiplies back.
fn logical(pixels: [f64; 2], monitor: &Monitor) -> [f32; 2] {
    #[allow(clippy::cast_possible_truncation, reason = "screen coordinates")]
    pixels.map(|v| (v / monitor.scale) as f32)
}

/// The size of the main window when no placement was saved: 1440 by 900 points, at most nine
/// tenths of the primary monitor.
fn default_size(monitor: Option<&Monitor>) -> [f64; 2] {
    const WIDTH: f64 = 1440.0;
    const HEIGHT: f64 = 900.0;
    match monitor {
        Some(m) if m.scale > 0.0 => {
            let [w, h] = m.size.map(|v| f64::from(v) / m.scale * 0.9);
            [WIDTH.min(w.max(640.0)), HEIGHT.min(h.max(480.0))]
        }
        _ => [WIDTH, HEIGHT],
    }
}

impl Handler {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Error) {
        self.failure.get_or_insert(error);
        event_loop.exit();
    }

    /// Opens the main window (`model` is `None`) or the window of a floating tree.
    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        model: Option<&WindowModel>,
    ) -> Result<Open> {
        let (list, primary) = monitors(event_loop);
        if let Some(Monitor { size: [w, h], .. }) = list.get(primary) {
            telemetry::fact("screen", &format!("{w}x{h}"));
        }
        let key = model.map_or(MAIN_WINDOW, |m| m.id.as_str()).to_owned();
        let mut attributes = Window::default_attributes().with_title(self.title.clone());
        let kept = self.states.restore(&list, primary, &key);
        // A window placed only by its layout comes back into view too: the screens may differ
        // from those the layout was made on.
        let kept =
            kept.or_else(|| clamp(placement(model?.rect, list.get(primary)?), &list, primary));
        if let Some(p) = kept {
            attributes = attributes
                .with_position(PhysicalPosition::new(p.position[0], p.position[1]))
                .with_inner_size(PhysicalSize::new(p.size[0], p.size[1]))
                .with_maximized(p.maximized);
        } else if let Some(m) = model {
            // No screen is known: the system places it.
            let [_, _, w, h] = m.rect;
            attributes = attributes.with_inner_size(LogicalSize::new(w, h));
        } else {
            let [w, h] = default_size(list.get(primary));
            attributes = attributes.with_inner_size(LogicalSize::new(w, h));
        }
        let window = Arc::new(event_loop.create_window(attributes).map_err(window_error)?);
        let surface_error =
            |e: wgpu::CreateSurfaceError| Error::new(codes::WINDOW_SURFACE_FAILED).with_source(e);
        let surface = self
            .gpu
            .instance()
            .create_surface(Arc::clone(&window))
            .map_err(surface_error)?;
        let size = window.inner_size();
        let caps = surface.get_capabilities(self.gpu.adapter());
        // egui writes gamma-space colors, so a non-sRGB format shows them unchanged.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| Error::new(codes::WINDOW_SURFACE_FAILED))?;
        let mut config = surface
            .get_default_config(self.gpu.adapter(), size.width.max(1), size.height.max(1))
            .ok_or_else(|| Error::new(codes::WINDOW_SURFACE_FAILED))?;
        config.format = format;
        let max = self.gpu.device().limits().max_texture_dimension_2d;
        let refused = config.width > max || config.height > max;
        config.width = config.width.min(max);
        config.height = config.height.min(max);
        if refused {
            let error = Error::new(codes::WINDOW_SIZE_REFUSED);
            self.shell.report(&self.app, error);
        }
        if let Err(e) = self.gpu.configure_surface(&surface, &config) {
            self.shell.error(e);
        }
        let ctx = egui::Context::default();
        platform::install_fonts(&ctx);
        // Work on another thread that finishes wakes the sleeping window. A weak reference: the
        // thread may outlive the window.
        let sleeping = Arc::downgrade(&window);
        ctx.set_request_repaint_callback(move |info| {
            if info.delay.is_zero()
                && let Some(window) = sleeping.upgrade()
            {
                window.request_redraw();
            }
        });
        #[allow(clippy::cast_possible_truncation, reason = "a scale factor")]
        let scale = window.scale_factor() as f32;
        let max_side = usize::try_from(self.gpu.device().limits().max_texture_dimension_2d).ok();
        let egui = egui_winit::State::new(
            ctx,
            egui::ViewportId::ROOT,
            &window,
            Some(scale),
            None,
            max_side,
        );
        let renderer = egui_wgpu::Renderer::new(
            self.gpu.device(),
            format,
            egui_wgpu::RendererOptions::default(),
        );
        if model.is_none() {
            let entries = self.shell.menu_entries(&self.app, &self.localizer);
            self.native_menu = self.menu.install(&entries);
        }
        let scale = window.scale_factor();
        Ok(Open {
            key,
            window,
            surface,
            config,
            refused,
            egui,
            renderer,
            textures: BTreeMap::new(),
            scale,
            wake: None,
        })
    }

    /// Saves the placement of window `id`, or of every window with `None`.
    fn save_placement(&mut self, event_loop: &ActiveEventLoop, id: Option<WindowId>) {
        let (list, primary) = monitors(event_loop);
        let windows = self.window.iter().chain(&self.floating);
        for w in windows.filter(|w| id.is_none_or(|id| w.window.id() == id)) {
            // Some window systems do not say where a window is.
            let at = w.window.outer_position().ok();
            let position = at.unwrap_or_default();
            let size = w.window.inner_size();
            // A minimized window reports a place that is no place, and one on the whole screen
            // opens in its frame next time.
            if w.window.is_minimized() == Some(true) || w.window.fullscreen().is_some() {
                continue;
            }
            if w.key != MAIN_WINDOW
                && !w.window.is_maximized()
                && let Some(monitor) = list.get(primary)
            {
                let at = at.map(|p| logical([p.x.into(), p.y.into()], monitor));
                let size = logical([size.width.into(), size.height.into()], monitor);
                self.shell.place_window(&w.key, at, size);
            }
            self.states.save(
                &list,
                &w.key,
                Placement {
                    position: [position.x, position.y],
                    size: [size.width, size.height],
                    maximized: w.window.is_maximized(),
                },
            );
        }
    }

    /// The open window `id`: the main one or a secondary one.
    fn open_mut(&mut self, id: WindowId) -> Option<&mut Open> {
        if self.window.as_ref().is_some_and(|w| w.window.id() == id) {
            return self.window.as_mut();
        }
        self.floating.iter_mut().find(|w| w.window.id() == id)
    }

    /// Opens a window for every floating tree that has none and closes the windows of trees
    /// that are gone.
    fn sync_windows(&mut self, event_loop: &ActiveEventLoop) {
        for id in self.shell.take_floated() {
            self.states.forget(&id);
            // An open window that has to move opens again where the layout has it.
            self.floating.retain(|w| w.key != id);
        }
        let models = self.shell.windows();
        self.floating
            .retain(|w| models.iter().any(|m| m.id == w.key));
        for model in &models {
            if self.floating.iter().any(|w| w.key == model.id) {
                continue;
            }
            match self.open_window(event_loop, Some(model)) {
                Ok(w) => {
                    w.window.request_redraw();
                    self.floating.push(w);
                }
                Err(e) => {
                    // The tree goes back into the main window rather than staying invisible.
                    self.shell.dock_window(&model.id);
                    self.shell.error(e);
                }
            }
        }
    }

    fn write_states(&self) {
        if let Some(path) = &self.states_path {
            // A placement that cannot be written is not worth stopping the shutdown for.
            let _ = self.states.save_to(path);
        }
    }

    /// Copies new viewport frames into textures the egui renderer of window `w` samples.
    fn register_frames(gpu: &Gpu, shell: &Shell, w: &mut Open, encoder: &mut wgpu::CommandEncoder) {
        let device = gpu.device();
        let frames = shell.viewport_frames();
        w.textures
            .retain(|tab, _| frames.iter().any(|(t, _)| t == tab));
        for (tab, frame) in frames {
            let size = wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            };
            let current = w.textures.get(&tab);
            if current.is_some_and(|r| r.number == frame.number) {
                continue;
            }
            let reuse = current
                .filter(|r| r.texture.size() == size)
                .map(|r| r.texture.clone());
            let texture = reuse.unwrap_or_else(|| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("arc-app viewport"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    // The egui renderer samples gamma-space texels; the frame is sRGB, and a
                    // copy between the two formats keeps the bytes.
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
            });
            encoder.copy_texture_to_texture(
                frame.texture.as_image_copy(),
                texture.as_image_copy(),
                size,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let id = match w.textures.get(&tab) {
                Some(r) => {
                    w.renderer.update_egui_texture_from_wgpu_texture(
                        device,
                        &view,
                        wgpu::FilterMode::Linear,
                        r.image.texture,
                    );
                    r.image.texture
                }
                None => w
                    .renderer
                    .register_native_texture(device, &view, wgpu::FilterMode::Linear),
            };
            w.textures.insert(
                tab,
                Registered {
                    number: frame.number,
                    texture,
                    image: ViewportImage {
                        texture: id,
                        camera: frame.camera,
                        size: [frame.width, frame.height],
                    },
                },
            );
        }
    }

    /// Draws the interface of one window and shows it.
    fn present(
        w: &mut Open,
        gpu: &Gpu,
        jobs: &[egui::ClippedPrimitive],
        screen: &egui_wgpu::ScreenDescriptor,
        mut encoder: wgpu::CommandEncoder,
        surface_texture: Option<wgpu::SurfaceTexture>,
    ) {
        let (device, queue) = (gpu.device(), gpu.queue());
        let mut buffers = w
            .renderer
            .update_buffers(device, queue, &mut encoder, jobs, screen);
        if let Some(target) = &surface_texture {
            let view = target
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("arc-app egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            w.renderer.render(&mut pass.forget_lifetime(), jobs, screen);
        }
        buffers.push(encoder.finish());
        queue.submit(buffers);
        if let Some(target) = surface_texture {
            queue.present(target);
        }
    }

    #[allow(clippy::too_many_lines, reason = "one frame of the window")]
    fn redraw(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        // The renderer of egui panics on a lost device; `about_to_wait` replaces it.
        if self.gpu.is_lost() {
            return;
        }
        let began = Instant::now();
        let device = self.gpu.device().clone();
        let queue = self.gpu.queue().clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("arc-app frame"),
        });
        let main = self.window.as_ref().is_some_and(|w| w.window.id() == id);
        let (gpu, shell) = (self.gpu.clone(), &self.shell);
        let Some(w) = (if main {
            self.window.as_mut()
        } else {
            self.floating.iter_mut().find(|w| w.window.id() == id)
        }) else {
            return;
        };
        Self::register_frames(&gpu, shell, w, &mut encoder);
        let mut raw = w.egui.take_egui_input(&w.window);
        // Where the window is on the screen, so that a floated panel opens under the pointer.
        let points = egui_winit::pixels_per_point(w.egui.egui_ctx(), &w.window);
        raw.viewports.entry(raw.viewport_id).or_default().inner_rect =
            egui_winit::inner_rect_in_points(&w.window, points);
        let ctx = w.egui.egui_ctx().clone();
        let images: BTreeMap<TabId, ViewportImage> =
            w.textures.iter().map(|(t, r)| (*t, r.image)).collect();
        let input = FrameInput {
            raw,
            time: self.started.elapsed().as_secs_f64(),
            localize: &self.localizer,
            language: self.localizer.active().language.as_str(),
            images: &images,
            menu_intents: if main { self.menu.poll() } else { Vec::new() },
            native_menu: self.native_menu,
        };
        let out = if main {
            self.shell.frame(&mut self.app, &ctx, input)
        } else {
            let key = w.key.clone();
            self.shell.frame_window(&mut self.app, &ctx, input, &key)
        };
        if main {
            let wanted = Self::window_title(&self.app, &self.localizer, &self.title);
            if wanted != self.shown_title {
                w.window.set_title(&wanted);
                self.shown_title = wanted;
            }
        }
        let mut full = out.full;
        w.egui
            .handle_platform_output(&w.window, full.platform_output);
        let jobs = ctx.tessellate(full.shapes, full.pixels_per_point);
        for (id, deltas) in &full.textures_delta.set {
            for delta in deltas {
                w.renderer.update_texture(&device, &queue, *id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [w.config.width, w.config.height],
            pixels_per_point: full.pixels_per_point,
        };
        let surface_texture = match w.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
            wgpu::CurrentSurfaceTexture::Outdated
            | wgpu::CurrentSurfaceTexture::Lost
            | wgpu::CurrentSurfaceTexture::Validation => {
                // Draw again on the fresh surface, so the old picture does not stay.
                if gpu.configure_surface(&w.surface, &w.config).is_ok() && !w.refused {
                    w.window.request_redraw();
                }
                None
            }
            _ => None,
        };
        // A device can be lost while the frame is built, and egui-wgpu panics on a lost one. The
        // loss callback runs when the device is polled; `about_to_wait` replaces the device.
        let _ = device.poll(wgpu::PollType::Poll);
        if !gpu.is_lost() {
            let shown = surface_texture.is_some();
            Self::present(w, &gpu, &jobs, &screen, encoder, surface_texture);
            if shown && let Some(log) = self.start_log.take() {
                log.shown();
            }
        }
        for id in &full.textures_delta.free {
            w.renderer.free_texture(id);
        }
        // Every delta was applied above; dropping applied deltas uncleared is a fault in egui.
        full.textures_delta.clear();
        telemetry::frame(began.elapsed());
        let delay = full.viewport_output.values().map(|v| v.repaint_delay).min();
        if out.busy || delay.is_some_and(|d| d.is_zero()) {
            w.window.request_redraw();
        }
        // An endless delay, which no point in time reaches, wakes nothing.
        w.wake = delay
            .filter(|d| *d <= MAX_WAKE)
            .and_then(|d| Instant::now().checked_add(d));
        self.after_frame(event_loop, out.settings_changed, &out.requests);
    }

    /// Applies a changed language, carries out the frame's requests and opens or closes the
    /// windows of floating trees.
    fn after_frame(
        &mut self,
        event_loop: &ActiveEventLoop,
        settings_changed: bool,
        requests: &[Request],
    ) {
        if settings_changed {
            prefs::apply_language(&self.app, &mut self.localizer, &self.os_locales);
            follow_usage(&self.app, &self.localizer);
            self.request_redraw_all();
        }
        for request in requests {
            self.carry_out(event_loop, request);
        }
        self.sync_windows(event_loop);
    }

    /// The title of the main window: the active document's file name, a mark for unsaved
    /// changes, and the product's name.
    fn window_title(app: &Application, localizer: &Localizer, product: &str) -> String {
        let tab = app.active().and_then(|t| app.tab(t).ok());
        tab.map_or_else(
            || product.to_owned(),
            |t| {
                let name = t.title().unwrap_or_else(|| UNTITLED.text(localizer));
                let mark = if t.is_dirty() { "*" } else { "" };
                format!("{mark}{name} - {product}")
            },
        )
    }

    fn request_redraw_all(&self) {
        for w in self.window.iter().chain(&self.floating) {
            w.window.request_redraw();
        }
    }

    fn carry_out(&mut self, event_loop: &ActiveEventLoop, request: &Request) {
        if *request == Request::FullScreen {
            if let Some(w) = &self.window {
                let wanted = w.window.fullscreen().is_none();
                w.window
                    .set_fullscreen(wanted.then_some(Fullscreen::Borderless(None)));
            }
            return;
        }
        if let Request::Automation(request) = request {
            let file = self.shell.files.as_ref().map(|f| f.settings.clone());
            let result = if let AutomationRequest::Send(text) = request {
                self.send_message(text)
            } else if *request == AutomationRequest::AllowDocument {
                let tab = self.app.active().and_then(|t| self.app.tab(t).ok());
                if let Some(tab) = tab {
                    let document = tab.shared_document();
                    self.automation.allow(self.app.settings(), document);
                }
                Ok(())
            } else {
                let settings = self.app.settings_mut();
                self.automation
                    .carry_out(settings, file.as_deref(), request)
            };
            if let Err(e) = result {
                self.shell.report(&self.app, e);
            }
            self.request_redraw_all();
            return;
        }
        let mut dialogs = NativeDialogs {
            localize: Some(&self.localizer),
        };
        let dialogs: &mut dyn FileDialogs = &mut dialogs;
        // The name of a document that is about to close is read first.
        let closing = match request {
            Request::AskClose(tab) => self.app.tab(*tab).ok().and_then(|t| t.title()),
            _ => None,
        };
        match platform::carry_out(&mut self.shell, &mut self.app, dialogs, request) {
            Ok(Done::Quit) => {
                self.save_placement(event_loop, None);
                self.write_states();
                self.shell.save_recent(&self.app);
                event_loop.exit();
            }
            // The dialog library cannot tell a cancel from a missing dialog service, so both read
            // as a neutral line that also says how to go on without a dialog, instead of silence.
            Ok(Done::Cancelled)
                if matches!(
                    request,
                    Request::OpenDialog | Request::SaveDialog(_) | Request::PathDialog { .. }
                ) =>
            {
                // The line names the command to type, so it fits the dialog that did not show.
                let command = match request {
                    Request::OpenDialog => crate::commands::FILE_OPEN,
                    Request::PathDialog { then, .. } => then.command.as_str(),
                    _ => crate::commands::FILE_SAVE_AS,
                };
                let error =
                    Error::new(crate::error::codes::NO_FILE_CHOSEN).with_arg("command", command);
                self.shell.report(&self.app, error);
            }
            Ok(Done::Opened(tab)) => {
                self.shell
                    .announced_file(&self.app, tab, super::FILE_OPENED.message_id)
            }
            Ok(Done::Saved) => {
                if let Request::SaveDialog(tab) = request {
                    self.shell
                        .announced_file(&self.app, *tab, super::FILE_SAVED.message_id);
                }
            }
            // The question was answered with Cancel, or no dialog could show it: the document
            // stays open and the history says so, so the key or button never seems dead.
            Ok(Done::Closed(Closed::Cancelled)) => self.shell.announce_kept(&self.app),
            Ok(Done::Closed(Closed::Closed)) => {
                if matches!(request, Request::AskClose(_)) {
                    self.shell.announce_closed(&self.app, closing);
                }
            }
            Ok(Done::Cancelled | Done::Ran | Done::Asking) => {}
            Err(e) => self.shell.report(&self.app, e),
        }
        self.shell.save_recent(&self.app);
        if let Some(w) = &self.window {
            w.window.request_redraw();
        }
    }
}

impl ApplicationHandler for Handler {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        match self.open_window(event_loop, None) {
            Ok(w) => {
                w.window.request_redraw();
                self.window = Some(w);
            }
            Err(e) => self.fail(event_loop, e),
        }
        self.sync_windows(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let main = self.window.as_ref().is_some_and(|w| w.window.id() == id);
        let gpu = self.gpu.clone();
        let Some(w) = self.open_mut(id) else {
            return;
        };
        let response = w.egui.on_window_event(&w.window, &event);
        match event {
            WindowEvent::CloseRequested if main => self.carry_out(event_loop, &Request::Quit),
            WindowEvent::CloseRequested => {
                // Closing a floating window docks its panels back into the main window.
                let key = w.key.clone();
                self.save_placement(event_loop, Some(id));
                self.shell.dock_window(&key);
                self.sync_windows(event_loop);
                self.request_redraw_all();
            }
            // A minimized window keeps the size it had.
            WindowEvent::Resized(size) if size.width == 0 || size.height == 0 => {}
            WindowEvent::Resized(size) => {
                let mut wanted = w.config.clone();
                wanted.width = size.width;
                wanted.height = size.height;
                let problem = if gpu.is_lost() {
                    None
                } else {
                    keep_last_good(&mut w.config, wanted, &mut w.refused, |c| {
                        gpu.configure_surface(&w.surface, c)
                    })
                };
                w.window.request_redraw();
                if let Some(e) = problem {
                    let e = Error::new(codes::WINDOW_SIZE_REFUSED).with_source(e);
                    self.shell.report(&self.app, e);
                }
                self.save_placement(event_loop, Some(id));
            }
            WindowEvent::Moved(_) => self.save_placement(event_loop, Some(id)),
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                let size = w.window.inner_size();
                let [width, height] = rescale([size.width, size.height], w.scale, scale_factor);
                w.scale = scale_factor;
                let _ = inner_size_writer.request_inner_size(PhysicalSize::new(width, height));
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop, id),
            _ => {
                if response.repaint {
                    w.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.receive_forwarded();
        self.apply_automation();
        self.show_automation();
        // The loss callback runs when the device is polled.
        let _ = self.gpu.device().poll(wgpu::PollType::Poll);
        if self.reopen || self.gpu.is_lost() {
            self.replace_device(event_loop);
        }
        let now = Instant::now();
        // The socket's threads change documents and ask questions without waking the window.
        let mut next = if self.automation.is_running() || self.assisting {
            Some(now + AUTOMATION_POLL)
        } else {
            self.instance.as_ref().map(|_| now + FORWARD_POLL)
        };
        if self.reopen || self.gpu.is_lost() {
            let retry = now + DEVICE_RETRY;
            next = Some(next.map_or(retry, |n| n.min(retry)));
        }
        for w in self.window.iter_mut().chain(&mut self.floating) {
            match w.wake {
                Some(at) if at <= now => {
                    w.wake = None;
                    w.window.request_redraw();
                }
                Some(at) => next = Some(next.map_or(at, |n| n.min(at))),
                None => {}
            }
        }
        // Without a device nothing is drawn: wait for the next attempt instead of polling.
        if self.shell.busy() && !(self.reopen || self.gpu.is_lost()) {
            self.request_redraw_all();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if let Some(at) = next {
            event_loop.set_control_flow(ControlFlow::WaitUntil(at));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

impl Handler {
    /// After a device loss: a new device and new windows on it, with every document drawn again.
    /// What cannot be made yet is tried again later, so the loss never ends the program.
    fn replace_device(&mut self, event_loop: &ActiveEventLoop) {
        if self.replaced.is_some_and(|at| at.elapsed() < DEVICE_RETRY) {
            return;
        }
        self.replaced = Some(Instant::now());
        if self.gpu.is_lost() {
            let gpu = match self.gpu.recreate() {
                Ok(gpu) => gpu,
                Err(e) => {
                    self.shell.error(e);
                    return;
                }
            };
            if !self.reopen {
                self.save_placement(event_loop, None);
            }
            self.reopen = true;
            self.floating.clear();
            self.window = None;
            // The new window starts with the default title.
            self.shown_title.clear();
            self.gpu = gpu.clone();
            self.shell.replace_gpu(&self.app, gpu);
        }
        match self.open_window(event_loop, None) {
            Ok(w) => {
                w.window.request_redraw();
                self.window = Some(w);
                self.reopen = false;
                self.sync_windows(event_loop);
            }
            Err(e) => self.shell.error(e),
        }
    }

    /// Opens the files other starts forwarded, through the application's open flow. Paths are
    /// not logged.
    fn receive_forwarded(&mut self) {
        let paths = match &mut self.instance {
            Some(instance) => instance.poll(Instant::now()),
            None => return,
        };
        if paths.is_empty() {
            return;
        }
        for path in &paths {
            if let Err(e) = self.app.open(path) {
                self.shell.error(e);
            }
        }
        self.request_redraw_all();
    }

    /// Sends a message of the panel to the user's model, about the active document.
    fn send_message(&mut self, text: &str) -> Result<()> {
        let tab = self.app.active().and_then(|t| self.app.tab(t).ok());
        let Some(tab) = tab else {
            return Ok(());
        };
        let product = self.app.product().headless();
        let specs = product.registry.iter();
        let texts = specs
            .flat_map(|spec| [spec.label(), spec.description()])
            .map(|id| (id.to_owned(), self.localizer.format(id, &[]).text))
            .collect();
        let (settings, document) = (self.app.settings(), tab.shared_document());
        self.automation
            .send(text, settings, document, product, texts)
    }

    /// Serves the active document to the clients and draws the window again when a client changed
    /// it, connected, or asks about a change.
    fn show_automation(&mut self) {
        if self.automation_dir.is_none() {
            return;
        }
        let tab = self.app.active().and_then(|t| self.app.tab(t).ok());
        self.automation.publish(tab.map(Tab::shared_document));
        let revision = tab.map(|t| (t.id(), t.document().snapshot().revision()));
        let moved = self.automation_revision != revision;
        self.automation_revision = revision;
        self.automation.stop_unless(|document| {
            let tabs = self.app.tabs();
            tabs.iter()
                .any(|t| Arc::ptr_eq(t.shared_document(), document))
        });
        let document = tab.map(Tab::shared_document);
        let chat = self.automation.chat(self.app.settings(), document);
        // One more look after the end, for what it changed last.
        self.assisting = chat.busy || chat.trial == Some(automation::Trial::Running);
        let view = AutomationView {
            enabled: self.automation_applied == Some(true),
            failure: self.automation.failure(),
            clients: self.automation.clients(),
            connections: self.automation.connections(),
            question: self.automation.approvals().question(),
            unasked: self.automation.approvals().unasked(),
            setup: self.automation_setup.clone(),
            chat,
        };
        if self.shell.set_automation(Some(view)) || moved {
            self.request_redraw_all();
        }
    }

    /// Starts or stops the automation socket when the effective value of its switch changed since
    /// the last attempt. A failure is shown once; the next change tries again.
    fn apply_automation(&mut self) {
        let Some(dir) = &self.automation_dir else {
            return;
        };
        let enabled = matches!(
            self.app
                .settings()
                .get(automation::ENABLED)
                .map(|e| e.value),
            Ok(SettingValue::Bool(true))
        );
        if self.automation_applied == Some(enabled) {
            return;
        }
        self.automation_applied = Some(enabled);
        let product = self.app.product();
        if let Err(e) = self.automation.sync(
            self.app.settings(),
            dir,
            product.headless(),
            product.view_renderer(),
        ) {
            self.shell.error(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_place_survives_the_way_to_the_layout_and_back() {
        let monitor = Monitor {
            position: [0, 0],
            size: [3840, 2160],
            scale: 1.5,
        };
        let [x, y] = logical([3000.0, 150.0], &monitor);
        let [w, h] = logical([600.0, 450.0], &monitor);
        let back = placement([x, y, w, h], &monitor);
        assert_eq!((back.position, back.size), ([3000, 150], [600, 450]));
    }

    #[test]
    fn a_refused_size_keeps_the_last_good_one_and_is_reported_once() {
        let (mut good, mut refused) = (1000_u32, false);
        let mut set = Vec::new();
        let mut reports = 0;
        for wanted in [3000, 9000, 9001, 2000, 9002] {
            let problem = keep_last_good(&mut good, wanted, &mut refused, |size| {
                set.push(*size);
                if *size > 4096 {
                    return Err(Error::new(codes::WINDOW_SIZE_REFUSED));
                }
                Ok(())
            });
            reports += u32::from(problem.is_some());
        }
        // Every refusal is followed by the last good size, so the surface stays usable.
        assert_eq!(set, [3000, 9000, 3000, 9001, 3000, 2000, 9002, 2000]);
        assert_eq!(good, 2000);
        // Once for the two refusals in a row, once more after a size that worked.
        assert_eq!(reports, 2);
    }
}
