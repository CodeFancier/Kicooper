//! Model IDs on the wire and the corresponding Kiro ACP selections.
use crate::{cli_proxy::DEFAULT_MODEL, request::Protocol};
use std::borrow::Cow;

const GATEWAY_PREFIX: &str = "claude-kicooper-";

// Claude Code filters out gateway IDs without "claude". Keep the original
// display name and round-trip only IDs from the live CLI catalog.
pub fn discovery_id(id: &str) -> Cow<'_, str> {
    if id.contains("claude") {
        Cow::Borrowed(id)
    } else {
        Cow::Owned(format!("{GATEWAY_PREFIX}{id}"))
    }
}

// Claude Code can use built-in versioned names even with gateway discovery
// enabled. Kiro typically spells the same version with a dot and no date.
fn claude_name(id: &str) -> Option<(&str, &str)> {
    let id = id.strip_prefix("claude-").unwrap_or(id);
    let (family, version) = id.split_once('-').unwrap_or((id, ""));
    if !matches!(family, "sonnet" | "opus" | "haiku" | "fable") {
        return None;
    }
    if version.is_empty() || version == "latest" {
        return Some((family, ""));
    }
    let version = version
        .rsplit_once('-')
        .filter(|(_, date)| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        .map_or(version, |(v, _)| v);
    version
        .split(['-', '.'])
        .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .then_some((family, version))
}

pub fn resolve<'a>(models: &'a [String], protocol: Protocol, requested: &str) -> Option<&'a str> {
    let exact = |id: &str| models.iter().find(|m| *m == id).map(String::as_str);
    if let Some(id) = exact(requested) {
        return Some(id);
    }
    if protocol != Protocol::Messages {
        return None;
    }
    if let Some(id) = requested.strip_prefix(GATEWAY_PREFIX) {
        return exact(id);
    }
    if requested.len() > 256 {
        return None;
    }
    let lower = requested.to_ascii_lowercase();
    let name = lower.strip_suffix("[1m]").unwrap_or(&lower);
    if let Some(id) = exact(name) {
        return Some(id);
    }
    let (family, version) = claude_name(name)?;
    let mut matches = models.iter().filter(|id| {
        claude_name(id).is_some_and(|(f, v)| {
            f == family && (version.is_empty() || version.split(['-', '.']).eq(v.split(['-', '.'])))
        })
    });
    // Only resolve an unambiguous match. Otherwise use the CLI default.
    if let Some(id) = matches.next()
        && matches.next().is_none()
    {
        return Some(id);
    }
    Some(DEFAULT_MODEL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_names_resolve_only_to_advertised_models_or_the_default() {
        let models = [
            "kiro-default",
            "claude-sonnet-4.5",
            "claude-sonnet-4.6",
            "claude-haiku-4.5",
            "other",
        ]
        .map(str::to_owned);
        for (name, id) in [
            ("claude-sonnet-4-5-20250929", "claude-sonnet-4.5"),
            ("claude-sonnet-4-6[1m]", "claude-sonnet-4.6"),
            ("haiku", "claude-haiku-4.5"),
            ("sonnet", DEFAULT_MODEL),
            ("claude-opus-5-5", DEFAULT_MODEL),
            ("other", "other"),
        ] {
            assert_eq!(resolve(&models, Protocol::Messages, name), Some(id));
        }
        assert_eq!(resolve(&models, Protocol::Messages, "claude-missing"), None);
        assert_eq!(
            resolve(&models, Protocol::Responses, "claude-opus-5-5"),
            None
        );
    }
}
