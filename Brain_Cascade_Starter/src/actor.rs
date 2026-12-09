//! Serialized database access: one writer thread owns the rusqlite
//! connection, read paths use a small pool of separate read-only connections
//! (WAL). Commands travel over std mpsc; every mutation gets a typed reply
//! channel so callers see the actor's result, not just a queue ack.

use crate::{
    Batch, Commit, Event, Memory, MemoryDetail, PendingSession, PersonDetail, Proposal,
    PruneReport, ScopeInfo, SnapshotPage, Store, Utterance,
};
use anyhow::{anyhow, Context, Result};
use std::{
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

enum DbCommand {
    Ingest {
        utterance: Utterance,
        reply: Sender<Result<i64>>,
    },
    Grant {
        scope: String,
        user: String,
        name: String,
        reply: Sender<Result<()>>,
    },
    Revoke {
        scope: String,
        user: String,
        reply: Sender<Result<()>>,
    },
    Approve {
        scope: String,
        id: i64,
        reply: Sender<Result<()>>,
    },
    Batch {
        scope: String,
        session: String,
        max_rows: usize,
        max_bytes: usize,
        reply: Sender<Result<Option<Batch>>>,
    },
    Commit {
        batch: Batch,
        proposal: Proposal,
        reply: Sender<Result<Commit>>,
    },
    Pending {
        reply: Sender<Result<Vec<PendingSession>>>,
    },
    Prune {
        transcript_before_ms: Option<i64>,
        event_before_ms: Option<i64>,
        checkpoint: bool,
        vacuum: bool,
        reply: Sender<Result<PruneReport>>,
    },
    Backup {
        path: PathBuf,
        reply: Sender<Result<()>>,
    },
    Vacuum {
        reply: Sender<Result<()>>,
    },
    Shutdown {
        reply: Sender<()>,
    },
}

struct ReaderPool {
    path: PathBuf,
    idle: Mutex<Vec<Store>>,
    max_idle: usize,
}

impl ReaderPool {
    fn new(path: PathBuf, max_idle: usize) -> Self {
        Self {
            path,
            idle: Mutex::new(Vec::new()),
            max_idle: max_idle.max(1),
        }
    }

    fn checkout(&self) -> Result<Store> {
        if let Some(store) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Ok(store);
        }
        Store::open_readonly(&self.path).with_context(|| {
            format!(
                "opening read-only brain connection at {}",
                self.path.display()
            )
        })
    }

    fn checkin(&self, store: Store) {
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < self.max_idle {
            idle.push(store);
        }
    }
}

/// Cloneable handle. Dropping every clone does not stop the actor; call
/// `DbActor::shutdown` (or drop the actor) for that.
#[derive(Clone)]
pub struct DbHandle {
    tx: Sender<DbCommand>,
    readers: Arc<ReaderPool>,
    path: PathBuf,
}

impl DbHandle {
    fn call<T: Send + 'static>(
        &self,
        make: impl FnOnce(Sender<Result<T>>) -> DbCommand,
    ) -> Result<T> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(make(reply))
            .map_err(|_| anyhow!("brain database actor is not running"))?;
        rx.recv()
            .map_err(|_| anyhow!("brain database actor stopped without replying"))?
    }

    fn read<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut store = self.readers.checkout()?;
        let result = f(&mut store);
        self.readers.checkin(store);
        result
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn ingest(&self, utterance: &Utterance) -> Result<i64> {
        let utterance = utterance.clone();
        self.call(|reply| DbCommand::Ingest { utterance, reply })
    }

    pub fn grant(&self, scope: &str, user: &str, name: &str) -> Result<()> {
        self.call(|reply| DbCommand::Grant {
            scope: scope.into(),
            user: user.into(),
            name: name.into(),
            reply,
        })
    }

    pub fn revoke(&self, scope: &str, user: &str) -> Result<()> {
        self.call(|reply| DbCommand::Revoke {
            scope: scope.into(),
            user: user.into(),
            reply,
        })
    }

    pub fn approve(&self, scope: &str, id: i64) -> Result<()> {
        self.call(|reply| DbCommand::Approve {
            scope: scope.into(),
            id,
            reply,
        })
    }

    pub fn batch(
        &self,
        scope: &str,
        session: &str,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Option<Batch>> {
        self.call(|reply| DbCommand::Batch {
            scope: scope.into(),
            session: session.into(),
            max_rows,
            max_bytes,
            reply,
        })
    }

    pub fn commit(&self, batch: &Batch, proposal: &Proposal) -> Result<Commit> {
        let batch = batch.clone();
        let proposal = proposal.clone();
        self.call(|reply| DbCommand::Commit {
            batch,
            proposal,
            reply,
        })
    }

    pub fn pending(&self) -> Result<Vec<PendingSession>> {
        self.call(|reply| DbCommand::Pending { reply })
    }

    pub fn prune(
        &self,
        transcript_before_ms: Option<i64>,
        event_before_ms: Option<i64>,
        checkpoint: bool,
        vacuum: bool,
    ) -> Result<PruneReport> {
        self.call(|reply| DbCommand::Prune {
            transcript_before_ms,
            event_before_ms,
            checkpoint,
            vacuum,
            reply,
        })
    }

    pub fn backup(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref().to_path_buf();
        self.call(|reply| DbCommand::Backup { path, reply })
    }

    pub fn vacuum(&self) -> Result<()> {
        self.call(|reply| DbCommand::Vacuum { reply })
    }

    pub fn ping(&self) -> Result<()> {
        self.read(|store| store.ping())
    }

    pub fn snapshot_page(
        &self,
        scope: &str,
        users: &[String],
        limit: usize,
        cursor: Option<i64>,
    ) -> Result<SnapshotPage> {
        let scope = scope.to_string();
        let users = users.to_vec();
        self.read(move |store| store.snapshot_page(&scope, &users, limit, cursor))
    }

    pub fn events_after(&self, scope: &str, users: &[String], seq: i64) -> Result<Vec<Event>> {
        let scope = scope.to_string();
        let users = users.to_vec();
        self.read(move |store| store.events_after(&scope, &users, seq))
    }

    pub fn retrieve(
        &self,
        scope: &str,
        users: &[String],
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        let scope = scope.to_string();
        let users = users.to_vec();
        let query = query.to_string();
        self.read(move |store| store.retrieve(&scope, &users, &query, limit))
    }

    pub fn person(&self, scope: &str, users: &[String], user_id: &str) -> Result<PersonDetail> {
        let scope = scope.to_string();
        let users = users.to_vec();
        let user_id = user_id.to_string();
        self.read(move |store| store.person(&scope, &users, &user_id))
    }

    pub fn memory(&self, scope: &str, users: &[String], id: i64) -> Result<MemoryDetail> {
        let scope = scope.to_string();
        let users = users.to_vec();
        self.read(move |store| store.memory(&scope, &users, id))
    }

    pub fn scopes(&self) -> Result<Vec<ScopeInfo>> {
        self.read(|store| store.scopes())
    }

    pub fn secure_delete(&self) -> Result<bool> {
        self.read(|store| store.secure_delete())
    }

    fn shutdown(&self) {
        let (reply, _rx) = mpsc::channel();
        let _ = self.tx.send(DbCommand::Shutdown { reply });
    }
}

impl crate::BrainBackend for DbHandle {
    fn next_batch(
        &mut self,
        scope: &str,
        session: &str,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Option<Batch>> {
        self.batch(scope, session, max_rows, max_bytes)
    }

    fn commit_batch(&mut self, batch: &Batch, proposal: &Proposal) -> Result<Commit> {
        self.commit(batch, proposal)
    }
}

/// Owns the writer thread. Shut it down explicitly, or drop it (which joins).
pub struct DbActor {
    handle: DbHandle,
    join: Option<JoinHandle<()>>,
}

impl DbActor {
    pub fn start(path: impl AsRef<Path>, max_idle_readers: usize) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        anyhow::ensure!(
            path != Path::new(":memory:"),
            "DbActor requires a file-backed database (readers use separate connections)"
        );
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
        }
        let store = Store::open(&path)?;
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("brain-db-writer".into())
            .spawn(move || writer_loop(store, rx))
            .context("spawning brain db writer")?;
        let readers = Arc::new(ReaderPool::new(path.clone(), max_idle_readers));
        Ok(Self {
            handle: DbHandle { tx, readers, path },
            join: Some(join),
        })
    }

    pub fn handle(&self) -> DbHandle {
        self.handle.clone()
    }

    fn shutdown_inner(&mut self) {
        self.handle.shutdown();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }
}

impl Drop for DbActor {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn writer_loop(mut store: Store, rx: Receiver<DbCommand>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            DbCommand::Ingest { utterance, reply } => {
                let _ = reply.send(store.ingest(&utterance));
            }
            DbCommand::Grant {
                scope,
                user,
                name,
                reply,
            } => {
                let _ = reply.send(store.grant(&scope, &user, &name));
            }
            DbCommand::Revoke { scope, user, reply } => {
                let _ = reply.send(store.revoke(&scope, &user));
            }
            DbCommand::Approve { scope, id, reply } => {
                let _ = reply.send(store.approve(&scope, id));
            }
            DbCommand::Batch {
                scope,
                session,
                max_rows,
                max_bytes,
                reply,
            } => {
                let _ = reply.send(store.batch(&scope, &session, max_rows, max_bytes));
            }
            DbCommand::Commit {
                batch,
                proposal,
                reply,
            } => {
                let _ = reply.send(store.commit(&batch, &proposal));
            }
            DbCommand::Pending { reply } => {
                let _ = reply.send(store.pending_sessions());
            }
            DbCommand::Prune {
                transcript_before_ms,
                event_before_ms,
                checkpoint,
                vacuum,
                reply,
            } => {
                let _ = reply.send(store.prune(
                    transcript_before_ms,
                    event_before_ms,
                    checkpoint,
                    vacuum,
                ));
            }
            DbCommand::Backup { path, reply } => {
                let _ = reply.send(store.backup_to(&path));
            }
            DbCommand::Vacuum { reply } => {
                let _ = reply.send(store.prune(None, None, false, true).map(|_| ()));
            }
            DbCommand::Shutdown { reply } => {
                let _ = reply.send(());
                break;
            }
        }
    }
}
