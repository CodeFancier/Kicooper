//! Match a Kiro IDE usage sync to a user ID. The SDK redacts email before
//! logging, so no log entry is a source of account email.
use chrono::{Local, NaiveDateTime};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

// A response and the subsequent extension-state write are separate events.
const SYNC_SKEW_MS: u64 = 5_000;
const TAIL_BYTES: u64 = 512 * 1024;
const MAX_WINDOWS: usize = 12;

struct Response {
    at: i64,
    user: Option<String>,
    profile_arn: Option<String>,
}

fn response(line: &str) -> Option<Response> {
    if !line.contains("GetUsageLimits") {
        return None;
    }
    // The prefix is local wall time, not UTC. Reject ambiguous DST times.
    let (stamp, rest) = line.split_at_checked(23)?;
    let at = NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.3f")
        .ok()?
        .and_local_timezone(Local)
        .single()?
        .timestamp_millis();
    let rest = rest.trim_start();
    let body = match rest.strip_prefix('[') {
        Some(level) => level.split_once(']')?.1.trim_start(),
        None => rest,
    };
    let entry: Value = serde_json::from_str(body).ok()?;
    if !matches!(
        entry["commandName"].as_str()?,
        "GetUsageLimitsCommand" | "GetUsageLimits"
    ) || entry["input"]["origin"] != "AI_EDITOR"
        || entry
            .get("clientName")
            .is_some_and(|s| s != "CodeWhispererRuntimeClient")
    {
        return None;
    }
    // Request-only events don't identify the account.
    let status = entry["metadata"]
        .get("httpStatusCode")
        .or_else(|| entry["output"]["$metadata"].get("httpStatusCode"))
        .or_else(|| entry["error"]["$metadata"].get("httpStatusCode"))?;
    // Keep failed responses in the timeline so they can invalidate an older ID.
    let user = entry["output"]["userInfo"]["userId"].as_str().filter(|s| {
        status == 200
            && (1..=256).contains(&s.len())
            && crate::cli_identity::unmasked_id(s)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
    });
    Some(Response {
        at,
        user: user.map(str::to_owned),
        profile_arn: entry["input"]["profileArn"]
            .as_str()
            .filter(|arn| crate::cli_identity::valid_profile_arn(arn))
            .map(str::to_owned),
    })
}

fn latest_session(logs: &Path) -> Option<PathBuf> {
    if !logs.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let mut newest = None;
    for (index, entry) in fs::read_dir(logs).ok()?.enumerate() {
        if index >= 128 {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        if name.len() == 15
            && NaiveDateTime::parse_from_str(&name.to_string_lossy(), "%Y%m%dT%H%M%S").is_ok()
            && entry.file_type().ok()?.is_dir()
        {
            newest = newest.max(Some(name));
        }
    }
    Some(logs.join(newest?))
}

fn read_window(window: &Path, responses: &mut Vec<Response>) -> Option<()> {
    let host = window.join("exthost");
    let extension = host.join("kiro.kiroAgent");
    let path = extension.join("q-client.log");
    for dir in [&host, &extension] {
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Some(());
        }
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Some(());
    }
    let mut file = fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    // A truncated first line might start in the middle of a message.
    let mut offset = if start == 0 {
        0
    } else {
        bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |i| i + 1)
    };
    // JSON may span multiple lines. Delimit records by their log headers,
    // never by a timestamp inside the response (such as a billing reset).
    let mut begin = offset;
    for line in bytes[offset..].split_inclusive(|b| *b == b'\n') {
        if line.get(4) == Some(&b'-') && line.get(10) == Some(&b' ') {
            responses.extend(
                std::str::from_utf8(&bytes[begin..offset])
                    .ok()
                    .and_then(response),
            );
            begin = offset;
        }
        offset += line.len();
    }
    responses.extend(std::str::from_utf8(&bytes[begin..]).ok().and_then(response));
    Some(())
}

pub(super) struct Usage {
    pub user: String,
    pub profile_arn: Option<String>,
}

pub(super) fn matched(logs: &Path, synced_ms: i64) -> Option<Usage> {
    let mut responses = Vec::new();
    let mut windows = 0;
    for (index, entry) in fs::read_dir(latest_session(logs)?).ok()?.enumerate() {
        if index >= 128 {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .strip_prefix("window")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            && entry.file_type().ok()?.is_dir()
        {
            windows += 1;
            if windows > MAX_WINDOWS {
                return None;
            }
            read_window(&entry.path(), &mut responses)?;
        }
    }

    // Only the newest sync can identify this record. Fail closed if windows
    // disagree, a newer lookup failed or the local snapshot is out of date.
    let latest = responses.iter().max_by_key(|r| r.at)?;
    if latest.at.abs_diff(synced_ms) > SYNC_SKEW_MS {
        return None;
    }
    let user = latest.user.as_ref()?;
    let mut profile_arn = latest.profile_arn.as_ref();
    for response in responses
        .iter()
        .filter(|r| r.at.abs_diff(synced_ms) <= SYNC_SKEW_MS)
    {
        if response.user.as_ref() != Some(user) {
            return None;
        }
        // A user can switch profiles without switching accounts.
        if response.profile_arn.as_ref() != profile_arn {
            profile_arn = None;
        }
    }
    Some(Usage {
        user: user.clone(),
        profile_arn: profile_arn.cloned(),
    })
}
