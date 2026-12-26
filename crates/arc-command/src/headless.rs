//! The headless runner (CORE-CMD-031, feature `headless`): the subcommands, flags and exit codes
//! every `<product>-cli` shares.
//!
//! [`run`] is the whole command-line program as a library function: it takes the arguments
//! (without the program name), the [`Product`] and the three standard streams, and returns the
//! [`Exit`] code. A product's `main` only gathers these and returns the code, so tests call the
//! runner in-process. Standard output carries JSON only (one value per line, or the protocol
//! messages of `serve --stdio`); diagnostics and errors go to standard error as JSON lines.
//! Arguments are parsed by hand. The rules are specified in `docs/crates/arc-command.md`,
//! section "Headless runner as implemented".

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use arc_base::{Error, Limits};
use arc_doc::graph::Evaluators;
use arc_doc::package::{self, Contents, LockOwner, Metadata, Mode, Package};
use arc_doc::{Document, DocumentConfig, LoadOptions, TypeRegistry};
use serde_json::{Map, Value, json};

use crate::context::{Clock, Session};
use crate::error::codes;
use crate::macros::{self, MacroStep, Recorder, parse_macro};
use crate::protocol::{
    ACTIVE_DOCUMENT, Log, LogLevel, McpConfig, Server, ServerConfig, SocketClient, SocketConfig,
    ViewRenderer, errors,
};
use crate::registry::Registry;
use crate::roots::Roots;
use crate::schema::parse_params;
use crate::selection::LastHook;
use crate::spec::{Permission, Surface};

/// The exit code of a runner invocation; the numbers follow the headless CLI conventions of
/// the automation architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Exit {
    /// 0: the operation succeeded.
    Success,
    /// 1: the command or operation failed (not found, conflict, cancelled, input/output or a
    /// failed operation).
    Failed,
    /// 2: the arguments do not follow the grammar, or a required command parameter is missing.
    Usage,
    /// 3: the input is invalid or corrupt: parameters that fail validation, a package check
    /// with findings, malformed data.
    Invalid,
    /// 4: an unsupported format, version or feature.
    Unsupported,
    /// 5: a permission class is not granted or a path lies outside the roots.
    Denied,
    /// 6: a limit was exceeded.
    Limit,
    /// 70: an internal fault.
    Internal,
}

impl Exit {
    /// Every exit code, in numeric order.
    pub const ALL: [Self; 8] = [
        Self::Success,
        Self::Failed,
        Self::Usage,
        Self::Invalid,
        Self::Unsupported,
        Self::Denied,
        Self::Limit,
        Self::Internal,
    ];

    /// The process exit code.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failed => 1,
            Self::Usage => 2,
            Self::Invalid => 3,
            Self::Unsupported => 4,
            Self::Denied => 5,
            Self::Limit => 6,
            Self::Internal => 70,
        }
    }

    /// The exit code of an error of `category` (an [`arc_base::Category`] name).
    fn of_category(category: &str) -> Self {
        match category {
            "invalid_input" | "corrupt_data" => Self::Invalid,
            "unsupported" => Self::Unsupported,
            "permission_denied" => Self::Denied,
            "limit_exceeded" => Self::Limit,
            "internal" => Self::Internal,
            _ => Self::Failed,
        }
    }

    /// The exit code of a JSON-RPC error object: `cmd.cli.usage` and parameters missing a
    /// required member are usage errors; everything else goes by category.
    fn of_error(object: &Value) -> Self {
        let data = &object["data"];
        let required = data["details"]["violations"]
            .as_array()
            .is_some_and(|v| v.iter().any(|v| v["kind"] == "required"));
        match data["code"].as_str() {
            Some("cmd.cli.usage") => Self::Usage,
            Some("cmd.params.invalid") if required => Self::Usage,
            _ => Self::of_category(data["category"].as_str().unwrap_or("internal")),
        }
    }
}

/// What a product gives the runner: its name and version, its object types and commands, and
/// the clock and edit-lock owner of the process.
pub struct Product {
    /// The product name reported by `arc.initialize`.
    pub name: String,
    /// The product version reported by `arc.initialize`.
    pub version: String,
    /// The object types documents are loaded with.
    pub types: Arc<TypeRegistry>,
    /// The node evaluators of documents.
    pub evaluators: Arc<Evaluators>,
    /// The commands.
    pub registry: Registry,
    /// The clock of command sessions.
    pub clock: Arc<dyn Clock>,
    /// The owner written to the edit lock of a package opened for saving.
    pub owner: LockOwner,
    /// The product's answer for the keyword `last`, given to every session of the runner.
    pub last: Option<LastHook>,
}

impl std::fmt::Debug for Product {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Product")
            .field("name", &self.name)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// The usage text written to standard error by `help`.
pub const USAGE: &str = "\
usage: <product>-cli <subcommand> [flags]
  commands                                      list the commands (JSON)
  describe <command>                            describe one command
  validate-params <command> [--params P]        validate parameters without running
  run <file> --command <id> [--params P] [--seed N] [--save] [--create] [--record M]
                                                run one command against a package
  play <file> --macro M [--save] [--create]     play a macro or command list on a package
  batch <file>... --macro M [--save] [--create] play it on each package, one result per file
  inspect <file> [--check]                      dump a package (and check it)
  validate <file>                               check a package
  serve --stdio [<file>...] [--save] [--create] [--record M]
                                                serve the automation protocol on stdin/stdout
  mcp [<file>] [--save] [--create] [--record M] [--all-tools]
                                                serve the Model Context Protocol on stdin/stdout,
                                                with one tool per command with --all-tools
  mcp --attach [--all-tools]                    the same on the active document of the running
                                                application, which must allow automation
  help                                          this text
flags: --seed N (run, play, batch, serve, mcp), --read-root <dir>, --write-root <dir>
       (repeatable), --allow-edit, --allow-network,
       --allow-process, --json (output is always JSON); --create makes an empty package at
       a new path inside a write root; P is JSON text or @<file>;
       M is a macro file path inside the read roots (--macro) or write roots (--record)
";

/// The subcommands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sub {
    Commands,
    Describe,
    ValidateParams,
    Run,
    Inspect,
    Validate,
    Serve,
    Mcp,
    Play,
    Batch,
    Help,
}

/// The parsed arguments.
#[derive(Debug)]
struct Options {
    sub: Sub,
    positional: Vec<OsString>,
    command: Option<String>,
    params: Option<OsString>,
    seed: Option<u64>,
    save: bool,
    create: bool,
    check: bool,
    stdio: bool,
    attach: bool,
    all_tools: bool,
    macro_path: Option<PathBuf>,
    record: Option<PathBuf>,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    allow: BTreeSet<Permission>,
}

/// A failed invocation: its exit code and the JSON-RPC error object reported on stderr.
#[derive(Debug)]
struct Failure {
    exit: Exit,
    error: Value,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let error = errors::error_object(&error, Map::new());
        Self {
            exit: Exit::of_error(&error),
            error,
        }
    }
}

fn usage(reason: impl Into<String>) -> Failure {
    Error::new(codes::CLI_USAGE)
        .with_detail("reason", reason.into())
        .into()
}

/// Runs the command-line program: parses `args` (without the program name), performs the
/// subcommand for `product` with the given streams and returns the exit code. Never panics: a
/// fault is contained and reported as [`Exit::Internal`].
pub fn run<R, W, E>(
    args: impl IntoIterator<Item = OsString>,
    product: &Product,
    stdin: R,
    stdout: W,
    stderr: E,
) -> Exit
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    run_with_renderer(args, product, None, stdin, stdout, stderr)
}

/// The per-document setup a product gives the runner: it is called once for every document the
/// runner opens or creates, before any command runs on it. A product installs its document
/// validators and other document hooks here; an error stops the subcommand and is reported
/// like an error of opening the document.
pub type DocumentSetup = dyn Fn(&Document) -> arc_base::Result<()> + Send + Sync;

/// [`run`] with a renderer for `view.render` and the MCP `render_view` tool of the protocol
/// subcommands (`serve`, `mcp`). Without one those answer `cmd.render.unavailable`.
pub fn run_with_renderer<R, W, E>(
    args: impl IntoIterator<Item = OsString>,
    product: &Product,
    renderer: Option<&dyn ViewRenderer>,
    stdin: R,
    stdout: W,
    stderr: E,
) -> Exit
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    run_with_setup(args, product, renderer, None, stdin, stdout, stderr)
}

/// [`run_with_renderer`] with the product's [`DocumentSetup`], called for every document the
/// subcommand opens or creates.
pub fn run_with_setup<R, W, E>(
    args: impl IntoIterator<Item = OsString>,
    product: &Product,
    renderer: Option<&dyn ViewRenderer>,
    setup: Option<&DocumentSetup>,
    stdin: R,
    stdout: W,
    stderr: E,
) -> Exit
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    let host = Host {
        renderer,
        setup,
        ..Host::default()
    };
    run_hosted(args, product, &host, stdin, stdout, stderr)
}

/// What a product gives the runner beyond its commands. The default has none of it.
#[derive(Default)]
pub struct Host<'a> {
    /// Answers `view.render` and the MCP `render_view` tool.
    pub renderer: Option<&'a dyn ViewRenderer>,
    /// Called for every document the runner opens or creates.
    pub setup: Option<&'a DocumentSetup>,
    /// The texts of message identifiers, for the descriptions of the MCP tools and commands.
    pub messages: BTreeMap<String, String>,
    /// The automation socket of the product's application, for `mcp --attach`.
    pub application: Option<SocketConfig>,
}

impl std::fmt::Debug for Host<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("application", &self.application)
            .finish_non_exhaustive()
    }
}

/// [`run`] with everything a product may add.
pub fn run_hosted<R, W, E>(
    args: impl IntoIterator<Item = OsString>,
    product: &Product,
    host: &Host<'_>,
    stdin: R,
    stdout: W,
    mut stderr: E,
) -> Exit
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    let args: Vec<OsString> = args.into_iter().collect();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        execute(args, product, host, stdin, stdout, &mut stderr)
    }));
    let failure = match outcome {
        Ok(Ok(exit)) => return exit,
        Ok(Err(failure)) => failure,
        Err(_) => Error::new(codes::FAULT).into(),
    };
    let line = json!({"error": failure.error}).to_string();
    let _ = writeln!(stderr, "{line}");
    failure.exit
}

fn parse(args: Vec<OsString>) -> Result<Options, Failure> {
    let mut args = args.into_iter();
    let sub = match args.next().as_ref().and_then(|a| a.to_str()) {
        Some("commands") => Sub::Commands,
        Some("describe") => Sub::Describe,
        Some("validate-params") => Sub::ValidateParams,
        Some("run") => Sub::Run,
        Some("inspect") => Sub::Inspect,
        Some("validate") => Sub::Validate,
        Some("serve") => Sub::Serve,
        Some("mcp") => Sub::Mcp,
        Some("play") => Sub::Play,
        Some("batch") => Sub::Batch,
        Some("help" | "--help" | "-h") => Sub::Help,
        Some(_) => return Err(usage("unknown_subcommand")),
        None => return Err(usage("no_subcommand")),
    };
    let mut o = Options {
        sub,
        positional: Vec::new(),
        command: None,
        params: None,
        seed: None,
        save: false,
        create: false,
        check: false,
        stdio: false,
        attach: false,
        all_tools: false,
        macro_path: None,
        record: None,
        read_roots: Vec::new(),
        write_roots: Vec::new(),
        allow: BTreeSet::new(),
    };
    let mut flags_ended = false;
    while let Some(arg) = args.next() {
        let flag = arg.to_str().filter(|a| !flags_ended && a.starts_with("--"));
        let Some(flag) = flag else {
            o.positional.push(arg);
            continue;
        };
        if flag == "--" {
            flags_ended = true;
            continue;
        }
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(OsString::from(value))),
            None => (flag, None),
        };
        flag_into(&mut o, name, inline, &mut args)?;
    }
    check_arity(&o)?;
    Ok(o)
}

/// Applies the flag `name` (with its `=value`, if any) to `o`.
fn flag_into(
    o: &mut Options,
    name: &str,
    inline: Option<OsString>,
    rest: &mut impl Iterator<Item = OsString>,
) -> Result<(), Failure> {
    let sub = o.sub;
    let allowed = |subs: &[Sub]| -> Result<(), Failure> {
        if subs.contains(&sub) || sub == Sub::Help {
            Ok(())
        } else {
            Err(usage(format!("flag_not_allowed:{name}")))
        }
    };
    let has_value = inline.is_some();
    let mut value = || -> Result<OsString, Failure> {
        inline
            .clone()
            .or_else(|| rest.next())
            .ok_or_else(|| usage(format!("missing_value:{name}")))
    };
    let text = |value: OsString| -> Result<String, Failure> {
        value
            .into_string()
            .map_err(|_| usage(format!("not_utf8:{name}")))
    };
    let once = |taken: bool| -> Result<(), Failure> {
        if taken {
            Err(usage(format!("repeated:{name}")))
        } else {
            Ok(())
        }
    };
    match name {
        "--read-root" => o.read_roots.push(PathBuf::from(value()?)),
        "--write-root" => o.write_roots.push(PathBuf::from(value()?)),
        "--command" => {
            allowed(&[Sub::Run])?;
            once(o.command.is_some())?;
            o.command = Some(text(value()?)?);
        }
        "--params" => {
            allowed(&[Sub::Run, Sub::ValidateParams])?;
            once(o.params.is_some())?;
            o.params = Some(value()?);
        }
        "--macro" => {
            allowed(&[Sub::Play, Sub::Batch])?;
            once(o.macro_path.is_some())?;
            o.macro_path = Some(PathBuf::from(value()?));
        }
        "--record" => {
            allowed(&[Sub::Run, Sub::Serve, Sub::Mcp])?;
            once(o.record.is_some())?;
            o.record = Some(PathBuf::from(value()?));
        }
        "--seed" => {
            allowed(&[Sub::Run, Sub::Serve, Sub::Mcp, Sub::Play, Sub::Batch])?;
            once(o.seed.is_some())?;
            let seed = text(value()?)?;
            let seed = (!seed.starts_with('+'))
                .then(|| seed.parse::<u64>().ok())
                .flatten()
                .ok_or_else(|| usage("seed"))?;
            o.seed = Some(seed);
        }
        _ => {
            if has_value {
                return Err(usage(format!("unexpected_value:{name}")));
            }
            switch_into(o, name, allowed)?;
        }
    }
    Ok(())
}

/// Applies the flag `name`, which takes no value, to `o`. `allowed` refuses a flag that the
/// subcommand does not take.
fn switch_into(
    o: &mut Options,
    name: &str,
    allowed: impl Fn(&[Sub]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let edits = [Sub::Run, Sub::Serve, Sub::Mcp, Sub::Play, Sub::Batch];
    let permission = match name {
        "--allow-edit" => Some(Permission::Edit),
        "--allow-network" => Some(Permission::Network),
        "--allow-process" => Some(Permission::Process),
        _ => None,
    };
    if let Some(permission) = permission {
        o.allow.insert(permission);
        return Ok(());
    }
    let (subs, switch): (&[Sub], _) = match name {
        "--json" => return Ok(()),
        "--help" => {
            o.sub = Sub::Help;
            return Ok(());
        }
        "--save" => (&edits, &mut o.save),
        "--create" => (&edits, &mut o.create),
        "--check" => (&[Sub::Inspect], &mut o.check),
        "--stdio" => (&[Sub::Serve], &mut o.stdio),
        "--attach" => (&[Sub::Mcp], &mut o.attach),
        "--all-tools" => (&[Sub::Mcp], &mut o.all_tools),
        _ => return Err(usage(format!("unknown_flag:{name}"))),
    };
    allowed(subs)?;
    *switch = true;
    Ok(())
}

fn check_arity(o: &Options) -> Result<(), Failure> {
    let count = o.positional.len();
    let fits = match o.sub {
        Sub::Commands => count == 0,
        Sub::Describe
        | Sub::ValidateParams
        | Sub::Run
        | Sub::Inspect
        | Sub::Validate
        | Sub::Play => count == 1,
        Sub::Batch => count >= 1,
        Sub::Mcp => count <= 1,
        Sub::Serve | Sub::Help => true,
    };
    if !fits {
        return Err(usage("arguments"));
    }
    if o.sub == Sub::Run && o.command.is_none() {
        return Err(usage("missing_flag:--command"));
    }
    if o.sub == Sub::Serve && !o.stdio {
        return Err(usage("missing_flag:--stdio"));
    }
    if matches!(o.sub, Sub::Play | Sub::Batch) && o.macro_path.is_none() {
        return Err(usage("missing_flag:--macro"));
    }
    // The document, its file and the permissions are those of the running application.
    if o.attach
        && (count > 0
            || o.save
            || o.create
            || o.record.is_some()
            || !o.allow.is_empty()
            || !o.read_roots.is_empty()
            || !o.write_roots.is_empty())
    {
        return Err(usage("attach_arguments"));
    }
    // A macro names no document, so a recording covers one.
    if o.record.is_some() && count > 1 {
        return Err(usage("record_documents"));
    }
    Ok(())
}

/// Writes log records to stderr as JSON lines.
struct StderrLog<E>(Mutex<E>);

impl<E: Write + Send> Log for StderrLog<E> {
    fn log(&self, level: LogLevel, event: &str, detail: &str) {
        let level = match level {
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warning => "warning",
            LogLevel::Error => "error",
        };
        let line = json!({"level": level, "event": event, "detail": detail}).to_string();
        let mut stderr = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(stderr, "{line}");
    }
}

fn execute<R, W, E>(
    args: Vec<OsString>,
    product: &Product,
    host: &Host<'_>,
    stdin: R,
    mut stdout: W,
    stderr: &mut E,
) -> Result<Exit, Failure>
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    let o = parse(args)?;
    if o.sub == Sub::Help {
        let _ = stderr.write_all(USAGE.as_bytes());
        return Ok(Exit::Success);
    }
    let limits = Limits::DEFAULT;
    let config = config(&o, product)?;
    if o.sub == Sub::Batch {
        return batch(&o, product, &config, host.setup, &limits, &mut stdout);
    }
    // The recording's path is checked before anything runs; the file is written at the end.
    if let Some(path) = o.record.as_deref() {
        config.roots.check_write(path)?;
    }
    // The packages this run creates are removed again unless the run succeeds or saves them;
    // the list outlives the packages, which must be closed before their files are removed.
    let mut created = Vec::new();
    let result = run_session(
        &o,
        product,
        config,
        host,
        &limits,
        stdin,
        &mut stdout,
        stderr,
        &mut created,
    );
    if result.is_ok() {
        keep(&mut created);
    }
    result
}

/// The body of [`execute`]: opens the documents, serves or runs, saves and records.
#[allow(clippy::too_many_arguments, reason = "the parts of one invocation")]
fn run_session<R, W, E>(
    o: &Options,
    product: &Product,
    config: ServerConfig,
    host: &Host<'_>,
    limits: &Limits,
    stdin: R,
    stdout: &mut W,
    stderr: &mut E,
    created: &mut Vec<Created>,
) -> Result<Exit, Failure>
where
    R: BufRead,
    W: Write + Send,
    E: Write + Send,
{
    let recorder = Recorder::new(&product.name, &product.version, limits);
    let record = o.record.as_deref();
    let log = StderrLog(Mutex::new(stderr));
    let mut documents = BTreeMap::new();
    let mut packages = Vec::new();
    if matches!(o.sub, Sub::Run | Sub::Serve | Sub::Mcp | Sub::Play) {
        for path in &o.positional {
            let path = Path::new(path);
            let key = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| usage("document_name"))?
                .to_owned();
            let (package, document) =
                open(product, &config.roots, path, o, host.setup, limits, created)?;
            if documents.insert(key, document).is_some() {
                return Err(usage("duplicate_document_name"));
            }
            packages.push(package);
        }
    }
    let session = session(&config, limits);
    let roots = config.roots.clone();
    let recording = record.is_some().then_some(&recorder);
    let server = Server::new(&product.registry, &documents, config, &log);
    let server = attached(server, recording, host.renderer);
    let call = |method: &str, params: Value| server.call(method, params).map_err(failure);
    let name = || -> Result<String, Failure> {
        o.positional
            .first()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .ok_or_else(|| usage("not_utf8:command"))
    };
    let file = || o.positional.first().map(Path::new).unwrap_or(Path::new(""));
    let (output, exit) = match o.sub {
        Sub::Commands => (call("command.list", json!({}))?, Exit::Success),
        Sub::Describe => (
            call("command.describe", json!({"command": name()?}))?,
            Exit::Success,
        ),
        Sub::ValidateParams => {
            let params = read_params(o.params.as_ref(), limits)?;
            let result = call(
                "command.validate",
                json!({"command": name()?, "params": params}),
            )?;
            let exit = if result["valid"] == true {
                Exit::Success
            } else {
                Exit::Invalid
            };
            (result, exit)
        }
        Sub::Run => {
            let params = read_params(o.params.as_ref(), limits)?;
            let document = documents.keys().next().cloned().unwrap_or_default();
            let result = call(
                "command.run",
                json!({"document": document, "command": o.command, "params": params,
                       "seed": o.seed.unwrap_or(0)}),
            )?;
            check_recording(record, &recorder)?;
            save_if(o.save, &mut packages, &documents, created)?;
            write_record(record, &roots, &recorder)?;
            (result, Exit::Success)
        }
        Sub::Play => {
            let steps = read_macro(&session, o.macro_path.as_deref(), limits)?;
            let document = documents
                .values()
                .next()
                .ok_or_else(|| usage("arguments"))?;
            let result = play_on(product, document, &session, &steps, o.seed.unwrap_or(0))?;
            save_if(o.save, &mut packages, &documents, created)?;
            (result, Exit::Success)
        }
        Sub::Inspect | Sub::Validate => check(o.sub, o.check, file(), limits)?,
        Sub::Serve | Sub::Mcp | Sub::Batch | Sub::Help => {
            if o.sub == Sub::Mcp {
                serve_mcp(&server, o, host, &documents, stdin, stdout)?;
            } else {
                server.serve(stdin, stdout).map_err(io_failure)?;
            }
            check_recording(record, &recorder)?;
            save_if(o.save, &mut packages, &documents, created)?;
            write_record(record, &roots, &recorder)?;
            return Ok(Exit::Success);
        }
    };
    writeln!(stdout, "{output}")
        .and_then(|()| stdout.flush())
        .map_err(io_failure)?;
    Ok(exit)
}

/// The server with the recorder and the renderer the run was given, when there are any.
fn attached<'a>(
    server: Server<'a>,
    recorder: Option<&'a Recorder>,
    renderer: Option<&'a dyn ViewRenderer>,
) -> Server<'a> {
    let server = match recorder {
        Some(recorder) => server.with_recorder(recorder),
        None => server,
    };
    match renderer {
        Some(renderer) => server.with_view_renderer(renderer),
        None => server,
    }
}

/// Serves the Model Context Protocol over the streams: on the first document, or with `--attach`
/// on the active document of the running application.
fn serve_mcp<R: BufRead, W: Write + Send>(
    server: &Server<'_>,
    o: &Options,
    host: &Host<'_>,
    documents: &BTreeMap<String, Document>,
    stdin: R,
    stdout: &mut W,
) -> Result<(), Failure> {
    let document = if o.attach {
        ACTIVE_DOCUMENT.to_owned()
    } else {
        documents.keys().next().cloned().unwrap_or_default()
    };
    let config = McpConfig {
        document,
        messages: host.messages.clone(),
        compact: !o.all_tools,
    };
    if !o.attach {
        return server.serve_mcp(&config, stdin, stdout).map_err(io_failure);
    }
    let application = host
        .application
        .clone()
        .ok_or_else(|| Error::new(codes::SOCKET_UNSUPPORTED))?;
    let client = SocketClient::new(application, "mcp", [Permission::Read, Permission::Edit]);
    let call = |method: &str, params: Value| client.call(method, &params);
    server
        .serve_mcp_through(&call, &config, stdin, stdout)
        .map_err(io_failure)
}

/// The protocol configuration of the flags: the ceiling is `read`, the classes of the
/// `--allow-*` flags, `file_read` with any root and `file_write` with a write root.
fn config(o: &Options, product: &Product) -> Result<ServerConfig, Failure> {
    let mut ceiling = o.allow.clone();
    ceiling.insert(Permission::Read);
    if !o.read_roots.is_empty() || !o.write_roots.is_empty() {
        ceiling.insert(Permission::FileRead);
    }
    if !o.write_roots.is_empty() {
        ceiling.insert(Permission::FileWrite);
    }
    let mut config = ServerConfig::new(&product.name, &product.version, ceiling);
    config.roots = Roots::new(&o.read_roots, &o.write_roots)?;
    config.clock = Arc::clone(&product.clock);
    config.last = product.last.clone();
    config.seed = o.seed.unwrap_or(0);
    if o.sub == Sub::Mcp {
        config.surface = Surface::Mcp;
    }
    Ok(config)
}

/// A command session granted the whole ceiling of `config`, as [`Server::call`] uses.
fn session(config: &ServerConfig, limits: &Limits) -> Session {
    let mut session = Session::new(Surface::Automation, config.ceiling.clone());
    session.limits = *limits;
    session.clock = Arc::clone(&config.clock);
    session.units = config.units.clone();
    session.roots = config.roots.clone();
    session.with_last_hook(config.last.clone())
}

/// Refuses a recording the session could not express, before anything is saved.
fn check_recording(record: Option<&Path>, recorder: &Recorder) -> Result<(), Failure> {
    if record.is_some() && recorder.is_unrecordable() {
        return Err(Error::new(codes::MACRO_UNRECORDABLE).into());
    }
    Ok(())
}

/// Writes the recorded macro to `record` through the write roots. Nothing is written, and an
/// existing file stays as it is, when the recording has no step.
fn write_record(record: Option<&Path>, roots: &Roots, recorder: &Recorder) -> Result<(), Failure> {
    let Some(path) = record else {
        return Ok(());
    };
    check_recording(Some(path), recorder)?;
    if recorder.is_empty() {
        return Ok(());
    }
    let mut file = roots.create_write(path)?;
    file.write_all(recorder.text().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(io_failure)
}

/// Reads and parses the macro at `path` through the session's read roots, at most
/// `input_bytes` bytes.
fn read_macro(
    session: &Session,
    path: Option<&Path>,
    limits: &Limits,
) -> Result<Vec<MacroStep>, Failure> {
    let path = path.ok_or_else(|| usage("missing_flag:--macro"))?;
    let file = session.roots.open_read(path)?;
    let mut bytes = Vec::new();
    file.take(limits.input_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_failure)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        Error::new(codes::MACRO_MALFORMED)
            .with_arg("line", 0)
            .with_detail("line", 0)
            .with_detail("reason", "utf8")
    })?;
    Ok(parse_macro(&text, limits)?.steps)
}

/// Plays `steps` on `document` and gives the output: the revision after playback and, per
/// step, its line number, command and result value. `seed` is mixed into the steps that were not
/// recorded (a command list); a recorded step keeps the identifiers it was recorded with.
fn play_on(
    product: &Product,
    document: &Document,
    session: &Session,
    steps: &[MacroStep],
    seed: u64,
) -> Result<Value, Failure> {
    let mut steps = steps.to_vec();
    for step in &mut steps {
        if step.revision.is_none() {
            step.seed ^= seed;
        }
    }
    let outcomes = macros::play(&product.registry, document, session, &steps, "macro")?;
    let results: Vec<Value> = steps
        .iter()
        .zip(&outcomes)
        .map(|(step, outcome)| {
            json!({"line": step.line_number, "command": outcome.command, "value": outcome.value})
        })
        .collect();
    Ok(json!({"revision": document.snapshot().revision(), "results": results}))
}

/// `batch`: plays the macro on each package in turn, saving each that succeeded with
/// `--save`, and writes one line `{"file", "result"}` or `{"file", "error"}` per package.
/// Exit 1 when any package failed; a macro that cannot be read fails before any package.
fn batch<W: Write>(
    o: &Options,
    product: &Product,
    config: &ServerConfig,
    setup: Option<&DocumentSetup>,
    limits: &Limits,
    stdout: &mut W,
) -> Result<Exit, Failure> {
    let session = session(config, limits);
    let steps = read_macro(&session, o.macro_path.as_deref(), limits)?;
    let mut exit = Exit::Success;
    for path in &o.positional {
        let path = Path::new(path);
        // Each package stands on its own: a failed one is reported and its new file removed.
        let mut created = Vec::new();
        let played = open(product, &config.roots, path, o, setup, limits, &mut created).and_then(
            |(mut package, document)| {
                let result = play_on(product, &document, &session, &steps, o.seed.unwrap_or(0))?;
                if o.save {
                    package.save_document(&document, &[], None, &mut |_| Ok(()))?;
                }
                Ok(result)
            },
        );
        if played.is_ok() {
            keep(&mut created);
        }
        let file = path.to_string_lossy();
        let line = match played {
            Ok(result) => json!({"file": file, "result": result}),
            Err(failure) => {
                exit = Exit::Failed;
                json!({"file": file, "error": failure.error})
            }
        };
        writeln!(stdout, "{line}").map_err(io_failure)?;
    }
    stdout.flush().map_err(io_failure)?;
    Ok(exit)
}

/// Writes `error` to `stderr` as the runner reports errors (one line `{"error": <error
/// object>}`) and returns its exit code. Product subcommands use it to report like the shared
/// ones.
pub fn report_error<E: Write>(error: Error, stderr: &mut E) -> Exit {
    let failure = Failure::from(error);
    let line = json!({"error": failure.error}).to_string();
    let _ = writeln!(stderr, "{line}");
    failure.exit
}

fn failure(error: Value) -> Failure {
    Failure {
        exit: Exit::of_error(&error),
        error,
    }
}

fn io_failure(error: io::Error) -> Failure {
    let reason = match error.kind() {
        io::ErrorKind::BrokenPipe => "broken_pipe",
        io::ErrorKind::PermissionDenied => "denied",
        _ => "other",
    };
    Error::new(codes::PATH_IO)
        .with_detail("reason", reason)
        .into()
}

/// Opens the package at `path` as a document, or creates it when `--create` is given; then
/// calls the product's setup on the document. An existing package is opened for editing when
/// it is to be saved, and read-only otherwise. A new package is reserved under the write roots
/// (the name is taken exclusively, see [`Roots::reserve`]), written in place and opened for
/// editing; the reserved file is listed in `created` before anything else can fail.
fn open(
    product: &Product,
    roots: &Roots,
    path: &Path,
    o: &Options,
    setup: Option<&DocumentSetup>,
    limits: &Limits,
    created: &mut Vec<Created>,
) -> Result<(Package, Document), Failure> {
    let package = if o.create {
        let target = roots.reserve(path)?;
        created.push(Created {
            path: target.clone(),
            keep: false,
        });
        let metadata = Metadata {
            created_by: Some(format!("{} {}", product.name, product.version)),
            ..Metadata::default()
        };
        let contents = Contents {
            metadata: &metadata,
            types: &[],
            objects: &[],
            previews: &[],
            snapshot: None,
        };
        package::write(&target, &contents, &mut |_| Ok(()))?;
        Package::open(&target, Mode::Edit(&product.owner), limits)?
    } else {
        let mode = if o.save {
            Mode::Edit(&product.owner)
        } else {
            Mode::ReadOnly
        };
        Package::open(path, mode, limits)?
    };
    let options = LoadOptions {
        limits: *limits,
        ..LoadOptions::default()
    };
    let document = package.open_document(
        Arc::clone(&product.types),
        Arc::clone(&product.evaluators),
        &options,
        DocumentConfig::default(),
    )?;
    if let Some(setup) = setup {
        setup(&document)?;
    }
    Ok((package, document))
}

/// [`save`] when `wanted`; a saved package is kept even if the run fails later.
fn save_if(
    wanted: bool,
    packages: &mut [Package],
    documents: &BTreeMap<String, Document>,
    created: &mut [Created],
) -> Result<(), Failure> {
    if wanted {
        save(packages, documents)?;
        keep(created);
    }
    Ok(())
}

/// A package file this run created at a reserved name. It is removed when dropped unless kept,
/// so a run that fails before its result is kept leaves no file behind.
struct Created {
    path: PathBuf,
    keep: bool,
}

impl Drop for Created {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Keeps the files `created` lists.
fn keep(created: &mut [Created]) {
    for file in created {
        file.keep = true;
    }
}

/// Saves every document into its package, in the order they were named.
fn save(packages: &mut [Package], documents: &BTreeMap<String, Document>) -> Result<(), Failure> {
    for package in packages {
        let document = documents.iter().find_map(|(key, document)| {
            let stem = package.path().file_stem().and_then(|s| s.to_str());
            (stem == Some(key.as_str())).then_some(document)
        });
        if let Some(document) = document {
            package.save_document(document, &[], None, &mut |_| Ok(()))?;
        }
    }
    Ok(())
}

/// The output and exit code of `inspect` (with `findings` when `check` is set) and `validate`.
fn check(sub: Sub, check: bool, path: &Path, limits: &Limits) -> Result<(Value, Exit), Failure> {
    let mut output = if sub == Sub::Inspect {
        package::inspect(path, limits)?
    } else {
        json!({})
    };
    let mut exit = Exit::Success;
    if check || sub == Sub::Validate {
        let findings = findings(path, limits)?;
        if !findings.is_empty() {
            exit = Exit::Invalid;
        }
        if let Some(map) = output.as_object_mut() {
            map.insert("findings".into(), Value::Array(findings));
        }
    }
    Ok((output, exit))
}

fn findings(path: &Path, limits: &Limits) -> Result<Vec<Value>, Failure> {
    Ok(package::check(path, limits)?
        .iter()
        .map(|finding| errors::error_data(finding, Map::new()))
        .collect())
}

/// The parameters of `--params`: JSON text, or `@<file>` for the JSON text of a file, read
/// with at most `input_bytes` bytes; none is `{}`.
fn read_params(params: Option<&OsString>, limits: &Limits) -> Result<Value, Failure> {
    let Some(params) = params else {
        return Ok(json!({}));
    };
    let text = params.to_str().ok_or_else(|| usage("not_utf8:--params"))?;
    let Some(path) = text.strip_prefix('@') else {
        return Ok(parse_params(text, limits)?);
    };
    let file = std::fs::File::open(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Error::new(codes::PATH_NOT_FOUND).into()
        } else {
            io_failure(e)
        }
    })?;
    let mut bytes = Vec::new();
    file.take(limits.input_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_failure)?;
    let text = String::from_utf8(bytes).map_err(|_| Error::new(codes::PARAMS_MALFORMED))?;
    Ok(parse_params(&text, limits)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_session_carries_the_products_last_hook() {
        let mut config = ServerConfig::new("p", "1", [Permission::Read]);
        assert!(session(&config, &Limits::DEFAULT).last.is_none());
        let hook: LastHook = Arc::new(|_: &arc_doc::Snapshot| Vec::new());
        config.last = Some(hook);
        assert!(session(&config, &Limits::DEFAULT).last.is_some());
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn reason(result: Result<Options, Failure>) -> String {
        match result {
            Ok(o) => panic!("parsed: {o:?}"),
            Err(f) => {
                assert_eq!(f.exit, Exit::Usage);
                f.error["data"]["details"]["reason"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
        }
    }

    #[test]
    fn subcommands_and_flags_parse() {
        let o = parse(args(&[
            "run",
            "a.arc",
            "--command=x.y.z",
            "--params",
            "{}",
            "--seed",
            "7",
            "--save",
            "--allow-edit",
            "--read-root",
            "/r",
            "--json",
        ]))
        .unwrap();
        assert_eq!(o.sub, Sub::Run);
        assert_eq!(o.positional, args(&["a.arc"]));
        assert_eq!(o.command.as_deref(), Some("x.y.z"));
        assert_eq!(o.seed, Some(7));
        assert!(o.save && o.allow.contains(&Permission::Edit));
        assert_eq!(o.read_roots, vec![PathBuf::from("/r")]);
        let o = parse(args(&["serve", "--stdio", "--", "--a.arc", "b.arc"])).unwrap();
        assert_eq!(o.positional, args(&["--a.arc", "b.arc"]));
    }

    #[test]
    fn malformed_arguments_are_usage_errors() {
        assert_eq!(reason(parse(args(&[]))), "no_subcommand");
        assert_eq!(reason(parse(args(&["frobnicate"]))), "unknown_subcommand");
        assert_eq!(reason(parse(args(&["commands", "x"]))), "arguments");
        assert_eq!(reason(parse(args(&["run", "a"]))), "missing_flag:--command");
        assert_eq!(reason(parse(args(&["serve"]))), "missing_flag:--stdio");
        assert_eq!(reason(parse(args(&["mcp", "a", "b"]))), "arguments");
        assert_eq!(
            reason(parse(args(&["mcp", "--stdio"]))),
            "flag_not_allowed:--stdio"
        );
        assert_eq!(
            reason(parse(args(&["commands", "--save"]))),
            "flag_not_allowed:--save"
        );
        assert_eq!(
            reason(parse(args(&["run", "a", "--command"]))),
            "missing_value:--command"
        );
        assert_eq!(
            reason(parse(args(&[
                "run",
                "a",
                "--command",
                "x",
                "--command",
                "y"
            ]))),
            "repeated:--command"
        );
        assert_eq!(
            reason(parse(args(&["run", "a", "--command", "x", "--seed", "+1"]))),
            "seed"
        );
        assert_eq!(
            reason(parse(args(&["commands", "--json=1"]))),
            "unexpected_value:--json"
        );
        assert_eq!(
            reason(parse(args(&["commands", "--nope"]))),
            "unknown_flag:--nope"
        );
        assert_eq!(reason(parse(args(&["play", "a"]))), "missing_flag:--macro");
        assert_eq!(reason(parse(args(&["batch", "--macro", "m"]))), "arguments");
        assert_eq!(
            reason(parse(args(&["run", "a", "--macro", "m"]))),
            "flag_not_allowed:--macro"
        );
        assert_eq!(
            reason(parse(args(&[
                "serve", "--stdio", "--record", "r", "a", "b"
            ]))),
            "record_documents"
        );
        let o = parse(args(&["batch", "a", "b", "--macro=m", "--save"])).unwrap();
        assert_eq!((o.sub, o.positional.len()), (Sub::Batch, 2));
    }

    #[test]
    fn errors_map_to_exit_codes() {
        let exit = |code| Failure::from(Error::new(code)).exit;
        assert_eq!(exit(codes::CLI_USAGE), Exit::Usage);
        assert_eq!(exit(codes::PARAMS_MALFORMED), Exit::Invalid);
        assert_eq!(exit(codes::PREVIEW_UNSUPPORTED), Exit::Unsupported);
        assert_eq!(exit(codes::PATH_OUTSIDE_ROOTS), Exit::Denied);
        assert_eq!(exit(codes::PARAMS_LIMIT_EXCEEDED), Exit::Limit);
        assert_eq!(exit(codes::FAULT), Exit::Internal);
        assert_eq!(exit(codes::UNKNOWN), Exit::Failed);
        let missing = Error::new(codes::PARAMS_INVALID)
            .with_detail("violations", r#"[{"pointer":"/a","kind":"required"}]"#);
        assert_eq!(Failure::from(missing).exit, Exit::Usage);
        let wrong = Error::new(codes::PARAMS_INVALID)
            .with_detail("violations", r#"[{"pointer":"/a","kind":"type"}]"#);
        assert_eq!(Failure::from(wrong).exit, Exit::Invalid);
        let codes: Vec<u8> = Exit::ALL.iter().map(|e| e.code()).collect();
        assert_eq!(codes, [0, 1, 2, 3, 4, 5, 6, 70]);
    }
}
