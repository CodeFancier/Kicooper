'use strict';
const fs = require('node:fs/promises');
const { createBridge } = require('./bridge');
const { prepareSession } = require('./transcript');

const CREATE = 'kiroAgent.sessions.create';
const SUBMIT = 'kiroAgent.sessions.sendPrompt';
const CONNECT = 'kicooper.connect';
const DISCONNECT = 'kicooper.disconnect';
const APPROVE = '允许本次请求';
const PAIR = '开始配对';
const COPY = '复制配对码';
const TURN_FAILURE = {
  tools: '会话中出现了工具调用，已丢弃回复。请在 Kiro 中检查已执行的操作。',
  unsupported: '窗口、请求或会话记录格式不受支持。请使用专用空窗口和纯文本请求。',
  timeout: '等待确认或完整回复超时。请在 Kiro 中检查并停止仍在执行的请求。',
  failed: '未取得可核对的完整回复。请检查 Kiro 登录状态和新建会话。',
};
const REQUIREMENTS = '请在已登录 Kiro 的本机专用空窗口中连接。仅支持无文件夹或单个空文件夹，请关闭所有文件。';

function fail(code) {
  throw Object.assign(new Error(code), { code });
}

function openFile(document) {
  return ['file', 'untitled', 'vscode-remote', 'vscode-notebook-cell'].includes(document.uri.scheme);
}

async function eligible(vscode) {
  const { env, workspace, window, commands } = vscode;
  if (!/^Kiro(?:\s|$)/i.test(env.appName) || env.remoteName || workspace.workspaceFile) return false;
  const folders = workspace.workspaceFolders || [];
  if (folders.length > 1) return false;
  if (folders.length) {
    const { uri } = folders[0];
    if (uri.scheme !== 'file' || uri.authority || !(await fs.lstat(uri.fsPath)).isDirectory()) return false;
    const dir = await fs.opendir(uri.fsPath);
    try {
      if (await dir.read()) return false;
    } finally {
      await dir.close();
    }
  }
  // Also exclude inactive file tabs with no loaded TextDocument.
  if (workspace.textDocuments.some(openFile) || window.tabGroups.all.some(group =>
    group.tabs.some(({ input }) => input?.uri || input?.original || input?.modified))) return false;
  const available = await commands.getCommands(true);
  return available.includes(CREATE) && available.includes(SUBMIT);
}

async function turn(vscode, prepare, text, signal, confirmAccount) {
  async function check() {
    if (signal.aborted || !(await eligible(vscode)) || signal.aborted) fail('unsupported');
  }
  await check();
  const choice = await vscode.window.showWarningMessage(
    '将以下完整内容发送到新的 Kiro 会话？可能消耗额度和执行工具。看不到全文或不信任内容时请取消。',
    { modal: true, detail: text }, APPROVE);
  if (choice !== APPROVE) fail('declined');
  await check();
  const session = await vscode.commands.executeCommand(CREATE);
  if (signal.aborted || !session?.sessionId) fail('unsupported');
  const readReply = await prepare(session.sessionId, text, signal);
  await check();
  await confirmAccount();
  if (signal.aborted) fail('failed');
  await vscode.commands.executeCommand(SUBMIT, session.sessionId, text);
  if (signal.aborted) fail('failed');
  const result = await readReply();
  await check();
  return result;
}

function register(vscode, context, prepare = prepareSession) {
  const { window, workspace, commands } = vscode;
  const indicator = window.createStatusBarItem(vscode.StatusBarAlignment.Left);
  indicator.command = DISCONNECT;
  indicator.tooltip = '点击断开 Kicooper。已提交的请求可能仍需在 Kiro 内手动停止。';
  let current;
  function stop() {
    const previous = current;
    current = undefined;
    previous?.bridge?.dispose();
    indicator.hide();
  }
  async function connect() {
    if (current) return;
    const attempt = {};
    current = attempt;
    try {
      if (!(await eligible(vscode))) throw new Error();
      if (current !== attempt) return;
      const choice = await window.showWarningMessage('允许本机 Kicooper 使用此 Kiro 窗口？', {
        modal: true,
        detail: '每次确认后会在当前账户创建新会话并使用额度。Kiro 可能保存对话、读取本机内容或执行工具。请先关闭自动批准、MCP 和钩子，使用专用空窗口，并拒绝所有工具请求。扩展只转发纯文本，不能阻止 Kiro 自主执行操作。断开后请在 Kiro 内停止尚未结束的请求。'
      }, PAIR);
      if (current !== attempt) return;
      if (choice !== PAIR) return stop();
      if (!(await eligible(vscode))) throw new Error();
      if (current !== attempt) return;
      const bridge = createBridge((...args) => turn(vscode, prepare, ...args), (state, reason) => {
        if (current !== attempt) return;
        if (state === 'closed') {
          current = undefined;
          indicator.hide();
          if (TURN_FAILURE[reason]) void window.showErrorMessage('Kicooper 已断开。' + TURN_FAILURE[reason]);
          return;
        }
        const label = { waiting: '等待配对', connected: '已连接', running: '请求处理中' }[state];
        indicator.text = '$(plug) Kicooper · ' + label;
        indicator.show();
      });
      attempt.bridge = bridge;
      await bridge.start();
      if (current !== attempt) return;
      const copy = await window.showInformationMessage('一次性配对码，两分钟内有效。仅粘贴到本机 Kicooper。', {
        modal: true, detail: bridge.code()
      }, COPY);
      if (current !== attempt || !bridge.code()) return;
      if (copy !== COPY) return stop();
      await vscode.env.clipboard.writeText(bridge.code());
    } catch {
      if (current !== attempt) return;
      stop();
      void window.showErrorMessage('无法连接 Kicooper。' + REQUIREMENTS + '本版本还需支持 Kiro 会话命令。');
    }
  }
  context.subscriptions.push(
    commands.registerCommand(CONNECT, connect),
    commands.registerCommand(DISCONNECT, stop),
    workspace.onDidChangeWorkspaceFolders(stop),
    workspace.onDidOpenTextDocument(doc => { if (openFile(doc)) stop(); }),
    { dispose: stop },
    indicator
  );
  return { dispose: stop };
}

function activate(context) {
  register(require('vscode'), context);
}

module.exports = { activate, register };
