# Kiro accounts and usage

[Back to the dashboard](../README.md#dashboard-shortcuts)

## Which account is active?

Open **Kiro 账户** from the dashboard. You can check the saved entries even while the proxy is stopped.

- **Kicooper 登录** shows the Profile authorized through your browser. **已保存** means a login is stored locally. **代理使用中** means it is serving requests.
- **Kiro CLI** uses the login shown by `kiro-cli whoami`. Changing the IDE login leaves a running CLI proxy on its original account. If Kicooper detects a different CLI login, check the email before clicking **确认账户并启动**.
- **Kiro APP** shows the latest local record from the IDE. It can survive a sign-out or account change. Check the actual login in the paired Kiro window before approving a request.

Kicooper checks the default IDE profile at startup, when its window regains focus, when you open the account page and when you refresh it.

## Sign in from Kicooper (experimental)

1. Stop the proxy, open **Kiro 账户 → Kicooper 登录 → 在浏览器中登录** and enter the AWS access portal URL and IAM Identity Center region supplied by your organization. For example, use `https://example.awsapps.com/start` and `us-east-1`. Your SSO region can differ from your Kiro Profile region.
2. Select **继续到浏览器**. Check the AWS page, the account, the application name **Kicooper** and the device code against the code in Kicooper before approving. Reopen the tray panel if it hides. Never share the code. Kicooper does not ask for your password.
3. Return to Kicooper. If your account has multiple Kiro Profiles, select one. The saved label is the Profile name and region. A team Profile can be shared by multiple people.
4. Choose **使用此账户启动代理**. Check **模型** and **用量查询**, then try **单轮对话** if you want to spend credits on a test. Starting this mode is always explicit. The CLI auto-start preference still applies to the CLI account.
5. To change accounts or Profiles, stop the proxy and select **移除账户 → 确认移除** before signing in again. This removes the one local Kicooper login and leaves IDE, CLI and browser sessions unchanged. To revoke authorization remotely, use your organization's AWS access portal.

If AWS rate-limits a check for device approval, leave the login window open. Kicooper waits before checking again with the same code. The original expiry still applies. If the code expires, start a new sign-in.

Kicooper registers its own public client with [AWS IAM Identity Center OIDC](https://docs.aws.amazon.com/singlesignon/latest/OIDCAPIReference/API_StartDeviceAuthorization.html). It requests CodeWhisperer completions, analysis and conversations permissions. After approval it queries Kiro's US and EU management endpoints for authorized Profiles. Registration and refresh credentials and the chosen Profile are stored in macOS Keychain or Windows Credential Manager. If storage is unavailable, sign-in fails. Access tokens stay in memory and travel to the installed Kiro engine over its private process pipe. No AWS tokens are sent to the desktop WebView or local API.

This integration follows the [Kiro Crew client-authentication flow](https://github.com/kirodotdev/KiroCrew/blob/fd717ed28ca89b716e37bb6857700bb1d7c28c6b/docs/system-specs/modules/kas-auth.md#L284-L311). Your organization must permit the requested access. Support can vary by CLI version. Only install a trusted Kiro CLI in a standard location. Kicooper starts it with `--auth-method client` and requires its authorization callback before sending a prompt or displaying account usage. A missing callback fails the operation without falling back to a CLI login. Google, GitHub and Builder ID are outside this sign-in flow.

## Read the account labels

| Label | Meaning |
| --- | --- |
| **用量同步于** | When the IDE last saved its usage snapshot. This time can be older than your current login. |
| **本次运行 · 账户** | A temporary number distinguishes IDE accounts when no email is available. It resets when Kicooper quits. |
| **仅有本地用量记录** | The IDE saved usage data, but Kicooper could not reliably identify the account. Try syncing usage in Kiro and refreshing this page. |
| **与 CLI 使用相同 Profile** | The two records share a profile. Multiple people can use one profile, so this does not confirm a shared login. |

## Compare credits and local requests

The **Kiro CLI 账户用量** or **Kicooper 登录账户用量** section shows plan credits across clients, the remaining balance and the reset date when available. Bonus and add-on credits appear separately. Opening **用量查询** or clicking refresh queries `_kiro/account/getUsage` through Kiro CLI. This sends no prompt. When the proxy is stopped, only CLI account usage is available.

**本次代理启动以来** covers this proxy session. Choose all traffic, Responses or Messages to filter the totals and **模型请求量** chart. Use the copy button for the corresponding [usage query](api.md#usage-counters). Local requests may already count toward the plan balance, so avoid adding the two figures together.

If the CLI cannot report account credits, you can still see local statistics. In APP mode, this page shows local statistics only.

## What Kicooper reads

The IDE account check is local. The base folder is `%APPDATA%\Kiro` on Windows and `~/Library/Application Support/Kiro` on macOS.

- Under `User/globalStorage`, Kicooper reads `state.vscdb` for account and usage information and `profile.json` for the configured profile. Only the IDE database can supply the APP email.
- Some IDE versions, including Kiro 1.7.76, can save usage without account details. In this case Kicooper checks the last 512 KiB of each window's `exthost/kiro.kiroAgent/q-client.log` in the latest session under `logs`. It needs a successful usage response within five seconds of the snapshot and one unambiguous user ID across windows.
- To compare profiles, Kicooper matches the full profile ARN against the CLI record. For a usage-only snapshot, the corresponding IDE request must also agree with the configured profile.

The check needs no IDE credentials or network access. Kicooper does not persist the account record, include it in runtime logs or expose it through the local API. Raw IDE logs, user IDs, team names and profile ARNs stay out of the WebView.
