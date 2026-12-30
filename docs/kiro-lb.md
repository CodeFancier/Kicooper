# Kiro LB backend review

- Source [minpeter/kiro-lb](https://github.com/minpeter/kiro-lb) on `main`
- Reviewed through `15dcfa0dd7dacae5cdd6758894f115f7d44c2b78`
- Kicooper branch `sync/kiro-lb-rust`

The scheduled Codex task compares new upstream commits with the revision above. It evaluates behavior that fits Kicooper's local Kiro CLI and ACP sessions. Kiro LB uses AGPL-3.0 and Kicooper uses Apache-2.0. Implement changes independently and keep upstream code, scripts and workflows out of this branch.

For each applicable update, add a regression test and run `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked`. Advance the revision with the tested change. Leave the revision in place if work is blocked or incomplete. Review and merge into `main` separately.

## 2026-12-30 · Rate limits during sign-in and generation

The [two commits through v0.2.22](https://github.com/minpeter/kiro-lb/compare/598ce70ecd3568a90e842b5ca6964d58bbeb3f6c...15dcfa0dd7dacae5cdd6758894f115f7d44c2b78) include [#147](https://github.com/minpeter/kiro-lb/pull/147) and the release notes. Kicooper already limits each local CLI or browser proxy to two requests and the paired IDE to one. Its single source stays fixed until shutdown. Account routing, adjustable concurrency and per-account request budgets do not apply.

When AWS returns HTTP 429 during device approval polling, Kicooper keeps the challenge and increases the polling interval by five seconds, as it does for OAuth `slow_down`. For the next poll it also honors the longer valid delay from `Retry-After` (seconds or an HTTP date) and `x-amz-retry-after` (milliseconds). No wait extends the original deadline. Registration, token refresh and prompt submission remain single attempts.

An explicit numeric ACP error code 429 or a throttled browser token refresh now produces a safe rate-limit error. Kicooper returns HTTP 429 before streaming or a terminal failure event during a stream. Tests cover both APIs, account usage, malformed retry hints, expiry, recovery, redaction and single prompt submission.

## 2026-12-28 · Local streaming and JSON responses

The [five commits through v0.2.21](https://github.com/minpeter/kiro-lb/compare/1903da0c180b1a81a73b57af71fa998e98313eaa...598ce70ecd3568a90e842b5ca6964d58bbeb3f6c) include [#150](https://github.com/minpeter/kiro-lb/pull/150). Kicooper now requests `TCP_NODELAY` on each accepted loopback connection so small SSE writes can proceed while earlier packets await acknowledgement. A socket that rejects the option keeps its default behavior.

For Messages and Responses, JSON requests now accumulate text and build only the final reply. Previously they also built and discarded SSE events for each chunk and at completion. Both paths share the size limit, completion checks and credit accounting. Tests check the socket option across connections, JSON byte lengths, SSE completion data and rejection of incomplete or late output.

Kicooper keeps request logs in memory and reports ACP credits. It has no dashboard database writes, local BPE vocabulary or embedded dashboard assets to optimize. The release, frontend and Clippy changes required no further adaptation.

## 2026-12-23 · ACP completion checks

The [three commits since the initial review](https://github.com/minpeter/kiro-lb/compare/7fd18aaf8b9cb6f68405f765b2078f6f1437094c...1903da0c180b1a81a73b57af71fa998e98313eaa) include the v0.2.19 dashboard release and tool validation changes in [#142](https://github.com/minpeter/kiro-lb/pull/142) and [#144](https://github.com/minpeter/kiro-lb/pull/144). Kicooper uses ACP and never forwards client tool schemas. The schema compiler and AWS event parser do not apply here.

Kicooper now checks tool metadata in each ACP completion before accepting a successful turn. Missing, null and empty lists remain valid. Each entry in `promptTurnSummaries` must be an object. A malformed list or entry fails the request immediately, even if a later update reports success. A nonempty `usedTools` list still triggers the existing tool denial. Tests cover JSON and SSE failures for both APIs and check that rejected metadata stays out of responses, logs and credit totals.

## Initial review

Kiro LB [v0.2.17](https://github.com/minpeter/kiro-lb/releases/tag/v0.2.17) introduced [API discovery](https://github.com/minpeter/kiro-lb/commit/e1155ab988a16e04090039ceda63408783f2bee1). Kicooper serves its own route descriptions at `/llms.txt` and `/.well-known/agent.json`. Both use the proxy's existing authentication and describe only the local text API. The subsequent upstream formatting, release and dashboard changes required no backend changes here.
