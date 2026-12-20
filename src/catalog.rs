use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

type Mappings = BTreeMap<String, String>;
const MAX_MODEL_PAGES: usize = 100;

// Keep the configured generation host and bearer identity for catalogue requests.
pub(super) async fn upstream_model_details(
    client: &reqwest::Client,
    upstream: &reqwest::Url,
    token: &str,
    profile: Option<&str>,
) -> Option<Vec<Value>> {
    let mut url = upstream.join("/").ok()?;
    let mut body = BTreeMap::from([("origin", "CLI".to_owned())]);
    if let Some(profile) = profile {
        body.insert("profileArn", profile.to_owned());
    }
    // Pagination cursors belong in the JSON body only.
    url.query_pairs_mut().extend_pairs(&body);
    let mut models = Vec::new();
    let mut ids = HashSet::new();
    let mut cursors = HashSet::new();
    for _ in 0..MAX_MODEL_PAGES {
        let response = client
            .post(url.clone())
            .bearer_auth(token)
            .header(
                "x-amz-target",
                "AmazonCodeWhispererService.ListAvailableModels",
            )
            .header("content-type", "application/x-amz-json-1.0")
            .json(&body)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut page: Value = response.json().await.ok()?;
        for model in page.get_mut("models")?.as_array_mut()?.drain(..) {
            let id = model.get("modelId")?.as_str()?;
            if id.trim().is_empty() {
                return None;
            }
            if ids.insert(id.to_owned()) {
                models.push(model);
            }
        }
        let cursor = match page.get("nextToken") {
            None | Some(Value::Null) => return Some(models),
            Some(value) => value.as_str()?,
        };
        if cursor.is_empty() {
            return Some(models);
        }
        if !cursors.insert(cursor.to_owned()) {
            return None;
        }
        body.insert("nextToken", cursor.to_owned());
    }
    None
}

pub(crate) struct Catalog {
    default: String,
    path: Option<PathBuf>,
    entries: Mappings,
}

fn load(path: &Path) -> io::Result<Mappings> {
    match File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(file)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Mappings::new()),
        Err(e) => Err(e),
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:/@".contains(&b))
}

impl Catalog {
    pub(crate) fn new(default: String, path: Option<PathBuf>) -> io::Result<Self> {
        let mut entries = path.as_deref().map(load).transpose()?.unwrap_or_default();
        entries.insert(default.clone(), default.clone());
        Ok(Self {
            default,
            path,
            entries,
        })
    }

    pub(crate) fn entries(&self) -> &Mappings {
        &self.entries
    }

    pub(crate) fn set(&mut self, alias: &str, target: &str) -> io::Result<()> {
        if !valid_id(alias) || !valid_id(target) || alias == self.default && alias != target {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "模型 ID 无效，或尝试修改默认模型的映射",
            ));
        }
        if let Some(path) = &self.path {
            let parent = path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent)?;
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path.with_added_extension("lock"))?;
            lock.lock()?;
            let mut entries = load(path)?;
            entries.insert(alias.into(), target.into());
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(&mut tmp, &entries)?;
            tmp.flush()?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
            entries.insert(self.default.clone(), self.default.clone());
            self.entries = entries;
        } else {
            self.entries.insert(alias.into(), target.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, body::Bytes, http::Uri, routing::post};
    use serde_json::json;
    use tokio::net::TcpListener;

    async fn fetch_pages(second_page: Value) -> Option<Vec<Value>> {
        let app = Router::new().route(
            "/",
            post(move |uri: Uri, body: Bytes| {
                let second_page = second_page.clone();
                async move {
                    let params: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(uri.query(), Some("origin=CLI&profileArn=profile"));
                    assert_eq!(params["profileArn"], "profile");
                    if params.get("nextToken").is_none() {
                        return Json(json!({
                            "models":[{"modelId":"a","rateMultiplier":1}],
                            "nextToken":"next/+"
                        }));
                    }
                    assert_eq!(params["nextToken"], "next/+");
                    Json(second_page)
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = upstream_model_details(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            &format!("http://{addr}/generate").parse().unwrap(),
            "token",
            Some("profile"),
        )
        .await;
        server.abort();
        result
    }

    #[tokio::test]
    async fn merges_overlapping_pages_without_exposing_cursors_in_urls() {
        let models = fetch_pages(json!({
            "models":[{"modelId":"a","rateMultiplier":2},{"modelId":"b"}],
            "nextToken":null
        }))
        .await
        .unwrap();
        assert_eq!(
            models,
            vec![
                json!({"modelId":"a","rateMultiplier":1}),
                json!({"modelId":"b"})
            ]
        );
    }

    #[tokio::test]
    async fn rejects_incomplete_catalogues() {
        for invalid in [
            json!({"models":[], "nextToken":false}),
            json!({"models":[], "nextToken":"next/+"}),
            json!({"models":[{"modelId":""}]}),
        ] {
            assert!(fetch_pages(invalid).await.is_none());
        }
    }

    #[test]
    fn retains_mappings_across_restarts_and_other_writers() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("models.json"));
        let mut first = Catalog::new("default".into(), path.clone()).unwrap();
        let mut second = Catalog::new("default".into(), path.clone()).unwrap();
        first.set("fast", "upstream-a").unwrap();
        second.set("large", "upstream-b").unwrap();
        second.set("fast", "upstream-c").unwrap();
        let restored = Catalog::new("default".into(), path).unwrap();
        assert_eq!(restored.entries()["fast"], "upstream-c");
        assert_eq!(restored.entries()["large"], "upstream-b");
        assert_eq!(restored.entries()["default"], "default");
    }
}
