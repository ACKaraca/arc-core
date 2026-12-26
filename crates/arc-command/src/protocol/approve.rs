//! Asking a person before a client changes a document: the host of a running application gives the
//! server an [`Approver`], and every change of a client is previewed and shown to it first.

use arc_base::{Cancel, Error};
use arc_doc::Document;
use serde_json::Value;

use super::encode::Summary;
use super::{Failure, Server};
use crate::context::Session;
use crate::error::codes;
use crate::invoke::Invocation;
use crate::spec::Permission;

/// A change a client asks for, as the person who decides sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProposedChange {
    /// The identifier of the document.
    pub document: String,
    /// The command, or `history.undo` or `history.redo`.
    pub command: String,
    /// The command's parameters.
    pub params: Value,
    /// What the change does, as the `summary` of a preview of `command.run`; null for a step of
    /// the history.
    pub summary: Value,
}

/// Decides about the changes of clients. Called on the thread of the client's session, which
/// waits for the answer.
pub trait Approver: Send + Sync {
    /// Whether `change` may be applied to `document`. An implementation that waits for a person returns
    /// `false` when `cancel` is cancelled, which happens when the client goes away.
    fn approve(&self, document: &Document, change: ProposedChange, cancel: &Cancel) -> bool;
}

impl Server<'_> {
    /// Asks the host's approver about `change`; without one everything is approved.
    pub(super) fn ask(
        &self,
        document: &Document,
        change: ProposedChange,
        cancel: &Cancel,
    ) -> Result<(), Failure> {
        let approved = self
            .approver
            .is_none_or(|approver| approver.approve(document, change, cancel));
        if cancel.is_cancelled() {
            Err(Error::new(codes::CANCELLED).into())
        } else if approved {
            Ok(())
        } else {
            Err(Error::new(codes::CHANGE_DECLINED).into())
        }
    }

    /// Previews `invocation` and asks the host's approver about it. A command that only reads
    /// needs no approval. An approved invocation is bound to the revision it was previewed on, so
    /// what runs is what the person saw.
    pub(super) fn approve(
        &self,
        id: &str,
        document: &Document,
        session: &Session,
        invocation: &mut Invocation,
    ) -> Result<(), Failure> {
        if self.approver.is_none() {
            return Ok(());
        }
        let spec = self.command(&invocation.command)?;
        if spec.permissions().iter().all(|p| *p == Permission::Read) {
            return Ok(());
        }
        let preview = self.dry_run(document, session, invocation.clone())?;
        let change = ProposedChange {
            document: id.to_owned(),
            command: spec.id().to_owned(),
            params: invocation.params.clone(),
            summary: Summary::of_ops(&preview.ops).json(),
        };
        self.ask(document, change, &invocation.cancel)?;
        invocation.expected_revision = Some(preview.outcome.revision);
        Ok(())
    }
}
