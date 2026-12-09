use std::{num::NonZeroI64, path::PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};
use stemaria::{Change, Outcome, Store, graph::GraphStore, inventory, local::LocalStore, sync};
use uuid::Uuid;

#[derive(Parser)]
#[command(about = "Replay and commit SQLite inventory changes with a conditional HEAD update")]
struct Cli {
    /// Use a local SQLite file as the store. Otherwise use Microsoft Graph.
    #[arg(long, value_name = "PATH")]
    local: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Apply an inventory change. Reuse the request ID after a timeout.
    Adjust {
        request_id: Uuid,
        sku: String,
        #[arg(allow_negative_numbers = true)]
        delta: NonZeroI64,
    },
    /// Print the committed inventory as JSON.
    Inventory,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let store: Box<dyn Store> = match cli.local {
        Some(path) => Box::new(LocalStore::open(path)?),
        None => Box::new(GraphStore::from_env()?),
    };

    match cli.command {
        Command::Adjust {
            request_id,
            sku,
            delta,
        } => {
            let outcome = sync(
                store.as_ref(),
                Change {
                    request_id,
                    sku,
                    delta,
                },
            )?;
            match outcome {
                Outcome::Committed => println!("committed {request_id}"),
                Outcome::AlreadyCommitted => println!("already committed {request_id}"),
            }
        }
        Command::Inventory => println!("{}", serde_json::to_string(&inventory(store.as_ref())?)?),
    }
    Ok(())
}
