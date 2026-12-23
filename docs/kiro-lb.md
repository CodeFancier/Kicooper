# Kiro LB backend review

- Source [minpeter/kiro-lb](https://github.com/minpeter/kiro-lb) on `main`
- Reviewed through `1903da0c180b1a81a73b57af71fa998e98313eaa`
- Kicooper branch `sync/kiro-lb-rust`

The scheduled Codex task compares new upstream commits with the revision above. It evaluates behavior that fits Kicooper's local Kiro CLI and ACP sessions. Kiro LB uses AGPL-3.0 and Kicooper uses Apache-2.0. Implement changes independently and keep upstream code, scripts and workflows out of this branch.

For each applicable update, add a regression test and run `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked`. Advance the revision with the tested change. Leave the revision in place if work is blocked or incomplete. Review and merge into `main` separately.

## 2026-12-23 · ACP completion checks

The [three commits since the initial review](https://github.com/minpeter/kiro-lb/compare/7fd18aaf8b9cb6f68405f765b2078f6f1437094c...1903da0c180b1a81a73b57af71fa998e98313eaa) include the v0.2.19 dashboard release and tool validation changes in [#142](https://github.com/minpeter/kiro-lb/pull/142) and [#144](https://github.com/minpeter/kiro-lb/pull/144). Kicooper uses ACP and never forwards client tool schemas. The schema compiler and AWS event parser do not apply here.

Kicooper now checks tool metadata in each ACP completion before accepting a successful turn. Missing, null and empty lists remain valid. Each entry in `promptTurnSummaries` must be an object. A malformed list or entry fails the request immediately, even if a later update reports success. A nonempty `usedTools` list still triggers the existing tool denial. Tests cover JSON and SSE failures for both APIs and check that rejected metadata stays out of responses, logs and credit totals.

## Initial review

Kiro LB [v0.2.17](https://github.com/minpeter/kiro-lb/releases/tag/v0.2.17) introduced [API discovery](https://github.com/minpeter/kiro-lb/commit/e1155ab988a16e04090039ceda63408783f2bee1). Kicooper serves its own route descriptions at `/llms.txt` and `/.well-known/agent.json`. Both use the proxy's existing authentication and describe only the local text API. The subsequent upstream formatting, release and dashboard changes required no backend changes here.
