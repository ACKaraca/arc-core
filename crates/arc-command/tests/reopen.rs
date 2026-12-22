//! A document saved and opened again takes new objects: the identifier stream starts over at
//! revision 0 and must pass over the identifiers the document already holds.

#![cfg(feature = "headless")]
#![allow(clippy::unwrap_used, reason = "test code")]

mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use arc_base::Limits;
use arc_command::protocol::{MCP_VERSIONS, McpConfig, pipe};
use arc_command::{NoLog, Permission, Server, ServerConfig, Surface};
use arc_doc::graph::Evaluators;
use arc_doc::package::{LockOwner, Metadata, Mode, Package};
use arc_doc::{Document, DocumentConfig, LoadOptions};
use common::{registry, types};
use serde_json::{Value, json};

fn owner() -> LockOwner {
    LockOwner {
        user: "test".into(),
        host: "test".into(),
        application: "test".into(),
        time_unix_ms: 0,
    }
}

/// Opens the package, serves `messages` over the protocol or MCP, saves, and gives the replies.
fn run(path: &Path, mcp: bool, seed: u64, messages: &[Value]) -> Vec<Value> {
    let mut package = Package::open(path, Mode::Edit(&owner()), &Limits::DEFAULT).unwrap();
    let document: Document = package
        .open_document(
            types(),
            Arc::new(Evaluators::new()),
            &LoadOptions::default(),
            DocumentConfig::default(),
        )
        .unwrap();
    let documents = BTreeMap::from([("main".to_owned(), document)]);
    let mut config = ServerConfig::new("arc-test", "0.1.0", [Permission::Read, Permission::Edit]);
    config.seed = seed;
    if mcp {
        config.surface = Surface::Mcp;
    }
    let registry = registry();
    let server = Server::new(&registry, &documents, config, &NoLog);
    let (mut to, server_in) = pipe();
    let (server_out, from) = pipe();
    let mut from = from.with_timeout(Duration::from_secs(30));
    let replies = std::thread::scope(|scope| {
        let served = scope.spawn(|| {
            if mcp {
                server.serve_mcp(&McpConfig::new("main"), server_in, server_out)
            } else {
                server.serve(server_in, server_out)
            }
        });
        let mut replies = Vec::new();
        for message in messages {
            writeln!(to, "{message}").unwrap();
            // A notification is not answered; events are passed over.
            while message.get("id").is_some() {
                let mut line = String::new();
                from.read_line(&mut line).unwrap();
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply.get("id") == message.get("id") {
                    replies.push(reply);
                    break;
                }
            }
        }
        drop(to);
        let mut rest = String::new();
        while from.read_line(&mut rest).unwrap() > 0 {}
        served.join().unwrap().unwrap();
        replies
    });
    package
        .save_document(&documents["main"], &[], None, &mut |_| Ok(()))
        .unwrap();
    replies
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

#[test]
fn a_saved_document_takes_new_objects_over_serve_and_mcp() {
    let dir = std::env::temp_dir().join(format!("arc-command-reopen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("model.arcpkg");
    let _ = std::fs::remove_file(&path);
    drop(Package::create(&path, &Metadata::default(), &owner()).unwrap());

    let params = json!({"name": "wall", "length": 1});
    let serve = [
        request(
            1,
            "arc.initialize",
            json!({"clientName": "t", "protocolVersions": {"min": "1.0", "max": "1.0"},
                   "permissions": ["read", "edit"]}),
        ),
        request(
            2,
            "command.run",
            json!({"document": "main", "command": "test.item.create", "params": params}),
        ),
    ];
    let mcp = [
        request(
            1,
            "initialize",
            json!({"protocolVersion": MCP_VERSIONS[0], "capabilities": {},
                   "clientInfo": {"name": "t", "version": "1"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        request(
            2,
            "tools/call",
            json!({"name": "test_item_create", "arguments": params}),
        ),
    ];
    for round in 0..2 {
        let reply = run(&path, false, 0, &serve).pop().unwrap();
        assert!(reply.get("error").is_none(), "serve {round}: {reply}");
        let reply = run(&path, true, 0, &mcp).pop().unwrap();
        assert_eq!(
            reply["result"]["isError"],
            json!(false),
            "mcp {round}: {reply}"
        );
    }
    // The server's seed stands in for a request that names none: the same one gives the same
    // identifiers on new documents, another one gives others.
    let made = |name: &str, seed: u64| {
        let other = dir.join(name);
        let _ = std::fs::remove_file(&other);
        drop(Package::create(&other, &Metadata::default(), &owner()).unwrap());
        let reply = run(&other, false, seed, &serve).pop().unwrap();
        reply["result"]["value"]["id"].clone()
    };
    assert_eq!(made("a.arcpkg", 7), made("b.arcpkg", 7));
    assert_ne!(made("c.arcpkg", 7), made("d.arcpkg", 8));
    let package = Package::open(&path, Mode::ReadOnly, &Limits::DEFAULT).unwrap();
    let loaded = package.load(types(), &LoadOptions::default()).unwrap();
    assert_eq!(loaded.snapshot.iter().count(), 4);
    std::fs::remove_dir_all(&dir).unwrap();
}
