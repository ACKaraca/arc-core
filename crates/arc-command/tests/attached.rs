//! A program of the same user works on the document of a running application through its local
//! socket: the client, the documents the host publishes, the person who approves changes
//! (CORE-CMD-030) and the Model Context Protocol tools on top.

#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_base::Cancel;
use arc_command::protocol::{
    ACTIVE_DOCUMENT, Approver, HANDSHAKE_TIMEOUT, LiveDocuments, LocalSocket, McpConfig,
    ProposedChange, SocketClient, SocketConfig, SocketStop,
};
use arc_command::{NoLog, Permission, Server, ServerConfig, Surface};
use arc_doc::Document;
use common::{document, registry};
use serde_json::{Value, json};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arc-att-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn config(&self) -> SocketConfig {
        SocketConfig {
            enabled: true,
            directory: self.0.join("run"),
            name: "automation".into(),
            handshake_timeout: HANDSHAKE_TIMEOUT,
        }
    }

    fn client(&self) -> SocketClient {
        SocketClient::new(self.config(), "test", [Permission::Read, Permission::Edit])
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Answers every change with one answer and keeps what it was asked.
struct Person {
    yes: AtomicBool,
    asked: Mutex<Vec<ProposedChange>>,
}

impl Person {
    fn saying(yes: bool) -> Self {
        Self {
            yes: AtomicBool::new(yes),
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl Approver for Person {
    fn approve(&self, _: &Document, change: ProposedChange, _: &Cancel) -> bool {
        self.asked.lock().unwrap().push(change);
        self.yes.load(Ordering::SeqCst)
    }
}

/// Stops the server even when the body panics, so a failure is not a hang.
struct StopOnDrop(SocketStop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Runs `body` while an application with `documents` listens with one client that may edit.
fn application(
    temp: &Temp,
    documents: &LiveDocuments,
    approver: &dyn Approver,
    body: impl FnOnce(&LocalSocket),
) {
    let socket = LocalSocket::bind_clients(&temp.config()).unwrap();
    socket
        .add_client(
            "client-1",
            BTreeSet::from([Permission::Read, Permission::Edit]),
        )
        .unwrap();
    let registry = registry();
    let config = ServerConfig::new("app", "1", [Permission::Read, Permission::Edit]);
    let server = Server::live(&registry, documents, config, &NoLog).with_approver(approver);
    std::thread::scope(|scope| {
        let served = scope.spawn(|| socket.serve(&server));
        let guard = StopOnDrop(socket.stopper());
        body(&socket);
        drop(guard);
        served.join().unwrap().unwrap();
    });
}

fn open() -> (LiveDocuments, Arc<Document>) {
    let documents = LiveDocuments::new();
    let active = Arc::new(document());
    documents.publish(ACTIVE_DOCUMENT, Some(&active));
    (documents, active)
}

fn create(name: &str) -> Value {
    json!({"document": ACTIVE_DOCUMENT, "command": "test.item.create", "params": {"name": name, "length": "1 m"}})
}

fn code(answer: Result<Value, Value>) -> String {
    answer.unwrap_err()["data"]["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_change_runs_only_after_a_yes_and_an_undo_is_asked_about_too() {
    let temp = Temp::new();
    let (documents, active) = open();
    let person = Person::saying(false);
    application(&temp, &documents, &person, |_| {
        let client = temp.client();
        assert_eq!(
            code(client.call("command.run", &create("a"))),
            "cmd.change.declined"
        );
        assert_eq!(active.snapshot().iter().count(), 0);

        person.yes.store(true, Ordering::SeqCst);
        client.call("command.run", &create("a")).unwrap();
        assert_eq!(active.snapshot().iter().count(), 1);

        // Reading and a preview ask nobody.
        let asked = person.asked.lock().unwrap().len();
        client
            .call("query.objects", &json!({"document": ACTIVE_DOCUMENT}))
            .unwrap();
        let mut preview = create("b");
        preview["preview"] = json!(true);
        client.call("command.run", &preview).unwrap();
        assert_eq!(person.asked.lock().unwrap().len(), asked);

        client
            .call("history.undo", &json!({"document": ACTIVE_DOCUMENT}))
            .unwrap();
        assert_eq!(active.snapshot().iter().count(), 0);
    });
    let asked = person.asked.lock().unwrap();
    assert_eq!(asked[1].command, "test.item.create");
    assert_eq!(asked[1].params, json!({"name": "a", "length": "1 m"}));
    assert_eq!(asked[1].summary["created"].as_array().unwrap().len(), 1);
    assert_eq!(asked[2].command, "history.undo");
}

/// Changes the document while it is asked, like a person who goes on working.
struct Busy(Arc<Document>);

impl Approver for Busy {
    fn approve(&self, _: &Document, _: ProposedChange, _: &Cancel) -> bool {
        let registry = registry();
        let session = arc_command::Session::new(Surface::Ui, [Permission::Read, Permission::Edit]);
        arc_command::Invoker::new(&registry)
            .invoke(
                &self.0,
                &session,
                arc_command::Invocation::new(
                    "test.item.create",
                    json!({"name": "mine", "length": "1 m"}),
                ),
            )
            .unwrap();
        true
    }
}

#[test]
fn an_approved_change_does_not_run_on_a_document_that_moved_on() {
    let temp = Temp::new();
    let (documents, active) = open();
    application(&temp, &documents, &Busy(Arc::clone(&active)), |_| {
        let error = temp
            .client()
            .call("command.run", &create("theirs"))
            .unwrap_err();
        assert_eq!(error["code"], -32006, "{error}");
        assert_eq!(active.snapshot().iter().count(), 1);
    });
}

/// Waits like a dialog nobody answers.
struct Nobody(AtomicBool);

impl Approver for Nobody {
    fn approve(&self, _: &Document, _: ProposedChange, cancel: &Cancel) -> bool {
        let start = std::time::Instant::now();
        self.0.store(true, Ordering::SeqCst);
        while !cancel.is_cancelled() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }
}

#[test]
fn a_question_ends_when_its_client_is_removed() {
    let temp = Temp::new();
    let (documents, active) = open();
    let nobody = Nobody(AtomicBool::new(false));
    application(&temp, &documents, &nobody, |socket| {
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| temp.client().call("command.run", &create("a")));
            while !nobody.0.load(Ordering::SeqCst) && !waiting.is_finished() {
                std::thread::sleep(Duration::from_millis(2));
            }
            socket.remove_client("client-1");
            assert!(waiting.join().unwrap().is_err());
        });
    });
    assert_eq!(active.snapshot().iter().count(), 0);
}

#[test]
fn a_client_follows_the_active_document_and_finds_the_application_again() {
    let temp = Temp::new();
    let client = temp.client();
    let list = json!({"document": ACTIVE_DOCUMENT});
    assert_eq!(code(client.call("query.objects", &list)), "cmd.socket.io");
    let person = Person::saying(true);
    let (documents, first) = open();
    application(&temp, &documents, &person, |_| {
        client.call("command.run", &create("a")).unwrap();
        let second = Arc::new(document());
        documents.publish(ACTIVE_DOCUMENT, Some(&second));
        client.call("command.run", &create("b")).unwrap();
        assert_eq!(first.snapshot().iter().count(), 1);
        assert_eq!(second.snapshot().iter().count(), 1);
        documents.publish(ACTIVE_DOCUMENT, None);
        assert_eq!(
            code(client.call("query.objects", &list)),
            "cmd.document.unknown"
        );
    });
    if cfg!(windows) {
        // A pipe exists while a client holds it, so a socket started again in the same process waits
        // for the next call of its earlier clients. The end of a process closes it at once.
        let _ = client.call("query.objects", &list);
    }
    // The application was closed and started again: at most one call is lost.
    let (documents, _again) = open();
    application(&temp, &documents, &person, |_| {
        let _ = client.call("query.objects", &list);
        client.call("query.objects", &list).unwrap();
    });
}

#[test]
fn the_tools_of_an_attached_session_work_on_the_window() {
    let temp = Temp::new();
    let (documents, active) = open();
    let person = Person::saying(true);
    let request = |id: u64, name: &str, arguments: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": arguments}})
    };
    let input = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18"}}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        request(2, "list_commands", json!({"search": "item CREATES"})),
        request(
            3,
            "run_command",
            json!({"command": "test.item.create", "params": {"name": "a", "length": "1 m"}}),
        ),
        request(4, "query_objects", json!({})),
        request(5, "undo", json!({})),
    ]
    .map(|line| line.to_string())
    .join("\n")
        + "\n";
    let mut output = Vec::new();
    application(&temp, &documents, &person, |_| {
        let registry = registry();
        let none = BTreeMap::new();
        let mut config = ServerConfig::new("app", "1", [Permission::Read]);
        config.surface = Surface::Mcp;
        let server = Server::new(&registry, &none, config, &NoLog);
        let mut mcp = McpConfig::new(ACTIVE_DOCUMENT);
        mcp.compact = true;
        mcp.messages
            .insert("test-create-description".into(), "Creates an item.".into());
        let client = temp.client();
        server
            .serve_mcp_through(
                &|method, params| client.call(method, &params),
                &mcp,
                input.as_bytes(),
                &mut output,
            )
            .unwrap();
    });
    let answers: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tools = answers[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), arc_command::protocol::MCP_FIXED_TOOLS.len());
    let text = |at: usize| -> Value {
        assert_eq!(answers[at]["result"]["isError"], false, "{}", answers[at]);
        serde_json::from_str(
            answers[at]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let found = text(2);
    let found = found["commands"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["id"], "test.item.create");
    assert_eq!(found[0]["description"], "Creates an item.");
    assert_eq!(text(4)["objects"].as_array().unwrap().len(), 1);
    text(5);
    assert_eq!(active.snapshot().iter().count(), 0);
}
