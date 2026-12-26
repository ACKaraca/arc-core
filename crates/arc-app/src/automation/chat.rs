//! The conversation of the window with the user's model: runs [`Conversation`] on a thread of its
//! own and holds what the panel shows.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;

use arc_base::{Cancel, Error, Result};
use arc_command::protocol::{ACTIVE_DOCUMENT, Approver, LiveDocuments, McpConfig, ProposedChange};
use arc_command::{Permission, Server, ServerConfig, Surface, headless};
use arc_doc::Document;

use super::assist::{Conversation, Model, Turn};
use super::{Approvals, TraceLog};
use crate::codes;

/// What the panel shows of the conversation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatView {
    /// The address of the model, as set.
    pub address: String,
    /// The name of the model, as set.
    pub model: String,
    /// What was said and done.
    pub turns: Arc<Vec<Turn>>,
    /// Whether the model works on an answer.
    pub busy: bool,
}

struct Running {
    cancel: Cancel,
    document: Weak<Document>,
}

#[derive(Default)]
struct State {
    turns: Arc<Vec<Turn>>,
    conversation: Conversation,
    running: Option<Running>,
    /// Counts the conversations, so that the end of a cleared one changes nothing.
    number: u64,
}

/// The conversation.
#[derive(Default)]
pub(super) struct Chat(Arc<Mutex<State>>);

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks at the desk of all clients, and stops waiting when the conversation is stopped.
struct Desk<'a>(&'a Approvals, &'a Cancel);

impl Approver for Desk<'_> {
    fn approve(&self, document: &Document, change: ProposedChange, _: &Cancel) -> bool {
        self.1.check().is_ok() && self.0.approve(document, change, self.1)
    }
}

impl Chat {
    pub(super) fn turns(&self) -> Arc<Vec<Turn>> {
        Arc::clone(&lock(&self.0).turns)
    }

    pub(super) fn is_busy(&self) -> bool {
        lock(&self.0).running.is_some()
    }

    /// Sends `text` to `model`, which works on `document` until it has answered. Does nothing
    /// while the model still works.
    pub(super) fn send(
        &self,
        text: String,
        model: impl Model + 'static,
        document: &Arc<Document>,
        product: &headless::Product,
        messages: BTreeMap<String, String>,
        approvals: &Arc<Approvals>,
    ) -> Result<()> {
        let cancel = Cancel::new();
        let (mut conversation, number) = {
            let mut state = lock(&self.0);
            if state.running.is_some() {
                return Ok(());
            }
            state.running = Some(Running {
                cancel: cancel.clone(),
                document: Arc::downgrade(document),
            });
            (state.conversation.clone(), state.number)
        };
        // The document stays the one the user wrote about, also when another tab is chosen.
        let documents = LiveDocuments::new();
        documents.publish(ACTIVE_DOCUMENT, Some(document));
        let registry = product.registry.clone();
        let permissions = [Permission::Read, Permission::Edit];
        let mut config = ServerConfig::new(&product.name, &product.version, permissions);
        config.last.clone_from(&product.last);
        config.surface = Surface::Mcp;
        let approvals = Arc::clone(approvals);
        let shared = Arc::clone(&self.0);
        let worker = move || {
            let desk = Desk(&approvals, &cancel);
            let server =
                Server::live(&registry, &documents, config, &TraceLog).with_approver(&desk);
            let mut mcp = McpConfig::new(ACTIVE_DOCUMENT);
            mcp.compact = true;
            mcp.messages = messages;
            let mut show = |turn| {
                let mut state = lock(&shared);
                if state.number == number {
                    Arc::make_mut(&mut state.turns).push(turn);
                }
            };
            let result = conversation.send(&text, &model, &server, &mcp, &cancel, &mut show);
            if let Err(error) = result {
                tracing::warn!(error = %error, "assistant stopped with an error");
                show(Turn::Failed {
                    message_id: error.message_id(),
                    arguments: error.arguments().clone(),
                });
            }
            // A run without questions ends with the message it was given for.
            approvals.ask_again();
            let mut state = lock(&shared);
            if state.number == number {
                state.conversation = conversation;
                state.running = None;
            }
        };
        let started = thread::Builder::new().name("arc-assistant".into());
        if let Err(error) = started.spawn(worker) {
            lock(&self.0).running = None;
            return Err(Error::new(codes::AUTOMATION_FAILED).with_source(error));
        }
        Ok(())
    }

    /// Stops the model: what it already changed stays.
    pub(super) fn stop(&self) {
        if let Some(running) = &lock(&self.0).running {
            running.cancel.cancel();
        }
    }

    /// Stops the model when its document is not one of `open` any more.
    pub(super) fn stop_unless(&self, open: impl Fn(&Arc<Document>) -> bool) {
        let gone = lock(&self.0)
            .running
            .as_ref()
            .is_some_and(|r| r.document.upgrade().is_none_or(|d| !open(&d)));
        if gone {
            self.stop();
        }
    }

    /// Stops the model and forgets the conversation.
    pub(super) fn clear(&self) {
        self.stop();
        let mut state = lock(&self.0);
        *state = State {
            number: state.number + 1,
            ..State::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::automation::Answer;

    /// Proposes a layer for every message; the second request says the change's outcome.
    struct Proposes(mpsc::Sender<Value>);

    impl Model for Proposes {
        fn complete(&self, body: &Value, _: &Cancel) -> Result<Value> {
            let last = body["messages"].as_array().unwrap().last().unwrap().clone();
            let answer = if last["role"] == "tool" {
                json!({"content": "Finished."})
            } else {
                let arguments = json!({"command": "shell.layer.create", "params": {"name": "A"}});
                json!({"tool_calls": [{"id": "1", "type": "function", "function":
                    {"name": "run_command", "arguments": arguments.to_string()}}]})
            };
            let _ = self.0.send(last);
            Ok(json!({"choices": [{"message": answer}]}))
        }
    }

    fn until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("nothing happened");
    }

    #[test]
    fn a_message_asks_before_its_change_and_can_be_stopped_while_it_asks() {
        let owner = arc_doc::package::LockOwner {
            user: "test".into(),
            host: "test".into(),
            application: "test".into(),
            time_unix_ms: 0,
        };
        let clock = Arc::new(arc_command::FixedClock(0));
        let product = arc_shell_sample::product(clock, owner).unwrap();
        let types = Arc::new(arc_shell_sample::types().unwrap());
        let document = Arc::new(Document::new(types, Arc::default()).unwrap());
        let count = || document.snapshot().iter().count();
        let approvals = Arc::new(Approvals::default());
        let chat = Chat::default();
        let (sent, got) = mpsc::channel();
        let send = || {
            let model = Proposes(sent.clone());
            chat.send(
                "add".into(),
                model,
                &document,
                &product,
                BTreeMap::new(),
                &approvals,
            )
            .unwrap();
        };

        send();
        until(|| approvals.question().is_some());
        let question = approvals.question().unwrap();
        assert!(question.is_for(&document) && chat.is_busy() && count() == 0);
        chat.stop_unless(|d| Arc::ptr_eq(d, &document));
        approvals.answer(question.number, Answer::ApplyRun);
        until(|| !chat.is_busy());
        assert_eq!((count(), approvals.unasked()), (1, 0));
        assert_eq!(chat.turns().len(), 3);

        // The document is closed while the question waits.
        send();
        until(|| approvals.question().is_some());
        chat.stop_unless(|_| false);
        until(|| !chat.is_busy());
        assert_eq!((count(), approvals.question()), (1, None));
        let cancelled = |t: &Turn| matches!(t, Turn::Failed { message_id, .. } if *message_id == "base-cancelled");
        assert!(chat.turns().last().is_some_and(cancelled));

        // A cleared conversation starts again without the earlier messages.
        send();
        until(|| approvals.question().is_some());
        chat.clear();
        assert!(!chat.is_busy() && chat.turns().is_empty());
        until(|| approvals.question().is_none());
        drop(sent);
        let last = got.iter().last().unwrap();
        assert_eq!(last["role"], "user");
        assert!(chat.turns().is_empty());
    }
}
