# Pair Kicooper with Kiro IDE

[Back to setup](../README.md#choose-how-to-connect-to-kiro)

Use this experimental mode when you want to work through a signed-in Kiro IDE without installing the CLI. Stay at the computer to review each prompt. For unattended use, choose Kiro CLI.

## Prepare a safe window

**Kiro retains its normal permissions.** The extension discards replies that contain tool activity, but it cannot prevent or reverse actions the IDE has already taken.

1. Use only local clients you trust. In Kiro, check the active account and model. Turn off auto-approval, MCP and hooks.
2. Open a dedicated local Kiro window. Close all files, including inactive tabs. Leave the window without a folder, or open one empty folder. Remote windows and multi-folder workspaces are unsupported.
3. In Kicooper, stop any running proxy. Click the account below the status, then **Kiro APP → 使用 APP 启动代理**.

## Install the extension once

Click **保存 Kiro 扩展**. Kicooper saves a file named `Kicooper-Bridge-*.vsix` in Downloads. In Kiro, open the Extensions menu, choose **Install from VSIX…** and select the file you just saved. Only pair with an extension you installed yourself.

## Start a session

1. In the dedicated Kiro window, run **Kicooper: 连接本机代理** from the command palette. Read the warning, select **开始配对**, then **复制配对码**.
2. Within two minutes, paste the single-use code into **APP 配对码** in Kicooper and click **配对并启动**. Keep the code private and the Kiro window open.
3. [Connect your client](../README.md#connect-a-client). When a request arrives, read the entire prompt in Kiro. Click **允许本次请求** only if you recognize and trust it. Cancel if you cannot see the full text. Reject all tool requests.

An approved request opens a new Kiro conversation and can use IDE credits. You receive the final text after Kiro finishes.

## Disconnect or recover

Stop the proxy in Kicooper or run **Kicooper: 断开连接** in Kiro. This discards any pending reply. After a disconnect or timeout, check the IDE and manually stop any turn still running. To reconnect, [start a new session](#start-a-session).

| What happened | What to do |
| --- | --- |
| Pairing is disabled | Sign in to Kiro, sync usage in the IDE and refresh [**Kiro 账户**](accounts.md#which-account-is-active). Kicooper needs an identifiable local record. |
| The pairing code disappeared | The field clears when the window loses focus. Paste the code and submit it before switching windows. |
| The connection closed after an account change | Confirm the active account in Kiro. Kicooper checks the record before forwarding a prompt, after approval and before returning the reply. A changed or unreadable record closes the connection. |
| Kicooper started the CLI after a restart | Turn off CLI auto-start in **偏好设置**. A failed APP request never falls back to the CLI. |

## Compatibility and limits

- Kiro APP advertises only `kiro-default`. It accepts one plain-text request at a time, up to 64 KiB including history and instructions. IDE context references such as `#[[...]]` are unsupported.
- The extension allows 270 seconds for approval and completion. With SSE, the whole reply arrives in one text event.
- The extension relies on the [Kiro session commands](https://github.com/kirodotdev/Kiro/issues/12806) `kiroAgent.sessions.create` and `kiroAgent.sessions.sendPrompt` and the IDE's v2 transcript format. It checks only the new session's `~/.kiro/sessions/<workspace>/sess_<id>/messages.jsonl`. Missing or incompatible records, multiple turns and transcripts over 4 MiB cause the request to fail.
- The pairing connection stays on loopback. Kiro handles its own credentials and the network request.
