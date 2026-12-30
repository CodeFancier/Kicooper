//! AWS IAM Identity Center public client. Only the AWS verification link may
//! leave the native process. The supplied start URL is data sent to AWS.
use super::{Checked, INVALID, NETWORK, RELOGIN, THROTTLED, read_json};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use reqwest::{Client, Response, Url, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const REGION: &str = "请输入 IAM Identity Center 所在的 AWS 区域，例如 us-east-1";
const START_URL: &str = "请使用组织的 IAM Identity Center HTTPS 启动网址";
pub(super) const EXPIRED: &str = "授权已超时，请重新登录";

fn valid_region(s: &str) -> bool {
    let mut parts = s.split('-');
    let (Some(area), Some(zone), Some(number), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    matches!(
        area,
        "us" | "ca" | "sa" | "af" | "eu" | "ap" | "me" | "il" | "mx"
    ) && (2..=12).contains(&zone.len())
        && zone.bytes().all(|b| b.is_ascii_lowercase())
        && (1..=2).contains(&number.len())
        && !number.starts_with('0')
        && number.bytes().all(|b| b.is_ascii_digit())
}

fn portal(input: &str) -> Checked<Url> {
    let input = input.trim();
    if input.len() > 1024 || input.contains(['\\', '@']) || input.contains(char::is_whitespace) {
        return Err(START_URL);
    }
    let mut url = Url::parse(input).map_err(|_| START_URL)?;
    let host = url
        .domain()
        .filter(|name| name.contains('.'))
        .ok_or(START_URL)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || url.query().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || matches!(host, "view.awsapps.com" | "amzn.awsapps.com")
    {
        return Err(START_URL);
    }
    if host.ends_with(".awsapps.com") && url.path() == "/" {
        url.set_path("/start");
    }
    url.set_fragment(None);
    Ok(url)
}

fn text<'a>(data: &'a Value, key: &str) -> Checked<&'a str> {
    data[key]
        .as_str()
        .filter(|s| valid_secret(s))
        .ok_or(INVALID)
}

fn valid_secret(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16384 && s.bytes().all(|b| b.is_ascii_graphic())
}

async fn send(client: &Client, region: &str, path: &str, body: Value) -> Checked<Response> {
    if !valid_region(region) {
        return Err(REGION);
    }
    client
        .post(format!("https://oidc.{region}.amazonaws.com/{path}"))
        .json(&body)
        .send()
        .await
        .map_err(|_| NETWORK)
}

async fn post(client: &Client, region: &str, path: &str, body: Value) -> Checked<Value> {
    let response = send(client, region, path, body).await?;
    reply(response, path, false).await
}

async fn reply(response: Response, path: &str, device_grant: bool) -> Checked<Value> {
    let status = response.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(THROTTLED);
    }
    if status.is_server_error() {
        return Err(NETWORK);
    }
    let reply = read_json(response).await?;
    if status.is_success() && reply.get("error").is_none() {
        return Ok(reply);
    }
    match reply["error"].as_str() {
        Some("authorization_pending" | "slow_down") if device_grant => {
            Ok(json!({"error":reply["error"]}))
        }
        Some("expired_token") => Err(EXPIRED),
        Some("access_denied") => Err("AWS 未授权 Kicooper，请检查组织权限或重新登录"),
        _ if path == "client/register" => Err("AWS 未允许注册 Kicooper，请检查区域和组织授权策略"),
        _ if path == "device_authorization" => Err("无法发起设备授权，请核对启动网址和区域"),
        _ if device_grant => Err("未能完成 AWS 设备授权，请重新登录"),
        _ => Err(RELOGIN),
    }
}

fn retry_after(headers: &header::HeaderMap, now: DateTime<Utc>) -> Duration {
    fn number(s: &str) -> Option<u64> {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    let amazon = headers
        .get("x-amz-retry-after")
        .and_then(|h| h.to_str().ok())
        .and_then(number)
        .map(Duration::from_millis);
    let standard = headers
        .get(header::RETRY_AFTER)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| {
            if let Some(seconds) = number(s) {
                return Some(Duration::from_secs(seconds));
            }
            let date = NaiveDateTime::parse_from_str(s, "%a, %d %b %Y %T GMT").ok()?;
            (date.and_utc() - now).to_std().ok()
        });
    standard.max(amazon).unwrap_or_default()
}

#[derive(Serialize, Deserialize)]
struct Registration {
    region: String,
    id: String,
    secret: String,
}

impl Registration {
    fn credentials(&self) -> Value {
        json!({"clientId":self.id, "clientSecret":self.secret})
    }
    fn valid(&self) -> bool {
        valid_region(&self.region) && valid_secret(&self.id) && valid_secret(&self.secret)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Grant {
    registration: Registration,
    refresh: String,
}

impl Grant {
    pub(super) fn region(&self) -> &str {
        &self.registration.region
    }

    pub(super) fn valid(&self) -> bool {
        self.registration.valid() && valid_secret(&self.refresh)
    }

    pub(super) async fn refresh(&mut self, client: &Client) -> Checked<(Access, bool)> {
        let mut body = self.registration.credentials();
        body["grantType"] = json!("refresh_token");
        body["refreshToken"] = json!(self.refresh);
        let reply = post(client, self.region(), "token", body).await?;
        self.rotate(&reply)
    }

    fn rotate(&mut self, reply: &Value) -> Checked<(Access, bool)> {
        let token = Access::parse(reply)?;
        let mut rotated = false;
        if !reply["refreshToken"].is_null() {
            let replacement = text(reply, "refreshToken")?;
            if self.refresh != replacement {
                self.refresh = replacement.to_owned();
                rotated = true;
            }
        }
        Ok((token, rotated))
    }
}

pub(super) struct Access {
    pub(super) token: String,
    expires: chrono::DateTime<Utc>,
}

impl Access {
    fn parse(reply: &Value) -> Checked<Self> {
        let ttl = reply["expiresIn"]
            .as_i64()
            .filter(|s| (240..=86400).contains(s))
            .ok_or(INVALID)?;
        Ok(Self {
            token: text(reply, "accessToken")?.to_owned(),
            expires: Utc::now() + chrono::Duration::seconds(ttl),
        })
    }
    pub(super) fn usable(&self) -> bool {
        self.expires > Utc::now() + chrono::Duration::seconds(210)
    }
    pub(super) fn expires_at(&self) -> String {
        self.expires.to_rfc3339_opts(SecondsFormat::Millis, true)
    }
}

pub(super) struct Device {
    registration: Registration,
    device_code: String,
    pub(super) code: String,
    pub(super) verification: Url,
    pub(super) deadline: Instant,
    next: Instant,
    interval: Duration,
}

impl Device {
    pub(super) async fn begin(client: &Client, url: &str, region: &str) -> Checked<Self> {
        let start = portal(url)?;
        let region = region.trim();
        let data = post(client, region, "client/register", json!({
            "clientName":"Kicooper","clientType":"public",
            "scopes":["codewhisperer:completions","codewhisperer:analysis","codewhisperer:conversations"]
        })).await?;
        let registration = Registration {
            region: region.to_owned(),
            id: text(&data, "clientId")?.to_owned(),
            secret: text(&data, "clientSecret")?.to_owned(),
        };
        let mut body = registration.credentials();
        body["startUrl"] = json!(start.as_str());
        let reply = post(client, region, "device_authorization", body).await?;
        Self::challenge(registration, &reply)
    }

    fn challenge(registration: Registration, reply: &Value) -> Checked<Self> {
        let code = text(reply, "userCode")?;
        if code.len() > 128
            || !code
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        // AWS uses both a regional device endpoint and a directory portal
        // with a fragment route. Never launch a server-provided complete URL.
        let regional = format!("https://device.sso.{}.amazonaws.com/", registration.region);
        let mut verification = Url::parse(text(reply, "verificationUri")?).map_err(|_| INVALID)?;
        if verification.as_str() == regional {
            verification
                .query_pairs_mut()
                .append_pair("user_code", code);
        } else {
            let alias = verification
                .domain()
                .and_then(|h| h.strip_suffix(".awsapps.com"))
                .ok_or(INVALID)?;
            if !(1..=63).contains(&alias.len())
                || !alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || verification.as_str() != format!("https://{alias}.awsapps.com/start/#/device")
            {
                return Err(INVALID);
            }
            verification.set_fragment(Some(&format!("/device?user_code={code}")));
        }
        let ttl = reply["expiresIn"]
            .as_u64()
            .filter(|s| (1..=3600).contains(s))
            .ok_or(INVALID)?;
        let interval = Duration::from_secs(reply["interval"].as_u64().unwrap_or(5).clamp(1, 3600));
        let now = Instant::now();
        Ok(Self {
            registration,
            code: code.to_owned(),
            verification,
            device_code: text(reply, "deviceCode")?.to_owned(),
            deadline: now + Duration::from_secs(ttl),
            next: now + interval,
            interval,
        })
    }

    pub(super) async fn poll(&mut self, client: &Client) -> Checked<Option<Value>> {
        if Instant::now() >= self.deadline {
            return Err(EXPIRED);
        }
        if Instant::now() < self.next {
            return Ok(None);
        }
        let mut body = self.registration.credentials();
        body["grantType"] = json!(DEVICE_GRANT);
        body["deviceCode"] = json!(self.device_code);
        let response = send(client, &self.registration.region, "token", body).await?;
        self.poll_response(response).await
    }

    async fn poll_response(&mut self, response: Response) -> Checked<Option<Value>> {
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            // Only device polling can resume without replaying a one-shot request.
            return self.defer(true, retry_after(response.headers(), Utc::now()));
        }
        self.accept(reply(response, "token", true).await?)
    }

    fn accept(&mut self, data: Value) -> Checked<Option<Value>> {
        if Instant::now() >= self.deadline {
            return Err(EXPIRED);
        }
        match data["error"].as_str() {
            Some("authorization_pending") => self.defer(false, Duration::ZERO),
            Some("slow_down") => self.defer(true, Duration::ZERO),
            Some(_) => Err(RELOGIN),
            None => Ok(Some(data)),
        }
    }

    fn defer(&mut self, slow_down: bool, retry_after: Duration) -> Checked<Option<Value>> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(EXPIRED);
        }
        if slow_down {
            self.interval += Duration::from_secs(5);
        }
        let wait = self.interval.max(retry_after).min(self.deadline - now);
        self.next = now + wait;
        Ok(None)
    }

    pub(super) fn authorize(self, response: &Value) -> Checked<(Grant, Access)> {
        let grant = Grant {
            registration: self.registration,
            refresh: text(response, "refreshToken")
                .map_err(|_| "AWS 未返回可续期的授权，请检查组织登录策略")?
                .to_owned(),
        };
        Ok((grant, Access::parse(response)?))
    }
}

#[cfg(test)]
pub(super) fn fixture() -> (Grant, Access) {
    let grant = Grant {
        registration: Registration {
            region: "us-east-1".into(),
            id: "test-id".into(),
            secret: "test-secret".into(),
        },
        refresh: "test-refresh".into(),
    };
    (
        grant,
        Access::parse(&json!({"accessToken":"test-access-only","expiresIn":3600})).unwrap(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGIONAL: &str = "https://device.sso.us-east-1.amazonaws.com/";
    const DIRECTORY: &str = "https://my-team.awsapps.com/start/#/device";

    fn challenge(url: &str, code: &str) -> Checked<Device> {
        Device::challenge(
            fixture().0.registration,
            &json!({
                "deviceCode":"private", "userCode":code, "verificationUri":url,
                "verificationUriComplete":"https://other.example.org", "expiresIn":600,"interval":3
            }),
        )
    }

    #[test]
    fn accepts_organization_urls_but_never_uses_them_as_service_hosts() {
        let url = portal("https://org.awsapps.com/#/").unwrap();
        assert_eq!(url.as_str(), "https://org.awsapps.com/start");
        assert_eq!(
            portal("https://example.org/start").unwrap().path(),
            "/start"
        );
        for url in [
            "http://org.awsapps.com/start",
            "file:///secret",
            "https://localhost",
            "https://user:secret@example.com",
            "https://example.com:123/start",
            "https://example.com/start?x",
            "https://view.awsapps.com/start",
        ] {
            assert!(portal(url).is_err());
        }
        for region in ["us-east-1", "eu-central-1", "ap-southeast-2"] {
            assert!(valid_region(region));
        }
        for region in [
            "us.invalid",
            "us-east-1/x",
            "us-east-1@evil",
            "us-east-1.evil",
            "us-east-0",
            "cn-north-1",
        ] {
            assert!(!valid_region(region));
        }
    }

    #[test]
    fn opens_only_aws_device_pages_with_the_challenge_code() {
        for url in [REGIONAL, DIRECTORY] {
            let device = challenge(url, "ABCD-EFGH").unwrap();
            assert_eq!(
                device.verification.as_str(),
                format!("{url}?user_code=ABCD-EFGH")
            );
        }
        assert!(challenge(DIRECTORY, &"A".repeat(65)).is_ok());
        for uri in [
            "https://device.sso.eu-west-1.amazonaws.com/",
            "http://device.sso.us-east-1.amazonaws.com/",
            "https://device.sso.us-east-1.amazonaws.com.evil.org/",
            "https://org.awsapps.com/start/#/device?user_code=OTHER",
            "https://example.com@org.awsapps.com/start/#/device",
            "https://org.awsapps.com.invalid/start/#/device",
            "https://org.awsapps.com/other",
            "file:///secret",
        ] {
            assert!(challenge(uri, "ABCD-EFGH").is_err());
        }
        for code in ["bad&other", "a#b", "abc?", "\n", ""] {
            assert!(challenge(REGIONAL, code).is_err());
        }
    }

    #[tokio::test]
    async fn throttles_polls_and_rejects_expired_challenges() {
        let mut device = challenge(REGIONAL, "ABCD-EFGH").unwrap();
        assert!(
            device
                .accept(json!({"error":"authorization_pending"}))
                .unwrap()
                .is_none()
        );
        assert_eq!(device.interval, Duration::from_secs(3));
        device.accept(json!({"error":"slow_down"})).unwrap();
        device.accept(json!({"error":"slow_down"})).unwrap();
        assert_eq!(device.interval, Duration::from_secs(13));
        assert!(device.poll(&Client::new()).await.unwrap().is_none());
        device.deadline = Instant::now();
        assert_eq!(device.accept(json!({"accessToken":"secret"})), Err(EXPIRED));
    }

    #[test]
    fn retry_hints_accept_http_dates_seconds_and_aws_milliseconds() {
        let now = "2026-12-30T10:00:00Z".parse().unwrap();
        let mut headers = header::HeaderMap::new();
        for invalid in [
            "-1",
            "+1",
            "NaN",
            "1.5",
            "18446744073709551616",
            "Wed, 30 Dec 2026 09:59:59 GMT",
            "Wed, 31 Feb 2027 10:00:00 GMT",
        ] {
            headers.insert(header::RETRY_AFTER, invalid.parse().unwrap());
            assert_eq!(retry_after(&headers, now), Duration::ZERO);
        }
        headers.insert(
            header::RETRY_AFTER,
            "Wed, 30 Dec 2026 10:00:45 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after(&headers, now), Duration::from_secs(45));
        headers.insert("x-amz-retry-after", "12500".parse().unwrap());
        assert_eq!(retry_after(&headers, now), Duration::from_secs(45));
        headers.insert(header::RETRY_AFTER, "10".parse().unwrap());
        assert_eq!(retry_after(&headers, now), Duration::from_millis(12500));
    }

    #[tokio::test]
    async fn throttling_keeps_the_device_challenge_available_for_approval() {
        let mut device = challenge(REGIONAL, "ABCD-EFGH").unwrap();
        let limited = axum::http::Response::builder()
            .status(429)
            .body("")
            .unwrap();
        assert_eq!(device.poll_response(limited.into()).await, Ok(None));
        let data =
            json!({"accessToken":"test-access","refreshToken":"test-refresh","expiresIn":3600});
        let approved = axum::http::Response::new(data.to_string());
        let result = device
            .poll_response(approved.into())
            .await
            .unwrap()
            .unwrap();
        let (grant, token) = device.authorize(&result).unwrap();
        assert!(grant.valid() && token.usable());
    }

    #[tokio::test]
    async fn only_device_polls_resume_after_http_throttling_within_the_original_deadline() {
        let throttled = |delay: &str| {
            Response::from(
                axum::http::Response::builder()
                    .status(429)
                    .header(header::RETRY_AFTER, delay)
                    .body("private, non-JSON error")
                    .unwrap(),
            )
        };
        for path in ["client/register", "device_authorization", "token"] {
            assert_eq!(reply(throttled("20"), path, false).await, Err(THROTTLED));
        }
        let mut device = challenge(REGIONAL, "ABCD-EFGH").unwrap();
        let deadline = device.deadline;
        let before = Instant::now();
        assert_eq!(device.poll_response(throttled("20")).await, Ok(None));
        assert!(device.next >= before + Duration::from_secs(20));
        assert_eq!(device.interval, Duration::from_secs(8));
        assert_eq!(device.poll(&Client::new()).await, Ok(None));
        let before = Instant::now();
        assert_eq!(device.poll_response(throttled("invalid")).await, Ok(None));
        assert!(device.next >= before + Duration::from_secs(13));
        assert_eq!(device.interval, Duration::from_secs(13));
        assert_eq!(
            device
                .poll_response(throttled("18446744073709551615"))
                .await,
            Ok(None)
        );
        assert_eq!(device.deadline, deadline);
        assert_eq!(device.next, deadline);
        device.deadline = Instant::now();
        assert_eq!(device.poll_response(throttled("0")).await, Err(EXPIRED));
    }

    #[test]
    fn refresh_requires_a_fresh_token_and_uses_rotated_grants() {
        let mut grant = fixture().0;
        let mut data = json!({"accessToken":"new","expiresIn":3600});
        assert!(!grant.rotate(&data).unwrap().1);
        assert_eq!(grant.refresh, "test-refresh");
        data["refreshToken"] = json!("rotated");
        assert!(grant.rotate(&data).unwrap().1);
        assert_eq!(grant.refresh, "rotated");
        data["refreshToken"] = json!("lost");
        data["expiresIn"] = json!(180);
        assert!(grant.rotate(&data).is_err());
        assert_eq!(grant.refresh, "rotated");
        assert!(
            challenge(REGIONAL, "ABCD-EFGH")
                .unwrap()
                .authorize(&json!({"accessToken":"without-refresh","expiresIn":3600}))
                .is_err()
        );
    }
}
