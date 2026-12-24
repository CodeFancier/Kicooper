'use strict';
const net = require('node:net');
const { randomBytes, timingSafeEqual } = require('node:crypto');

const MAX_LINE = 512 * 1024;
const MAX_PROMPT = 64 * 1024;
const MAX_REPLY = 4 * 1024 * 1024;
const HEX = /^[0-9a-f]{32}$/;
const REASONS = new Set(['declined', 'unsupported', 'failed', 'timeout', 'tools']);
const utf8 = new TextDecoder('utf-8', { fatal: true });
const encode = value => JSON.stringify(value) + '\n';

function validPrompt(value) {
  return typeof value === 'string' && value.trim().length > 0 &&
    Buffer.byteLength(value) <= MAX_PROMPT && !value.includes('#[[') &&
    !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f\u202a-\u202e\u2066-\u2069\ud800-\udfff]/u.test(value);
}

// One approval creates one short-lived listener. Once paired, the sole
// connection owns this bridge. Dropping it cancels any outstanding approval.
function createBridge(run, status, { pairMs = 120_000, helloMs = 5_000, turnMs = 270_000 } = {}) {
  const server = net.createServer(accept);
  server.maxConnections = 8;
  const candidates = new Set();
  const seen = new Set();
  let peer, key, proof, expiry, active;
  let closed = false;

  function closeListener() {
    clearTimeout(expiry);
    key = proof = undefined;
    for (const candidate of candidates) candidate.destroy();
    candidates.clear();
    if (server.listening) server.close();
  }

  function dispose(lastMessage) {
    if (closed) return;
    closed = true;
    closeListener();
    if (active) {
      clearTimeout(active.timer);
      active.controller.abort();
      active.ack?.reject(new Error());
      active = undefined;
    }
    if (peer) {
      if (lastMessage) {
        peer.end(encode(lastMessage));
        peer.destroySoon();
      } else peer.destroy();
    }
    status('closed', lastMessage?.reason);
  }

  function handle(message) {
    const { type, id, text } = message;
    if (type === 'submit') {
      if (!active?.ack || id !== active.id || Object.keys(message).length !== 2) return dispose();
      const { resolve } = active.ack;
      active.ack = undefined;
      active.authorized = true;
      resolve();
      return;
    }
    if (type !== 'prompt' || typeof id !== 'string' || !HEX.test(id) ||
        Object.keys(message).length !== 3 || seen.has(id) || seen.size >= 65536) {
      return dispose();
    }
    if (active) return dispose({ type: 'error', id, reason: 'failed' });
    if (!validPrompt(text)) return dispose({ type: 'error', id, reason: 'unsupported' });
    seen.add(id);
    const controller = new AbortController();
    const timer = setTimeout(() => dispose({ type: 'error', id, reason: 'timeout' }), turnMs);
    active = { controller, timer, id };
    // The app must recheck the account after the modal and before the
    // approved prompt leaves the extension. A disconnect rejects this wait.
    function confirmAccount() {
      return new Promise((resolve, reject) => {
        if (closed || peer.destroyed || active?.id !== id || active.ack || active.authorized) {
          return reject(new Error());
        }
        active.ack = { resolve, reject };
        peer.write(encode({ type: 'approved', id }));
      });
    }
    status('running');
    void (async () => {
      try {
        const result = await run(text, controller.signal, confirmAccount);
        if (closed) return;
        if (!active.authorized || typeof result !== 'string' || !result.trim() || Buffer.byteLength(result) > MAX_REPLY) {
          return dispose({ type: 'error', id, reason: 'unsupported' });
        }
        peer.write(encode({ type: 'result', id, text: result }));
      } catch (error) {
        if (closed) return;
        const reason = REASONS.has(error?.code) ? error.code : 'failed';
        const reply = { type: 'error', id, reason };
        if (reason !== 'declined') return dispose(reply);
        peer.write(encode(reply));
      }
      clearTimeout(timer);
      active = undefined;
      status('connected');
    })();
  }

  function accept(socket) {
    if (closed || peer || socket.remoteAddress !== '127.0.0.1') return socket.destroy();
    candidates.add(socket);
    const timer = setTimeout(() => socket.destroy(), helloMs);
    function disconnected() {
      clearTimeout(timer);
      candidates.delete(socket);
      if (peer === socket) dispose();
    }
    socket.on('error', disconnected);
    socket.on('end', disconnected);
    socket.on('close', disconnected);

    // One bounded buffer even if the client dribbles out individual bytes.
    let buffer = Buffer.alloc(256), size = 0;
    socket.on('data', chunk => {
      if (closed || socket.destroyed) return;
      const end = chunk.indexOf(10);
      // The protocol never pipelines prompts or pre-sends one with hello.
      const length = end < 0 ? chunk.length : end;
      if ((active && !active.ack && end < 0) || size + length > buffer.length ||
          (end !== -1 && end !== chunk.length - 1)) {
        return socket.destroy();
      }
      chunk.copy(buffer, size, 0, length);
      size += length;
      if (end < 0) return;
      let message;
      try {
        message = JSON.parse(utf8.decode(buffer.subarray(0, size)));
      } catch {
        return socket.destroy();
      }
      buffer.fill(0, 0, size);
      size = 0;
      if (!message || typeof message !== 'object') return socket.destroy();
      if (peer === socket) return handle(message);
      if (peer || message.type !== 'hello' || Object.keys(message).length !== 2 ||
          typeof message.key !== 'string' || !HEX.test(message.key) ||
          !timingSafeEqual(Buffer.from(message.key), Buffer.from(key))) return socket.destroy();
      clearTimeout(timer);
      candidates.delete(socket);
      buffer = Buffer.alloc(MAX_LINE);
      peer = socket;
      peer.write(encode({ type: 'ready', proof }));
      closeListener();
      status('connected');
    });
  }

  function start() {
    return new Promise((resolve, reject) => {
      if (closed || key || peer) return reject(new Error());
      server.on('error', () => { dispose(); reject(new Error()); });
      server.listen(0, '127.0.0.1', () => {
        if (closed) { closeListener(); return reject(new Error()); }
        key = randomBytes(16).toString('hex');
        proof = randomBytes(16).toString('hex');
        expiry = setTimeout(() => dispose(), pairMs);
        status('waiting');
        resolve();
      });
    });
  }
  return {
    start,
    code: () => key ? `KCP1:${server.address().port}:${key}:${proof}` : undefined,
    dispose: () => dispose(),
  };
}

module.exports = { createBridge };
