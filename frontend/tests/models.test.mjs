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
  browser = await chromium.launch({ channel: "chrome", headless: true });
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
  await page.getByRole("button", { name: /dev@example.com/ }).click();
  await page.getByRole("heading", { name: "Kiro CLI 登录" }).waitFor();
  assert.equal(await page.getByRole("combobox").count(), 0);
  await button("返回主页").click();
  for (const name of [/^Responses OpenAI/, /^Messages Anthropic/, /^单轮对话/]) {
    await page.getByRole("button", { name }).click();
    assert.equal(await page.getByRole("combobox").inputValue(), model);
    if (await page.getByRole("textbox").count() === 0) {
      assert.ok((await page.locator("pre").innerText()).includes(model));
    }
    await button("返回主页").click();
  }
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
  await page.getByText(/未返回可选模型/).waitFor();
});

test("CLI preferences configure the local proxy and stopping returns to the signed-in home", async t => {
  const page = await preview(t, "?cli=ready", "Kiro CLI 已登录");
  const button = name => page.getByRole("button", { name, exact: true });
  const port = page.getByRole("spinbutton", { name: "本机端口" });
  await button("偏好设置").click();
  await page.getByRole("heading", { name: "偏好设置" }).waitFor();
  assert.equal(await page.locator(".kp-body button").count(), 0);
  assert.ok(await page.getByRole("checkbox", { name: "打开应用时自动开启代理" }).isEnabled());
  await port.fill("8543");
  await button("返回主页").click();
  await button("开启本机代理").click();
  await page.getByRole("heading", { name: "本机代理已就绪" }).waitFor();
  await page.getByText("127.0.0.1:8543", { exact: true }).waitFor();
  await button("偏好设置").click();
  assert.ok(await port.isDisabled());
  await button("返回主页").click();
  await page.getByRole("switch", { name: "停止代理" }).click();
  await page.getByRole("heading", { name: "Kiro CLI 已登录" }).waitFor();
  await page.getByText("尚未监听").waitFor();
  await button("开启本机代理").waitFor();
});
