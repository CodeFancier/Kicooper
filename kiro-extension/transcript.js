'use strict';

const { constants, promises: fs } = require('node:fs');
const { homedir } = require('node:os');
const { basename, join } = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { TextDecoder } = require('node:util');

const MAX_BYTES = 4 * 1024 * 1024;
const MAX_EVENTS = 8192;

function fail(code = 'unsupported') {
  throw Object.assign(new Error(code), { code });
}

// Filesystem and parser errors may contain paths or message text.
async function safe(fn) {
  try {
    return await fn();
  } catch (error) {
    if (['unsupported', 'tools', 'failed', 'timeout'].includes(error?.code)) throw error;
    fail('failed');
  }
}

async function stat(path) {
  try {
    return await fs.lstat(path);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    return null;
  }
}

function sameFile(a, b) {
  return a.dev === b.dev && a.ino === b.ino;
}

// Enumerate only the workspace buckets. Never list other sessions or try
// another session based on recency, workspace, title or matching prompt.
async function locate(home, sessionId) {
  const kiro = join(home, '.kiro');
  const root = join(kiro, 'sessions');
  for (const dir of [home, kiro, root]) {
    const meta = await stat(dir);
    if (!meta) return null; // The first session may be created lazily.
    if (!meta.isDirectory()) fail();
  }
  let found = null;
  let count = 0;
  for await (const bucket of await fs.opendir(root)) {
    if (++count > 256 || bucket.isSymbolicLink()) fail();
    if (!bucket.isDirectory() || bucket.name === 'cli') continue;
    const dir = join(root, bucket.name, sessionId);
    const meta = await stat(dir);
    if (!meta) continue;
    if (found || !meta.isDirectory() || basename(await fs.realpath(dir)) !== sessionId) fail();
    found = { dir, meta };
  }
  return found;
}

async function snapshot(dir) {
  const path = join(dir, 'messages.jsonl');
  const meta = await stat(path);
  if (!meta) return null;
  if (!meta.isFile() || meta.nlink !== 1 || meta.size > MAX_BYTES) fail();
  const file = await fs.open(path, constants.O_RDONLY | (constants.O_NOFOLLOW || 0));
  try {
    const opened = await file.stat();
    if (!sameFile(meta, opened) || !opened.isFile() || opened.nlink !== 1 || opened.size > MAX_BYTES) fail();
    const bytes = Buffer.alloc(opened.size);
    let offset = 0;
    while (offset < bytes.length) {
      const { bytesRead } = await file.read(bytes, offset, bytes.length - offset, offset);
      if (!bytesRead) fail();
      offset += bytesRead;
    }
    const after = await stat(path);
    if (!after || !sameFile(after, opened) || !after.isFile() || after.nlink !== 1) fail();
    return { meta, bytes, growing: after.size !== bytes.length };
  } finally {
    await file.close();
  }
}

function present(value) {
  return value != null && (!Array.isArray(value) || value.length !== 0);
}

// Kiro IDE v2 events are append-only. A partial last line may still be flushing.
// Only a single, completed, text-only turn can contribute a reply.
function parse(bytes, sessionId, text, beforeSend) {
  let raw;
  try {
    raw = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    if (beforeSend) fail();
    return null;
  }
  const lines = raw.split('\n', MAX_EVENTS + 1);
  if (lines.length > MAX_EVENTS) fail();
  let started = false, user, execution, answer, done = false;
  for (const [index, line] of lines.entries()) {
    if (!line.trim()) continue;
    let event;
    try {
      event = JSON.parse(line);
    } catch {
      if (!beforeSend && index === lines.length - 1) return null;
      fail();
    }
    const p = event?.payload;
    if (typeof p?.type !== 'string' ||
        [event.sessionId, p.sessionId].some(id => id != null && id !== sessionId)) fail();
    if (beforeSend && !['session_start', 'session_metadata'].includes(p.type)) fail();
    if (/^tool/i.test(p.type) || /^tool/i.test(p.operationType) ||
        ['toolCalls', 'tool_calls', 'tools', 'usedTools', 'toolCall', 'function_call'].some(key =>
          present(p[key]))) fail('tools');
    if (p.error || p.success === false || ['failed', 'aborted', 'cancelled'].includes(p.status)) fail('failed');
    switch (p.type) {
      case 'session_start':
        if (started || user) fail();
        started = true;
        break;
      case 'usage_summary':
        if (!execution || (p.status != null && p.status !== 'success')) fail('failed');
        if (p.promptTurnSummaries != null) {
          if (!Array.isArray(p.promptTurnSummaries)) fail();
          if (p.promptTurnSummaries.some(summary => present(summary?.usedTools))) fail('tools');
        }
        if (p.executionId != null && p.executionId !== execution) fail();
        break;
      case 'session_metadata':
        if (p.executionId != null && p.executionId !== execution) fail();
        break;
      case 'user':
        if (user || p.content !== text || present(p.images) || present(p.documents)) fail();
        user = p;
        break;
      case 'turn_start':
        if (!user || execution || typeof p.executionId !== 'string' || !p.executionId.trim()) fail();
        if (user.executionId != null && user.executionId !== p.executionId) fail();
        execution = p.executionId;
        break;
      case 'assistant':
        if (!execution || done || p.executionId !== execution) fail();
        if (p.operationType === 'Reasoning') break;
        if (p.operationType !== 'Say' || typeof p.content !== 'string') fail();
        if (/<tool_use\b/i.test(p.content)) fail('tools');
        answer = p.content;
        break;
      case 'turn_end':
        if (!execution || done || p.executionId !== execution) fail();
        if (p.stopReason !== 'end_turn' || !answer?.trim()) fail('failed');
        done = true;
        break;
      default:
        fail();
    }
  }
  return done ? answer : null;
}

// Called after sessions.create and before sessions.sendPrompt. Some IDE builds
// create the session directory only when the first prompt is submitted.
async function prepareSession(sessionId, text, signal, { home = homedir(), flushMs = 5000 } = {}) {
  return safe(async () => {
    if (signal?.aborted) fail('timeout');
    if (typeof sessionId !== 'string' || !/^sess_[a-zA-Z0-9_-]{1,160}$/.test(sessionId) ||
        typeof text !== 'string' || !text.trim() || Buffer.byteLength(text) > MAX_BYTES) fail();
    const earliest = Date.now() - 30_000;
    let session = await locate(home, sessionId);
    if (session && session.meta.birthtimeMs < earliest) fail();
    const initial = session && await snapshot(session.dir);
    if (initial) {
      if (initial.growing) fail();
      parse(initial.bytes, sessionId, text, true);
    }
    if (signal?.aborted) fail('timeout');
    return () => safe(async () => {
      const until = Date.now() + flushMs;
      do {
        if (signal?.aborted) fail('timeout');
        const current = await locate(home, sessionId);
        if (session && (!current || current.dir !== session.dir || !sameFile(session.meta, current.meta))) fail();
        if (current) {
          if (current.meta.birthtimeMs < earliest) fail();
          session = current;
          const file = await snapshot(current.dir);
          if (initial && (!file || !sameFile(initial.meta, file.meta) ||
              !file.bytes.subarray(0, initial.bytes.length).equals(initial.bytes))) fail();
          if (file && !file.growing) {
            const reply = parse(file.bytes, sessionId, text, false);
            if (signal?.aborted) fail('timeout');
            if (reply !== null) return reply;
          }
        }
        if (Date.now() >= until) fail('timeout');
        await delay(100, undefined, { signal }).catch(() => fail('timeout'));
      } while (Date.now() < until);
      fail('timeout');
    });
  });
}

module.exports = { prepareSession };
