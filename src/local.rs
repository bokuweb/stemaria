use std::{path::Path, time::Duration};

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{Commit, Head, Store};

pub struct LocalStore(Connection);

impl LocalStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS commits (id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS head (
                 singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                 commit_id TEXT
             );
             INSERT INTO head (singleton) VALUES (1) ON CONFLICT DO NOTHING;",
        )?;
        Ok(Self(db))
    }
}

impl Store for LocalStore {
    fn head(&self) -> Result<Head> {
        let value: Option<String> = self.0.query_row(
            "SELECT commit_id FROM head WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        Ok(Head {
            commit: value.as_deref().map(Uuid::parse_str).transpose()?,
            revision: value.unwrap_or_default(),
        })
    }

    fn read_commit(&self, id: Uuid) -> Result<Commit> {
        let body: String = self.0.query_row(
            "SELECT body FROM commits WHERE id = ?1",
            [id.to_string()],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&body)?)
    }

    fn append(&self, id: Uuid, commit: &Commit) -> Result<()> {
        self.0.execute(
            "INSERT INTO commits (id, body) VALUES (?1, ?2)",
            params![id.to_string(), serde_json::to_string(commit)?],
        )?;
        Ok(())
    }

    fn publish(&self, expected: &Head, id: Uuid) -> Result<bool> {
        let id = id.to_string();
        ensure!(
            self.0.query_row(
                "SELECT EXISTS (SELECT 1 FROM commits WHERE id = ?1)",
                [&id],
                |row| { row.get::<_, bool>(0) }
            )?,
            "missing commit {id}"
        );
        let rows = self.0.execute(
            "UPDATE head SET commit_id = ?1
             WHERE singleton = 1 AND COALESCE(commit_id, '') = ?2",
            params![id, expected.revision],
        )?;
        Ok(rows == 1)
    }
}
