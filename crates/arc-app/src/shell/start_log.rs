//! The start log: a small file that says how far the last start came. A crash inside a graphics
//! driver ends the process without a message, so every step is on the disk before it runs. The next
//! start reads the file; when the last one ended before its window showed anything, it draws with
//! the other graphics backend of the system and says so. On Windows the first choice is DirectX 12,
//! the system's own way to a window; Vulkan is the other one.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use arc_base::{Error, Result};
use arc_gpu::{BackendKind, Gpu, GpuSettings};

use crate::codes;

/// The start log's file name in the log directory.
pub const START_LOG: &str = "start.log";
/// The log of the start before.
pub const PREVIOUS_START_LOG: &str = "start-previous.log";
/// The most bytes read of the last log.
const MAX_BYTES: u64 = 64 << 10;

const VERSION: &str = "version";
const TRYING: &str = "graphics: trying";
const USING: &str = "graphics: using";
const SHOWN: &str = "window: shown";

/// The words of the log for the backends a start can be asked to use.
const BACKENDS: [(BackendKind, &str); 2] = [
    (BackendKind::Vulkan, "vulkan"),
    (BackendKind::Dx12, "directx12"),
];

/// The backend the next start asks for, and whether the last start ended before its window showed.
type Plan = (Option<BackendKind>, bool);

/// Reads the last log. Only a start of the same version counts, so a new version starts afresh, and
/// only where the system has two backends (`two`) one is asked for: DirectX 12 first.
fn plan(last: &str, version: &str, two: bool) -> Plan {
    let first = two.then_some(BackendKind::Dx12);
    // Every line is `<milliseconds> <text>`.
    let lines = || last.lines().filter_map(|l| l.split_once(' ')).map(|l| l.1);
    let value = |key: &str| lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
    if value(VERSION) != Some(version) || value(TRYING).is_none() {
        return (first, false);
    }
    let named = |key: &str| {
        let word = value(key)?.split(' ').next()?;
        BACKENDS.iter().find(|(_, w)| *w == word).map(|(b, _)| *b)
    };
    let asked = named(TRYING);
    if lines().any(|l| l == SHOWN) {
        return (asked.or(first), false);
    }
    // A start that did not say what it used died while it asked for its choice.
    let other = match named(USING).or(asked) {
        Some(BackendKind::Dx12) => BackendKind::Vulkan,
        _ => BackendKind::Dx12,
    };
    (two.then_some(other), true)
}

/// The log of this start. Cloning shares the file. A log that cannot be written never stops the
/// start.
#[derive(Debug, Clone)]
pub struct StartLog {
    file: Arc<Mutex<Option<File>>>,
    began: Instant,
    backend: Option<BackendKind>,
    /// The log of the last start, when that one ended before its window showed.
    failed: Option<PathBuf>,
}

impl StartLog {
    /// Keeps the last log as [`PREVIOUS_START_LOG`] in `dir` and begins a new one, which every panic
    /// of this process is written to as well.
    #[must_use]
    pub fn begin(dir: &Path, version: &str) -> Self {
        let log = Self::open(dir, version);
        log.note_panics();
        log
    }

    // shortcut: a second start within the first seconds of another one reads that one as ended;
    // hold a lock on the file when starts are often doubled.
    fn open(dir: &Path, version: &str) -> Self {
        let _ = fs::create_dir_all(dir);
        let path = dir.join(START_LOG);
        let mut last = Vec::new();
        if let Ok(file) = File::open(&path) {
            let _ = file.take(MAX_BYTES).read_to_end(&mut last);
        }
        let last = String::from_utf8_lossy(&last);
        let (backend, failed) = plan(&last, version, cfg!(windows));
        let kept = dir.join(PREVIOUS_START_LOG);
        let _ = fs::rename(&path, &kept);
        let log = Self {
            file: Arc::new(Mutex::new(File::create(&path).ok())),
            began: Instant::now(),
            backend,
            failed: failed.then_some(kept),
        };
        log.note(&format!("{VERSION} {version}"));
        log
    }

    /// Writes one line.
    pub fn note(&self, text: &str) {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = file.as_mut() {
            let text = text.replace(['\r', '\n'], " ");
            let _ = writeln!(file, "{} {text}", self.began.elapsed().as_millis());
        }
    }

    /// Writes every panic with its place, before the handler that was there runs.
    fn note_panics(&self) {
        let log = self.clone();
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log.note(&info.to_string());
            before(info);
        }));
    }

    /// The device of this start, on the backend the last start leaves.
    ///
    /// # Errors
    /// As [`Gpu::new`].
    pub fn gpu(&self) -> Result<Gpu> {
        let word = BACKENDS.iter().find(|(b, _)| Some(*b) == self.backend);
        self.note(&format!("{TRYING} {}", word.map_or("any", |(_, w)| w)));
        let settings = GpuSettings {
            backend: self.backend,
            ..GpuSettings::default()
        };
        // A backend that is missing here, or draws only in software, gives way to the best there is.
        let gpu = match Gpu::new(&settings) {
            Ok(gpu) if self.backend.is_none() || !gpu.report().fallback => gpu,
            Err(e) if self.backend.is_none() => return Err(e),
            _ => Gpu::new(&GpuSettings::default())?,
        };
        let r = gpu.report();
        let word = BACKENDS.iter().find(|(b, _)| *b == r.backend);
        let word = word.map_or("other", |(_, w)| w);
        self.note(&format!("{USING} {word} {} {}", r.name, r.driver));
        Ok(gpu)
    }

    /// The window has shown its first picture.
    pub fn shown(&self) {
        self.note(SHOWN);
        crate::telemetry::took("start", self.began.elapsed());
    }

    /// What to tell the user when the last start ended before its window showed.
    #[must_use]
    pub fn problem(&self) -> Option<Error> {
        self.failed.as_ref().map(|path| {
            Error::new(codes::START_ENDED_EARLY).with_arg("path", path.display().to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::dir;

    #[test]
    fn a_start_that_ended_early_changes_the_backend_until_the_next_version() {
        use BackendKind::{Dx12, Vulkan};
        let at = |text: &str| plan(text, "1.0", true);
        assert_eq!(at(""), (Some(Dx12), false));
        assert_eq!(plan("", "1.0", false), (None, false));
        assert_eq!(
            at("0 version 1.0\n"),
            (Some(Dx12), false),
            "not the graphics"
        );
        // It died while it asked for a device, or after it had one.
        let asked = "0 version 1.0\n1 graphics: trying directx12\n";
        assert_eq!(at(asked), (Some(Vulkan), true));
        let used = format!("{asked}2 graphics: using directx12 Some card 1.2\n");
        assert_eq!(at(&used), (Some(Vulkan), true));
        assert_eq!(plan(&used, "1.0", false), (None, true));
        assert_eq!(at(&format!("{used}3 window: shown\n")), (Some(Dx12), false));
        // What helped stays.
        let helped = "0 version 1.0\n1 graphics: trying vulkan\n2 window: shown\n";
        assert_eq!(at(helped), (Some(Vulkan), false));
        assert_eq!(plan(helped, "1.1", true), (Some(Dx12), false));
        assert_eq!(plan(asked, "1.1", true), (Some(Dx12), false));
    }

    #[test]
    fn the_log_of_an_early_end_is_kept_and_told_once() {
        let d = dir("start-log");
        let first = StartLog::open(&d, "1.0");
        assert!(first.problem().is_none());
        first.note(&format!("{TRYING} any"));
        first.note("two\nlines");
        let second = StartLog::open(&d, "1.0");
        assert_eq!(second.problem().unwrap().code(), "app.start.ended_early");
        let kept = fs::read_to_string(d.join(PREVIOUS_START_LOG)).unwrap();
        assert_eq!(kept.lines().count(), 3, "{kept}");
        second.note(&format!("{TRYING} any"));
        second.shown();
        assert!(StartLog::open(&d, "1.0").problem().is_none());
        let _ = fs::remove_dir_all(d);
    }
}
