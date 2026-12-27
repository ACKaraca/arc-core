//! The changes of clients that wait for the user: the serving threads put a question here and
//! wait, the window shows the first one and answers it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use arc_base::{Cancel, ObjectId};
use arc_command::protocol::{Approver, ProposedChange};
use arc_doc::Document;

/// How many changes [`Answer::ApplyRun`] lets through without a question.
pub const UNASKED_RUN: u32 = 50;

/// How often a waiting thread looks whether its client went away.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// A change that waits for the user's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// Identifies the question in [`Approvals::answer`]; unique for the life of the desk.
    pub number: u64,
    /// The change.
    pub change: ProposedChange,
    /// The address of the document the change is for; the request holds the document while it
    /// waits, so no other document has it.
    document: usize,
}

impl Question {
    /// Whether the change is for `document`.
    #[must_use]
    pub fn is_for(&self, document: &Document) -> bool {
        self.document == address(document)
    }

    /// The objects of the document that the change modifies or deletes, as far as its summary
    /// lists them.
    #[must_use]
    pub fn touched(&self) -> Vec<ObjectId> {
        ["modified", "deleted"]
            .iter()
            .filter_map(|what| self.change.summary.get(what)?.as_array())
            .flatten()
            .filter_map(|id| id.as_str()?.parse().ok())
            .collect()
    }
}

fn address(document: &Document) -> usize {
    std::ptr::from_ref(document).addr()
}

/// The user's answer to a [`Question`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Apply this change.
    Apply,
    /// Apply this change and up to [`UNASKED_RUN`] that follow, without asking.
    ApplyRun,
    /// Do not apply it.
    Decline,
}

#[derive(Debug, Default)]
struct Desk {
    waiting: VecDeque<Question>,
    answered: BTreeMap<u64, bool>,
    next: u64,
    /// How many more changes apply without a question.
    unasked: u32,
}

/// The questions of the automation clients and the user's answers.
#[derive(Debug, Default)]
pub struct Approvals {
    desk: Mutex<Desk>,
    changed: Condvar,
}

impl Approvals {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The question to show: the one that has waited longest.
    #[must_use]
    pub fn question(&self) -> Option<Question> {
        self.desk().waiting.front().cloned()
    }

    /// How many more changes apply without a question.
    #[must_use]
    pub fn unasked(&self) -> u32 {
        self.desk().unasked
    }

    /// Answers question `number`; nothing when it no longer waits.
    pub fn answer(&self, number: u64, answer: Answer) {
        let mut desk = self.desk();
        let Some(at) = desk.waiting.iter().position(|q| q.number == number) else {
            return;
        };
        desk.waiting.remove(at);
        desk.answered.insert(number, answer != Answer::Decline);
        if answer == Answer::ApplyRun {
            desk.unasked = UNASKED_RUN;
        }
        drop(desk);
        self.changed.notify_all();
    }

    /// Lets the next [`UNASKED_RUN`] changes through without a question.
    pub fn run_unasked(&self) {
        self.desk().unasked = UNASKED_RUN;
    }

    /// Ends a run without questions: the next change is asked about.
    pub fn ask_again(&self) {
        self.desk().unasked = 0;
    }
}

impl Approver for Approvals {
    fn approve(&self, document: &Document, change: ProposedChange, cancel: &Cancel) -> bool {
        let mut desk = self.desk();
        if let Some(left) = desk.unasked.checked_sub(1) {
            desk.unasked = left;
            return true;
        }
        desk.next += 1;
        let number = desk.next;
        desk.waiting.push_back(Question {
            number,
            change,
            document: address(document),
        });
        loop {
            if let Some(yes) = desk.answered.remove(&number) {
                return yes;
            }
            if cancel.is_cancelled() {
                desk.waiting.retain(|q| q.number != number);
                return false;
            }
            desk = self
                .changed
                .wait_timeout(desk, CANCEL_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn change(command: &str) -> ProposedChange {
        ProposedChange {
            document: "active".into(),
            command: command.into(),
            params: serde_json::Value::Null,
            summary: serde_json::Value::Null,
        }
    }

    fn document() -> Document {
        let product = arc_shell_sample::types().unwrap();
        Document::new(Arc::new(product), Arc::default()).unwrap()
    }

    /// The question that shows once a thread asks.
    fn shown(desk: &Approvals) -> Question {
        loop {
            if let Some(question) = desk.question() {
                return question;
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_change_waits_for_its_answer_and_a_run_ends_when_it_is_used_up() {
        let desk = Approvals::default();
        let (document, other) = (document(), document());
        let cancel = Cancel::new();
        let ask = |command: &str| desk.approve(&document, change(command), &cancel);
        std::thread::scope(|scope| {
            for (answer, expected) in [
                (Answer::Decline, false),
                (Answer::Apply, true),
                (Answer::ApplyRun, true),
            ] {
                let asked = scope.spawn(|| ask("test.one"));
                let question = shown(&desk);
                assert!(question.is_for(&document) && !question.is_for(&other));
                // An answer to another question changes nothing.
                desk.answer(question.number + 1, Answer::Apply);
                assert_eq!(desk.question().as_ref(), Some(&question));
                desk.answer(question.number, answer);
                assert_eq!(asked.join().unwrap(), expected);
                assert_eq!(desk.question(), None);
            }
            for _ in 0..UNASKED_RUN {
                assert!(ask("test.many"));
            }
            assert_eq!(desk.unasked(), 0);
            let asked = scope.spawn(|| ask("test.after"));
            desk.answer(shown(&desk).number, Answer::Decline);
            assert!(!asked.join().unwrap());
        });
    }

    #[test]
    fn a_question_goes_away_with_its_client() {
        let desk = Approvals::default();
        let document = document();
        let cancel = Cancel::new();
        std::thread::scope(|scope| {
            let asked = scope.spawn(|| desk.approve(&document, change("test.one"), &cancel));
            shown(&desk);
            cancel.cancel();
            assert!(!asked.join().unwrap());
        });
        assert_eq!(desk.question(), None);
    }
}
