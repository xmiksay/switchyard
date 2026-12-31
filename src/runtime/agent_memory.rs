//! An agent run's memory (issue #65): the files it starts with ([`Executor::memory_job`], as of
//! its own start — a session's continuation too) and the server's half of the sync
//! ([`MemoryServer::serve`]): each `memory` frame the runner sent, applied in order, one at a
//! time, and answered with one ack. It ends when the job's sync channel closes, after applying
//! what was queued before — so every frame the runner sent before `finish` is stored. A sync
//! sent again (its ack was lost, `Tracker::resend_overdue`) carries a `seq` already answered for
//! its file: it gets that ack again and is not applied twice (a merge applied twice would nest).
//!
//! A draft run reads and writes its plan's draft layer (`plan.draft.layer`; an agent invoked by a
//! draft script uses that script version's layer, keyed by the agent's slug — like state); a
//! personal agent has no layer.

use std::collections::BTreeMap;

use tokio::sync::mpsc;
use uuid::Uuid;

use crate::agent::memory::{MemoryLimits, MemoryRefusal, render};
use crate::exec::MemoryIo;
use crate::model::{MemoryAuthor, MemoryEdit, MemoryView, MemoryWrite, MemoryWriteOutcome};
use crate::resolve::EndpointPlan;
use crate::resolve::agent::PlannedAgent;
use crate::runner::protocol::{
    MemoryAck, MemoryChange, MemoryFileJob, MemoryJob, MemoryOutcome, MemorySync,
};
use crate::store::{MemoryStore, StoreError};

use super::Executor;
use super::agent::Refusal;

/// The memory an agent's run on `plan` reads and writes.
pub(super) fn memory_view(plan: &EndpointPlan, agent: &PlannedAgent) -> MemoryView {
    let scope = agent.def.scope;
    MemoryView {
        scope,
        agent: agent.def.slug.clone(),
        layer: if scope.is_space() {
            plan.draft.as_ref().map(|d| d.layer)
        } else {
            None
        },
    }
}

impl Executor {
    /// The memory a run starts with; `None` when the agent's memory is off.
    pub(super) async fn memory_job(
        &self,
        view: &MemoryView,
        limits: MemoryLimits,
    ) -> Result<Option<MemoryJob>, Refusal> {
        if !limits.enabled() {
            return Ok(None);
        }
        let files = match self.stores.memory().snapshot(view).await {
            Ok(f) => f,
            Err(StoreError::DraftLayerGone) => {
                return Err((
                    crate::model::DRAFT_LAYER_GONE,
                    MemoryRefusal::LayerGone.message().to_owned(),
                ));
            }
            Err(e) => return Err(("internal", format!("reading the agent's memory: {e}"))),
        };
        Ok(Some(MemoryJob {
            index: crate::model::index_of(&files),
            instruction: render::instruction(&limits),
            max_files: limits.max_files,
            max_bytes: limits.max_bytes,
            files: files
                .into_iter()
                .filter_map(|f| {
                    let content = f.content?;
                    Some((
                        f.file,
                        MemoryFileJob {
                            version: f.version,
                            content,
                        },
                    ))
                })
                .collect(),
        }))
    }
}

/// The server's half of one run's memory sync.
pub(super) struct MemoryServer {
    view: MemoryView,
    run_id: Uuid,
    limits: MemoryLimits,
    /// What memory is masked against: the run's secrets.
    secrets: Vec<Vec<u8>>,
    syncs: mpsc::UnboundedReceiver<MemorySync>,
    acks: mpsc::UnboundedSender<MemoryAck>,
}

/// The job's end of the channels and the server's.
pub(super) fn wire(
    view: MemoryView,
    run_id: Uuid,
    limits: MemoryLimits,
    secrets: Vec<Vec<u8>>,
) -> (MemoryIo, MemoryServer) {
    let (sync_tx, syncs) = mpsc::unbounded_channel();
    let (acks, ack_rx) = mpsc::unbounded_channel();
    (
        MemoryIo {
            syncs: sync_tx,
            acks: ack_rx,
        },
        MemoryServer {
            view,
            run_id,
            limits,
            secrets,
            syncs,
            acks,
        },
    )
}

impl MemoryServer {
    /// Applies every sync in order until the job's end closes the channel.
    pub(super) async fn serve(mut self, store: MemoryStore) {
        // Each file's last ack (seqs grow per run), for a sync sent again.
        let mut answered: BTreeMap<String, MemoryAck> = BTreeMap::new();
        while let Some(sync) = self.syncs.recv().await {
            let ack = match answered.get(&sync.file) {
                Some(last) if last.seq >= sync.seq => {
                    if last.seq > sync.seq {
                        // Older than what was answered: its ack is long superseded.
                        continue;
                    }
                    last.clone()
                }
                _ => {
                    let outcome = self.apply(&store, &sync).await;
                    let ack = MemoryAck {
                        seq: sync.seq,
                        file: sync.file,
                        outcome,
                    };
                    answered.insert(ack.file.clone(), ack.clone());
                    ack
                }
            };
            // The job is over when nobody takes the ack: what was stored stays stored.
            let _ = self.acks.send(ack);
        }
    }

    async fn apply(&self, store: &MemoryStore, sync: &MemorySync) -> MemoryOutcome {
        let w = MemoryWrite {
            file: sync.file.clone(),
            base: sync.base,
            edit: match &sync.change {
                MemoryChange::Put { content } => MemoryEdit::Put(content.clone()),
                MemoryChange::Delete => MemoryEdit::Delete,
            },
            by: MemoryAuthor::Run(self.run_id),
        };
        let refusal = |reason: MemoryRefusal| MemoryOutcome::Refused {
            reason,
            message: reason.message().to_owned(),
        };
        if !self.limits.enabled() {
            return refusal(MemoryRefusal::Disabled);
        }
        match store
            .apply(&self.view, &w, self.limits, &self.secrets)
            .await
        {
            Ok(MemoryWriteOutcome::Stored {
                version,
                conflict,
                content,
            }) => MemoryOutcome::Stored {
                version,
                conflict,
                content,
            },
            Ok(MemoryWriteOutcome::Deleted { version }) => MemoryOutcome::Deleted { version },
            Ok(MemoryWriteOutcome::Refused(reason)) => refusal(reason),
            // A run's write never ends stale or missing (it merges, or deletes nothing).
            Ok(MemoryWriteOutcome::Stale { .. } | MemoryWriteOutcome::Missing) => {
                refusal(MemoryRefusal::Internal)
            }
            Err(e) => {
                tracing::error!(error = %e, run_id = %self.run_id, seq = sync.seq, "storing an agent's memory failed");
                refusal(MemoryRefusal::Internal)
            }
        }
    }
}
