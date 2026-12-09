pub mod graph;
pub mod local;

use std::{collections::HashSet, num::NonZeroI64};

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub request_id: Uuid,
    pub sku: String,
    pub delta: NonZeroI64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Commit {
    pub parent: Option<Uuid>,
    pub change: Change,
}

pub struct Head {
    pub commit: Option<Uuid>,
    pub revision: String,
}

pub trait Store {
    fn head(&self) -> Result<Head>;
    fn read_commit(&self, id: Uuid) -> Result<Commit>;
    fn append(&self, id: Uuid, commit: &Commit) -> Result<()>;
    fn publish(&self, expected: &Head, id: Uuid) -> Result<bool>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Committed,
    AlreadyCommitted,
}

pub fn sync(store: &dyn Store, change: Change) -> Result<Outcome> {
    ensure!(!change.sku.trim().is_empty(), "SKU must not be blank");

    for _ in 0..8 {
        let head = store.head()?;
        let (db, history) = replay(store, head.commit)?;
        if let Some(previous) = history
            .iter()
            .find(|entry| entry.request_id == change.request_id)
        {
            ensure!(
                previous == &change,
                "request ID already used with a different change"
            );
            return Ok(Outcome::AlreadyCommitted);
        }

        apply(&db, &change)?;
        let id = Uuid::new_v4();
        let commit = Commit {
            parent: head.commit,
            change: change.clone(),
        };
        store.append(id, &commit)?;
        if store.publish(&head, id)? {
            return Ok(Outcome::Committed);
        }
    }

    bail!("HEAD kept changing; retry with the same request ID")
}

pub fn inventory(store: &dyn Store) -> Result<Vec<(String, i64)>> {
    let (db, _) = replay(store, store.head()?.commit)?;
    let mut query = db.prepare("SELECT sku, quantity FROM inventory ORDER BY sku")?;
    let rows = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn replay(store: &dyn Store, mut next: Option<Uuid>) -> Result<(Connection, Vec<Change>)> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE inventory (
            sku TEXT PRIMARY KEY,
            quantity INTEGER NOT NULL CHECK (quantity >= 0)
        ) STRICT;",
    )?;

    let mut commits = HashSet::new();
    let mut history = Vec::new();
    while let Some(id) = next {
        ensure!(commits.insert(id), "cycle in commit history at {id}");
        let commit = store
            .read_commit(id)
            .with_context(|| format!("read commit {id}"))?;
        next = commit.parent;
        history.push(commit.change);
    }

    let mut requests = HashSet::new();
    for change in history.iter().rev() {
        ensure!(
            requests.insert(change.request_id),
            "duplicate request in committed history"
        );
        apply(&db, change).with_context(|| format!("replay request {}", change.request_id))?;
    }
    Ok((db, history))
}

fn apply(db: &Connection, change: &Change) -> Result<()> {
    let quantity = db
        .query_row(
            "SELECT quantity FROM inventory WHERE sku = ?1",
            [&change.sku],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0);
    let quantity = quantity
        .checked_add(change.delta.get())
        .context("quantity overflow")?;
    ensure!(quantity >= 0, "insufficient stock for {}", change.sku);
    db.execute(
        "INSERT INTO inventory (sku, quantity) VALUES (?1, ?2)
         ON CONFLICT(sku) DO UPDATE SET quantity = excluded.quantity",
        params![change.sku, quantity],
    )?;
    Ok(())
}
