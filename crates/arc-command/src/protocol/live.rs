//! The documents a server serves: a fixed set the host lends it, or a set the host changes while
//! the server runs (a windowed application that publishes what is open).

use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arc_doc::Document;

use super::run::DocState;

/// The identifier a windowed application publishes its active document under.
pub const ACTIVE_DOCUMENT: &str = "active";

type Entry = (Arc<Document>, Arc<DocState>);

/// Documents that a host publishes to a running [`Server`](super::Server) and withdraws again.
/// A request holds the document it started with, whatever is published in the meantime.
#[derive(Default)]
pub struct LiveDocuments(Mutex<BTreeMap<String, Entry>>);

impl std::fmt::Debug for LiveDocuments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.entries().keys()).finish()
    }
}

impl LiveDocuments {
    /// No document.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> MutexGuard<'_, BTreeMap<String, Entry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes `document` under `id`, or withdraws `id` with `None`. Publishing the document
    /// that is there already changes nothing.
    pub fn publish(&self, id: &str, document: Option<&Arc<Document>>) {
        let mut entries = self.entries();
        match document {
            None => {
                entries.remove(id);
            }
            Some(new)
                if entries
                    .get(id)
                    .is_some_and(|(old, _)| Arc::ptr_eq(old, new)) => {}
            Some(new) => {
                entries.insert(id.to_owned(), (Arc::clone(new), Arc::default()));
            }
        }
    }
}

/// Where a server finds its documents.
pub(super) enum Source<'a> {
    /// Lent for the life of the server, with what the sessions share about each.
    Fixed(
        &'a BTreeMap<String, Document>,
        BTreeMap<String, Arc<DocState>>,
    ),
    /// Published by the host.
    Live(&'a LiveDocuments),
}

/// A document a request works on.
#[derive(Clone)]
pub(super) enum Held<'a> {
    Lent(&'a Document),
    Shared(Arc<Document>),
}

impl Deref for Held<'_> {
    type Target = Document;

    fn deref(&self) -> &Document {
        match self {
            Self::Lent(document) => document,
            Self::Shared(document) => document,
        }
    }
}

impl<'a> Source<'a> {
    pub(super) fn fixed(documents: &'a BTreeMap<String, Document>) -> Self {
        let states = documents
            .keys()
            .map(|id| (id.clone(), Arc::default()))
            .collect();
        Self::Fixed(documents, states)
    }

    /// The document `id` and what the sessions share about it.
    pub(super) fn get(&self, id: &str) -> Option<(Held<'a>, Arc<DocState>)> {
        match self {
            Self::Fixed(documents, states) => {
                let state = states.get(id).map(Arc::clone).unwrap_or_default();
                Some((Held::Lent(documents.get(id)?), state))
            }
            Self::Live(live) => {
                let (document, state) = live.entries().get(id)?.clone();
                Some((Held::Shared(document), state))
            }
        }
    }

    /// The identifiers of the documents, in order.
    pub(super) fn ids(&self) -> Vec<String> {
        match self {
            Self::Fixed(documents, _) => documents.keys().cloned().collect(),
            Self::Live(live) => live.entries().keys().cloned().collect(),
        }
    }
}
