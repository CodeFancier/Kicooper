use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

type Mappings = BTreeMap<String, String>;
const MAX_MODEL_PAGES: usize = 100;
const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;
const INVALID_CATALOG: &str = "上游返回的模型目录格式异常，请检查 Kiro 生成端点";
const CATALOG_TIMEOUT: &str = "读取上游模型超时，请检查网络后重试";

async fn read_page(
    mut response: reqwest::Response,
    remaining: &mut usize,
) -> Result<Value, &'static str> {
    match response.status().as_u16() {
        200..=299 => {}
        401 | 403 => return Err("上游鉴权失败，请检查访问令牌和账户权限"),
        404 | 405 => return Err("找不到模型目录接口，请检查 Kiro 生成端点"),
        408 | 504 => return Err(CATALOG_TIMEOUT),
        429 => return Err("上游请求限流，请稍后重试"),
        _ => return Err("上游暂时无法提供模型目录，请检查生成端点或稍后重试"),
    }
    // Bound the entire catalogue, including paginated and chunked responses.
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "模型目录传输中断，请重试")?
    {
        *remaining = remaining
            .checked_sub(chunk.len())
            .ok_or("上游模型目录超过 4 MiB")?;
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID_CATALOG)
}

// Keep the configured generation host and bearer identity for catalogue requests.
pub(super) async fn upstream_model_details(
    client: &reqwest::Client,
    upstream: &reqwest::Url,
    token: &str,
    profile: Option<&str>,
) -> Result<Vec<Value>, &'static str> {
    let request = list_models(client, upstream, token, profile);
    tokio::time::timeout(std::time::Duration::from_secs(9), request)
        .await
        .map_err(|_| CATALOG_TIMEOUT)?
}

async fn list_models(
    client: &reqwest::Client,
    upstream: &reqwest::Url,
    token: &str,
    profile: Option<&str>,
) -> Result<Vec<Value>, &'static str> {
    let mut url = upstream.join("/").map_err(|_| "Kiro 生成端点无效")?;
    let mut body = BTreeMap::from([("origin", "CLI".to_owned())]);
    if let Some(profile) = profile {
        body.insert("profileArn", profile.to_owned());
    }
    // Pagination cursors belong in the JSON body only.
    url.query_pairs_mut().extend_pairs(&body);
    let mut models = Vec::new();
    let mut ids = HashSet::new();
    let mut cursors = HashSet::new();
    let mut remaining = MAX_CATALOG_BYTES;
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
            .map_err(|_| "无法连接上游，请检查 Kiro 生成端点和网络")?;
        let mut page = read_page(response, &mut remaining).await?;
        let entries = page
            .get_mut("models")
            .and_then(Value::as_array_mut)
            .ok_or(INVALID_CATALOG)?;
        for model in entries.drain(..) {
            let id = model["modelId"].as_str().ok_or(INVALID_CATALOG)?;
            if id.trim().is_empty() {
                return Err(INVALID_CATALOG);
            }
            if ids.insert(id.to_owned()) {
                models.push(model);
            }
        }
        let cursor = match page.get("nextToken") {
            None | Some(Value::Null) => return Ok(models),
            Some(value) => value.as_str().ok_or(INVALID_CATALOG)?,
        };
        if cursor.is_empty() {
            return Ok(models);
        }
        if !cursors.insert(cursor.to_owned()) {
            return Err("上游模型目录分页重复，请稍后重试");
        }
        body.insert("nextToken", cursor.to_owned());
    }
    Err("上游模型目录分页过多，无法完整读取")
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

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Change {
    Save,
    Enable,
    Disable,
}

impl Change {
    fn apply(self, entries: &mut Mappings, alias: &str, target: &str) -> io::Result<()> {
        let existing = entries.get(alias).map(String::as_str);
        match self {
            Self::Disable if existing == Some(target) => {
                entries.remove(alias);
            }
            Self::Disable => return Err(io::ErrorKind::AlreadyExists.into()),
            Self::Enable if existing.is_some() && existing != Some(target) => {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            Self::Save | Self::Enable => {
                entries.insert(alias.to_owned(), target.to_owned());
            }
        }
        Ok(())
    }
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

    pub(crate) fn update(&mut self, change: Change, alias: &str, target: &str) -> io::Result<()> {
        if !valid_id(alias)
            || !valid_id(target)
            || alias == self.default && (alias != target || change == Change::Disable)
        {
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
            if let Err(conflict) = change.apply(&mut entries, alias, target) {
                entries.insert(self.default.clone(), self.default.clone());
                self.entries = entries;
                return Err(conflict);
            }
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(&mut tmp, &entries)?;
            tmp.flush()?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
            entries.insert(self.default.clone(), self.default.clone());
            self.entries = entries;
        } else {
            change.apply(&mut self.entries, alias, target)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Bytes,
        http::{HeaderMap, Response, StatusCode, Uri},
        routing::post,
    };
    use serde_json::json;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn discovery_checks_only_the_catalogue_and_sanitizes_failures() {
        let app = Router::new()
            .route(
                "/",
                post(|headers: HeaderMap, body: Bytes| async move {
                    assert_eq!(
                        headers["x-amz-target"],
                        "AmazonCodeWhispererService.ListAvailableModels"
                    );
                    let params: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(params["origin"], "CLI");
                    assert_eq!(
                        params["profileArn"].as_str(),
                        std::env::var("KICOOPER_PROFILE_ARN").ok().as_deref()
                    );
                    let (status, body) = match headers["authorization"].to_str().unwrap() {
                        "Bearer good" => (StatusCode::OK, r#"{"models":[{"modelId":"m"}]}"#),
                        "Bearer empty" => (StatusCode::OK, r#"{"models":[]}"#),
                        "Bearer limited" => (StatusCode::TOO_MANY_REQUESTS, "private"),
                        "Bearer redirect" => (StatusCode::TEMPORARY_REDIRECT, "private"),
                        "Bearer malformed" => (StatusCode::OK, "[]"),
                        _ => (StatusCode::UNAUTHORIZED, "credentials: private"),
                    };
                    (status, [("location", "/other")], body)
                }),
            )
            .route(
                "/other",
                post(|| async { Json(json!({"models":[{"modelId":"redirected"}]})) }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/generate?private", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert_eq!(
            crate::discover_models(&url, "good").await.unwrap(),
            vec![json!({"modelId":"m"})]
        );
        for (token, expected) in [
            ("empty", "未返回可用模型"),
            ("limited", "限流"),
            ("private", "鉴权失败"),
            ("redirect", "无法提供模型目录"),
            ("malformed", "格式异常"),
        ] {
            let message = crate::discover_models(&url, token).await.unwrap_err();
            assert!(message.contains(expected));
            assert!(!message.contains("private"));
        }
        server.abort();
    }

    #[tokio::test]
    async fn discovery_rejects_remote_plaintext_and_bounds_combined_page_size() {
        let error = crate::discover_models("http://example.com/generate", "token")
            .await
            .unwrap_err();
        assert!(error.contains("HTTPS"));
        let mut remaining = 3;
        read_page(Response::new("{}").into(), &mut remaining)
            .await
            .unwrap();
        assert_eq!(remaining, 1);
        assert!(
            read_page(Response::new("{}").into(), &mut remaining)
                .await
                .is_err()
        );
    }

    async fn fetch_pages(second_page: Value) -> Result<Vec<Value>, &'static str> {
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
            assert!(fetch_pages(invalid).await.is_err());
        }
    }

    #[test]
    fn retains_mappings_across_restarts_and_other_writers() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("models.json"));
        let mut first = Catalog::new("default".into(), path.clone()).unwrap();
        let mut second = Catalog::new("default".into(), path.clone()).unwrap();
        first.update(Change::Enable, "fast", "upstream-a").unwrap();
        second.update(Change::Save, "large", "upstream-b").unwrap();
        second.update(Change::Save, "fast", "upstream-c").unwrap();
        for change in [Change::Enable, Change::Disable] {
            let error = first.update(change, "fast", "upstream-a").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(first.entries()["fast"], "upstream-c");
        }
        assert!(first.update(Change::Disable, "default", "default").is_err());
        first.update(Change::Enable, "extra", "upstream-d").unwrap();
        second
            .update(Change::Disable, "extra", "upstream-d")
            .unwrap();
        let restored = Catalog::new("default".into(), path).unwrap();
        assert!(!restored.entries().contains_key("extra"));
        assert_eq!(restored.entries()["fast"], "upstream-c");
        assert_eq!(restored.entries()["large"], "upstream-b");
        assert_eq!(restored.entries()["default"], "default");
    }
}
