'use strict';

const assert = require('node:assert/strict');
const test = require('node:test');
const net = require('node:net');
const { once } = require('node:events');
const { createInterface } = require('node:readline');
const { mkdtemp, rm, writeFile } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { register } = require('../extension');
const { createBridge } = require('../bridge');

const CREATE = 'kiroAgent.sessions.create';
const SUBMIT = 'kiroAgent.sessions.sendPrompt';
const frame = (text, id = '1') => ({ type: 'prompt', text, id: id.repeat(32) });
const approved = (id = '1') => ({ type: 'approved', id: id.repeat(32) });
const submit = (id = '1') => ({ type: 'submit', id: id.repeat(32) });
const error = (reason, id = '1') => ({ type: 'error', id: id.repeat(32), reason });

function mockIDE(t) {
  const callbacks = {};
  const api = {
    calls: [], warnings: [], errors: [], supported: [CREATE, SUBMIT],
    approve: async () => true,
    create: 0,
    commands: {
      registerCommand(id, fn) { callbacks[id] = fn; },
      getCommands: async () => api.supported,
      async executeCommand(id, ...args) {
        api.calls.push([id, ...args]);
        if (id === CREATE) return { sessionId: 'sess_' + ++api.create };
        if (id === SUBMIT) return api.submit?.();
        throw new Error('unexpected command');
      },
    },
    env: { appName: 'Kiro', clipboard: { writeText: async code => { api.code = code; } } },
    StatusBarAlignment: { Left: 1 },
    window: {
      tabGroups: { all: [] },
      createStatusBarItem: () => ({
        show() { api.status = this.text; },
        hide() { api.status = null; },
      }),
      async showWarningMessage(title, options, choice) {
        api.warnings.push({ title, options, choice });
        return choice === '开始配对' || await api.approve() ? choice : undefined;
      },
      async showInformationMessage(title, options, choice) {
        api.pairing = options;
        return api.cancelCopy ? undefined : choice;
      },
      showErrorMessage(message) { api.errors.push(message); },
    },
    workspace: {
      textDocuments: [],
      onDidChangeWorkspaceFolders(handler) { api.changed = handler; },
      onDidOpenTextDocument(handler) { api.opened = handler; },
    },
    connect: () => callbacks['kicooper.connect'](),
    stop: () => callbacks['kicooper.disconnect'](),
  };
  const ext = register(api, { subscriptions: [] }, async (id, text, signal) => {
    api.calls.push(['prepare', id, text]);
    api.signal = signal;
    return async () => {
      api.calls.push(['readReply', id]);
      return api.answer || '结果 🐾';
    };
  });
  t.after(() => ext.dispose());
  return api;
}

async function socket(t, code) {
  assert.match(code, /^KCP1:\d+:[a-f0-9]{32}:[a-f0-9]{32}$/);
  const [, port, key, proof] = code.split(':');
  assert.notEqual(key, proof);
  const connection = net.connect(Number(port), '127.0.0.1');
  t.after(() => connection.destroy());
  await once(connection, 'connect');
  const lines = createInterface({ input: connection })[Symbol.asyncIterator]();
  return {
    connection, key, proof,
    send: value => connection.write(JSON.stringify(value) + '\n'),
    next: async () => {
      const line = await lines.next();
      return line.done ? null : JSON.parse(line.value);
    },
  };
}

async function pair(t, code) {
  const peer = await socket(t, code);
  peer.send({ type: 'hello', key: peer.key });
  assert.deepEqual(await peer.next(), { type: 'ready', proof: peer.proof });
  return peer;
}

test('a single paired client can request separately approved, fresh text sessions', async t => {
  const api = mockIDE(t);
  assert.equal(api.code, undefined);
  await api.connect();
  assert.deepEqual(api.pairing, { modal: true, detail: api.code });
  assert.match(api.status, /等待配对/);
  const peer = await pair(t, api.code);
  assert.match(api.status, /已连接/);
  for (const [id, text] of [['1', '中文\n🗺️'], ['2', 'Second request']]) {
    // A UTF-8 codepoint may span TCP reads.
    const bytes = Buffer.from(JSON.stringify(frame(text, id)) + '\n');
    const split = bytes.indexOf(Buffer.from(text[0])) + 1;
    peer.connection.write(bytes.subarray(0, split));
    peer.connection.write(bytes.subarray(split));
    assert.deepEqual(await peer.next(), approved(id));
    assert.deepEqual(api.calls, [[CREATE], ['prepare', 'sess_' + id, text]]);
    peer.send(submit(id));
    assert.deepEqual(await peer.next(), { type: 'result', id: id.repeat(32), text: '结果 🐾' });
    assert.equal(api.warnings.at(-1).choice, '允许本次请求');
    assert.deepEqual(api.warnings.at(-1).options, { modal: true, detail: text });
    assert.deepEqual(api.calls.splice(0), [
      [CREATE], ['prepare', 'sess_' + id, text], [SUBMIT, 'sess_' + id, text], ['readReply', 'sess_' + id],
    ]);
  }
  assert.equal(api.warnings.length, 3);
  api.stop();
  assert.equal(await peer.next(), null);
  assert.equal(api.status, null);
});

test('no pairing outside a local, empty Kiro window with both commands', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'kicooper-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, 'note.txt'), 'private');
  for (const mutate of [
    api => { api.env.appName = 'Visual Studio Code'; },
    api => { api.env.remoteName = 'ssh-remote'; },
    api => { api.supported = [CREATE]; },
    api => { api.workspace.workspaceFolders = [{ uri: { scheme: 'file', fsPath: dir } }]; },
    api => { api.workspace.textDocuments = [{ uri: { scheme: 'untitled' } }]; },
    api => { api.window.tabGroups.all = [{ tabs: [{ input: { uri: { scheme: 'file' } } }] }]; },
  ]) {
    const api = mockIDE(t);
    mutate(api);
    await api.connect();
    assert.equal(api.code, undefined);
    assert.deepEqual(api.warnings, []);
    assert.equal(api.errors.length, 1);
    assert.ok(!api.errors[0].includes(dir));
  }
});

test('canceling copy closes the listener, changing workspace drops the pairing', async t => {
  const api = mockIDE(t);
  api.cancelCopy = true;
  await api.connect();
  assert.equal(api.code, undefined);
  assert.equal(api.status, null);
  api.cancelCopy = false;
  await api.connect();
  const peer = await pair(t, api.code);
  api.opened({ uri: { scheme: 'file' } });
  assert.equal(await peer.next(), null);
});

test('an initially empty local folder must still be empty after approval', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'kicooper-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const api = mockIDE(t);
  api.workspace.workspaceFolders = [{ uri: { scheme: 'file', fsPath: dir } }];
  api.approve = async () => {
    await writeFile(join(dir, 'file'), 'private');
    return true;
  };
  await api.connect();
  const peer = await pair(t, api.code);
  peer.send(frame('text'));
  assert.deepEqual(await peer.next(), error('unsupported'));
  assert.deepEqual(api.calls, []);
  assert.equal(await peer.next(), null);
});

test('wrong keys and stalled handshakes do not consume or extend the pairing', async t => {
  const relay = createBridge(assert.fail, () => {}, { helloMs: 100 });
  t.after(relay.dispose);
  await relay.start();
  const code = relay.code();
  const bad = await socket(t, code);
  bad.send({ type: 'hello', key: bad.proof });
  assert.equal(await bad.next(), null);
  const slow = await socket(t, code);
  assert.equal(await slow.next(), null);
  assert.equal(relay.code(), code);
  const peer = await pair(t, code);
  assert.equal(relay.code(), undefined);
  await assert.rejects(socket(t, code), { code: 'ECONNREFUSED' });
  relay.dispose();
  assert.equal(await peer.next(), null);
});

test('pairing expires permanently even with an open candidate', async t => {
  const relay = createBridge(assert.fail, () => {}, { pairMs: 500 });
  t.after(relay.dispose);
  await relay.start();
  const waiting = await socket(t, relay.code());
  assert.equal(await waiting.next(), null);
  assert.equal(relay.code(), undefined);
});

test('malformed UTF-8, invalid IDs and extra arguments never reach confirmation', async t => {
  for (const bytes of [
    Buffer.from([0xff, 10]),
    Buffer.from(JSON.stringify(frame('request', 'x')) + '\n'),
    Buffer.from(JSON.stringify({ ...frame('request'), model: 'other' }) + '\n'),
  ]) {
    const api = mockIDE(t);
    await api.connect();
    const peer = await pair(t, api.code);
    peer.connection.write(bytes);
    assert.equal(await peer.next(), null);
    assert.equal(api.warnings.length, 1);
    assert.deepEqual(api.calls, []);
  }
});

test('decline never executes a command, and duplicate request IDs close the connection', async t => {
  const api = mockIDE(t);
  api.approve = async () => false;
  await api.connect();
  const peer = await pair(t, api.code);
  peer.send(frame('request'));
  assert.deepEqual(await peer.next(), error('declined'));
  peer.send(frame('replay'));
  assert.equal(await peer.next(), null);
  assert.deepEqual(api.calls, []);
});

test('the app must confirm the same turn after user approval or nothing is submitted', async t => {
  for (const invalid of [null, submit('2'), { ...submit(), text: 'replacement' }, approved()]) {
    const api = mockIDE(t);
    await api.connect();
    const peer = await pair(t, api.code);
    peer.send(frame('private'));
    assert.deepEqual(await peer.next(), approved());
    if (invalid) peer.send(invalid);
    else peer.connection.end(); // Kicooper dropped the socket after an account switch.
    assert.equal(await peer.next(), null);
    assert.deepEqual(api.calls, [[CREATE], ['prepare', 'sess_1', 'private']]);
    assert.ok(api.signal.aborted);
  }
});

test('a submit message sent before approval invalidates the pairing', async t => {
  const api = mockIDE(t);
  let release;
  const waiting = new Promise(resolve => {
    api.approve = () => new Promise(accept => { release = accept; resolve(); });
  });
  await api.connect();
  const peer = await pair(t, api.code);
  peer.send(frame('not yet confirmed'));
  await waiting;
  peer.send(submit());
  assert.equal(await peer.next(), null);
  release(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(api.calls, []);
});

test('disconnect and concurrent requests discard late approvals', async t => {
  for (const busy of [true, false]) {
    const api = mockIDE(t);
    let release;
    const waiting = new Promise(resolve => {
      api.approve = () => new Promise(accept => { release = accept; resolve(); });
    });
    await api.connect();
    const peer = await pair(t, api.code);
    peer.send(frame('approve?'));
    await waiting;
    assert.match(api.status, /请求处理中/);
    if (busy) {
      peer.send(frame('second', '2'));
      assert.deepEqual(await peer.next(), error('failed', '2'));
      assert.equal(await peer.next(), null);
    } else {
      peer.connection.end();
      assert.equal(await peer.next(), null);
    }
    release(true);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(api.calls, []);
  }
});

test('a canceled or timed-out running turn cannot return a late result', async t => {
  for (const cancel of [false, true]) {
    let signal, finish, started;
    const running = new Promise(resolve => { started = resolve; });
    const relay = createBridge((_, s) => new Promise(resolve => {
      signal = s;
      finish = resolve;
      started();
    }), () => {}, { turnMs: cancel ? 2000 : 50 });
    t.after(relay.dispose);
    await relay.start();
    const peer = await pair(t, relay.code());
    peer.send(frame('text'));
    if (cancel) {
      await running;
      relay.dispose();
    } else assert.deepEqual(await peer.next(), error('timeout'));
    assert.equal(await peer.next(), null);
    assert.ok(signal.aborted);
    finish('late private data');
  }
});

test('unsupported inputs, tool responses and IDE errors fail closed without private details', async t => {
  for (const [text, code] of [['bad\0text', 'unsupported'], ['🗺'.repeat(16385), 'unsupported'],
    ['read #[[file:notes.txt]]', 'unsupported'],
    ['tool', 'tools'], ['unknown', 'failed'], ['too long', 'unsupported']]) {
    const api = mockIDE(t);
    api.submit = () => {
      if (text === 'too long') api.answer = 'a'.repeat(4 * 1024 * 1024 + 1);
      else throw Object.assign(new Error('private'), { code: text === 'tool' ? 'tools' : 'private' });
    };
    await api.connect();
    const peer = await pair(t, api.code);
    peer.send(frame(text));
    const reachesKiro = ['tool', 'unknown', 'too long'].includes(text);
    if (reachesKiro) {
      assert.deepEqual(await peer.next(), approved());
      peer.send(submit());
    }
    assert.deepEqual(await peer.next(), error(code));
    assert.equal(await peer.next(), null);
    assert.equal(api.errors.length, 1);
    assert.doesNotMatch(api.errors[0], /private|notes\.txt/);
    if (!reachesKiro) assert.deepEqual(api.calls, []);
  }
});
