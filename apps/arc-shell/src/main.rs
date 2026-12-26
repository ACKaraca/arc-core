//! `arc-shell`: the reference windowed shell. Gathers the clock, the edit-lock owner, the data
//! directory with the user settings, recent files, window states and logs, and the files named
//! on the command line, builds the product and runs the event loop. A start-up failure is
//! reported on standard error with a non-zero exit code.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use arc_app::application::{AppConfig, Application};
use arc_app::locale::Localizer;
use arc_app::managed;
use arc_app::recent::RecentFiles;
use arc_app::run_dir::{self, RunInputs};
use arc_app::shell::UserFiles;
use arc_app::shell::event_loop::{self, Startup};
use arc_app::shell::start_log::StartLog;
use arc_app::single_instance::{Acquisition, SingleInstance};
use arc_base::id::{IdGenerator, RandomSource, TimeSource};
use arc_base::{Error, Limits};
use arc_command::Clock;
use arc_doc::package::LockOwner;

/// The most recent files kept.
const RECENT: usize = 20;

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The system clock.
struct SystemClock;

impl Clock for SystemClock {
    fn now_unix_millis(&self) -> u64 {
        now_millis()
    }
}

impl TimeSource for SystemClock {
    fn unix_millis(&mut self) -> u64 {
        now_millis()
    }
}

/// SplitMix64 over a seed from the clock, the process and a counter: the random field of
/// identifiers needs uniqueness, not secrecy.
struct Mix(u64);

impl RandomSource for Mix {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// The first of the environment variables that is set, or `fallback`.
fn env(names: &[&str], fallback: &str) -> String {
    names
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| fallback.to_owned())
}

/// The per-user data directory: `ARC_SHELL_DATA`, else the platform's application data
/// directory with `arc-shell` appended.
fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ARC_SHELL_DATA")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let base = if cfg!(target_os = "windows") {
        PathBuf::from(env(&["APPDATA"], "."))
    } else if cfg!(target_os = "macos") {
        PathBuf::from(env(&["HOME"], ".")).join("Library/Application Support")
    } else {
        std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|v| !v.is_empty())
            .map_or_else(
                || PathBuf::from(env(&["HOME"], ".")).join(".local/share"),
                PathBuf::from,
            )
    };
    base.join("arc-shell")
}

/// The administrator's settings file. It is read from a fixed system location only: a path from
/// the environment would let a user choose a file that locks nothing.
fn managed_settings_path() -> PathBuf {
    if cfg!(target_os = "windows") {
        // shortcut: fixed system drive path; asking the system for the known folder is a later step
        PathBuf::from("C:\\ProgramData\\arc-shell\\managed-settings.toml")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/arc-shell/managed-settings.toml")
    } else {
        PathBuf::from("/etc/arc-shell/managed-settings.toml")
    }
}

/// Writes a start-up problem that does not stop the shell to standard error, once.
fn report(error: &Error, localizer: &Localizer) {
    let _ = writeln!(
        std::io::stderr(),
        "{}",
        arc_shell::describe(error, Some(localizer))
    );
}

/// The run directory of the sockets (see `arc_app::run_dir`), or `None` after the reason has been
/// reported. The environment is read here and passed in.
fn run_directory(data: &Path, localizer: &Localizer) -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let temp = std::env::temp_dir();
    let chosen = run_dir::choose(&RunInputs {
        app: "arc-shell",
        runtime_dir: runtime.as_deref(),
        data_dir: data,
        temp_dir: &temp,
        sockets: &["instance/instance.sock", "automation/automation.sock"],
    });
    match chosen {
        Ok(run) => Some(run),
        Err(e) => {
            report(&e, localizer);
            None
        }
    }
}

/// Runs the shell; the error is the start-up failure as a line for standard error.
/// The localizer for the requested languages; a shipped language whose catalog does not parse is
/// reported on standard error and left out.
fn reported_localizer(requested: &[String]) -> Result<arc_app::locale::Localizer, Error> {
    let (localizer, skipped) = arc_shell::localizer_with_report(requested)?;
    for line in &skipped {
        let _ = writeln!(
            std::io::stderr(),
            "arc-shell: catalog skipped, its messages fall back to English: {line}"
        );
    }
    Ok(localizer)
}

/// The English localizer for errors raised before the user's language is known.
fn fallback_localizer() -> Option<arc_app::locale::Localizer> {
    arc_shell::localizer_with_report(&[]).ok().map(|(l, _)| l)
}

fn start() -> Result<(), String> {
    let fail = |e: Error| arc_shell::describe(&e, None);
    let owner = LockOwner {
        user: arc_app::user::system_user_name().unwrap_or_default(),
        host: env(&["HOSTNAME", "COMPUTERNAME"], "localhost"),
        application: format!("arc-shell {}", env!("CARGO_PKG_VERSION")),
        time_unix_ms: now_millis(),
    };
    let os_locales: Vec<String> = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|n| std::env::var(n).ok())
        .collect();
    let localizer = reported_localizer(&os_locales).map_err(fail)?;
    let with = |e: Error| arc_shell::describe(&e, fallback_localizer().as_ref());
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| {
        with(
            Error::new(arc_app::codes::FILE_WRITE_FAILED)
                .with_arg("path", dir.display().to_string())
                .with_source(e),
        )
    })?;
    // The shell starts as the only instance without automation when no run directory can be chosen
    // or the channel cannot be set up: the reason is reported once and the start goes on.
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let run = run_directory(&dir, &localizer);
    // A running instance takes the files and this start ends.
    let instance = match &run {
        None => None,
        Some(run) => match SingleInstance::acquire(&run.join("instance"), &files) {
            Ok(Acquisition::Forwarded) => return Ok(()),
            Ok(Acquisition::Primary(instance)) => Some(instance),
            Err(e) => {
                report(&e, &localizer);
                None
            }
        },
    };
    let product = arc_shell::product(Arc::new(SystemClock), owner).map_err(with)?;
    let recent_path = dir.join("recent.toml");
    let (recent, _) =
        RecentFiles::load(&recent_path, RECENT).unwrap_or((RecentFiles::new(RECENT), None));
    let seed = now_millis() ^ (u64::from(std::process::id()) << 32);
    let counter = AtomicU64::new(0);
    let config = AppConfig {
        data_dir: dir.clone(),
        limits: Limits::DEFAULT,
        id_generators: Box::new(move || {
            let n = counter.fetch_add(1, Ordering::Relaxed);
            IdGenerator::new(
                SystemClock,
                Mix(seed ^ n.wrapping_mul(0xA24B_AED4_963E_E407)),
            )
        }),
        recent,
    };
    let mut app = Application::new(product, config);
    // Fail closed: an administrator file that exists but cannot be used stops the start, so the
    // user cannot run without the locks it sets (CORE-APP-013).
    match managed::apply_system(app.settings_mut(), &managed_settings_path()) {
        Ok(applied) => {
            // The log subscriber does not exist yet, so the ignored file is reported here.
            if let Some(reason) = applied.ignored_file {
                let _ = writeln!(
                    std::io::stderr(),
                    "managed settings file ignored (not owned by an administrator): {reason}"
                );
            }
        }
        Err(e) => {
            if managed::is_fatal(&e) {
                return Err(arc_shell::describe(&e, Some(&localizer)));
            }
            report(&e, &localizer);
        }
    }
    for file in &files {
        // A file that cannot be opened is reported and the shell still starts.
        if let Err(e) = app.open(file) {
            report(&e, &localizer);
        }
    }
    if app.tabs().is_empty() {
        app.new_document_in(localizer.active().language.as_str())
            .map_err(with)?;
    }
    let start_log = StartLog::begin(&dir.join("logs"), env!("CARGO_PKG_VERSION"));
    let gpu = start_log.gpu().map_err(with)?;
    let title = arc_shell::title(&localizer);
    let result = event_loop::run(Startup {
        app,
        config: arc_shell::config(seed.rotate_left(17)).map_err(with)?,
        localizer,
        gpu,
        title,
        window_states: Some(dir.join("windows.toml")),
        files: Some(UserFiles {
            settings: dir.join("settings.toml"),
            recent: recent_path,
        }),
        os_locales,
        problems: Vec::new(),
        log_dir: Some(dir.join("logs")),
        instance,
        automation_dir: run.map(|run| run.join("automation")),
        start_log: Some(start_log),
    });
    result.map_err(with)
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(line) => {
            let _ = writeln!(std::io::stderr(), "{line}");
            ExitCode::FAILURE
        }
    }
}
