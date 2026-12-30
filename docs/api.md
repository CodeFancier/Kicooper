# Local API guide

[Endpoint list and authentication](../README.md#local-api) · [Client setup](../README.md#connect-a-client) · [Usage counters](#usage-counters)

## Try a request

Start the proxy and copy the key from the dashboard. Use the address shown there if you changed the port. Listing models and reading the discovery endpoints do not consume credits. Sending a prompt can.

### PowerShell

Run the first line and paste the key when prompted. The last line lists models.

```powershell
$secret = Read-Host "Kicooper key" -AsSecureString
$key = [System.Net.NetworkCredential]::new("", $secret).Password
$headers = @{ Authorization = "Bearer $key" }
Invoke-RestMethod -Uri "http://127.0.0.1:8337/v1/models" -Headers $headers
```

To send a question in the same PowerShell session, run the following.

```powershell
$body = @{ model = "kiro-default"; input = "What is a solar eclipse?" } | ConvertTo-Json
Invoke-RestMethod -Uri "http://127.0.0.1:8337/v1/responses" -Method Post -Headers $headers -ContentType "application/json" -Body $body
```

### Bash or Zsh

Run the [model list example](../README.md#local-api) first to set `KICOOPER_API_KEY` in this shell. You can also copy a command for your current port and model from **快速接入 → Responses** or **Messages**.

#### OpenAI Responses

```sh
curl -fsS http://127.0.0.1:8337/v1/responses \
  -H "Authorization: Bearer $KICOOPER_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"kiro-default","input":"What is a solar eclipse?","store":false}'
```

Read the answer from `output[0].content[0].text`. You can omit `store` or set it to `false`. Use `instructions` for system instructions and pass a string or a list of messages as `input`.

#### Anthropic Messages

```sh
curl -fsS http://127.0.0.1:8337/v1/messages \
  -H "x-api-key: $KICOOPER_API_KEY" \
  -H 'anthropic-version: 2023-06-01' \
  -H 'Content-Type: application/json' \
  -d '{"model":"kiro-default","max_tokens":256,"messages":[{"role":"user","content":"What is a solar eclipse?"}]}'
```

Read the answer from `content[0].text`. Supply a positive integer for `max_tokens`. Use `system` for optional instructions.

## Conversation history and streaming

For follow-ups, send the earlier messages along with the new question. Kicooper combines instructions and text history into one prompt with role labels. Each prompt opens a fresh CLI ACP session or IDE conversation.

- Use `user`, `assistant`, `system` or `developer` messages. End the exchange with a nonempty user message. Slash commands are unsupported.
- To stream, add `"stream": true` to the JSON body and use `curl -N`. Read `response.output_text.delta` for Responses or `content_block_delta` for Messages. See [APP mode limits](kiro-app.md#compatibility-and-limits) for how the IDE delivers replies.
- Clients may advertise optional tools with `tool_choice` set to `auto` or `none`. Kicooper does not pass tool schemas, sampling parameters or reasoning settings to Kiro. If the history contains tool calls or results, start a new text conversation.
- Keep the JSON request within 1 MiB.

## Choosing a model

Use `kiro-default` to follow the active backend. With a CLI or Kicooper login, you can also send an ID from `GET /v1/models`. Check **用量查询** to see which model handled a request.

### Claude Code and CC Switch

During a CLI import, leave **在 Claude Code 中选择** selected to enable gateway discovery. Run `/model` in Claude Code and choose a model marked **From gateway**, or start with `claude --model <Kiro ID>`. Choosing a model during import sets only the initial selection. If an older import pinned the Haiku, Sonnet, Opus and Fable aliases, [import the provider again](../README.md#connect-a-client).

For model discovery with the `anthropic-version` header, Kicooper prefixes IDs that lack `claude` with `claude-kicooper-` and preserves the original display name. Messages resolves these IDs back to the advertised Kiro models. Built-in Claude names match by family and version, allowing dots, hyphens and date suffixes. If there is no unique match, Kicooper uses the CLI default.

CC Switch receives the temporary key through the registered `ccswitch://` handler. Version 4.0.10 or later can download the Kicooper icon from GitHub. If the download fails, the provider displays **K**.

## Usage counters

`GET /v1/usage` returns a `total` object and an `endpoints` map keyed by `/v1/messages` and `/v1/responses`. The two per-API routes each return a single counter object.

```json
{
  "requests": 4,
  "model_requests": { "auto": 3, "claude-sonnet-4.5": 1 },
  "active": 1,
  "completed": 2,
  "failed": 1,
  "cancelled": 0,
  "reported": 2,
  "credits": 0.75
}
```

| Field | What it counts |
| --- | --- |
| `requests` | JSON and streaming generation requests that passed initial validation. Local authentication failures, local concurrency rejections, model listings and usage queries are excluded. |
| `active`, `completed`, `failed`, `cancelled` | Requests in each state. Their sum equals `requests`. |
| `model_requests` | Requests per resolved model ID. A request stays under `kiro-default` until Kiro reports a selection. |
| `reported` | Requests for which the CLI reported credits. |
| `credits` | Sum of those reports, or `null` if none were available. |

Counters reset each time the proxy starts. The dashboard shows the 30 most recent requests across both APIs, while totals include the whole session. For plan balances, see [account credits](accounts.md#compare-credits-and-local-requests).

Kiro reports credits rather than exact token counts. The Responses `usage` field is `null`. The Messages token fields contain zeros for compatibility.

## Diagnosing a failed request

- **400** — Check the model ID, text history, request fields and required headers. For APP mode, also check the prompt size and IDE context references.
- **401** — Check the [current key](../README.md#faq). Requests with an `Origin` or `Sec-Fetch-Site` header are rejected even with a valid key.
- **429** — If all local workers are busy, wait for an active request to finish. CLI and Kicooper sign-ins support two requests at a time. APP mode handles one. If Kiro reports a rate limit, back off before sending another request. These upstream failures count toward `failed` and appear as **上游限流** in the log.

Once a stream starts, check its final event even when the HTTP status is 200. For an upstream rate limit, Messages sends an `error` event with `error.type` set to `rate_limit_error`. Responses sends `response.failed` with `response.error.code` set to `rate_limit_exceeded`. Any text received so far is incomplete. Kicooper never resends the prompt automatically.

Open **运行日志** to see the protocol, model, outcome and duration. Kicooper keeps the latest 200 events in memory across proxy restarts and clears them when you quit. Only the desktop app can read these logs. They exclude API keys, account details, prompts, replies and raw CLI output.
