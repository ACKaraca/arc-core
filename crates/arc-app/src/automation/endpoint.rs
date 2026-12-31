//! The connection to a chat completions endpoint: without encryption to an address of this
//! computer, and encrypted, with the user's key, to a provider anywhere else.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use arc_base::{Cancel, Error, Result};
use serde_json::{Value, json};

use super::assist::Model;
use crate::codes;
use crate::secrets::Secret;

/// The most bytes of an answer that are read.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;
/// The most characters of the endpoint's reason that are shown when it refuses a request.
const MAX_REASON_CHARS: usize = 300;
/// How long a model may work on one answer.
const ANSWER_TIME: Duration = Duration::from_mins(10);
const CONNECT_TIME: Duration = Duration::from_secs(5);
#[cfg(feature = "window")]
const HOSTED_CONNECT_TIME: Duration = Duration::from_secs(20);
/// How often a waiting request looks whether it was cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(200);

/// A model behind an address of this computer or of a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Host and port, as in the address.
    authority: String,
    host: String,
    port: u16,
    path: String,
    model: String,
    /// The address is a provider's, reached encrypted, and not one of this computer.
    hosted: bool,
    key: Option<Secret>,
}

impl Endpoint {
    /// The model `model` behind `address`, such as `http://localhost:8080/v1`.
    ///
    /// # Errors
    /// `app.assistant.address_refused` when the address is neither an `https` address nor an
    /// `http` address of this computer, and `app.assistant.model_missing` for an empty model name.
    pub fn new(address: &str, model: &str) -> Result<Self> {
        let refused = || Error::new(codes::ASSISTANT_ADDRESS_REFUSED);
        let address = address.trim();
        let (hosted, rest) = match address.strip_prefix("https://") {
            Some(rest) => (true, rest),
            None => (false, address.strip_prefix("http://").ok_or_else(refused)?),
        };
        // The address goes into the head of the request, so nothing may end a line there.
        if !rest.bytes().all(|b| b.is_ascii_graphic()) || rest.contains(['@', '?', '#']) {
            return Err(refused());
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let port_at = authority
            .rfind(':')
            .filter(|at| !authority[*at..].contains(']'));
        let (host, port) = match port_at {
            Some(at) => (
                &authority[..at],
                authority[at + 1..].parse().map_err(|_| refused())?,
            ),
            None => (authority, 80),
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() || !hosted && !["localhost", "127.0.0.1", "::1"].contains(&host) {
            return Err(refused());
        }
        let model = model.trim();
        if model.is_empty() {
            return Err(Error::new(codes::ASSISTANT_MODEL_MISSING));
        }
        let path = path.trim_end_matches('/');
        let slash = if path.is_empty() { "" } else { "/" };
        Ok(Self {
            authority: authority.to_owned(),
            host: host.to_owned(),
            port,
            path: format!("{slash}{path}/chat/completions"),
            model: model.to_owned(),
            hosted,
            key: None,
        })
    }

    /// The same model, asked with `key`. An address of this computer never gets it.
    #[must_use]
    pub fn with_key(mut self, key: Option<Secret>) -> Self {
        self.key = key.filter(|_| self.hosted);
        self
    }

    /// Whether the address is a provider's, so that what is sent leaves this computer.
    #[must_use]
    pub fn is_hosted(&self) -> bool {
        self.hosted
    }

    fn connect(&self) -> std::io::Result<TcpStream> {
        let mut last = ErrorKind::NotFound.into();
        for address in (self.host.as_str(), self.port).to_socket_addrs()? {
            // `localhost` can be set to anything on a machine.
            if !address.ip().is_loopback() {
                continue;
            }
            match TcpStream::connect_timeout(&address, CONNECT_TIME) {
                Ok(stream) => return Ok(stream),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Sends `body` to the provider: the status and the body of its answer.
    ///
    /// shortcut: a cancelled request is left to end on its thread and its answer is dropped, since
    /// `ureq` cannot be interrupted; it holds one connection for at most [`ANSWER_TIME`].
    #[cfg(feature = "window")]
    fn exchange_hosted(&self, body: String, cancel: &Cancel) -> Result<(i64, Vec<u8>)> {
        use std::sync::mpsc::{RecvTimeoutError, channel};

        let (sent, answered) = channel();
        let endpoint = self.clone();
        std::thread::Builder::new()
            .name("arc-assistant-request".into())
            .spawn(move || sent.send(endpoint.request(&body)))
            .map_err(|e| Error::new(codes::AUTOMATION_FAILED).with_source(e))?;
        loop {
            cancel.check()?;
            match answered.recv_timeout(CANCEL_POLL) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::new(codes::ASSISTANT_UNREACHABLE));
                }
            }
        }
    }

    #[cfg(not(feature = "window"))]
    fn exchange_hosted(&self, _: String, _: &Cancel) -> Result<(i64, Vec<u8>)> {
        Err(Error::new(codes::ASSISTANT_ADDRESS_REFUSED))
    }

    /// One encrypted request. A redirection is an answer like any other: neither the key nor the
    /// drawing follows it to another address.
    #[cfg(feature = "window")]
    fn request(&self, body: &str) -> Result<(i64, Vec<u8>)> {
        let lost = |e: ureq::Error| match e {
            ureq::Error::BodyExceedsLimit(_) => Error::new(codes::ASSISTANT_ANSWER_INVALID),
            e => Error::new(codes::ASSISTANT_UNREACHABLE).with_source(e),
        };
        let agent = hosted_agent(ANSWER_TIME, false);
        let mut request = agent
            .post(format!("https://{}{}", self.authority, self.path))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        if let Some(key) = &self.key {
            let key = key.expose();
            if !key.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(Error::new(codes::SECRET_INVALID));
            }
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut answer = request.send(body).map_err(lost)?;
        let status = i64::from(answer.status().as_u16());
        let limit = MAX_ANSWER_BYTES as u64;
        let body = answer.body_mut().with_config().limit(limit).read_to_vec();
        Ok((status, body.map_err(lost)?))
    }

    /// Sends `body` to an address of this computer and reads the whole answer.
    fn exchange(&self, body: &str, cancel: &Cancel) -> Result<Vec<u8>> {
        let lost = |e: std::io::Error| Error::new(codes::ASSISTANT_UNREACHABLE).with_source(e);
        let mut stream = self.connect().map_err(lost)?;
        stream.set_write_timeout(Some(CONNECT_TIME)).map_err(lost)?;
        stream.set_read_timeout(Some(CANCEL_POLL)).map_err(lost)?;
        // Version 1.0 asks for an answer in one piece, which ends with the connection.
        let head = format!(
            "POST {} HTTP/1.0\r\nHost: {}\r\nContent-Type: application/json\r\n\
             Accept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.path,
            self.authority,
            body.len()
        );
        stream.write_all(head.as_bytes()).map_err(lost)?;
        stream.write_all(body.as_bytes()).map_err(lost)?;
        let started = Instant::now();
        let mut answer = Vec::new();
        let mut piece = [0; 16 * 1024];
        loop {
            cancel.check()?;
            if started.elapsed() > ANSWER_TIME {
                return Err(lost(ErrorKind::TimedOut.into()));
            }
            match stream.read(&mut piece) {
                Ok(0) => return Ok(answer),
                Ok(read) => answer.extend_from_slice(piece.get(..read).unwrap_or_default()),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(lost(e)),
            }
            if answer.len() > MAX_ANSWER_BYTES {
                return Err(Error::new(codes::ASSISTANT_ANSWER_INVALID));
            }
            if is_whole(&answer) {
                return Ok(answer);
            }
        }
    }
}

/// What sends one encrypted request (`plain` allows an unencrypted one, to this computer only) and
/// waits at most `time` for the whole answer. A status that says no is an answer like any other, and
/// so is a redirection.
#[cfg(all(feature = "window", not(target_arch = "wasm32")))]
pub(crate) fn hosted_agent(time: Duration, plain: bool) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};

    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    ureq::Agent::config_builder()
        .https_only(!plain)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(HOSTED_CONNECT_TIME))
        .timeout_global(Some(time))
        .tls_config(tls)
        .build()
        .new_agent()
}

/// The head and the body of an answer, once the head has arrived.
fn parts(answer: &[u8]) -> Option<(&str, &[u8])> {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(answer.get(..end)?).ok()?;
    Some((head, answer.get(end + 4..)?))
}

/// Whether the body is as long as its head says, for an endpoint that keeps the connection open.
fn is_whole(answer: &[u8]) -> bool {
    let Some((head, body)) = parts(answer) else {
        return false;
    };
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, length)| length.trim().parse::<usize>().ok())
        .is_some_and(|length| body.len() >= length)
}

impl Model for Endpoint {
    fn is_hosted(&self) -> bool {
        self.hosted
    }

    fn complete(&self, body: &Value, cancel: &Cancel) -> Result<Value> {
        let invalid = || Error::new(codes::ASSISTANT_ANSWER_INVALID);
        let mut body = body.clone();
        body["model"] = json!(self.model);
        body["stream"] = json!(false);
        let (status, body) = if self.hosted {
            self.exchange_hosted(body.to_string(), cancel)?
        } else {
            let answer = self.exchange(&body.to_string(), cancel)?;
            let (head, body) = parts(&answer).ok_or_else(invalid)?;
            let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok());
            (status.ok_or_else(invalid)?, body.to_vec())
        };
        let body = serde_json::from_slice::<Value>(&body);
        if status == 200 {
            return body.map_err(|e| invalid().with_source(e));
        }
        let body = body.unwrap_or_default();
        let reason = body.pointer("/error/message").or_else(|| body.get("error"));
        let reason = reason.and_then(Value::as_str).unwrap_or_default();
        let reason = match &self.key {
            // A provider may repeat the key it refuses, and reasons are shown and logged.
            Some(key) => reason.replace(key.expose(), "\u{2026}"),
            None => reason.to_owned(),
        };
        let reason: String = reason.chars().take(MAX_REASON_CHARS).collect();
        Err(Error::new(codes::ASSISTANT_REFUSED)
            .with_arg("status", status)
            .with_arg("reason", reason))
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    use super::*;

    /// Answers one request with `answer`, keeps the connection open for `hold` and returns the
    /// request.
    fn serve(answer: &'static str, hold: Duration) -> (Endpoint, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !is_whole(&request) {
                let mut piece = [0; 1024];
                let read = stream.read(&mut piece).unwrap();
                request.extend_from_slice(&piece[..read]);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            thread::sleep(hold);
            String::from_utf8(request).unwrap()
        });
        let address = format!("http://127.0.0.1:{port}/v1/");
        (Endpoint::new(&address, "small").unwrap(), served)
    }

    #[test]
    fn only_this_computer_is_reached_without_encryption() {
        for address in [
            "http://localhost:8080/v1",
            "http://127.0.0.1",
            " http://[::1]:9/v1/ ",
        ] {
            let endpoint = Endpoint::new(address, "m").unwrap();
            assert!(!endpoint.is_hosted());
            // A key is for the provider it was given for.
            let key = Some(Secret::new("k"));
            assert_eq!(endpoint.clone().with_key(key), endpoint);
        }
        let hosted = Endpoint::new("https://example.com/v1", "m").unwrap();
        assert!(hosted.is_hosted());
        let keyed = hosted.with_key(Some(Secret::new("s3cr3t-value")));
        assert!(!format!("{keyed:?}").contains("s3cr3t"));
        for address in [
            "",
            "localhost:8080",
            "https://",
            "https:///v1",
            "https://user@example.com/v1",
            "https://example.com/v1?key=1",
            "ftp://example.com",
            "http://example.com/v1",
            "http://localhost.example.com",
            "http://localhost@example.com",
            "http://localhost:99999",
            "http://localhost/v1\r\nX: y",
            "http://192.168.1.2/v1",
        ] {
            let error = Endpoint::new(address, "m").unwrap_err();
            assert_eq!(error.code(), "app.assistant.address_refused", "{address}");
        }
        let error = Endpoint::new("http://localhost", " ").unwrap_err();
        assert_eq!(error.code(), "app.assistant.model_missing");
    }

    #[test]
    fn a_request_carries_the_model_and_its_answer_ends_with_its_length() {
        let answer = "HTTP/1.1 200 OK\r\ncontent-length: 11\r\n\r\n{\"ok\":true}";
        let (endpoint, served) = serve(answer, Duration::from_secs(1));
        let started = Instant::now();
        let got = endpoint.complete(&json!({"messages": []}), &Cancel::new());
        assert_eq!(got.unwrap(), json!({"ok": true}));
        assert!(started.elapsed() < Duration::from_millis(900));
        let request = served.join().unwrap();
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.0\r\n"));
        assert!(request.contains("\"model\":\"small\"") && request.contains("\"stream\":false"));
    }

    #[test]
    fn refusals_cancellation_and_a_missing_endpoint_are_errors() {
        let answer = "HTTP/1.0 404 Not Found\r\n\r\n{\"error\":{\"message\":\"no such model\"}}";
        let (endpoint, served) = serve(answer, Duration::ZERO);
        let error = endpoint.complete(&json!({}), &Cancel::new()).unwrap_err();
        assert_eq!(error.code(), "app.assistant.refused");
        assert_eq!(error.arguments()["reason"], "no such model".into());
        served.join().unwrap();
        // The listener is gone.
        let error = endpoint.complete(&json!({}), &Cancel::new()).unwrap_err();
        assert_eq!(error.code(), "app.assistant.unreachable");

        let (endpoint, served) = serve("", Duration::from_secs(1));
        let cancel = Cancel::new();
        cancel.cancel();
        let error = endpoint.complete(&json!({}), &cancel).unwrap_err();
        assert_eq!(error.code(), "base.cancelled");
        served.join().unwrap();
    }

    #[cfg(feature = "window")]
    #[test]
    fn a_provider_without_a_trusted_certificate_gets_neither_the_key_nor_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut hello = [0; 4096];
            let read = stream.read(&mut hello).unwrap();
            hello[..read].to_vec()
        });
        let endpoint = Endpoint::new(&format!("https://127.0.0.1:{port}/v1"), "small").unwrap();
        let endpoint = endpoint.with_key(Some(Secret::new("s3cr3t-value")));
        let error = endpoint.complete(&json!({}), &Cancel::new()).unwrap_err();
        assert_eq!(error.code(), "app.assistant.unreachable");
        let hello = served.join().unwrap();
        // The start of a TLS handshake.
        assert_eq!(hello[0], 0x16);
        assert!(!hello.windows(6).any(|w| w == b"s3cr3t"));
    }

    /// Needs the network: `cargo nextest run -p arc-app --features window --run-ignored only`.
    #[cfg(feature = "window")]
    #[test]
    #[ignore = "sends a request with a wrong key to a real provider"]
    fn a_real_provider_refuses_a_wrong_key() {
        for address in ["https://api.openai.com/v1", "https://api.anthropic.com/v1"] {
            let endpoint = Endpoint::new(address, "none").unwrap();
            let endpoint = endpoint.with_key(Some(Secret::new("wrong-key-of-a-test")));
            let body = json!({"messages": [{"role": "user", "content": "ok"}]});
            let error = endpoint.complete(&body, &Cancel::new()).unwrap_err();
            assert_eq!(error.code(), "app.assistant.refused", "{error:?}");
            assert_eq!(error.arguments()["status"], 401.into(), "{error:?}");
            assert!(!format!("{error:?}").contains("wrong-key-of-a-test"));
        }
    }
}
