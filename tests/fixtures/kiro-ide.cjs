// Only the IDE APIs and its transcript writer are simulated. The extension,
// pairing socket, user approval flow and response reader are the shipped code.
'use strict';
const { register } = require('../../kiro-extension/extension');
const { prepareSession } = require('../../kiro-extension/transcript');
const { join } = require('node:path');
const fs = require('node:fs/promises');
const home = process.argv[2];
const handlers = {};
const create = 'kiroAgent.sessions.create', send = 'kiroAgent.sessions.sendPrompt';
let count = 0;
const vscode = {
  env: { appName: 'Kiro', clipboard: { writeText: code => process.stdout.write(code + '\n') } },
  StatusBarAlignment: { Left: 1 },
  window: {
    tabGroups: { all: [] },
    createStatusBarItem: () => ({ show() {}, hide() {} }),
    async showWarningMessage(title, options, choice) {
      if (options.detail === 'hold for switch') {
        await fs.writeFile(join(home, 'approving'), '');
        while (!require('node:fs').existsSync(join(home, 'approved'))) {
          await new Promise(resolve => setTimeout(resolve, 20));
        }
      }
      return options.detail === 'decline' ? undefined : choice;
    },
    showInformationMessage: (title, options, choice) => choice,
    showErrorMessage: () => { process.exitCode = 1; },
  },
  workspace: { textDocuments: [], onDidChangeWorkspaceFolders() {}, onDidOpenTextDocument() {} },
  commands: {
    registerCommand: (name, fn) => { handlers[name] = fn; },
    getCommands: () => [create, send],
    async executeCommand(name, sessionId, text) {
      if (name === create) return { sessionId: 'sess_test-' + (++count) };
      if (name !== send || sessionId !== 'sess_test-' + count) throw new Error();
      const dir = join(home, '.kiro', 'sessions', 'test', sessionId);
      await fs.mkdir(dir, { recursive: true });
      if (text === 'pending') return new Promise(() => {});
      const events = [
        { type: 'session_start' },
        { type: 'user', content: text },
        { type: 'turn_start', executionId: 'current' },
        { type: 'assistant', executionId: 'current', operationType: 'Reasoning', content: 'private' },
        { type: 'assistant', executionId: 'current', operationType: 'Say', content: 'IDE答复 ' + count },
        { type: 'turn_end', executionId: 'current', stopReason: 'end_turn' },
      ];
      await fs.writeFile(join(dir, 'messages.jsonl'), events.map(payload => JSON.stringify({ payload }) + '\n').join(''));
    }
  },
};
register(vscode, { subscriptions: [] }, (id, text, signal) => prepareSession(id, text, signal, { home }));
void handlers['kicooper.connect']();
