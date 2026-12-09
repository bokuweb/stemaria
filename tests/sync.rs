use std::{cell::RefCell, num::NonZeroI64};

use anyhow::{Result, bail};
use stemaria::{Change, Commit, Head, Outcome, Store, inventory, local::LocalStore, sync};
use tempfile::tempdir;
use uuid::Uuid;

fn change(delta: i64) -> Change {
    Change {
        request_id: Uuid::new_v4(),
        sku: "desk".into(),
        delta: NonZeroI64::new(delta).unwrap(),
    }
}

struct InterruptedStore {
    local: LocalStore,
    interruption: RefCell<Option<Interruption>>,
}

enum Interruption {
    BeforePublish,
    AfterPublish,
    CompetingWrite(LocalStore, Change),
}

impl Store for InterruptedStore {
    fn head(&self) -> Result<Head> {
        self.local.head()
    }

    fn read_commit(&self, id: Uuid) -> Result<Commit> {
        self.local.read_commit(id)
    }

    fn append(&self, id: Uuid, commit: &Commit) -> Result<()> {
        self.local.append(id, commit)
    }

    fn publish(&self, expected: &Head, id: Uuid) -> Result<bool> {
        match self.interruption.take() {
            Some(Interruption::BeforePublish) => bail!("lost connection before publish"),
            Some(Interruption::AfterPublish) => {
                assert!(self.local.publish(expected, id)?);
                bail!("lost publish response")
            }
            Some(Interruption::CompetingWrite(writer, change)) => {
                assert_eq!(sync(&writer, change)?, Outcome::Committed);
            }
            None => {}
        }
        self.local.publish(expected, id)
    }
}

#[test]
fn stale_writer_revalidates_inventory_and_cannot_oversell() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("store.db");
    let writer = LocalStore::open(&path)?;
    assert_eq!(sync(&writer, change(1))?, Outcome::Committed);

    let stale_writer = InterruptedStore {
        local: LocalStore::open(&path)?,
        interruption: RefCell::new(Some(Interruption::CompetingWrite(writer, change(-1)))),
    };
    let error = sync(&stale_writer, change(-1)).unwrap_err();
    assert!(error.to_string().contains("insufficient stock"));
    assert_eq!(
        inventory(&LocalStore::open(path)?)?,
        vec![("desk".into(), 0)]
    );
    Ok(())
}

#[test]
fn stale_writer_retries_against_the_new_head() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("store.db");
    let stale_writer = InterruptedStore {
        local: LocalStore::open(&path)?,
        interruption: RefCell::new(Some(Interruption::CompetingWrite(
            LocalStore::open(&path)?,
            change(2),
        ))),
    };

    assert_eq!(sync(&stale_writer, change(3))?, Outcome::Committed);
    assert_eq!(
        inventory(&LocalStore::open(path)?)?,
        vec![("desk".into(), 5)]
    );
    Ok(())
}

#[test]
fn uploaded_change_stays_invisible_until_publish() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("store.db");
    let store = InterruptedStore {
        local: LocalStore::open(&path)?,
        interruption: RefCell::new(Some(Interruption::BeforePublish)),
    };
    let request = change(2);
    assert!(sync(&store, request.clone()).is_err());
    drop(store);

    let restarted = LocalStore::open(path)?;
    assert!(inventory(&restarted)?.is_empty());
    assert_eq!(sync(&restarted, request)?, Outcome::Committed);
    assert_eq!(inventory(&restarted)?, vec![("desk".into(), 2)]);
    Ok(())
}

#[test]
fn retry_after_lost_response_applies_the_change_once() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("store.db");
    let store = InterruptedStore {
        local: LocalStore::open(&path)?,
        interruption: RefCell::new(Some(Interruption::AfterPublish)),
    };
    let request = change(2);
    assert!(sync(&store, request.clone()).is_err());
    drop(store);

    let restarted = LocalStore::open(path)?;
    assert_eq!(
        sync(&restarted, request.clone())?,
        Outcome::AlreadyCommitted
    );
    let error = sync(
        &restarted,
        Change {
            delta: NonZeroI64::new(3).unwrap(),
            ..request
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("request ID already used"));
    assert_eq!(inventory(&restarted)?, vec![("desk".into(), 2)]);
    Ok(())
}
