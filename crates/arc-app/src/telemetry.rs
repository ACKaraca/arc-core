//! Usage data that a person may choose to send (CORE-APP-038, ADR-0019): off by default, in two
//! levels, summed on this computer and sent as at most one summary a day.
//!
//! A product calls [`begin`] with the address of its receiver. Without it every function here does
//! nothing: nothing is asked, kept or sent. With it the shell asks once ([`asks`], [`answered`]);
//! [`apply`] reads the two settings and starts or ends the recording. What is recorded are counts
//! under names the program itself gives: commands of the registry, error codes and the words of
//! this module. A name from anywhere else is dropped, so no text of a person or of a document can
//! enter a summary. The complete list of fields is `docs/usage-data.md`.
//!
//! A thread of its own keeps the counts in `usage.json` in the data directory and talks to the
//! receiver; the interface never waits for either. The state is one per process, so a product
//! reports from any place without passing a handle around.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_base::{Error, Result};
use arc_command::{Invocation, Invoker, Outcome, Registry, Session};
use arc_doc::Document;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::product::ProductBuilder;
use crate::settings::{Scope, Setting, SettingType, SettingValue, SettingsStore};

/// The setting that allows the basic summary.
pub const BASIC: &str = "telemetry.basic";
/// The setting that allows the advanced part as well; it counts only together with [`BASIC`].
pub const ADVANCED: &str = "telemetry.advanced";
/// The version of the summary's form.
pub const SCHEMA: u32 = 1;

/// The file the counts are kept in.
const FILE: &str = "usage.json";
/// The most bytes read of a file of this module.
const MAX_BYTES: u64 = 4 << 20;
/// How often the counts go to the file, and how often waiting summaries are tried again.
const PAUSE: Duration = Duration::from_mins(5);
/// The most names in one table of a day.
const MAX_NAMES: usize = 1000;
/// The most summaries that wait for a connection; older ones are dropped.
const MAX_PENDING: usize = 14;
/// The most sent summaries kept to be looked at.
const MAX_SENT: usize = 30;
/// The most faults of one day.
const MAX_FAULTS: usize = 5;
/// The most commands named before a fault.
const LAST: usize = 20;
/// The time a frame may take before it counts as slow.
const SLOW_FRAME: Duration = Duration::from_millis(50);

/// The endings of files whose format is counted; every other one counts as `other`.
const FORMATS: [&str; 27] = [
    "ifc", "dxf", "dwg", "pdf", "svg", "png", "jpg", "jpeg", "obj", "stl", "gltf", "glb", "step",
    "stp", "usda", "csv", "xlsx", "bcf", "bcfzip", "ids", "xml", "json", "las", "laz", "e57",
    "ply", "epw",
];

/// Where the summaries of a product go and where its counts are kept.
#[derive(Debug, Clone)]
pub struct Receiver {
    /// The address without a path, such as `https://usage.example.org`. Only an encrypted
    /// connection is made, except to this computer.
    pub address: String,
    /// The short name of the product: lower-case letters.
    pub app: String,
    /// The version of the product.
    pub version: String,
    /// The data directory of the product.
    pub dir: PathBuf,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Done,
    Undone,
    Cancelled,
    Failed,
}

/// A fault of the program: its place in the code and the commands before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Fault {
    at: String,
    last: Vec<String>,
}

/// The counts of a day, or of the minutes since they last went to the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Counts {
    sessions: u32,
    seconds: u64,
    unclean: u32,
    /// Done, undone, cancelled and failed.
    commands: BTreeMap<String, [u32; 4]>,
    /// The tables of the advanced part by the word of this module that names them.
    tables: BTreeMap<String, BTreeMap<String, u32>>,
    /// The most objects of a document that was saved or opened.
    objects: usize,
    /// All frames and the slow ones.
    frames: [u64; 2],
    faults: Vec<Fault>,
}

impl Counts {
    fn command(&mut self, name: &str, end: End) {
        if self.commands.len() < MAX_NAMES || self.commands.contains_key(name) {
            let ends = self.commands.entry(name.to_owned()).or_default();
            if let Some(n) = ends.get_mut(end as usize) {
                *n = n.saturating_add(1);
            }
        }
    }

    fn count(&mut self, table: &str, name: &str, by: u32) {
        let table = self.tables.entry(table.to_owned()).or_default();
        if table.len() < MAX_NAMES || table.contains_key(name) {
            let n = table.entry(name.to_owned()).or_default();
            *n = n.saturating_add(by);
        }
    }

    fn add(&mut self, other: Self) {
        self.sessions = self.sessions.saturating_add(other.sessions);
        self.seconds = self.seconds.saturating_add(other.seconds);
        self.unclean = self.unclean.saturating_add(other.unclean);
        for (name, ends) in other.commands {
            if self.commands.len() < MAX_NAMES || self.commands.contains_key(&name) {
                let own = self.commands.entry(name).or_default();
                for (a, b) in own.iter_mut().zip(ends) {
                    *a = a.saturating_add(b);
                }
            }
        }
        for (table, names) in other.tables {
            for (name, by) in names {
                self.count(&table, &name, by);
            }
        }
        self.objects = self.objects.max(other.objects);
        for (a, b) in self.frames.iter_mut().zip(other.frames) {
            *a = a.saturating_add(b);
        }
        self.faults.extend(other.faults);
        self.faults.truncate(MAX_FAULTS);
    }

    /// Leaves only what the basic summary has.
    fn basic(self) -> Self {
        Self {
            sessions: self.sessions,
            seconds: self.seconds,
            unclean: self.unclean,
            ..Self::default()
        }
    }
}

/// What the file keeps.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// The question was answered.
    asked: bool,
    /// The random identifier; empty until the first summary.
    id: String,
    /// The first summary, which does not wait for the end of the day, was made.
    greeted: bool,
    /// The day of the first summary, counted from 1970-01-01.
    first: u64,
    /// The day the counts belong to.
    day: u64,
    counts: Counts,
    /// The day after the first one on which a command first ran.
    learned: BTreeMap<String, u64>,
    /// Those of them that no summary has yet.
    fresh: BTreeSet<String>,
    /// What the computer and the interface are like.
    facts: BTreeMap<String, String>,
    /// Summaries that wait for a connection, the oldest first.
    pending: VecDeque<Value>,
    /// The last summaries the receiver took, the newest last.
    sent: VecDeque<Value>,
    /// Identifiers whose data the receiver still has to delete.
    forget: BTreeSet<String>,
}

/// What a person allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Level {
    #[default]
    Off,
    Basic,
    Advanced,
}

/// The recording of this process.
struct Active {
    receiver: Receiver,
    level: Level,
    asked: bool,
    live: Counts,
    facts: BTreeMap<String, String>,
    /// Since when the time of use is not counted yet.
    since: Instant,
    last: VecDeque<String>,
    /// The command that runs, and whether it did anything yet.
    running: Option<(String, bool)>,
    /// Locked as long as the process lives: a file that can be locked was left by one that ended
    /// without a word.
    alive: Option<(PathBuf, File)>,
    /// The thread runs.
    worker: bool,
    /// Something waits for the thread.
    wake: bool,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

fn active() -> MutexGuard<'static, Option<Active>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Calls `f` when the advanced part is allowed.
fn advanced(f: impl FnOnce(&mut Active)) {
    if let Some(a) = active().as_mut().filter(|a| a.level == Level::Advanced) {
        f(a);
    }
}

/// Registers [`BASIC`] and [`ADVANCED`], both off. A product does so only in a build that has a
/// receiver, so that no other build shows settings without an effect.
///
/// # Errors
/// `app.settings.duplicate_key` when the product registered one of the keys already.
pub fn register_settings(builder: &mut ProductBuilder) -> Result<()> {
    builder.setting(Setting {
        key: BASIC,
        ty: SettingType::Bool,
        default: SettingValue::Bool(false),
        scope: Scope::User,
        message_id: "app-setting-telemetry-basic",
    })?;
    builder.setting(Setting {
        key: ADVANCED,
        ty: SettingType::Bool,
        default: SettingValue::Bool(false),
        scope: Scope::User,
        message_id: "app-setting-telemetry-advanced",
    })?;
    Ok(())
}

/// Says where the summaries of this product go. Nothing is recorded before [`apply`]. An address
/// that is neither encrypted nor on this computer is refused: the process then has no receiver.
pub fn begin(receiver: Receiver) {
    if !(receiver.address.starts_with("https://") || is_local(&receiver.address)) {
        return;
    }
    let asked = read(&receiver.dir).asked;
    *active() = Some(Active {
        receiver,
        level: Level::Off,
        asked,
        live: Counts::default(),
        facts: BTreeMap::new(),
        since: Instant::now(),
        last: VecDeque::new(),
        running: None,
        alive: None,
        worker: false,
        wake: false,
    });
    note_faults();
}

fn is_local(address: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:"]
        .iter()
        .any(|start| address.starts_with(start))
}

/// Whether this build can send anything at all.
#[must_use]
pub fn is_available() -> bool {
    active().is_some()
}

/// Whether the shell has to ask now: there is a receiver, the question was never answered, and no
/// administrator decided it.
#[must_use]
pub fn asks(settings: &SettingsStore) -> bool {
    active().as_ref().is_some_and(|a| !a.asked)
        && settings.registry().get(BASIC).is_some()
        && !settings.is_locked(BASIC)
}

/// Remembers that the question was answered, whatever the answer was.
pub fn answered() {
    if let Some(a) = active().as_mut() {
        a.asked = true;
        change(&a.receiver.dir, |kept| kept.asked = true);
    }
}

fn is_on(settings: &SettingsStore, key: &str) -> bool {
    matches!(
        settings.get(key).map(|e| e.value),
        Ok(SettingValue::Bool(true))
    )
}

/// Follows the two settings: starts the recording, or ends it and drops what was not sent. Called
/// when the settings were read and whenever one changed.
pub fn apply(settings: &SettingsStore) {
    let level = match (is_on(settings, BASIC), is_on(settings, ADVANCED)) {
        (false, _) => Level::Off,
        (true, false) => Level::Basic,
        (true, true) => Level::Advanced,
    };
    let mut guard = active();
    let Some(a) = guard.as_mut() else {
        return;
    };
    let was = std::mem::replace(&mut a.level, level);
    let dir = a.receiver.dir.clone();
    if level < Level::Advanced {
        a.live = std::mem::take(&mut a.live).basic();
        a.last.clear();
        a.running = None;
    }
    if level == Level::Off {
        a.stop();
    }
    if level < was || (level < Level::Advanced && has_file(&dir)) {
        drop_unsent(&dir, level);
    }
    if level > Level::Off && a.alive.is_none() {
        a.since = Instant::now();
        a.live.sessions += 1;
        a.alive = mark(&dir);
    }
    if level > Level::Off || !read(&dir).forget.is_empty() {
        a.wake_worker();
    }
}

/// Takes what `level` does not allow out of the file.
fn drop_unsent(dir: &Path, level: Level) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(FAULT) {
            let _ = fs::remove_file(entry.path());
        }
    }
    change(dir, |kept| {
        kept.counts = match level {
            Level::Off => Counts::default(),
            _ => std::mem::take(&mut kept.counts).basic(),
        };
        kept.learned.clear();
        kept.fresh.clear();
        kept.facts
            .retain(|name, _| level > Level::Off && name == "language");
        if level == Level::Off {
            kept.pending.clear();
        }
        for summary in &mut kept.pending {
            if let Some(map) = summary.as_object_mut() {
                map.remove("advanced");
            }
        }
    });
}

/// Ends the recording: the counts go to the file, and the next start knows that this one ended as
/// it should. Nothing is sent, so the application closes without a wait.
pub fn end() {
    let Some(mut a) = active().take() else {
        return;
    };
    if a.level > Level::Off {
        let live = a.take();
        save_counts(&a.receiver, live, &a.facts, a.level, today());
    }
    if let Some((path, file)) = a.alive.take() {
        drop(file);
        let _ = fs::remove_file(path);
    }
    WAKE.notify_all();
}

impl Active {
    /// Records nothing any more and drops what was counted since the last write.
    fn stop(&mut self) {
        self.level = Level::Off;
        self.live = Counts::default();
        self.last.clear();
        self.running = None;
        if let Some((path, file)) = self.alive.take() {
            drop(file);
            let _ = fs::remove_file(path);
        }
    }

    /// Has the thread look at the file now, and starts it the first time.
    fn wake_worker(&mut self) {
        self.wake = true;
        if !self.worker {
            self.worker = std::thread::Builder::new()
                .name("arc-usage-data".into())
                .spawn(work)
                .is_ok();
        }
        WAKE.notify_all();
    }

    /// The counts since the last call, with the time of use.
    fn take(&mut self) -> Counts {
        let mut live = std::mem::take(&mut self.live);
        live.seconds += self.since.elapsed().as_secs();
        self.since = Instant::now();
        live
    }
}

// ----- What is recorded -----

/// Runs a command as [`Invoker::invoke`] does and counts how it ended. For a controller that runs
/// a command in a session of its own instead of through
/// [`Application::invoke`](crate::application::Application::invoke), which counts too.
///
/// # Errors
/// Those of [`Invoker::invoke`].
pub fn invoke(
    registry: &Registry,
    document: &Document,
    session: &Session,
    invocation: Invocation,
) -> Result<Outcome> {
    // Only what the registry knows has a name that is ours.
    let command = registry
        .get(&invocation.command)
        .map(|_| invocation.command.clone());
    let format = invocation
        .params
        .get("path")
        .and_then(Value::as_str)
        .map(format_of);
    let result = Invoker::new(registry).invoke(document, session, invocation);
    if let Some(command) = command {
        advanced(|a| a.ran(&command, format, result.as_ref().err()));
    }
    result
}

/// The format a path names by its ending.
fn format_of(path: &str) -> &'static str {
    let ending = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    FORMATS
        .iter()
        .find(|f| **f == ending)
        .copied()
        .unwrap_or("other")
}

impl Active {
    fn ran(&mut self, command: &str, format: Option<&str>, error: Option<&Error>) {
        let end = if error.is_some() {
            End::Failed
        } else {
            End::Done
        };
        self.live.command(command, end);
        if let Some(error) = error {
            self.live.count("errors", error.code(), 1);
        } else if let Some((_, did)) = &mut self.running {
            *did = true;
        }
        if let Some(format) = format {
            let end = if error.is_some() { "failed" } else { "done" };
            self.live
                .count("files", &format!("{command} {format} {end}"), 1);
        }
        if self.last.len() >= LAST {
            self.last.pop_front();
        }
        self.last.push_back(command.to_owned());
    }
}

/// A command of the registry was undone.
pub(crate) fn undone(registry: &Registry, command: &str) {
    if registry.get(command).is_some() {
        advanced(|a| a.live.command(command, End::Undone));
    }
}

/// A command of the registry was started and may ask for more.
#[cfg(feature = "window")]
pub(crate) fn started(registry: &Registry, command: &str) {
    if registry.get(command).is_some() {
        advanced(|a| a.running = Some((command.to_owned(), false)));
    }
}

/// The running command was left; it counts as cancelled when it did nothing.
#[cfg(feature = "window")]
pub(crate) fn cancelled() {
    advanced(|a| {
        if let Some((command, false)) = a.running.take() {
            a.live.command(&command, End::Cancelled);
        }
    });
}

/// Counts `name` in `table`, both words of the program itself: the origin of a command
/// (`origins`), the kind of a view that was opened (`views`).
pub fn count(table: &'static str, name: &'static str) {
    advanced(|a| a.live.count(table, name, 1));
}

/// A window or a tool of the product with the identifier `id` was used. Only an identifier in the
/// product's own name space is taken: lower-case words joined by dots that begin with its name.
pub fn used(id: &str) {
    advanced(|a| {
        let ours = id
            .strip_prefix(a.receiver.app.as_str())
            .is_some_and(|rest| rest.starts_with('.'));
        let plain =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_');
        if ours && id.len() <= 64 && id.bytes().all(plain) {
            a.live.count("windows", id, 1);
        }
    });
}

/// Something of the word `what` took `time`: the start, opening or saving a file.
pub fn took(what: &'static str, time: Duration) {
    let range = range_of(time.as_secs_f64(), &[0.1, 0.5, 1.0, 2.0, 5.0, 15.0]);
    advanced(|a| a.live.count("speed", &format!("{what} {range}"), 1));
}

/// Measures until it is dropped, then calls [`took`].
pub(crate) struct Timer(&'static str, Instant);

/// Measures what happens until the value is dropped.
pub(crate) fn timer(what: &'static str) -> Timer {
    Timer(what, Instant::now())
}

impl Drop for Timer {
    fn drop(&mut self) {
        took(self.0, self.1.elapsed());
    }
}

/// A document of `count` objects was opened or saved.
pub(crate) fn objects(count: usize) {
    advanced(|a| a.live.objects = a.live.objects.max(count));
}

/// A picture of the window was drawn in `time`.
pub fn frame(time: Duration) {
    advanced(|a| {
        let [all, slow] = &mut a.live.frames;
        *all += 1;
        *slow += u64::from(time > SLOW_FRAME);
    });
}

/// Says what the computer or the interface is like: `name` is a word of the program, `value` is
/// not text of the user. The interface language is part of the basic summary, the rest of the
/// advanced one.
pub fn fact(name: &'static str, value: &str) {
    if let Some(a) = active().as_mut() {
        // What a driver calls itself is not ours: no more than a line of plain characters.
        let plain: String = value.chars().filter(|c| !c.is_control()).take(80).collect();
        a.facts.insert(name.to_owned(), plain);
    }
}

// ----- What a person can look at and do -----

/// Where the privacy policy of the usage data is; `None` in a build without a receiver.
#[must_use]
pub fn policy() -> Option<String> {
    Some(format!("{}/privacy", active().as_ref()?.receiver.address))
}

/// The summaries the receiver took, the newest first, as text to be read.
#[must_use]
pub fn sent() -> Vec<String> {
    let Some(dir) = active().as_ref().map(|a| a.receiver.dir.clone()) else {
        return Vec::new();
    };
    let text = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    read(&dir).sent.iter().rev().map(text).collect()
}

/// The random identifier the data of this installation has; `None` before the first summary.
#[must_use]
pub fn identifier() -> Option<String> {
    let dir = active().as_ref()?.receiver.dir.clone();
    Some(read(&dir).id).filter(|id| !id.is_empty())
}

/// Takes a new random identifier: later summaries cannot be joined with the earlier ones.
pub fn renew() {
    if let Some(a) = active().as_ref() {
        change(&a.receiver.dir, |kept| {
            kept.id = new_id();
            kept.first = today();
            kept.pending.clear();
            kept.learned.clear();
            kept.fresh.clear();
        });
    }
}

/// Has the receiver delete everything it has under the identifier of this installation, and drops
/// what this computer keeps. Nothing is recorded until [`apply`] allows it again. Without a
/// connection the deletion is tried again later, also after the data was turned off.
pub fn forget() {
    let mut guard = active();
    let Some(a) = guard.as_mut() else {
        return;
    };
    // Now and not when the settings follow: until then a new summary would go out.
    a.stop();
    change(&a.receiver.dir, |kept| {
        let mut forget = std::mem::take(&mut kept.forget);
        if !kept.id.is_empty() {
            forget.insert(std::mem::take(&mut kept.id));
        }
        *kept = Kept {
            asked: kept.asked,
            forget,
            ..Kept::default()
        };
    });
    a.wake_worker();
}

/// Whether the receiver still has to delete data it was asked to delete.
#[must_use]
pub fn is_forgetting() -> bool {
    let dir = active().as_ref().map(|a| a.receiver.dir.clone());
    dir.is_some_and(|dir| !read(&dir).forget.is_empty())
}

// ----- The file -----

/// Seconds since 1970-01-01 as whole days.
fn today() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400
}

/// 128 random bits. The keys of the standard hasher come from the random source of the system.
fn new_id() -> String {
    let part = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

fn read_json<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    let mut text = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(MAX_BYTES).read_to_end(&mut text);
    }
    // A file that does not read is no reason to stop: the counts start again.
    serde_json::from_slice(&text).unwrap_or_default()
}

fn has_file(dir: &Path) -> bool {
    dir.join(FILE).is_file()
}

fn read(dir: &Path) -> Kept {
    read_json(&dir.join(FILE))
}

/// A file to be locked. It is not emptied: Windows refuses that while another process holds it.
fn open_lock(path: &Path) -> Option<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    options.open(path).ok()
}

/// Changes the file. Two running applications take turns by a lock on a file beside it.
fn change<R>(dir: &Path, f: impl FnOnce(&mut Kept) -> R) -> R {
    let _ = fs::create_dir_all(dir);
    let lock = open_lock(&dir.join("usage.lock"));
    if let Some(lock) = &lock {
        let _ = lock.lock();
    }
    let mut kept = read(dir);
    let result = f(&mut kept);
    if let Ok(text) = serde_json::to_vec(&kept) {
        let new = dir.join(".usage.json.tmp");
        let written = File::create(&new).and_then(|mut file| file.write_all(&text));
        if written
            .and_then(|()| fs::rename(&new, dir.join(FILE)))
            .is_err()
        {
            let _ = fs::remove_file(&new);
        }
    }
    result
}

/// The files that say which processes run.
const ALIVE: &str = "usage-running-";
/// The files a fault leaves.
const FAULT: &str = "usage-fault-";

// shortcut: a start that looks between the creation and the lock of another one's file counts that
// one as ended; create it under a name of its own first when doubled starts are common.
fn mark(dir: &Path) -> Option<(PathBuf, File)> {
    fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("{ALIVE}{}", std::process::id()));
    let file = open_lock(&path)?;
    file.try_lock().ok()?;
    Some((path, file))
}

/// What processes that ended without a word left behind; the files are taken away.
fn left_behind(dir: &Path) -> (u32, Vec<Fault>) {
    let (mut ended, mut faults) = (0, Vec::new());
    let own = format!("{ALIVE}{}", std::process::id());
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(FAULT) {
            faults.push(read_json(&entry.path()));
            let _ = fs::remove_file(entry.path());
        } else if name.starts_with(ALIVE) && name != own {
            let free = File::open(entry.path()).is_ok_and(|f| f.try_lock().is_ok());
            if free && fs::remove_file(entry.path()).is_ok() {
                ended += 1;
            }
        }
    }
    (ended, faults)
}

/// Adds `live` to the counts of the day; those of an earlier day become a summary first.
fn save_counts(
    receiver: &Receiver,
    live: Counts,
    facts: &BTreeMap<String, String>,
    level: Level,
    day: u64,
) {
    change(&receiver.dir, |kept| {
        if kept.id.is_empty() {
            kept.id = new_id();
            kept.first = day;
            kept.day = day;
        }
        if kept.day != day {
            if kept.counts != Counts::default() {
                let summary = kept.summary(receiver, level);
                kept.pending.push_back(summary);
                kept.fresh.clear();
            }
            kept.counts = Counts::default();
            kept.day = day;
        }
        if level == Level::Advanced {
            for name in live.commands.keys() {
                if kept.learned.len() < MAX_NAMES && !kept.learned.contains_key(name) {
                    kept.learned
                        .insert(name.clone(), day.saturating_sub(kept.first));
                    kept.fresh.insert(name.clone());
                }
            }
        }
        kept.counts.add(live);
        for (name, value) in facts {
            if level == Level::Advanced || name == "language" {
                kept.facts.insert(name.clone(), value.clone());
            }
        }
        // The first summary goes at once, so that one who only looks once is counted.
        if !std::mem::replace(&mut kept.greeted, true) {
            let summary = kept.summary(receiver, level);
            kept.pending.push_back(summary);
        }
        while kept.pending.len() > MAX_PENDING {
            kept.pending.pop_front();
        }
    });
}

/// The Gregorian date of the day `days` after 1970-01-01 (UTC).
pub(crate) fn civil(days: u64) -> (u64, u64, u64) {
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

/// The range `value` lies in, as text: `<5`, `5-15`, `15+`.
fn range_of(value: f64, ends: &[f64]) -> String {
    match ends.iter().position(|end| value < *end) {
        Some(0) => format!("<{}", ends.first().copied().unwrap_or_default()),
        Some(at) => {
            let from = ends.get(at - 1).copied().unwrap_or_default();
            format!("{from}-{}", ends.get(at).copied().unwrap_or_default())
        }
        None => format!("{}+", ends.last().copied().unwrap_or_default()),
    }
}

impl Kept {
    /// The summary of the day the counts belong to.
    #[expect(clippy::cast_precision_loss, reason = "only the range is told")]
    fn summary(&self, receiver: &Receiver, level: Level) -> Value {
        let (year, month, day) = civil(self.day);
        let (first_year, first_month, _) = civil(self.first);
        let c = &self.counts;
        let mut out = json!({
            "schema": SCHEMA,
            "id": self.id,
            "app": receiver.app,
            "version": receiver.version,
            "day": format!("{year:04}-{month:02}-{day:02}"),
            "first": format!("{first_year:04}-{first_month:02}"),
            "os": system(),
            "arch": std::env::consts::ARCH,
            "language": self.facts.get("language").map_or("", String::as_str),
            "sessions": c.sessions,
            "minutes": range_of(c.seconds as f64 / 60.0, &[5.0, 15.0, 60.0, 120.0, 240.0]),
            "unclean": c.unclean,
        });
        if level == Level::Advanced
            && let Some(map) = out.as_object_mut()
        {
            let sizes = [100.0, 1000.0, 5000.0, 20_000.0, 100_000.0];
            let objects = (c.objects > 0).then(|| range_of(c.objects as f64, &sizes));
            let learned: BTreeMap<_, _> = self
                .learned
                .iter()
                .filter(|(name, _)| self.fresh.contains(*name))
                .collect();
            let facts: BTreeMap<_, _> = self
                .facts
                .iter()
                .filter(|(name, _)| *name != "language")
                .collect();
            map.insert(
                "advanced".to_owned(),
                json!({
                    "commands": c.commands,
                    "tables": c.tables,
                    "objects": objects,
                    "frames": c.frames,
                    "faults": c.faults,
                    "learned": learned,
                    "facts": facts,
                }),
            );
        }
        out
    }
}

/// The system and its version, as far as the system says it without rights.
fn system() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let version = system_version().unwrap_or_default();
        format!("{} {version}", std::env::consts::OS)
            .trim()
            .to_owned()
    })
    .clone()
}

/// `10.0.26100` of `Microsoft Windows [Version 10.0.26100.4351]`, in any language.
#[cfg(windows)]
fn system_version() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("cmd")
        .args(["/D", "/C", "ver"])
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let numbers = text
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|part| part.matches('.').count() >= 2)?;
    Some(numbers.split('.').take(3).collect::<Vec<_>>().join("."))
}

/// `ubuntu 24.04` of the file every distribution has.
#[cfg(not(windows))]
fn system_version() -> Option<String> {
    let text = fs::read_to_string("/etc/os-release").ok()?;
    let value = |key: &str| {
        let line = text.lines().find_map(|l| l.strip_prefix(key))?;
        let plain = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        Some(line.chars().filter(plain).take(20).collect::<String>())
    };
    Some(format!(
        "{} {}",
        value("ID=")?,
        value("VERSION_ID=").unwrap_or_default()
    ))
}

// ----- The thread -----

/// What became of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Taken,
    /// The receiver says that it will never take this.
    Refused,
    /// No connection, or the receiver asks to come back later.
    Later,
}

fn work() {
    // Asked of the system before the lock is taken, which the interface needs too.
    system();
    loop {
        let mut guard = active();
        if guard.as_ref().is_some_and(|a| !a.wake) {
            guard = WAKE
                .wait_timeout(guard, PAUSE)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let Some(a) = guard.as_mut() else {
            return;
        };
        a.wake = false;
        // Under the lock, so that nothing is written after the data was turned off.
        if a.level > Level::Off {
            let live = a.take();
            keep(&a.receiver, live, &a.facts, a.level, today());
        }
        let receiver = a.receiver.clone();
        drop(guard);
        deliver(&receiver, &|path, body| post(&receiver.address, path, body));
    }
}

/// Puts the counts and what ended processes left into the file.
fn keep(
    receiver: &Receiver,
    mut live: Counts,
    facts: &BTreeMap<String, String>,
    level: Level,
    day: u64,
) {
    let (ended, faults) = left_behind(&receiver.dir);
    live.unclean += ended;
    if level == Level::Advanced {
        live.faults.extend(faults);
    }
    save_counts(receiver, live, facts, level, day);
}

/// Sends what waits in the file, deletions first. What a missing connection holds back stays.
fn deliver(receiver: &Receiver, post: &dyn Fn(&str, &Value) -> Answer) {
    let dir = &receiver.dir;
    let kept = read(dir);
    for id in kept.forget {
        if post("/v1/delete", &json!({"app": receiver.app, "id": id})) != Answer::Taken {
            return;
        }
        change(dir, |k| k.forget.remove(&id));
    }
    for summary in kept.pending {
        // Turned off or deleted while the last one was on its way.
        if !read(dir).pending.contains(&summary) {
            continue;
        }
        let answer = post("/v1/summary", &summary);
        if answer == Answer::Later {
            return;
        }
        change(dir, |k| {
            k.pending.retain(|p| *p != summary);
            if answer == Answer::Taken && summary.get("id").and_then(Value::as_str) == Some(&*k.id)
            {
                k.sent.push_back(summary);
                while k.sent.len() > MAX_SENT {
                    k.sent.pop_front();
                }
            }
        });
    }
}

#[cfg(all(feature = "window", not(target_arch = "wasm32")))]
fn post(address: &str, path: &str, body: &Value) -> Answer {
    let sent =
        crate::automation::endpoint::hosted_agent(Duration::from_secs(30), is_local(address))
            .post(format!("{address}{path}"))
            .header("Content-Type", "application/json")
            .send(body.to_string());
    match sent.map(|answer| answer.status().as_u16()) {
        Ok(200..=299) => Answer::Taken,
        Ok(400 | 413 | 422) => Answer::Refused,
        _ => Answer::Later,
    }
}

#[cfg(not(all(feature = "window", not(target_arch = "wasm32"))))]
fn post(_: &str, _: &str, _: &Value) -> Answer {
    Answer::Later
}

// ----- Faults -----

/// The place of a fault in the code without the folders of the computer that built the program.
fn place(file: &str, line: u32) -> String {
    let file = file.replace('\\', "/");
    let ours = ["crates/", "apps/"].iter().find_map(|top| file.rfind(top));
    let short = match ours.and_then(|at| file.get(at..)) {
        Some(short) => short.to_owned(),
        None => {
            let parts: Vec<&str> = file.rsplit('/').take(3).collect();
            parts.into_iter().rev().collect::<Vec<_>>().join("/")
        }
    };
    format!("{short}:{line}")
}

/// Leaves a file for every fault while the advanced part is allowed. The message of the fault is
/// not kept: it could name a file.
fn note_faults() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // The fault may have happened while this thread held the lock.
            let guard = match ACTIVE.try_lock() {
                Ok(guard) => Some(guard),
                Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            let a = guard.as_ref().and_then(|g| g.as_ref());
            if let Some((a, at)) = a
                .filter(|a| a.level == Level::Advanced)
                .zip(info.location())
            {
                let fault = Fault {
                    at: place(at.file(), at.line()),
                    last: a.last.iter().cloned().collect(),
                };
                let name = format!("{FAULT}{}-{}", std::process::id(), at.line());
                if let Ok(text) = serde_json::to_vec(&fault) {
                    let _ = fs::write(a.receiver.dir.join(name), text);
                }
            }
            drop(guard);
            before(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code")]

    use super::*;
    use crate::testutil::dir;

    /// 2026-12-31.
    const DAY: u64 = 20_818;

    fn receiver(name: &str) -> Receiver {
        Receiver {
            address: "https://usage.example.org".into(),
            app: "sample".into(),
            version: "1.2.3".into(),
            dir: dir(name),
        }
    }

    fn day_of(command: &str) -> Counts {
        let mut c = Counts {
            sessions: 1,
            seconds: 1200,
            ..Counts::default()
        };
        c.command(command, End::Done);
        c.count("errors", "cmd.unknown", 1);
        c
    }

    fn sending(receiver: &Receiver, answer: Answer) -> Vec<(String, Value)> {
        let seen = std::cell::RefCell::new(Vec::new());
        deliver(receiver, &|path, body| {
            seen.borrow_mut().push((path.to_owned(), body.clone()));
            answer
        });
        seen.into_inner()
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(11_017), (2000, 3, 1));
        assert_eq!(civil(DAY), (2026, 12, 31));
    }

    #[test]
    fn a_day_goes_out_once_and_the_first_one_at_once_as_well() {
        let r = receiver("usage-days");
        let facts = BTreeMap::from([
            ("language".to_owned(), "tr".to_owned()),
            ("gpu".to_owned(), "Card".to_owned()),
        ]);
        keep(&r, day_of("sample.wall"), &facts, Level::Advanced, DAY);
        // Without a connection it waits.
        assert_eq!(sending(&r, Answer::Later).len(), 1);
        let first = sending(&r, Answer::Taken);
        assert_eq!(first.len(), 1);
        assert!(sending(&r, Answer::Taken).is_empty(), "taken once");
        keep(&r, day_of("sample.wall"), &facts, Level::Advanced, DAY);
        assert!(sending(&r, Answer::Taken).is_empty(), "the day goes on");
        keep(&r, day_of("sample.door"), &facts, Level::Advanced, DAY + 1);
        let next = sending(&r, Answer::Taken);
        let [(path, whole)] = next.as_slice() else {
            panic!("one summary a day, not {}", next.len());
        };
        assert_eq!(path, "/v1/summary");
        assert_eq!(whole["id"], first[0].1["id"]);
        assert_eq!(
            (&whole["day"], &whole["first"]),
            (&json!("2026-12-31"), &json!("2026-12"))
        );
        assert_eq!(
            (&whole["sessions"], &whole["minutes"]),
            (&json!(2), &json!("15-60"))
        );
        assert_eq!(whole["language"], "tr");
        let advanced = &whole["advanced"];
        assert_eq!(advanced["commands"]["sample.wall"], json!([2, 0, 0, 0]));
        assert_eq!(advanced["learned"], json!({"sample.wall": 0}));
        assert_eq!(advanced["facts"], json!({"gpu": "Card"}));
        assert_eq!(read(&r.dir).sent.len(), 2);
    }

    #[test]
    fn the_basic_level_sends_no_advanced_part_and_turning_off_leaves_nothing_to_send() {
        let r = receiver("usage-levels");
        let facts = BTreeMap::from([("gpu".to_owned(), "Card".to_owned())]);
        keep(&r, day_of("sample.wall"), &facts, Level::Advanced, DAY);
        assert!(read(&r.dir).pending[0].get("advanced").is_some());
        drop_unsent(&r.dir, Level::Basic);
        let kept = read(&r.dir);
        assert!(kept.pending[0].get("advanced").is_none());
        assert_eq!((kept.counts.sessions, kept.counts.commands.len()), (1, 0));
        assert!(kept.facts.is_empty() && kept.learned.is_empty());
        drop_unsent(&r.dir, Level::Off);
        assert!(sending(&r, Answer::Taken).is_empty());
        assert_eq!(read(&r.dir).counts, Counts::default());
    }

    #[test]
    fn a_refused_summary_is_dropped_and_not_made_again() {
        let r = receiver("usage-refused");
        keep(
            &r,
            day_of("sample.wall"),
            &BTreeMap::new(),
            Level::Basic,
            DAY,
        );
        assert_eq!(sending(&r, Answer::Refused).len(), 1);
        keep(&r, Counts::default(), &BTreeMap::new(), Level::Basic, DAY);
        assert!(sending(&r, Answer::Taken).is_empty());
        assert!(read(&r.dir).sent.is_empty());
    }

    #[test]
    fn a_process_that_ended_without_a_word_is_counted_once_and_its_fault_told() {
        let r = receiver("usage-ended");
        fs::write(r.dir.join(format!("{ALIVE}1")), "").unwrap();
        let running = File::create(r.dir.join(format!("{ALIVE}2"))).unwrap();
        running.try_lock().unwrap();
        let fault = Fault {
            at: place("/home/someone/crates/arc-app/src/x.rs", 7),
            last: vec!["sample.wall".into()],
        };
        assert_eq!(fault.at, "crates/arc-app/src/x.rs:7");
        assert_eq!(
            place(r"C:\Users\Ada\.cargo\registry\src\i\gpu-1\src\a.rs", 3),
            "gpu-1/src/a.rs:3"
        );
        fs::write(
            r.dir.join(format!("{FAULT}1-7")),
            serde_json::to_vec(&fault).unwrap(),
        )
        .unwrap();
        assert_eq!(left_behind(&r.dir), (1, vec![fault]));
        assert_eq!(left_behind(&r.dir), (0, Vec::new()));
    }

    #[test]
    fn ranges_and_formats_say_no_more_than_they_should() {
        let ends = [5.0, 15.0];
        assert_eq!(
            [1.0, 5.0, 99.0].map(|v| range_of(v, &ends)),
            ["<5", "5-15", "15+"]
        );
        assert_eq!(format_of("/home/ada/Villa.IFC"), "ifc");
        assert_eq!(format_of("/home/ada/Villa.secret"), "other");
        assert_eq!(new_id().len(), 32);
        assert_ne!(new_id(), new_id());
    }

    /// The only test that uses the state of the process.
    #[test]
    fn nothing_is_kept_before_consent_and_only_names_of_the_program_afterwards() {
        let mut builder = ProductBuilder::new("sample", "1");
        register_settings(&mut builder).unwrap();
        let mut registry = crate::settings::SettingsRegistry::new();
        for key in [BASIC, ADVANCED] {
            registry
                .register(Setting {
                    key,
                    ty: SettingType::Bool,
                    default: SettingValue::Bool(false),
                    scope: Scope::User,
                    message_id: "x",
                })
                .unwrap();
        }
        let mut settings = SettingsStore::new(registry);
        let mut r = receiver("usage-consent");
        assert!(!asks(&settings), "a build without a receiver does not ask");
        r.address = "http://usage.example.org".into();
        begin(r.clone());
        assert!(!is_available(), "never without encryption");
        // A port nobody listens at: what is sent waits.
        r.address = "http://127.0.0.1:9".into();
        begin(r.clone());
        assert!(asks(&settings));
        apply(&settings);
        used("sample.window");
        count("views", "plan");
        assert_eq!(
            fs::read_dir(&r.dir).unwrap().count(),
            0,
            "nothing without consent"
        );
        // Advanced alone allows nothing.
        settings
            .set(Scope::User, ADVANCED, SettingValue::Bool(true))
            .unwrap();
        apply(&settings);
        assert_eq!(active().as_ref().unwrap().level, Level::Off);
        settings
            .set(Scope::User, BASIC, SettingValue::Bool(true))
            .unwrap();
        answered();
        assert!(!asks(&settings));
        apply(&settings);
        used("sample.window");
        used("sample.Ada's villa");
        used("other.window");
        count("views", "plan");
        end();
        let kept = read(&r.dir);
        assert!(kept.asked && kept.counts.sessions == 1);
        assert_eq!(
            serde_json::to_value(&kept.counts.tables).unwrap(),
            json!({"views": {"plan": 1}, "windows": {"sample.window": 1}})
        );
        // Deleting keeps the answer and the identifier that the receiver has to forget.
        begin(r.clone());
        assert!(!asks(&settings), "asked once");
        let id = identifier().unwrap();
        apply(&settings);
        forget();
        // The settings follow a frame later; nothing new may be made until then.
        assert_eq!(active().as_ref().unwrap().level, Level::Off);
        assert!(identifier().is_none() && is_forgetting());
        end();
        assert_eq!(read(&r.dir).counts.sessions, 0);
        let requests = sending(&r, Answer::Taken);
        assert_eq!(
            requests,
            [("/v1/delete".to_owned(), json!({"app": "sample", "id": id}))]
        );
        assert!(read(&r.dir).forget.is_empty());
    }
}
