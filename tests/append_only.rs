use std::{path::Path, sync::Barrier, thread, time::Duration};

use anyhow::Result;
use rusqlite::{Connection, ErrorCode, params};

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}

fn table(path: &Path) -> rusqlite::Result<Connection> {
    let db = open(path)?;
    db.execute_batch(
        "CREATE TABLE changes (
             revision INTEGER PRIMARY KEY,
             request_id TEXT NOT NULL UNIQUE,
             delta INTEGER NOT NULL
         ) STRICT;
         INSERT INTO changes VALUES (1, 'stock-in', 1);",
    )?;
    Ok(db)
}

fn inventory(db: &Connection) -> rusqlite::Result<(i64, i64)> {
    db.query_row("SELECT MAX(revision), SUM(delta) FROM changes", [], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
}

fn append(db: &Connection, revision: i64, request: &str, delta: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO changes VALUES (?1, ?2, ?3)",
        params![revision, request, delta],
    )?;
    Ok(())
}

#[test]
fn two_buyers_cannot_both_append_the_same_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sharepoint-list.db");
    let reader = table(&path)?;
    let ready = Barrier::new(2);
    let reserve = |request| -> Result<bool> {
        let db = open(&path)?;
        let before = inventory(&db)?;
        ready.wait();
        assert_eq!(before, (1, 1));
        match append(&db, before.0 + 1, request, -1) {
            Ok(()) => Ok(true),
            Err(err) if err.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) => {
                assert_eq!(inventory(&db)?, (2, 0));
                Ok(false)
            }
            Err(err) => Err(err.into()),
        }
    };
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| reserve("buyer-a"));
        let second = reserve("buyer-b");
        (first.join().unwrap(), second)
    });
    assert_ne!(first?, second?);
    assert_eq!(inventory(&reader)?, (2, 0));
    Ok(())
}

#[test]
fn request_id_rejects_a_second_append_even_at_a_free_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sharepoint-list.db");
    let db = table(&path)?;
    append(&db, 2, "incoming", 2)?;
    drop(db);

    let restarted = open(&path)?;
    let retry = append(&restarted, 3, "incoming", 2).unwrap_err();
    assert_eq!(
        retry.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    assert_eq!(inventory(&restarted)?, (2, 3));
    append(&restarted, 3, "another-delivery", 1)?;
    assert_eq!(inventory(&restarted)?, (3, 4));
    Ok(())
}
