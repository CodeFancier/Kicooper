import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { createServer } from "vite";

let browser, server, origin;
before(async () => {
  server = await createServer({
    server: { host: "127.0.0.1", port: 0, hmr: false },
    logLevel: "error",
  });
  await server.listen();
  origin = server.resolvedUrls.local[0];
  browser = await chromium.launch({ channel: "chrome", executablePath: process.env.CHROME_BIN, headless: true });
});
after(async () => {
  await browser?.close();
  await server?.close();
});

async function preview(t, path = "", heading = "本机代理已就绪") {
  const page = await browser.newPage({
    viewport: { width: 680, height: 646 },
    reducedMotion: "reduce",
    permissions: ["clipboard-read", "clipboard-write"],
  });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.goto(origin + path);
  await page.getByRole("heading", { name: heading }).waitFor();
  return page;
}

async function capture(page, name) {
  const dir = process.env.KICOOPER_SCREENSHOTS;
  if (dir) await page.screenshot({ path: join(dir, name + ".png") });
}

async function openQuickConnect(page) {
  await page.getByRole("button", { name: /^快速接入/ }).click();
  await page.getByRole("heading", { name: "快速接入" }).waitFor();
}

test("the tray dashboard fits without scrolling and groups connection options", async t => {
  const page = await preview(t);
  assert.equal(await page.getByRole("button", { name: "退出 Kicooper" }).count(), 0);
  for (const size of [{ width: 320, height: 480 }, { width: 440, height: 600 }]) {
    await page.setViewportSize(size);
    assert.ok(await page.locator(".kp-body").evaluate(el =>
      el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight));
  }
  assert.equal(await page.getByRole("button", { name: /^(Responses|Messages)$/ }).count(), 0);
  await openQuickConnect(page);
  assert.ok(await page.getByRole("button", { name: "CC Switch", exact: true, pressed: true }).isVisible());
  await page.keyboard.press("Escape");
  await page.getByRole("heading", { name: "本机代理已就绪" }).waitFor();
});

test("desktop window controls distinguish quitting from hiding the window", async t => {
  const page = await browser.newPage({ viewport: { width: 320, height: 480 }, hasTouch: true, reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.addInitScript(() => {
    window.isTauri = true;
    window.windowCommands = [];
    window.__TAURI_INTERNALS__ = {
      async invoke(command) {
        if (command === "proxy_action") return { state: "ready", revision: "stopped", service: null };
        if (command === "proxy_app_identity") return { state: "missing", email: null, profile_name: null };
        window.windowCommands.push(command);
      },
    };
  });
  await page.goto(origin);
  await page.getByRole("heading", { name: "本机代理未启动" }).waitFor();
  const header = page.locator("header");
  assert.ok(await header.evaluate(el => el.scrollWidth <= el.clientWidth));
  await header.getByRole("button", { name: "收起窗口" }).click();
  await page.keyboard.press("Escape");
  assert.deepEqual(await page.evaluate(() => window.windowCommands), ["hide_proxy", "hide_proxy"]);
  await header.getByRole("button", { name: "退出 Kicooper" }).click();
  assert.deepEqual(await page.evaluate(() => window.windowCommands), ["hide_proxy", "hide_proxy", "quit_proxy"]);
});

test("only logs are available until a changed account is confirmed", async t => {
  const page = await preview(t, "?cli=changed", "请确认当前账户");
  const tools = page.getByRole("navigation", { name: "工具" });
  assert.deepEqual(await tools.getByRole("button").allTextContents(), ["运行日志"]);
  assert.equal(await page.getByRole("switch").count(), 0);
  assert.equal(await page.getByRole("button", { name: /^快速接入/ }).count(), 0);
  await page.getByRole("button", { name: /dev@example.com/ }).click();
  await page.getByRole("region", { name: "Kiro CLI" }).getByText("待确认").waitFor();
  await page.getByRole("button", { name: "返回主页" }).click();
  await page.getByRole("button", { name: "确认账户并启动" }).click();
  await tools.getByRole("button", { name: "单轮对话" }).waitFor();
  await tools.getByRole("button", { name: "用量查询" }).waitFor();
});

test("a signed-in account can check its quota without starting the proxy", async t => {
  const page = await preview(t, "?cli=ready", "本机代理未启动");
  await page.getByRole("button", { name: "用量查询" }).click();
  await page.getByRole("region", { name: "Kiro CLI 账户用量" }).getByText(/KIRO PRO/).waitFor();
  assert.equal(await page.getByRole("combobox", { name: "查询接口" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "复制用量查询命令" }).count(), 0);
});

test("the model count opens the CLI list and the account opens login details", async t => {
  const page = await preview(t);
  const button = name => page.getByRole("button", { name, exact: true });
  assert.equal(await page.title(), "Kicooper");
  await page.getByRole("heading", { name: "Kicooper" }).waitFor();
  await capture(page, "kicooper");
  await button("3 个模型").click();
  await page.getByRole("heading", { name: "模型列表" }).waitFor();
  const rows = page.getByRole("list", { name: "可用模型" }).getByRole("listitem");
  assert.equal(await rows.count(), 3);
  assert.equal(await page.getByText("登录方式").count(), 0);
  assert.ok(await page.getByRole("radio", { name: "跟随 CLI" }).isChecked());
  await capture(page, "kicooper-models");

  const search = page.getByRole("searchbox");
  await search.fill("not-a-model");
  await page.getByText(/没有匹配的模型/).waitFor();
  await search.fill("SONNET");
  assert.equal(await rows.count(), 1);
  const model = "claude-sonnet-4.5";
  await page.getByRole("radio", { name: model }).check();
  await button("复制模型 ID " + model).click();
  await page.getByText("已复制").waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), model);
  await search.press("Escape");
  assert.equal(await rows.count(), 3);
  await button("返回主页").click();
  assert.ok((await button("3 个模型").innerText()).includes(model));
  await page.getByRole("button", { name: /dev@example.com/ }).click();
  await page.getByRole("heading", { name: "Kiro 账户" }).waitFor();
  await page.getByText("APP 记录与 CLI 的邮箱相同。").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /Profile/);
  assert.equal(await page.getByRole("combobox").count(), 0);
  await button("返回主页").click();
  await openQuickConnect(page);
  for (const name of ["Responses", "Messages"]) {
    await button(name).click();
    assert.equal(await page.getByRole("combobox").inputValue(), model);
    assert.ok((await page.locator("pre").innerText()).includes(model));
  }
  await button("返回主页").click();
  await button("单轮对话").click();
  assert.equal(await page.getByRole("combobox").inputValue(), model);
  await button("返回主页").click();
});

test("APP records are visible without CLI access and never enable proxy or quota controls", async t => {
  for (const [mode, heading] of [["missing", "未找到 Kiro CLI"], ["signed_out", "等待 CLI 登录"]]) {
    const page = await preview(t, "?cli=" + mode + "&app=other", heading);
    assert.equal(await page.getByRole("switch").count(), 0);
    assert.equal(await page.getByRole("button", { name: "用量查询" }).count(), 0);
    await page.getByRole("button", { name: /work@example.com.*APP 记录/ }).click();
    const app = page.getByRole("region", { name: "Kiro APP" });
    await app.getByText("GitHub").waitFor();
    await app.getByText(/同步于/).waitFor();
    await page.getByText(/APP 记录可能滞后/).waitFor();
    assert.doesNotMatch(await page.locator(".kp-body").innerText(), /Profile/);
    assert.doesNotMatch(await page.getByRole("region", { name: "Kiro CLI" }).innerText(), /@/);
  }
});

test("APP details distinguish differing, partial and unavailable records", async t => {
  const page = await preview(t, "?app=other");
  await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
  await page.getByText("APP 记录与 CLI 的邮箱不同。").waitFor();
  await page.getByText("与 CLI 使用不同 Profile").waitFor();
  await page.getByText(/仅凭 Profile 无法确认/).waitFor();
  await page.getByText(/代理和用量查询使用 CLI 账户/).waitFor();
  await capture(page, "kicooper-accounts");
  await page.setViewportSize({ width: 320, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  assert.ok(await page.locator(".kp-body").evaluate(el => el.scrollWidth <= el.clientWidth));
  for (const [mode, label] of [["partial", "未提供邮箱"], ["missing", "未找到本地记录"],
    ["signed_out", "无登录信息"], ["unknown", "无法读取"]]) {
    await page.goto(origin + "?app=" + mode);
    await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
    const app = page.getByRole("region", { name: "Kiro APP" });
    await app.getByText(label).waitFor();
    assert.doesNotMatch(await app.innerText(), /@|已登录/);
    assert.doesNotMatch(await page.locator(".kp-body").innerText(), /邮箱相同|邮箱不同/);
    if (mode === "partial") await page.getByText(/无法核对/).waitFor();
  }
});

test("an APP usage timestamp alone never identifies an account or promises a refresh will help", async t => {
  const page = await preview(t, "?cli=missing&app=usage_only", "未找到 Kiro CLI");
  assert.equal(await page.getByRole("switch").count(), 0);
  await page.getByRole("button", { name: "查看 Kiro 账户", exact: true }).click();
  const app = page.getByRole("region", { name: "Kiro APP" });
  await app.getByText("仅有本地用量记录").waitFor();
  await app.getByText(/用量同步于/).waitFor();
  assert.doesNotMatch(await app.innerText(), /@|已登录|无法读取|重试/);
  await capture(page, "kicooper-usage-only");
  await page.goto(origin + "?app=usage_only");
  await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
  await app.getByText("未找到账户邮箱").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /邮箱相同|邮箱不同|无法核对/);
});

test("the APP label is scoped to the current run and never compared with the CLI email", async t => {
  const page = await preview(t, "?cli=missing&app=identified", "未找到 Kiro CLI");
  assert.equal(await page.getByRole("switch").count(), 0);
  assert.equal(await page.getByRole("button", { name: "用量查询" }).count(), 0);
  await page.getByRole("button", { name: /账户 23AB1234.*APP 记录/ }).click();
  const app = page.getByRole("region", { name: "Kiro APP" });
  await app.getByText("本次运行 · 账户 23AB1234").waitFor();
  await app.getByText(/本地记录未提供邮箱.*重启 Kicooper/).waitFor();
  await app.getByText(/用量同步于/).waitFor();
  await page.getByText(/APP 记录可能滞后/).waitFor();
  assert.doesNotMatch(await app.innerText(), /@|已登录|重试/);
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /Profile/);
  await page.goto(origin + "?app=identified");
  await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
  await app.getByText("本次运行 · 账户 23AB1234").waitFor();
  await page.getByText("与 CLI 使用相同 Profile").waitFor();
  await page.getByText(/仅凭 Profile 无法确认/).waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /邮箱相同|邮箱不同|无法核对/);
  assert.doesNotMatch(await page.evaluate(() => JSON.stringify(localStorage)), /23AB1234/);
  await capture(page, "kicooper-identified");
});

test("APP details remain available during a CLI scan and profile results follow the CLI revision", async t => {
  const page = await browser.newPage({ reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.clock.install();
  await page.addInitScript(() => {
    window.isTauri = true;
    window.revision = "initial";
    window.busy = false;
    window.appReads = 0;
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_action") {
          if (window.busy) await new Promise(resolve => { window.finishScan = resolve; });
          if (args.action === "scan") window.revision = "switched";
          return { state: "ready", revision: window.revision, identity: { email: "dev@example.com", provider: "Google" } };
        }
        if (command === "proxy_app_identity") {
          window.appReads++;
          return {
            state: "identified", account_label: "23AB1234", email: null,
            cli_revision: window.busy ? null : window.revision,
            profile_match: window.busy ? null : window.revision === "initial",
          };
        }
        throw new Error(command);
      },
    };
  });
  await page.goto(origin);
  const open = page.getByRole("button", { name: /dev@example.com.*CLI/ });
  await open.waitFor();
  await page.evaluate(() => { window.busy = true; });
  await page.clock.fastForward(3500);
  await page.waitForFunction(() => !!window.finishScan);
  await open.click();
  const app = page.getByRole("region", { name: "Kiro APP" });
  await app.getByText(/账户 23AB1234/).waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /Profile/);
  const reads = await page.evaluate(() => window.appReads);
  await page.evaluate(() => { window.busy = false; window.finishScan(); });
  await page.getByText("与 CLI 使用相同 Profile").waitFor();
  assert.equal(await page.evaluate(() => window.appReads), reads + 1);
  await page.getByRole("button", { name: "重新检测" }).click();
  await page.getByText("与 CLI 使用不同 Profile").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /相同 Profile/);
  assert.doesNotMatch(await app.innerText(), /@|已登录/);
});

test("APP reads refresh independently, discard stale responses and keep the running CLI proxy", async t => {
  const page = await browser.newPage({ reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.addInitScript(() => {
    window.isTauri = true;
    window.actions = [];
    window.appReads = 0;
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_action") {
          window.actions.push(args.action);
          return { state: "running", revision: "current", identity: { email: "dev@example.com", provider: "Google" },
            service: { url: "http://127.0.0.1:8337", key_suffix: "1234", models: ["kiro-default", "fast"] } };
        }
        if (command !== "proxy_app_identity") throw new Error(command);
        const record = { state: "cached", email: "DEV@example.com", profile_name: "GitHub" };
        switch (++window.appReads) {
          case 1: return record;
          case 2: return new Promise(resolve => { window.finishRead = () => resolve({ ...record, email: "stale@example.com" }); });
          case 3: return { ...record, email: "new@example.com" };
          case 4: return record;
          case 5: return { state: "identified", account_label: "private-id", email: null };
          default: throw "private error";
        }
      },
    };
  });
  await page.goto(origin);
  await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
  await page.waitForFunction(() => !!window.finishRead);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const app = page.getByRole("region", { name: "Kiro APP" });
  await app.getByText("new@example.com").waitFor();
  await page.evaluate(() => window.finishRead());
  await page.getByText(/邮箱不同/).waitFor();
  assert.match(await app.innerText(), /new@example.com/);
  const refresh = page.getByRole("button", { name: "重新检测" });
  await refresh.click();
  await page.getByText("APP 记录与 CLI 的邮箱相同。").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /登录方式相同|登录方式不同/);
  await refresh.click();
  await app.getByText("无法读取").waitFor();
  assert.doesNotMatch(await app.innerText(), /@|private-id/);
  await refresh.click();
  await page.waitForFunction(() => window.appReads === 6);
  await app.getByText("无法读取").waitFor();
  assert.doesNotMatch(await app.innerText(), /@|private error/);
  await page.getByRole("button", { name: "返回主页" }).click();
  assert.ok(await page.getByRole("switch", { name: "停止代理" }).isChecked());
  assert.ok((await page.evaluate(() => window.actions)).every(action => ["status", "scan"].includes(action)));
  assert.doesNotMatch(await page.evaluate(() => JSON.stringify(localStorage)), /example.com/);
});

test("browser login demo is available without CLI, but starting requires installation", async t => {
  const page = await preview(t, "?cli=missing&app=missing", "未找到 Kiro CLI");
  const button = name => page.getByRole("button", { name, exact: true });
  await button("Kicooper 登录").click();
  await button("在浏览器中登录").click();
  const dialog = page.getByRole("dialog", { name: "Kicooper 登录" });
  await dialog.getByText(/IAM Identity Center/).waitFor();
  await page.setViewportSize({width:320, height:480});
  await page.emulateMedia({colorScheme:"dark"});
  assert.ok(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth));
  await capture(page, "browser-compact");
  await button("继续到浏览器").click();
  await dialog.getByText("DEMO-1234").waitFor();
  await dialog.getByRole("radio", {name:/Engineering/}).check();
  await button("使用此 Profile").click();
  await page.getByText(/启动需要安装 Kiro CLI 3.9/).waitFor();
  assert.ok(await button("使用此账户启动代理").isDisabled());
  assert.ok(!(await page.content()).includes("DEMO-1234"));
});

async function browserDesktop(t) {
  const page = await browser.newPage({ viewport: { width: 440, height: 600 }, reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.clock.install();
  await page.addInitScript(() => {
    window.isTauri = true;
    localStorage.setItem("kp.auto", "on");
    window.logins = [];
    window.actions = [];
    window.revision = "initial";
    const profiles = [{ name: "Engineering", region: "us-east-1" }, { name: "Design", region: "eu-west-1" }];
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_app_identity") return { state: "missing", email: null };
        if (command === "browser_login") {
          window.logins.push(args);
          if (args.action === "begin") {
            if (window.deferBegin) await new Promise(resolve => { window.releaseBegin = resolve; });
            return { id: args.id, code: window.code ?? "TEST-CODE", expires_in: window.expiry ?? 300, opened: false };
          }
          if (args.action === "poll") {
            if (window.deferPoll) await new Promise(resolve => { window.releasePoll = resolve; });
            if (window.loginError) throw window.loginError;
            if (!window.singleProfile) return window.approved ? { state: "profiles", profiles } : { state: "pending" };
          }
          if (args.action === "select" || args.action === "poll") {
            const profile = profiles[args.index ?? 0];
            window.saved = { email: null, profile: profile.name, region: profile.region };
            window.revision = "saved";
            return { state: "done" };
          }
          return;
        }
        if (command === "proxy_account_usage" && window.running && args.revision === "active")
          return { plan: "KIRO ENTERPRISE", pools: [] };
        if (command !== "proxy_action") throw new Error(command);
        const { action, revision } = args;
        if (!["status", "scan"].includes(action)) window.actions.push([action, revision]);
        if (action === "start_browser") {
          window.running = true;
          window.revision = "active";
        } else if (action === "stop") {
          window.running = false;
          window.revision = "stopped";
        } else if (action === "forget_browser") {
          window.saved = null;
          window.revision = "removed";
        }
        return {
          state: window.running ? "running" : "signed_out", cli_state: "signed_out", identity: null,
          source: window.running ? "browser" : "cli", revision: window.revision, browser: window.saved, browser_error: window.vaultError,
          service: window.running ? { url: "http://127.0.0.1:8337", key_suffix: "1234", models: ["kiro-default"],
            model: null, sandbox: true, recent: [], usage: { total: { requests: 0, model_requests: {} }, endpoints: {} } } : null,
        };
      },
    };
  });
  await page.goto(origin);
  await page.getByRole("button", { name: "Kicooper 登录", exact: true }).click();
  await page.getByRole("button", { name: "在浏览器中登录" }).click();
  return page;
}

test("browser login verifies the device, selects a Profile and starts only on explicit request", async t => {
  const page = await browserDesktop(t);
  const button = name => page.getByRole("button", { name, exact: true });
  const dialog = page.getByRole("dialog", { name: "Kicooper 登录" });
  const begin = button("继续到浏览器");
  await dialog.getByText(/美国和欧洲区域.*系统凭据库/).waitFor();
  await capture(page, "browser-login");
  const url = page.getByLabel("起始网址");
  const region = page.getByLabel("SSO 区域");
  await url.fill("https://test.awsapps.com/start");
  for (const invalid of ["US-EAST-1", "us-gov-west-1", "cn-north-1"]) {
    await region.fill(invalid);
    assert.ok(await begin.isDisabled());
  }
  await region.fill("us-east-1");
  for (const invalid of ["http://test.awsapps.com/start", "https://test.awsapps.com:443/start",
    "https://user@test.awsapps.com/start", "https://test.awsapps.com/start?x=y"]) {
    await url.fill(invalid);
    assert.ok(await begin.isDisabled());
  }
  await url.fill("https://test.awsapps.com/start#/");
  assert.deepEqual(await page.evaluate(() => window.logins), []);
  await begin.click();
  await dialog.getByText("TEST-CODE").waitFor();
  await dialog.getByText(/核对浏览器中的设备码/).waitFor();
  await capture(page, "browser-code");
  await button("打开浏览器").click();
  await page.clock.fastForward(2600);
  await page.waitForFunction(() => window.logins.some(item => item.action === "poll"));
  await page.evaluate(() => { window.approved = true; });
  await page.clock.fastForward(2600);
  await dialog.getByRole("radio", { name: /Design/ }).waitFor();
  assert.ok(await button("使用此 Profile").isDisabled());
  assert.doesNotMatch(await page.content(), /TEST-CODE/);
  await dialog.getByRole("radio", { name: /Design/ }).check();
  await capture(page, "browser-profiles");
  await button("使用此 Profile").click();
  await button("使用此账户启动代理").waitFor();
  await page.getByText("Design").waitFor();
  await capture(page, "browser-account");
  const logins = await page.evaluate(() => window.logins);
  const {id} = logins[0];
  assert.match(id, /^[a-f0-9-]{36}$/);
  assert.deepEqual(logins[0], {action: "begin", id, startUrl: "https://test.awsapps.com/start#/", region: "us-east-1"});
  assert.ok(logins.some(item => item.action === "open" && item.id === id));
  assert.deepEqual(logins.at(-1), {action: "select", id, index: 1});
  assert.deepEqual(await page.evaluate(() => window.actions), []);
  const storage = await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]));
  assert.doesNotMatch(storage, /TEST-CODE|awsapps/);
  assert.ok(!storage.includes(id) && !(await page.content()).includes(id));
  await button("使用此账户启动代理").click();
  await page.getByRole("button", {name: /Design.*Kicooper/}).waitFor();
  await capture(page, "browser-running");
  await button("用量查询").click();
  await page.getByRole("region", {name:"Kicooper 登录账户用量"}).getByText("KIRO ENTERPRISE").waitFor();
  await button("返回主页").click();
  await page.getByTitle("Kiro 账户").click();
  await page.getByRole("region", {name:"Kicooper 登录"}).getByText("代理使用中").waitFor();
  assert.equal(await button("移除账户").count(), 0);
  await button("返回主页").click();
  await page.getByRole("switch", { name: "停止代理" }).click();
  await button("使用此账户启动代理").waitFor();
  await page.getByTitle("Kiro 账户").click();
  await button("移除账户").click();
  await button("确认移除").click();
  await button("在浏览器中登录").waitFor();
  assert.deepEqual(await page.evaluate(() => window.actions),
    [["start_browser", "saved"], ["stop", "active"], ["forget_browser", "stopped"]]);
});

test("browser login cancels on escape, expiry and a late begin response", async t => {
  const page = await browserDesktop(t);
  const button = name => page.getByRole("button", { name, exact: true });
  const begin = async () => {
    await page.getByLabel("起始网址").fill("https://test.awsapps.com/start");
    await page.getByLabel("SSO 区域").fill("us-west-2");
    await button("继续到浏览器").click();
  };
  await page.evaluate(() => { window.deferBegin = true; });
  await begin();
  await page.waitForFunction(() => !!window.releaseBegin);
  await button("取消登录").click();
  await page.waitForFunction(() => window.logins.at(-1).action === "cancel");
  assert.ok(await page.evaluate(() => window.logins.at(-1).id === window.logins[0].id));
  await page.evaluate(() => { window.releaseBegin(); window.deferBegin = false; window.expiry = 10; });
  await button("在浏览器中登录").click();
  await begin();
  await page.getByText("TEST-CODE").waitFor();
  await page.clock.fastForward(10100);
  await page.getByText(/设备码已过期/).waitFor();
  assert.doesNotMatch(await page.content(), /TEST-CODE/);
  await page.setViewportSize({width:320, height:480});
  await page.evaluate(() => { window.deferPoll = true; window.expiry = 300; window.code = "ABCD".repeat(32); });
  await begin();
  const code = page.getByText("ABCD".repeat(32));
  assert.ok(await code.evaluate(el => el.scrollWidth <= el.clientWidth));
  await page.clock.fastForward(2600);
  await page.waitForFunction(() => !!window.releasePoll);
  await page.keyboard.press("Escape");
  await button("在浏览器中登录").waitFor();
  await page.evaluate(() => { window.approved = true; window.releasePoll(); });
  assert.equal(await page.getByRole("dialog").count(), 0);
  assert.equal(await page.evaluate(() => window.logins.filter(item => item.action === "cancel").length), 3);
  assert.deepEqual(await page.evaluate(() => window.actions), []);
});

test("browser login retries after a denial, handles a single Profile and a vault error", async t => {
  const page = await browserDesktop(t);
  const button = name => page.getByRole("button", { name, exact: true });
  await page.getByLabel("SSO 区域").fill("us-east-1");
  await page.evaluate(() => { window.loginError = "用户已拒绝授权"; });
  const attempt = async () => {
    await page.getByLabel("起始网址").fill("https://test.awsapps.com/start");
    await button("继续到浏览器").click();
    await page.getByText("TEST-CODE").waitFor();
    await page.clock.fastForward(2600);
  };
  await attempt();
  await page.getByText("用户已拒绝授权").waitFor();
  assert.doesNotMatch(await page.content(), /TEST-CODE/);
  await page.evaluate(() => { window.loginError = null; window.singleProfile = true; });
  await attempt();
  await button("使用此账户启动代理").waitFor();
  assert.ok(await page.evaluate(() => window.logins.every(item => item.action !== "select")));
  await page.evaluate(() => { window.saved = null; window.vaultError = "无法读取凭据库"; });
  await button("重新检测").click();
  await page.getByText(/无法读取凭据库/).waitFor();
  assert.equal(await button("使用此账户启动代理").count(), 0);
  await button("移除账户").click();
  await button("取消").click();
  assert.deepEqual(await page.evaluate(() => window.actions), []);
});

const pairingCode = "KCP1:49999:" + "a".repeat(32) + ":" + "b".repeat(32);

async function openAppSetup(page) {
  await page.getByTitle("Kiro 账户").click();
  await page.getByRole("button", { name: /使用 APP 启动代理/ }).click();
  await page.getByRole("heading", { name: "APP 代理" }).waitFor();
}

test("APP pairing requires a local account and a stopped proxy", async t => {
  const page = await preview(t, "?cli=signed_out&app=usage_only", "等待 CLI 登录");
  await openAppSetup(page);
  assert.ok(await page.getByLabel("APP 配对码").isDisabled());
  assert.ok(await page.getByRole("button", { name: "配对并启动" }).isDisabled());
  await page.goto(origin);
  await page.getByRole("button", { name: /dev@example.com.*CLI/ }).click();
  await page.getByText(/先在主页停止 CLI 代理/).waitFor();
  assert.equal(await page.getByRole("button", { name: /使用 APP 启动代理/ }).count(), 0);
});

test("APP pairing works without CLI and uses the IDE model and local-only stats", async t => {
  const page = await preview(t, "?cli=missing&app=identified", "未找到 Kiro CLI");
  const button = name => page.getByRole("button", { name, exact: true });
  await button("通过 Kiro APP 配对，无需 CLI").click();
  await page.getByText(/扩展不提供沙盒隔离/).waitFor();
  assert.ok(await button("保存 Kiro 扩展").isDisabled());
  await capture(page, "kicooper-pairing");
  await page.getByLabel("APP 配对码").fill(pairingCode);
  await button("配对并启动").click();
  await page.getByRole("switch", { name: "停止代理" }).waitFor();
  await page.getByRole("button", { name: /已配对 Kiro 扩展.*APP/ }).waitFor();
  await capture(page, "kicooper-app-running");
  await button("Kiro APP 当前模型").click();
  assert.ok(await page.getByRole("radio", { name: "Kiro APP 当前模型" }).isChecked());
  await button("返回主页").click();
  await openQuickConnect(page);
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /CLI/);
  await button("Responses").click();
  assert.match(await page.locator("pre").innerText(), /"stream":false/);
  await button("返回主页").click();
  await button("单轮对话").click();
  await page.getByText(/请在 Kiro 中确认请求/).waitFor();
  assert.equal(await page.locator("option:checked").innerText(), "Kiro APP 当前模型");
  await button("返回主页").click();
  await button("用量查询").click();
  await page.getByText(/仅显示本机统计/).waitFor();
  assert.equal(await page.getByRole("button", { name: "刷新账户用量" }).count(), 0);
  await button("返回主页").click();
  await page.getByRole("switch", { name: "停止代理" }).click();
  await page.getByRole("heading", { name: "未找到 Kiro CLI" }).waitFor();
});

test("desktop APP pairing protects the code, ignores stale polls and never falls back to CLI", async t => {
  const page = await browser.newPage({ viewport: { width: 440, height: 600 }, reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.clock.install();
  await page.addInitScript(code => {
    window.isTauri = true;
    localStorage.setItem("kp.auto", "on");
    localStorage.setItem("kp.port", "8531");
    window.starts = [];
    window.actions = [];
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "save_kiro_extension") return "Kicooper-Bridge-demo.vsix";
        if (command === "proxy_app_identity") return {
          state: "cached", email: "work@example.com", profile_match: true, cli_revision: "active",
        };
        if (command !== "proxy_action") throw new Error(command);
        const { action, pairing, revision, port } = args;
        window.actions.push(action);
        if (action === "start_app") {
          window.starts.push({ valid: code === pairing, revision, port });
          if (window.starts.length === 1) throw "private error " + pairing;
          window.running = true;
        } else if (pairing !== undefined) window.leaked = true;
        if (action === "stop") window.running = false;
        const ready = window.starts.length > 1;
        const snapshot = {
          identity: ready ? { provider: "Google", email: "old@example.com" } : null,
          cli_state: ready ? "ready" : "missing",
          state: window.running ? "running" : ready ? "ready" : "missing",
          source: window.running ? "app" : "cli",
          revision: window.running ? "active" : ready ? "stopped" : "initial",
          service: window.running ? { url: "http://127.0.0.1:8531", key_suffix: "1234",
            model: null, models: ["kiro-default"], sandbox: false } : null,
        };
        if (action === "status" && window.rejectPoll) throw "private error " + code;
        if (action === "status" && window.holdPoll) {
          window.holdPoll = false;
          await new Promise(resolve => { window.releasePoll = resolve; });
        }
        return snapshot;
      },
    };
  }, pairingCode);
  await page.goto(origin);
  const button = name => page.getByRole("button", { name, exact: true });
  const input = page.getByLabel("APP 配对码");
  const start = button("配对并启动");
  await page.getByRole("heading", { name: "未找到 Kiro CLI" }).waitFor();
  await openAppSetup(page);
  await page.getByText(/已开启 CLI 自动启动/).waitFor();
  await button("保存 Kiro 扩展").click();
  await page.getByText(/已保存到下载文件夹.*Kicooper-Bridge-demo.vsix/).waitFor();
  await capture(page, "kicooper-pairing-desktop");
  assert.equal(await input.getAttribute("type"), "password");
  for (const wrong of ["KCP1:1234", pairingCode.replace("49999", "1023"), pairingCode.replace("49999", "65536"), pairingCode.toUpperCase()]) {
    await input.fill(wrong);
    assert.ok(await start.isDisabled());
  }
  await input.fill(pairingCode);
  assert.ok(!(await page.content()).includes(pairingCode));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  assert.equal(await input.inputValue(), "");
  await input.fill(pairingCode);
  await start.click();
  await page.getByText(/APP 代理未能启动/).waitFor();
  assert.equal(await input.inputValue(), "");
  assert.doesNotMatch(await page.content(), /private error|KCP1:/);
  await page.evaluate(() => { window.holdPoll = true; });
  await page.clock.fastForward(3500);
  await page.waitForFunction(() => !!window.releasePoll);
  await input.fill(pairingCode);
  await start.click();
  await page.getByRole("switch", { name: "停止代理" }).waitFor();
  await page.evaluate(() => window.releasePoll());
  assert.deepEqual(await page.evaluate(() => window.starts), Array(2).fill({ valid: true, revision: "initial", port: 8531 }));
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /old@example.com|CLI/);
  await page.getByTitle("Kiro 账户").click();
  await page.getByText("上次检测").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /Profile|邮箱不同|邮箱相同|命令沙盒/);
  await button("返回主页").click();
  await page.evaluate(() => { window.rejectPoll = true; });
  await page.clock.fastForward(3500);
  await page.getByText(/无法刷新代理状态/).waitFor();
  assert.doesNotMatch(await page.content(), /private error|KCP1:/);
  await page.getByRole("switch", { name: "停止代理" }).click();
  await page.getByRole("heading", { name: "本机代理未启动" }).waitFor();
  assert.ok(!(await page.evaluate(() => window.actions.includes("start") || window.leaked)));
  assert.doesNotMatch(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage])), /KCP1:/);
});

test("the selected model can be reset in a narrow dark window", async t => {
  const page = await preview(t);
  await page.setViewportSize({ width: 320, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "3 个模型" }).click();
  const model = page.getByRole("radio", { name: "claude-haiku-4.5" });
  await model.check();
  assert.ok(await model.isChecked());
  const panel = page.locator(".kp-body");
  assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth));
  await page.getByRole("radio", { name: "跟随 CLI" }).check();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "单轮对话" }).click();
  assert.equal(await page.getByRole("combobox").inputValue(), "kiro-default");
});

test("a CLI with no named choices still exposes its default via the model list", async t => {
  const page = await preview(t, "?cli=default");
  await page.getByRole("button", { name: "CLI 默认模型" }).click();
  await page.getByRole("heading", { name: "模型列表" }).waitFor();
  assert.ok(await page.getByRole("radio", { name: "跟随 CLI" }).isChecked());
  assert.equal(await page.getByRole("listitem").count(), 0);
  assert.equal(await page.getByRole("searchbox").count(), 0);
});

test("CLI preferences configure the local proxy and the switch starts and stops it", async t => {
  const page = await preview(t, "?cli=ready", "本机代理未启动");
  const button = name => page.getByRole("button", { name, exact: true });
  const port = page.getByRole("spinbutton", { name: "本机端口" });
  await button("偏好设置").click();
  await page.getByRole("heading", { name: "偏好设置" }).waitFor();
  assert.equal(await page.locator(".kp-body button").count(), 0);
  assert.ok(await page.getByRole("checkbox", { name: "打开应用时自动开启代理" }).isEnabled());
  await port.fill("8543");
  await button("返回主页").click();
  await page.getByRole("switch", { name: "启动代理" }).click();
  await page.getByRole("heading", { name: "本机代理已就绪" }).waitFor();
  await page.getByText("http://127.0.0.1:8543", { exact: true }).waitFor();
  await button("偏好设置").click();
  assert.ok(await port.isDisabled());
  await button("返回主页").click();
  await page.getByRole("switch", { name: "停止代理" }).click();
  await page.getByRole("heading", { name: "本机代理未启动" }).waitFor();
  assert.equal(await button("复制密钥").count(), 0);
  assert.ok(!await page.getByRole("switch").isChecked());
});

test("the dashboard shows and copies the current key only while the proxy is running", async t => {
  const page = await preview(t, "?cli=ready", "本机代理未启动");
  const button = name => page.getByRole("button", { name, exact: true });
  const start = page.getByRole("switch", { name: "启动代理" });
  const key = page.locator('code[aria-label="API 密钥"]');
  async function copy(name) {
    await button(name).click();
    await button(name).getByText("已复制").waitFor();
    return page.evaluate(() => navigator.clipboard.readText());
  }
  assert.equal(await key.count(), 0);
  await start.click();
  await button("显示密钥").waitFor();
  assert.equal(await copy("复制地址"), "http://127.0.0.1:8337");
  const secret = await copy("复制密钥");
  assert.match(secret, /^kp_[a-f0-9]{32}$/);
  const mask = await key.textContent();
  assert.match(mask, /^kp_•+[a-f0-9]{4}$/);
  assert.ok(mask.endsWith(secret.slice(-4)));
  assert.ok(!(await page.content()).includes(secret));
  await button("显示密钥").click();
  await page.getByText(secret, { exact: true }).waitFor();
  await button("隐藏密钥").click();
  assert.equal(await key.textContent(), mask);

  await openQuickConnect(page);
  for (const endpoint of ["Responses", "Messages"]) {
    await button(endpoint).click();
    assert.equal(await button(endpoint).getAttribute("aria-pressed"), "true");
    assert.equal(await key.textContent(), mask);
    const url = "http://127.0.0.1:8337/v1/" + endpoint.toLowerCase();
    assert.equal(await copy("复制地址"), url);
    assert.equal(await copy("复制密钥"), secret);
    const example = await copy("复制示例");
    assert.ok(example.includes(url));
    assert.ok(!example.includes(secret));
    await button("显示密钥").click();
    await page.getByText(secret, { exact: true }).waitFor();
  }
  await button("返回主页").click();
  assert.equal(await key.textContent(), mask);
  await page.setViewportSize({ width: 320, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  await button("显示密钥").click();
  await page.getByText(secret, { exact: true }).waitFor();
  assert.ok(await page.locator(".kp-body").evaluate(el => el.scrollWidth <= el.clientWidth));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await button("显示密钥").waitFor();
  assert.equal(await key.textContent(), mask);
  assert.ok(!await page.evaluate(value => JSON.stringify(localStorage).includes(value), secret));

  await page.getByRole("switch", { name: "停止代理" }).click();
  await start.waitFor();
  assert.equal(await key.count(), 0);
  assert.equal(await button("复制密钥").count(), 0);
  await start.click();
  assert.notEqual(await copy("复制密钥"), secret);
});

test("desktop secret reads are on demand and a late reply stays hidden after blur", async t => {
  const page = await browser.newPage({ reducedMotion: "reduce", permissions: ["clipboard-read", "clipboard-write"] });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.addInitScript(() => {
    window.isTauri = true;
    window.reads = [];
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_action") return {
          state: "running", revision: "current",
          service: { url: "http://127.0.0.1:8337", key_suffix: "1234", models: ["kiro-default"] },
        };
        if (command !== "proxy_secret") throw new Error(command);
        window.reads.push(args.revision);
        if (window.reads.length === 1) return new Promise(resolve => { window.finishRead = resolve; });
        return "kp_test_1234";
      },
    };
  });
  await page.goto(origin);
  const reveal = page.getByRole("button", { name: "显示密钥" });
  await reveal.waitFor();
  assert.deepEqual(await page.evaluate(() => window.reads), []);
  await reveal.click();
  await page.waitForFunction(() => !!window.finishRead);
  await page.evaluate(() => {
    window.dispatchEvent(new Event("blur"));
    window.finishRead("kp_test_1234");
  });
  await reveal.waitFor();
  assert.ok(!(await page.content()).includes("kp_test_1234"));
  await page.getByRole("button", { name: "复制密钥" }).click();
  await page.getByText("已复制").waitFor();
  assert.deepEqual(await page.evaluate(() => window.reads), ["current", "current"]);
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "kp_test_1234");
});

test("account usage is on demand, retries independently and discards stale replies", async t => {
  const page = await browser.newPage({ reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.addInitScript(() => {
    window.isTauri = true;
    window.reads = [];
    window.revision = "first";
    const total = { requests: 2, reported: 2, completed: 2, failed: 0, active: 0, cancelled: 0,
      credits: 0.75, model_requests: { auto: 2 } };
    const messages = { ...total, requests: 1, reported: 1, completed: 1, credits: 0.25, model_requests: { auto: 1 } };
    const quota = { plan: "KIRO PRO", reset: "2027-01-01",
      pools: [{ kind: "plan", used: 23.25, limit: 100, expires_in_days: null }] };
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_action") return {
          state: "running", revision: window.revision, identity: { provider: "Google", email: null },
          service: { url: "http://127.0.0.1:8337", key_suffix: "1234", models: [], recent: [],
            usage: { total, endpoints: { "/v1/messages": messages } } },
        };
        if (command !== "proxy_account_usage") throw new Error(command);
        window.reads.push(args.revision);
        if (window.reads.length === 1) throw "账户用量暂不可用";
        if (window.reads.length === 3) return new Promise(resolve => { window.finishRead = () => resolve(quota); });
        return args.revision === "first" ? quota : { ...quota, plan: "KIRO FREE" };
      },
    };
  });
  await page.goto(origin);
  const open = page.getByRole("button", { name: "用量查询" });
  const account = page.getByRole("region", { name: "Kiro CLI 账户用量" });
  const refresh = account.getByRole("button", { name: "刷新账户用量" });
  const filter = page.getByRole("combobox", { name: "查询接口" });
  await open.waitFor();
  assert.deepEqual(await page.evaluate(() => window.reads), []);
  await open.click();
  await account.getByRole("alert").waitFor();
  await page.getByText("0.75 credits", { exact: true }).waitFor();
  await refresh.click();
  await account.getByText(/KIRO PRO/).waitFor();
  assert.equal(await account.getByRole("alert").count(), 0);
  await filter.selectOption("/v1/messages");
  await page.getByText("0.25 credits", { exact: true }).waitFor();
  const summary = await account.innerText();
  for (const value of ["23.25", "100", "76.75", "2027-01-01"]) {
    assert.ok(summary.includes(value), `Missing ${value} in ${summary}`);
  }
  assert.deepEqual(await page.evaluate(() => window.reads), ["first", "first"]);
  await refresh.click();
  await page.waitForFunction(() => !!window.finishRead);
  assert.ok(await refresh.isDisabled());
  await page.getByRole("button", { name: "返回主页" }).click();
  await open.click();
  await account.getByRole("status").waitFor();
  assert.equal(await page.evaluate(() => window.reads.length), 3);
  await page.evaluate(() => {
    window.revision = "next";
    window.dispatchEvent(new Event("focus"));
  });
  await account.getByText(/KIRO FREE/).waitFor();
  await page.evaluate(() => window.finishRead());
  await filter.selectOption("/v1/messages");
  assert.match(await account.innerText(), /KIRO FREE/);
  assert.deepEqual(await page.evaluate(() => window.reads), ["first", "first", "first", "next"]);
});

test("usage filters session totals, recent activity and the API command", async t => {
  const page = await preview(t);
  await page.getByRole("button", { name: "用量查询" }).click();
  await page.getByText("0.75 credits", { exact: true }).waitFor();
  const filter = page.getByRole("combobox", { name: "查询接口" });
  for (const [name, credits] of [["messages", "0.25"], ["responses", "0.5"]]) {
    await filter.selectOption("/v1/" + name);
    await page.getByText(credits + " credits", { exact: true }).waitFor();
    assert.equal(await page.getByText(/ · auto$/).count(), 1);
    await page.getByRole("button", { name: "复制用量查询命令" }).click();
    assert.ok((await page.evaluate(() => navigator.clipboard.readText())).includes("/v1/usage/" + name));
  }
});

test("model bars show request counts and shares for the selected endpoint", async t => {
  const page = await preview(t);
  await page.getByRole("button", { name: "用量查询" }).click();
  const chart = page.getByRole("region", { name: "各模型请求量" });
  const rows = chart.getByRole("listitem");
  await rows.first().waitFor();
  assert.deepEqual(await rows.locator("code").allTextContents(), ["claude-sonnet-4.5", "auto", "claude-haiku-4.5"]);
  assert.deepEqual(await rows.locator("span").allTextContents(), ["3 次 50%", "2 次 33.3%", "1 次 16.7%"]);
  assert.equal(await rows.first().locator(".kp-bar div").evaluate(el => el.style.width), "50%");
  await page.getByRole("region", { name: "Kiro CLI 账户用量" }).getByText(/KIRO PRO/).waitFor();
  await capture(page, "kicooper-usage");
  await page.getByRole("combobox", { name: "查询接口" }).selectOption("/v1/responses");
  assert.deepEqual(await rows.locator("code").allTextContents(), ["claude-sonnet-4.5", "auto"]);
  assert.deepEqual(await rows.locator("span").allTextContents(), ["2 次 66.7%", "1 次 33.3%"]);
  await page.setViewportSize({ width: 320, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  assert.ok(await page.locator(".kp-body").evaluate(el => el.scrollWidth <= el.clientWidth));
});

test("runtime logs filter and copy results and stay readable while the proxy is stopped", async t => {
  const page = await preview(t);
  const button = name => page.getByRole("button", { name, exact: true });
  await button("运行日志").click();
  const logs = page.getByRole("list", { name: "日志记录" });
  await logs.getByText(/代理已启动/).waitFor();
  await capture(page, "kicooper-logs");
  const filter = page.getByRole("combobox", { name: "日志级别" });
  await filter.selectOption("error");
  assert.equal(await logs.getByRole("listitem").count(), 1);
  await logs.getByText(/SSE · 连接中断 · 811 ms/).waitFor();
  await button("暂停刷新").click();
  await button("复制当前日志").click();
  await page.getByText("已复制").waitFor();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert.match(copied, /错误.*Responses · claude-sonnet-4.5.*连接中断/);
  assert.doesNotMatch(copied, /kp_|@|代理已启动|Messages/);
  await filter.selectOption("warn");
  await page.getByText("没有该级别的日志").waitFor();
  await button("继续刷新").click();
  await button("返回主页").click();
  await page.getByRole("switch", { name: "停止代理" }).click();
  await page.getByRole("switch", { name: "启动代理" }).waitFor();
  await button("运行日志").click();
  await logs.getByText("代理已停止").waitFor();
  assert.ok((await logs.getByRole("listitem").first().textContent()).includes("代理已停止"));
  await logs.getByText(/代理已启动/).waitFor();
  await page.setViewportSize({ width: 320, height: 480 });
  await page.emulateMedia({ colorScheme: "dark" });
  assert.ok(await page.locator(".kp-body").evaluate(el => el.scrollWidth <= el.clientWidth));
});

test("a new proxy starts with an empty chart and the first chat uses the selected model", async t => {
  const page = await preview(t, "?cli=ready", "本机代理未启动");
  const button = name => page.getByRole("button", { name, exact: true });
  await page.getByRole("switch", { name: "启动代理" }).click();
  await button("用量查询").click();
  await page.getByText("暂无模型请求").waitFor();
  await button("返回主页").click();
  await button("单轮对话").click();
  await page.getByRole("combobox").selectOption("claude-haiku-4.5");
  await page.getByRole("textbox").fill("private test prompt");
  await button("发送").click();
  await page.getByText(/这是模拟回复/).waitFor();
  await button("返回主页").click();
  await button("用量查询").click();
  const chart = page.getByRole("region", { name: "各模型请求量" });
  await chart.getByText("claude-haiku-4.5").waitFor();
  assert.equal(await chart.locator("li span").textContent(), "1 次 100%");
  await button("返回主页").click();
  await button("运行日志").click();
  await page.getByText("Responses · claude-haiku-4.5").waitFor();
  assert.doesNotMatch(await page.locator(".kp-body").innerText(), /private test prompt|模拟回复/);
});

test("desktop log polling is on demand, survives a stop and respects pause", async t => {
  const page = await browser.newPage({ reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.clock.install();
  await page.addInitScript(() => {
    window.isTauri = true;
    window.logReads = 0;
    window.__TAURI_INTERNALS__ = {
      async invoke(command) {
        if (command === "proxy_action") return window.logReads
          ? { state: "ready", revision: "stopped", service: null }
          : { state: "running", revision: "up", service: { url: "http://127.0.0.1:8337", key_suffix: "1234", models: [] } };
        if (command !== "proxy_logs") throw new Error(command);
        const message = ["代理已启动", "代理已停止", "代理端口不可用"][window.logReads++];
        return [{ at: Date.now(), level: "info", message }];
      },
    };
  });
  await page.goto(origin);
  await page.getByRole("heading", { name: "本机代理已就绪" }).waitFor();
  assert.equal(await page.evaluate(() => window.logReads), 0);
  await page.getByRole("button", { name: "运行日志" }).click();
  await page.getByText("代理已启动").waitFor();
  await page.clock.fastForward(4000);
  await page.getByText("代理已停止").waitFor();
  await page.getByRole("button", { name: "暂停刷新" }).click();
  await page.clock.fastForward(10000);
  assert.equal(await page.evaluate(() => window.logReads), 2);
  await page.getByRole("button", { name: "继续刷新" }).click();
  await page.getByText("代理端口不可用").waitFor();
  await page.getByRole("button", { name: "返回主页" }).click();
  await page.getByRole("heading", { name: "本机代理未启动" }).waitFor();
  await page.clock.fastForward(4000);
  assert.equal(await page.evaluate(() => window.logReads), 3);
});

test("CC Switch imports only the selected application and model on explicit click", async t => {
  const page = await browser.newPage({ viewport: { width: 440, height: 600 }, reducedMotion: "reduce" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.addInitScript(() => {
    window.isTauri = true;
    window.imports = [];
    window.__TAURI_INTERNALS__ = {
      async invoke(command, args) {
        if (command === "proxy_action") return {
          state: "running", revision: "current",
          service: { url: "http://127.0.0.1:9100", key_suffix: "1234", models: ["kiro-default", "fast"] },
        };
        if (command !== "import_cc_switch") throw new Error(command);
        window.imports.push(args);
        if (window.imports.length === 1) throw "无法打开 CC Switch";
      },
    };
  });
  await page.goto(origin);
  await openQuickConnect(page);
  assert.ok(await page.getByRole("radio", { name: "Claude Code" }).isChecked());
  await page.getByText("http://127.0.0.1:9100", { exact: true }).waitFor();
  const model = page.getByRole("combobox", { name: "选择模型" });
  assert.equal(await model.locator("option:checked").textContent(), "在 Claude Code 中选择");
  await page.getByText(/输入 \/model/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.imports), []);
  const send = page.getByRole("button", { name: "导入到 CC Switch" });
  await send.click();
  await page.getByRole("alert").waitFor();
  await page.getByRole("radio", { name: "Codex" }).check();
  await page.getByText("http://127.0.0.1:9100/v1", { exact: true }).waitFor();
  await page.getByRole("combobox").selectOption("fast");
  await send.click();
  await page.getByText("请在 CC Switch 中确认导入").waitFor();
  await page.getByRole("radio", { name: "Claude Code" }).check();
  assert.equal(await model.inputValue(), "kiro-default");
  await model.selectOption("fast");
  await send.click();
  await page.getByText("请在 CC Switch 中确认导入").waitFor();
  assert.deepEqual(await page.evaluate(() => window.imports), [
    { application: "claude", model: "kiro-default", revision: "current" },
    { application: "codex", model: "fast", revision: "current" },
    { application: "claude", model: "fast", revision: "current" },
  ]);
});
