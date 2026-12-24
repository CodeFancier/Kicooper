# Kiro accounts and usage

[Back to the dashboard](../README.md#dashboard-shortcuts)

## Which account is active?

Open **Kiro 账户** from the dashboard. You can compare both entries even while the proxy is stopped.

- **Kiro CLI** uses the login shown by `kiro-cli whoami`. Changing the IDE login leaves a running CLI proxy on its original account. If Kicooper detects a different CLI login, check the email before clicking **确认账户并启动**.
- **Kiro APP** shows the latest local record from the IDE. It can survive a sign-out or account change. Check the actual login in the paired Kiro window before approving a request.

Kicooper checks the default IDE profile at startup, when its window regains focus, when you open the account page and when you refresh it.

## Read the account labels

| Label | Meaning |
| --- | --- |
| **用量同步于** | When the IDE last saved its usage snapshot. This time can be older than your current login. |
| **本次运行 · 账户** | A temporary number distinguishes IDE accounts when no email is available. It resets when Kicooper quits. |
| **仅有本地用量记录** | The IDE saved usage data, but Kicooper could not reliably identify the account. Try syncing usage in Kiro and refreshing this page. |
| **与 CLI 使用相同 Profile** | The two records share a profile. Multiple people can use one profile, so this does not confirm a shared login. |

## Compare credits and local requests

**Kiro CLI 账户用量** shows plan credits across clients, the remaining balance and the reset date when available. Bonus and add-on credits appear separately. Opening **用量查询** or clicking refresh queries `_kiro/account/getUsage` through Kiro CLI. This works with the proxy stopped and sends no prompt.

**本次代理启动以来** covers this proxy session. Choose all traffic, Responses or Messages to filter the totals and **模型请求量** chart. Use the copy button for the corresponding [usage query](api.md#usage-counters). Local requests may already count toward the plan balance, so avoid adding the two figures together.

If the CLI cannot report account credits, you can still see local statistics. In APP mode, this page shows local statistics only.

## What Kicooper reads

The IDE account check is local. The base folder is `%APPDATA%\Kiro` on Windows and `~/Library/Application Support/Kiro` on macOS.

- Under `User/globalStorage`, Kicooper reads `state.vscdb` for account and usage information and `profile.json` for the configured profile. Only the IDE database can supply the APP email.
- Some IDE versions, including Kiro 1.7.76, can save usage without account details. In this case Kicooper checks the last 512 KiB of each window's `exthost/kiro.kiroAgent/q-client.log` in the latest session under `logs`. It needs a successful usage response within five seconds of the snapshot and one unambiguous user ID across windows.
- To compare profiles, Kicooper matches the full profile ARN against the CLI record. For a usage-only snapshot, the corresponding IDE request must also agree with the configured profile.

The check needs no IDE credentials or network access. Kicooper does not persist the account record, include it in runtime logs or expose it through the local API. Raw IDE logs, user IDs, team names and profile ARNs stay out of the WebView.
