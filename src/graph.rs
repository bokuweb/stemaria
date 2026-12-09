use std::{env, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{
    StatusCode, Url,
    blocking::Client,
    header::{CONTENT_RANGE, IF_MATCH},
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::{Commit, Head, Store};

pub struct GraphStore {
    client: Client,
    token: String,
    item: Url,
    drive_root: Url,
}

#[derive(Deserialize)]
struct ListItem {
    #[serde(rename = "eTag")]
    etag: String,
    fields: Fields,
}

#[derive(Deserialize)]
struct Fields {
    #[serde(rename = "StemariaHead")]
    head: Option<String>,
}

#[derive(Deserialize)]
struct UploadSession {
    #[serde(rename = "uploadUrl")]
    upload_url: String,
}

impl GraphStore {
    pub fn from_env() -> Result<Self> {
        let read = |key| -> Result<String> {
            let value = env::var(key).with_context(|| format!("set {key}"))?;
            ensure!(!value.trim().is_empty(), "set {key}");
            Ok(value)
        };
        let mut item = Url::parse("https://graph.microsoft.com/v1.0")?;
        item.path_segments_mut().unwrap().extend([
            "sites",
            &read("STEMARIA_SITE_ID")?,
            "lists",
            &read("STEMARIA_LIST_ID")?,
            "items",
            &read("STEMARIA_ITEM_ID")?,
        ]);
        let mut drive_root = Url::parse("https://graph.microsoft.com/v1.0")?;
        drive_root
            .path_segments_mut()
            .unwrap()
            .extend(["drives", &read("STEMARIA_DRIVE_ID")?]);
        Ok(Self {
            client: Client::builder()
                .https_only(true)
                .timeout(Duration::from_secs(30))
                .build()?,
            token: read("STEMARIA_GRAPH_TOKEN")?,
            item,
            drive_root,
        })
    }

    fn file_url(&self, id: Uuid, endpoint: &str) -> Url {
        let mut url = self.drive_root.clone();
        url.path_segments_mut().unwrap().extend([
            "root:",
            "stemaria-commits",
            &format!("{id}.json:"),
            endpoint,
        ]);
        url
    }
}

impl Store for GraphStore {
    fn head(&self) -> Result<Head> {
        let mut url = self.item.clone();
        url.query_pairs_mut().append_pair("$expand", "fields");
        let item: ListItem = self
            .client
            .get(url)
            .bearer_auth(&self.token)
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(
            !item.etag.is_empty() && item.etag != "*",
            "Graph returned an invalid HEAD ETag"
        );
        Ok(Head {
            commit: item
                .fields
                .head
                .filter(|value| !value.is_empty())
                .map(|value| Uuid::parse_str(&value))
                .transpose()?,
            revision: item.etag,
        })
    }

    fn read_commit(&self, id: Uuid) -> Result<Commit> {
        Ok(self
            .client
            .get(self.file_url(id, "content"))
            .bearer_auth(&self.token)
            .send()
            .map_err(reqwest::Error::without_url)?
            .error_for_status()
            .map_err(reqwest::Error::without_url)?
            .json()
            .map_err(reqwest::Error::without_url)?)
    }

    fn append(&self, id: Uuid, commit: &Commit) -> Result<()> {
        let body = serde_json::to_vec(commit)?;
        ensure!(body.len() <= 32 * 1024, "commit exceeds 32 KiB");
        let session: UploadSession = self
            .client
            .post(self.file_url(id, "createUploadSession"))
            .bearer_auth(&self.token)
            .json(&json!({ "item": { "@microsoft.graph.conflictBehavior": "fail" } }))
            .send()?
            .error_for_status()?
            .json()?;
        let upload_url =
            Url::parse(&session.upload_url).context("Graph returned an invalid upload URL")?;

        let length = body.len();
        let response = self
            .client
            .put(upload_url)
            .header(CONTENT_RANGE, format!("bytes 0-{}/{length}", length - 1))
            .body(body)
            .send()
            .map_err(reqwest::Error::without_url)?
            .error_for_status()
            .map_err(reqwest::Error::without_url)?;
        ensure!(
            matches!(response.status(), StatusCode::OK | StatusCode::CREATED),
            "Graph did not finalize the upload (HTTP {})",
            response.status()
        );
        Ok(())
    }

    fn publish(&self, expected: &Head, id: Uuid) -> Result<bool> {
        let mut fields = self.item.clone();
        fields.path_segments_mut().unwrap().push("fields");
        let response = self
            .client
            .patch(fields)
            .bearer_auth(&self.token)
            .header(IF_MATCH, &expected.revision)
            .json(&json!({ "StemariaHead": id }))
            .send()
            .context("HEAD update outcome unknown; retry with the same request ID")?;
        if response.status() == StatusCode::PRECONDITION_FAILED {
            return Ok(false);
        }
        ensure!(
            response.status() == StatusCode::OK,
            "HEAD update returned HTTP {}; retry with the same request ID",
            response.status()
        );
        Ok(true)
    }
}
