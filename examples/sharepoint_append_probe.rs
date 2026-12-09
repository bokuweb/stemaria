use std::{env, sync::Barrier, thread, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, Url, blocking::Client};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

#[derive(Deserialize)]
struct List {
    #[serde(rename = "displayName")]
    display_name: String,
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Column {
    name: String,
    #[serde(rename = "enforceUniqueValues", default)]
    unique: bool,
    #[serde(default)]
    indexed: bool,
    #[serde(default)]
    required: bool,
    number: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    fields: Fields,
}

#[derive(Deserialize)]
struct Fields {
    #[serde(rename = "Title")]
    title: String,
    #[serde(rename = "ProbeRevision")]
    revision: i64,
}

fn main() -> Result<()> {
    let token = env::var("STEMARIA_GRAPH_TOKEN").context("set a delegated Graph access token")?;
    let site = env::var("STEMARIA_SITE_ID").context("set the test SharePoint site ID")?;
    let list_id = env::var("STEMARIA_PROBE_LIST_ID").context("set the disposable list ID")?;
    let client = Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut list = Url::parse("https://graph.microsoft.com/v1.0")?;
    list.path_segments_mut()
        .unwrap()
        .extend(["sites", &site, "lists", &list_id]);
    let metadata: List = client
        .get(list.clone())
        .bearer_auth(&token)
        .send()?
        .error_for_status()?
        .json()?;
    ensure!(
        metadata.display_name == "Stemaria Append Probe",
        "use a disposable list named Stemaria Append Probe"
    );

    let mut columns = list.clone();
    columns.path_segments_mut().unwrap().push("columns");
    let columns: Collection<Column> = client
        .get(columns)
        .bearer_auth(&token)
        .send()?
        .error_for_status()?
        .json()?;
    ensure!(
        columns.value.iter().any(|c| c.name == "ProbeRevision"
            && c.unique
            && c.indexed
            && c.required
            && c.number.is_some()),
        "ProbeRevision must be a required, indexed, unique Number column"
    );

    let mut items = list;
    items.path_segments_mut().unwrap().push("items");
    ensure!(
        read_items(&client, &token, &items)?.is_empty(),
        "use an empty test list"
    );

    let submit = |title: &str, revision: i64| {
        client
            .post(items.clone())
            .bearer_auth(&token)
            .json(&json!({"fields": {"Title": title, "ProbeRevision": revision}}))
            .send()
            .map(|r| r.status())
    };
    let titles = [
        format!("stemaria-probe-{}", Uuid::new_v4()),
        format!("stemaria-probe-{}", Uuid::new_v4()),
    ];
    let ready = Barrier::new(2);
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| {
            ready.wait();
            submit(&titles[0], 1)
        });
        ready.wait();
        let second = submit(&titles[1], 1);
        (first.join().expect("request thread panicked"), second)
    });
    let statuses = [first?, second?];
    let winner = match statuses {
        [StatusCode::CREATED, rejected] if duplicate_candidate(rejected) => 0,
        [rejected, StatusCode::CREATED] if duplicate_candidate(rejected) => 1,
        _ => anyhow::bail!(
            "expected exactly one HTTP 201 and one duplicate rejection, got {statuses:?}"
        ),
    };
    let [item] = read_items(&client, &token, &items)?
        .try_into()
        .map_err(|rows: Vec<Item>| {
            anyhow::anyhow!(
                "expected one item after concurrent creates, found {}",
                rows.len()
            )
        })?;
    ensure!(
        item.fields.revision == 1 && item.fields.title == titles[winner],
        "stored item does not match the successful request"
    );
    ensure!(
        duplicate_candidate(submit(&titles[1 - winner], 1)?),
        "repeating the losing request did not produce a duplicate rejection"
    );
    println!("Concurrent create: {statuses:?}. Exactly one item was stored.");

    let mut item_url = items.clone();
    item_url.path_segments_mut().unwrap().push(&item.id);
    let mut fields_url = item_url.clone();
    fields_url.path_segments_mut().unwrap().push("fields");
    let edit = client
        .patch(fields_url)
        .bearer_auth(&token)
        .json(&json!({"Title": "stemaria-probe-unexpected-edit"}))
        .send()?
        .status();
    ensure!(
        edit == StatusCode::FORBIDDEN,
        "PATCH should return 403 with append-only permissions, got {edit}"
    );

    let delete = client.delete(item_url).bearer_auth(&token).send()?.status();
    ensure!(
        delete == StatusCode::FORBIDDEN,
        "DELETE should return 403 with append-only permissions, got {delete}"
    );
    let final_rows = read_items(&client, &token, &items)?;
    ensure!(
        matches!(final_rows.as_slice(), [row] if row.id == item.id && row.fields.revision == 1 && row.fields.title == titles[winner]),
        "the test item was changed or removed"
    );
    println!("PATCH and DELETE: both HTTP 403. The test item is unchanged.");
    let next = submit(&titles[1 - winner], 2)?;
    ensure!(
        next == StatusCode::CREATED,
        "the same losing payload should succeed at a free revision, got {next}"
    );
    println!("The losing request succeeded when submitted at revision 2.");
    Ok(())
}

fn duplicate_candidate(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_REQUEST | StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY
    )
}

fn read_items(client: &Client, token: &str, items: &Url) -> Result<Vec<Item>> {
    let mut url = items.clone();
    url.query_pairs_mut()
        .append_pair("$expand", "fields")
        .append_pair("$top", "2");
    let rows: Collection<Item> = client
        .get(url)
        .bearer_auth(token)
        .send()?
        .error_for_status()?
        .json()?;
    ensure!(rows.next.is_none(), "test list contains too many items");
    Ok(rows.value)
}
