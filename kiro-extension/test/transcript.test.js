'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const { join } = require('node:path');
const { tmpdir } = require('node:os');
const { prepareSession } = require('../transcript');

const id = 'sess_abc-123';
const prompt = '问题\n第二行';
const start = { type: 'session_start', agentType: 'vibe' };
const user = { type: 'user', content: prompt, images: [], documents: [] };
const turn = { type: 'turn_start', executionId: 'turn' };
const say = { type: 'assistant', executionId: 'turn', operationType: 'Say', content: '最终回复' };
const end = { type: 'turn_end', executionId: 'turn', stopReason: 'end_turn' };
const success = [user, turn, say, end];

function events(...payloads) {
  return payloads.map(payload => JSON.stringify({ payload })).join('\r\n') + '\r\n';
}

async function fixture(t) {
  const home = await fs.mkdtemp(join(tmpdir(), 'kicooper-test-'));
  t.after(() => fs.rm(home, { recursive: true, force: true }));
  const root = join(home, '.kiro', 'sessions');
  const dir = join(root, 'a4739c', id);
  const file = join(dir, 'messages.jsonl');
  function prepare({ sessionId = id, signal, flushMs = 0 } = {}) {
    return prepareSession(sessionId, prompt, signal, { home, flushMs });
  }
  return { home, root, dir, file, prepare };
}

test('returns only the last Say after exactly one matching successful turn', async t => {
  const { dir, file, prepare } = await fixture(t);
  await fs.mkdir(dir, { recursive: true });
  await fs.writeFile(file, events(start, { type: 'session_metadata' }));
  const read = await prepare();
  await fs.appendFile(file, events(user, turn,
    { ...say, operationType: 'Reasoning', content: 'private' },
    { ...say, content: 'initial' }, say,
    { type: 'usage_summary', executionId: 'turn', status: 'success', promptTurnSummaries: [{ usedTools: [] }] },
    end).trimEnd());
  assert.equal(await read(), say.content);
});

test('polls for a lazily created session and a partial trailing record', async t => {
  const { root, dir, file, prepare } = await fixture(t);
  await fs.mkdir(join(root, 'a4739c', 'sess_unrelated'), { recursive: true });
  await fs.writeFile(join(root, 'a4739c', 'sess_unrelated', 'messages.jsonl'), events(...success));
  const read = await prepare({ flushMs: 1800 });
  const pending = read();
  await fs.mkdir(dir, { recursive: true });
  const data = events(start, ...success);
  await fs.writeFile(file, data.slice(0, -9));
  await new Promise(resolve => setTimeout(resolve, 150));
  await fs.appendFile(file, data.slice(-9));
  assert.equal(await pending, say.content);
});

test('rejects invalid IDs, preexisting messages and duplicate session locations', async t => {
  const { root, dir, file, prepare } = await fixture(t);
  for (const sessionId of ['', 'sess_', '../sess_other', 'sess_../escape', 'sess_..\\escape', 'sess_abc:stream', 'abc']) {
    await assert.rejects(prepare({ sessionId }), { code: 'unsupported' });
  }
  await fs.mkdir(dir, { recursive: true });
  for (const data of [events(...success), events(user), events(say), '{"payload":']) {
    await fs.writeFile(file, data);
    await assert.rejects(prepare(), { code: 'unsupported' });
  }
  await fs.writeFile(file, '');
  const read = await prepare();
  await fs.mkdir(join(root, 'b97ba1', id), { recursive: true });
  await assert.rejects(read(), { code: 'unsupported' });
  await assert.rejects(prepare(), { code: 'unsupported' });
});

test('never returns partial, mixed, failed or unrelated answers', async t => {
  const { dir, file, prepare } = await fixture(t);
  await fs.mkdir(dir, { recursive: true });
  for (const [payloads, code] of [
    [[user, turn, say], 'timeout'],
    [[user, turn, { ...say, operationType: 'Reasoning' }, end], 'failed'],
    [[user, turn, say, { ...end, stopReason: 'cancelled' }], 'failed'],
    [[...success, { type: 'usage_summary', status: 'aborted' }], 'failed'],
    [[{ ...user, content: 'different' }, turn, say, end], 'unsupported'],
    [[{ ...user, executionId: 'wrong' }, turn, say, end], 'unsupported'],
    [[user, turn, { ...say, sessionId: 'sess_unrelated' }, end], 'unsupported'],
    [[user, turn, { ...say, operationType: 'Unexpected' }, end], 'unsupported'],
    [[user, turn, { ...say, executionId: 'wrong' }, end], 'unsupported'],
    [[user, turn, say, { ...end, executionId: 'wrong' }], 'unsupported'],
    [[turn, say, end], 'unsupported'],
    [[...success, user], 'unsupported'],
    [[user, turn, { type: 'tool_call' }, say, end], 'tools'],
    [[user, turn, { type: 'tool_result' }, say, end], 'tools'],
    [[user, turn, { ...say, toolCalls: [{}] }, end], 'tools'],
    [[...success, { type: 'usage_summary', promptTurnSummaries: [{ usedTools: ['write'] }] }], 'tools'],
    [[user, turn, { ...say, content: '<tool_use>run</tool_use>' }, end], 'tools'],
  ]) {
    await fs.writeFile(file, '');
    const read = await prepare();
    await fs.appendFile(file, events(...payloads));
    await assert.rejects(read(), { code, message: code });
  }
});

test('rejects symlinked directories, hardlinked files and replaced prefixes', async t => {
  const { root, dir, file, prepare } = await fixture(t);
  const target = join(root, 'a4739c', 'sess_elsewhere');
  await fs.mkdir(target, { recursive: true });
  const alias = join(root, 'b9287d');
  await fs.symlink(target, alias, process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(prepare(), { code: 'unsupported' });
  await fs.unlink(alias);
  await fs.symlink(target, dir, process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(prepare(), { code: 'unsupported' });
  await fs.unlink(dir);
  await fs.mkdir(dir);
  const other = join(target, 'messages.jsonl');
  await fs.writeFile(other, events(...success));
  await fs.link(other, file);
  await assert.rejects(prepare(), { code: 'unsupported' });
  await fs.unlink(file);
  await fs.writeFile(file, events(start));
  const read = await prepare();
  await fs.writeFile(file, events(...success));
  await assert.rejects(read(), { code: 'unsupported' });
});

test('enforces size bounds, cancellation and a finite flush timeout', async t => {
  const { dir, file, prepare } = await fixture(t);
  const read = await prepare();
  await assert.rejects(read(), { code: 'timeout' });
  const controller = new AbortController();
  const cancelled = await prepare({ signal: controller.signal, flushMs: 1800 });
  controller.abort();
  await assert.rejects(cancelled(), { code: 'timeout' });
  await assert.rejects(prepare({ signal: controller.signal }), { code: 'timeout' });
  await fs.mkdir(dir, { recursive: true });
  await fs.writeFile(file, '');
  await fs.truncate(file, 4 * 1024 * 1024 + 1);
  await assert.rejects(prepare(), { code: 'unsupported' });
});
