//! The client of a [`LocalSocket`](super::LocalSocket): what a program on the same machine uses to
//! work on the documents of a running application.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use arc_base::Error;
use serde_json::{Map, Value, json};

use super::{Channel, SocketConfig, TOKEN_BYTES, Wire, io_error, name_ok, transport};
use crate::protocol::{MAX_MESSAGE_BYTES, errors};
use crate::spec::Permission;

/// A connection to the socket of a running application, opened when it is needed: a call after the
/// application was closed, or started later, connects again.
pub struct SocketClient {
    config: SocketConfig,
    /// The name this program gives itself in its session.
    program: String,
    permissions: BTreeSet<Permission>,
    connection: Mutex<Option<Connection>>,
}

impl std::fmt::Debug for SocketClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocketClient").finish_non_exhaustive()
    }
}

struct Connection {
    reader: BufReader<Reading>,
    writer: transport::Stream,
    next: u64,
    /// The file of the token, which the application deletes when it stops admitting the client.
    token: PathBuf,
}

/// The time between two looks at the token file while an answer is awaited.
const LOOK: Duration = Duration::from_secs(1);

/// The reading half of a connection.
struct Reading(transport::Stream);

impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_part(buf)
    }
}

/// Why a request got no answer from the application.
enum Lost {
    /// The answer of the application is an error.
    Answered(Value),
    /// The connection is gone.
    Connection,
}

impl SocketClient {
    /// A client of the socket `config` names, for the program `program`, that asks for
    /// `permissions`. Nothing is connected yet.
    #[must_use]
    pub fn new(
        config: SocketConfig,
        program: impl Into<String>,
        permissions: impl IntoIterator<Item = Permission>,
    ) -> Self {
        Self {
            config,
            program: program.into(),
            permissions: permissions.into_iter().collect(),
            connection: Mutex::new(None),
        }
    }

    /// Calls `method` of the application and waits for its answer.
    ///
    /// # Errors
    ///
    /// The JSON-RPC error object of the application, or one of `cmd.socket.io` (the detail `reason`
    /// is `not_running` when no application listens, `clients` when it admits more than one client
    /// and none can be chosen, `closed` when it went away) and `cmd.socket.unauthorized`.
    pub fn call(&self, method: &str, params: &Value) -> Result<Value, Value> {
        let object = |error: &Error| errors::error_object(error, Map::new());
        let mut held = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A connection of an earlier call may have ended since; a request that could not be sent
        // is sent once more on a new one.
        if let Some(connection) = held.as_mut() {
            if connection.send(method, params).is_ok() {
                return match connection.receive() {
                    Ok(answer) => Ok(answer),
                    Err(Lost::Answered(error)) => Err(error),
                    Err(Lost::Connection) => {
                        *held = None;
                        Err(object(&io_error("closed")))
                    }
                };
            }
            *held = None;
        }
        let mut connection = self.connect().map_err(|e| object(&e))?;
        let answer = connection.request(method, params);
        match answer {
            Ok(answer) => {
                *held = Some(connection);
                Ok(answer)
            }
            Err(Lost::Answered(error)) => {
                *held = Some(connection);
                Err(error)
            }
            Err(Lost::Connection) => Err(object(&io_error("closed"))),
        }
    }

    /// The one client the running application admits, and the file of its token.
    fn client(&self) -> Result<(String, PathBuf), Error> {
        if !name_ok(&self.config.name) {
            return Err(io_error("name"));
        }
        let entries = fs::read_dir(&self.config.directory).map_err(|_| io_error("not_running"))?;
        let prefix = format!("{}@", self.config.name);
        let mut clients = entries.flatten().filter_map(|entry| {
            let file = entry.file_name().to_str()?.to_owned();
            let client = file.strip_prefix(&prefix)?.strip_suffix(".token")?;
            Some((client.to_owned(), entry.path()))
        });
        // shortcut: one client at a time; a name on the command line when the window lists several.
        match (clients.next(), clients.next()) {
            (Some(only), None) => Ok(only),
            (None, _) => Err(io_error("not_running")),
            (Some(_), Some(_)) => Err(io_error("clients")),
        }
    }

    fn connect(&self) -> Result<Connection, Error> {
        let (client, path) = self.client()?;
        let token = read_token(&self.config.directory, &path)?;
        let endpoint = transport::endpoint(&self.config)?;
        let stream = transport::connect(&endpoint).map_err(|_| io_error("not_running"))?;
        let reading = stream.duplicate().map_err(|_| io_error("connect"))?;
        let mut connection = Connection {
            reader: BufReader::new(Reading(reading)),
            writer: stream,
            next: 0,
            token: path,
        };
        let unauthorized = || Error::new(crate::error::codes::SOCKET_UNAUTHORIZED);
        connection
            .request(
                "arc.authenticate",
                &json!({"token": token, "clientName": client}),
            )
            .map_err(|_| unauthorized())?;
        connection
            .request(
                "arc.initialize",
                &json!({
                    "clientName": self.program,
                    "protocolVersions": {"min": "1.0", "max": "1.0"},
                    "permissions": self.permissions,
                }),
            )
            .map_err(|_| unauthorized())?;
        Ok(connection)
    }
}

/// The token in the file at `path`, which must be a regular file of the directory's owner.
fn read_token(directory: &Path, path: &Path) -> Result<String, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| io_error("token"))?;
    if !meta.is_file() {
        return Err(io_error("token"));
    }
    transport::owner_matches(directory, &meta)?;
    let mut token = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(TOKEN_BYTES as u64 + 1).read_to_string(&mut token))
        .map_err(|_| io_error("token"))?;
    Ok(token)
}

impl Connection {
    fn request(&mut self, method: &str, params: &Value) -> Result<Value, Lost> {
        self.send(method, params).map_err(|_| Lost::Connection)?;
        self.receive()
    }

    fn send(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.next += 1;
        let line = json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        writeln!(Wire(&self.writer), "{line}")
    }

    /// The answer to the last request; the notifications before it are skipped.
    fn receive(&mut self) -> Result<Value, Lost> {
        loop {
            let line = self.line()?;
            let Ok(Value::Object(mut message)) = serde_json::from_slice(&line) else {
                return Err(Lost::Connection);
            };
            if message.get("id").and_then(Value::as_u64) != Some(self.next) {
                continue;
            }
            if let Some(result) = message.remove("result") {
                return Ok(result);
            }
            let error = message.remove("error").ok_or(Lost::Connection)?;
            return Err(Lost::Answered(error));
        }
    }
}

impl Connection {
    /// The next line. The transport of Windows cannot close a connection whose peer only waits, so
    /// a client that is no longer admitted sees that at its token file.
    fn line(&mut self) -> Result<Vec<u8>, Lost> {
        let mut line = Vec::new();
        loop {
            let left = (MAX_MESSAGE_BYTES + 1).saturating_sub(line.len() as u64);
            self.writer
                .set_read_deadline(Some(Instant::now() + LOOK))
                .map_err(|_| Lost::Connection)?;
            match (&mut self.reader).take(left).read_until(b'\n', &mut line) {
                Ok(_) if line.last() == Some(&b'\n') => return Ok(line),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) && self.token.exists() => {}
                _ => return Err(Lost::Connection),
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Wakes a peer that waits in a read of a connection it has already ended (Windows).
        let _ = self.writer.write_part(b"\n");
        self.writer.end();
    }
}
