//! Resolve the Kiro profiles granted to this IAM Identity Center sign-in.
//! The SSO region and the region serving a profile can be different.
use crate::{Checked, cli_identity::valid_profile_arn};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

const US: &str = "https://management.us-east-1.kiro.dev/";
const EU: &str = "https://management.eu-central-1.kiro.dev/";
const TARGET: &str = "AmazonCodeWhispererService.ListAvailableProfiles";
const PAGE_SIZE: usize = 10;
const MAX_PAGES: usize = 20;
const FAILED: &str = "无法获取 Kiro 配置列表，请检查网络和账户权限";
const EMPTY: &str = "未找到此账户可用的 Kiro 配置，请检查组织授权";
const THROTTLED: &str = "Kiro 配置查询过于频繁，请稍后重试";

// The serialized form belongs to private account storage. The UI receives
// only the display name and region, never the ARN or a pagination token.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Profile {
    pub(super) arn: String,
    pub(super) name: String,
}

impl Profile {
    pub(super) fn region(&self) -> &str {
        self.arn.split(':').nth(3).unwrap_or_default()
    }

    pub(super) fn valid(&self) -> bool {
        valid_profile_arn(&self.arn)
            && self.region().len() <= 63
            && !self.name.is_empty()
            && self.name.len() <= 256
            && self.name.trim() == self.name
            && self
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || " -_.@+&()[]/".contains(c))
    }
}

fn endpoints(region: &str) -> [&'static str; 2] {
    match region {
        "eu-central-1" | "eu-west-1" => [EU, US],
        _ => [US, EU],
    }
}

#[derive(Default)]
struct Listing {
    profiles: Vec<Profile>,
    cursors: HashSet<String>,
}

impl Listing {
    fn append(&mut self, page: &Value) -> Checked<Option<String>> {
        let entries = page["profiles"].as_array().ok_or(FAILED)?;
        if entries.len() > PAGE_SIZE {
            return Err(FAILED);
        }
        let mut profiles = Vec::with_capacity(entries.len());
        for entry in entries {
            let profile = Profile {
                arn: entry["arn"].as_str().ok_or(FAILED)?.to_owned(),
                name: entry["profileName"].as_str().ok_or(FAILED)?.to_owned(),
            };
            if !profile.valid() {
                return Err(FAILED);
            }
            profiles.push(profile);
        }
        let next = match &page["nextToken"] {
            Value::Null => None,
            Value::String(token) if token.is_empty() => None,
            Value::String(token)
                if token.len() <= 8192
                    && !token.contains(char::is_control)
                    && self.cursors.len() < MAX_PAGES - 1
                    && self.cursors.insert(token.clone()) =>
            {
                Some(token.clone())
            }
            _ => return Err(FAILED),
        };
        // Never publish the first entries of a malformed or replayed page.
        for profile in profiles {
            if !self.profiles.iter().any(|p| p.arn == profile.arn) {
                self.profiles.push(profile);
            }
        }
        Ok(next)
    }
}

// Use the browser module's no-redirect client. Both the URL and the target
// are constants. A server-supplied cursor is only ever a JSON body field.
async fn at_host(
    client: &Client,
    endpoint: &'static str,
    access: &str,
    listing: &mut Listing,
) -> Checked<()> {
    listing.cursors.clear();
    let mut body = json!({"maxResults":PAGE_SIZE});
    loop {
        let response = client
            .post(endpoint)
            .bearer_auth(access)
            .header("Content-Type", "application/x-amz-json-1.0")
            .header("X-Amz-Target", TARGET)
            .json(&body)
            .send()
            .await
            .map_err(|_| FAILED)?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(THROTTLED);
        }
        let page = super::read_json(response).await.map_err(|_| FAILED)?;
        if status != StatusCode::OK {
            let throttled = page["__type"]
                .as_str()
                .is_some_and(|s| s.rsplit('#').next() == Some("ThrottlingException"));
            return Err(if throttled { THROTTLED } else { FAILED });
        }
        let Some(next) = listing.append(&page)? else {
            return Ok(());
        };
        body["nextToken"] = Value::String(next);
    }
}

pub(super) async fn list(client: &Client, region: &str, access: &str) -> Checked<Vec<Profile>> {
    let mut listing = Listing::default();
    let mut failure = EMPTY;
    // List both deployments, primary first. A host may refuse an otherwise
    // valid sign-in. Retain only profiles actually returned by successful pages.
    for endpoint in endpoints(region) {
        match tokio::time::timeout(
            Duration::from_secs(12),
            at_host(client, endpoint, access, &mut listing),
        )
        .await
        {
            Ok(Ok(())) => (),
            Ok(Err(THROTTLED)) => failure = THROTTLED,
            _ if failure != THROTTLED => failure = FAILED,
            _ => (),
        }
    }
    if listing.profiles.is_empty() {
        Err(failure)
    } else {
        Ok(listing.profiles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARN: &str = "arn:aws:codewhisperer:eu-central-1:000000000000:profile/Example";

    #[test]
    fn identity_center_region_only_orders_two_fixed_hosts() {
        for region in ["eu-west-1", "eu-central-1"] {
            assert_eq!(endpoints(region), [EU, US]);
        }
        for region in ["us-east-1", "ap-south-1", "https://untrusted.invalid", ""] {
            assert_eq!(endpoints(region), [US, EU]);
        }
    }

    #[test]
    fn accepts_an_empty_first_page_and_deduplicates_profiles_by_full_arn() {
        let mut listing = Listing::default();
        let more = listing.append(&json!({"profiles": [], "nextToken": "cursor"}));
        assert_eq!(more, Ok(Some("cursor".into())));
        let one = json!({"arn":ARN, "profileName":"研发 (EU)", "ignored":"private"});
        let other = json!({"arn":ARN.replace("eu-central-1","us-east-1"), "profileName":"US"});
        assert_eq!(
            listing.append(&json!({"profiles":[one, one, other]})),
            Ok(None)
        );
        assert_eq!(listing.profiles.len(), 2);
        assert_eq!(listing.profiles[0].name, "研发 (EU)");
        assert_eq!(listing.profiles[0].region(), "eu-central-1");
        assert_eq!(listing.profiles[1].region(), "us-east-1");
    }

    #[test]
    fn rejects_invalid_or_masked_profile_ids_and_unsafe_labels() {
        for arn in [
            ARN.replace("codewhisperer", "iam"),
            ARN.replace("000000000000", "123"),
            ARN.replace("Example", "***"),
            ARN.replace("Example", "REDACTED"),
            ARN.replace("eu-central-1", "untrusted.invalid"),
        ] {
            assert!(
                !Profile {
                    arn,
                    name: "Team".into()
                }
                .valid()
            );
        }
        for name in [
            "",
            " ",
            "team\nother",
            "a\u{202e}b",
            "<script>",
            ARN,
            &"x".repeat(257),
        ] {
            let mut listing = Listing::default();
            let page = json!({"profiles":[{"arn":ARN,"profileName":"Valid"},{"arn":ARN,"profileName":name}]});
            assert_eq!(listing.append(&page), Err(FAILED));
            assert!(listing.profiles.is_empty());
        }
    }

    #[test]
    fn bounds_pagination_and_never_returns_remote_diagnostics() {
        let mut listing = Listing::default();
        let entry = json!({"arn":ARN, "profileName":"Team"});
        for page in [
            json!({"message":"private"}),
            json!({"profiles":[{}]}),
            json!({"profiles":vec![entry.clone(); PAGE_SIZE + 1]}),
            json!({"profiles":[], "nextToken":123}),
            json!({"profiles":[], "nextToken":"x".repeat(8193)}),
        ] {
            assert_eq!(listing.append(&page), Err(FAILED));
        }
        for i in 0..MAX_PAGES - 1 {
            let page = json!({"profiles":[], "nextToken":i.to_string()});
            assert!(listing.append(&page).is_ok());
            let replay = json!({"profiles":[entry],"nextToken":i.to_string()});
            assert_eq!(listing.append(&replay), Err(FAILED));
            assert!(listing.profiles.is_empty());
        }
        assert_eq!(
            listing.append(&json!({"profiles":[],"nextToken":"new"})),
            Err(FAILED)
        );
    }
}
