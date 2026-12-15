#!/usr/bin/env node
// thinread-dsh-ask: send a question about what Thinread shows to a chat of a
// running DeepSeek Harness web host (`dsh web` with dsh-acp-server mounted).
// The conversation itself continues in the browser tab; nothing waits here
// for the answer.
//
//   thinread-dsh-ask send REQUEST.json   send the question Thinread wrote
//   thinread-dsh-ask list BOOK           chats to pick from, as JSON
//   thinread-dsh-ask pin BOOK SESSION    make SESSION the book's chat
//
// Each book (absolute file path) has one current chat: the one `pin` chose,
// else the one its last question went to. A question with "new_chat" starts
// a new chat and makes it the book's chat. The book -> chat map lives in
// ~/.local/share/thinread/dsh-chats.json.
//
// Config: DSH_ACP_URL (default http://127.0.0.1:3080); token from
// DSH_ACP_TOKEN or ~/.dsh/acp-token. Errors go to stderr as one line, which
// Thinread shows in its status bar; the exit status is non-zero.

import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const HOME = os.homedir();
const DSH_HOME = process.env.DSH_HOME || path.join(HOME, '.dsh');
const URL_BASE = (process.env.DSH_ACP_URL || 'http://127.0.0.1:3080').replace(/\/+$/, '');
const DATA_HOME = process.env.XDG_DATA_HOME || path.join(HOME, '.local/share');
const CACHE_HOME = process.env.XDG_CACHE_HOME || path.join(HOME, '.cache');
const STATE_FILE = path.join(DATA_HOME, 'thinread', 'dsh-chats.json');
// The agent's working folder: page images it makes go here, because /tmp is
// emptied between its commands.
const AGENT_DIR = path.join(CACHE_HOME, 'thinread', 'ask');
// Text beyond these is cut: one page is enough context, and the agent can
// open the file itself for more.
const MAX_SELECTION = 12000;
const MAX_CONTEXT = 6000;

class Failure extends Error {}

// THINREAD_ASK_DEBUG=1 prints each step's time to stderr.
const started = Date.now();
const debug = (what) => {
  if (process.env.THINREAD_ASK_DEBUG) process.stderr.write(`[${Date.now() - started} ms] ${what}\n`);
};

function token() {
  const env = process.env.DSH_ACP_TOKEN;
  if (env) return env.trim();
  try {
    return fs.readFileSync(path.join(DSH_HOME, 'acp-token'), 'utf8').trim();
  } catch {
    throw new Failure(`no ACP token: set DSH_ACP_TOKEN or write ${DSH_HOME}/acp-token`);
  }
}

/* ------------------------------------------------------------------ */
/* state: book -> chats                                                */
/* ------------------------------------------------------------------ */

function readState() {
  try {
    const state = JSON.parse(fs.readFileSync(STATE_FILE, 'utf8'));
    if (state && typeof state.books === 'object') return state;
  } catch {}
  return { books: {} };
}

function writeState(state) {
  fs.mkdirSync(path.dirname(STATE_FILE), { recursive: true });
  const temp = `${STATE_FILE}.${process.pid}.tmp`;
  fs.writeFileSync(temp, JSON.stringify(state, null, 1));
  fs.renameSync(temp, STATE_FILE);
}

function bookEntry(state, book) {
  const entry = state.books[book] || (state.books[book] = { current: null, introduced: [] });
  if (!Array.isArray(entry.introduced)) entry.introduced = [];
  // chat id -> hash of the instructions it was last given
  if (!entry.instructed || typeof entry.instructed !== 'object') entry.instructed = {};
  return entry;
}

/* ------------------------------------------------------------------ */
/* ACP over HTTP: POST /acp for requests, GET /acp/stream for answers  */
/* ------------------------------------------------------------------ */

class Connection {
  constructor() {
    this.token = token();
    this.cid = null;
    this.seq = 0;
    this.pending = new Map();
    this.abort = new AbortController();
  }

  headers(extra = {}) {
    const headers = { Authorization: `Bearer ${this.token}`, ...extra };
    if (this.cid) headers['Acp-Connection-Id'] = this.cid;
    return headers;
  }

  async open() {
    let response;
    try {
      response = await fetch(`${URL_BASE}/acp`, {
        method: 'POST',
        headers: this.headers({ 'Content-Type': 'application/json' }),
        body: JSON.stringify({
          jsonrpc: '2.0', id: 'init', method: 'initialize',
          params: { protocolVersion: 1, clientCapabilities: {} },
        }),
        signal: AbortSignal.timeout(10000),
      });
    } catch {
      throw new Failure(`DeepSeek Harness is not reachable at ${URL_BASE}: start it with "dsh web"`);
    }
    if (response.status === 401) throw new Failure(`the ACP token was refused: check ${DSH_HOME}/acp-token`);
    this.cid = response.headers.get('acp-connection-id');
    const body = await response.json().catch(() => null);
    if (!this.cid) throw new Failure(`DeepSeek Harness gave no ACP connection (HTTP ${response.status})`);
    if (body && body.error) throw new Failure(`initialize: ${body.error.message}`);
    this.capabilities = body && body.result && body.result.agentCapabilities;
    // The host may hold the stream's headers back until its first event, so
    // don't wait for them: answers wait in the stream until it is read.
    const listening = this.listen().catch((error) => { this.streamError = error; });
    await Promise.race([listening, new Promise((resolve) => setTimeout(resolve, 300))]);
    if (this.streamError) throw this.streamError;
  }

  async listen() {
    const response = await fetch(`${URL_BASE}/acp/stream`, {
      headers: this.headers({ Accept: 'text/event-stream' }),
      signal: this.abort.signal,
    });
    debug('stream open');
    if (!response.ok) throw new Failure(`ACP stream refused (HTTP ${response.status})`);
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    (async () => {
      let buffer = '';
      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let newline;
          while ((newline = buffer.indexOf('\n')) >= 0) {
            const line = buffer.slice(0, newline).replace(/\r$/, '');
            buffer = buffer.slice(newline + 1);
            const data = line.match(/^data:\s*(.+)$/);
            if (data) this.deliver(data[1]);
          }
        }
      } catch {}
      for (const [, waiter] of this.pending) waiter.reject(new Failure('ACP stream closed'));
      this.pending.clear();
    })();
  }

  deliver(text) {
    let message;
    try { message = JSON.parse(text); } catch { return; }
    if (!message || message.id === undefined) return;
    const waiter = this.pending.get(String(message.id));
    if (!waiter) return;
    this.pending.delete(String(message.id));
    if (message.error) waiter.reject(new Failure(message.error.message || 'request failed'));
    else waiter.resolve(message.result);
  }

  async call(method, params, timeoutMs = 60000) {
    debug(`-> ${method}`);
    const id = String(++this.seq);
    const answer = new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
    const timer = setTimeout(() => this.deliver(JSON.stringify({ id, error: { message: `${method} timed out` } })), timeoutMs);
    try {
      const response = await fetch(`${URL_BASE}/acp`, {
        method: 'POST',
        headers: this.headers({ 'Content-Type': 'application/json' }),
        body: JSON.stringify({ jsonrpc: '2.0', id, method, params }),
        signal: AbortSignal.timeout(timeoutMs),
      });
      // An answer may come back inline instead of on the stream.
      const text = await response.text();
      if (text.trim().startsWith('{')) this.deliver(text);
      const result = await answer;
      debug(`<- ${method} ${JSON.stringify(result).slice(0, 120)}`);
      return result;
    } catch (error) {
      this.pending.delete(id);
      throw error instanceof Failure ? error : new Failure(`${method}: ${error.message}`);
    } finally {
      clearTimeout(timer);
    }
  }

  // Leaving disposes nothing the browser needs: chats this connection opened
  // are released when their turn ends, and the browser reopens them.
  async close() {
    this.abort.abort();
    if (!this.cid) return;
    await fetch(`${URL_BASE}/acp`, {
      method: 'DELETE', headers: this.headers(), signal: AbortSignal.timeout(3000),
    }).catch(() => {});
  }
}

/* ------------------------------------------------------------------ */
/* prompts                                                             */
/* ------------------------------------------------------------------ */

const isDjvu = (file) => /\.(djvu|djv)$/i.test(file);

// The instructions sent with a chat's first question about a book: the ones
// Thinread sends (its Settings window's "AI instructions"), else these.
function intro(file) {
  const tools = isDjvu(file) ? 'ddjvu or djvutxt' : 'pdftoppm or pdftotext';
  return [
    "I'm reading a book in Thinread, a PDF and DjVu reader, and sending you questions from it. We continue the conversation here.",
    "Each question gives the book's file and my page. That is the page's position in the file, not the number printed on it. "
      + `Open any page you need, with ${tools} for example. Save page images in the current folder, because /tmp is emptied between commands. `
      + "Don't change my files. Before saying the book is wrong, check the page.",
    'Use markdown, with LaTeX math in $...$ or $$...$$.',
  ].join('\n\n');
}

const cut = (text, limit) => (text.length > limit ? `${text.slice(0, limit)} …[cut]` : text);
const quote = (text) => text.trim().split('\n').map((line) => `> ${line}`).join('\n');

const instructionsOf = (request) => {
  const text = typeof request.instructions === 'string' ? request.instructions.trim() : '';
  return text || intro(request.file);
};
const hash = (text) => crypto.createHash('sha256').update(text).digest('hex').slice(0, 16);

// introduce: null, 'first' or 'changed'.
function promptText(request, introduce, imageSent) {
  const parts = [];
  if (introduce === 'changed') parts.push(`My instructions have changed. From now on:\n\n${instructionsOf(request)}`, '---');
  else if (introduce) parts.push(instructionsOf(request), '---');
  parts.push(request.question.trim());
  const pages = request.last_page && request.last_page !== request.page
    ? `pages ${request.page}–${request.last_page}` : `page ${request.page}`;
  parts.push(`I am reading "${request.file}", ${pages} of the file.`);
  const selection = (request.selection || '').trim();
  const context = (request.context || '').trim();
  if (request.image) {
    parts.push(imageSent
      ? `The attached image is the area I selected on ${pages}.`
      : `I selected an area on ${pages}, but its image could not be attached (the current model takes no images): open the page to see it.`);
    if (selection) parts.push(`Text layer inside that area:\n\n${quote(cut(selection, MAX_SELECTION))}`);
  } else if (selection) {
    parts.push(`Passage from ${pages}:\n\n${quote(cut(selection, MAX_SELECTION))}`);
  }
  if (context && context !== selection) {
    parts.push(request.image || selection
      ? `Surrounding text on this page, context only (do not quote it back unless needed):\n\n${quote(cut(context, MAX_CONTEXT))}`
      : `The page I'm on, from its text layer:\n\n${quote(cut(context, MAX_CONTEXT))}`);
  }
  return parts.join('\n\n');
}

/* ------------------------------------------------------------------ */
/* send                                                                */
/* ------------------------------------------------------------------ */

const missing = (error) => /unknown session|not found|no such session/i.test(String(error && error.message));

async function waitUntilRunning(conn, sessionId, status) {
  for (let tries = 0; status !== 'running' && tries < 40; tries++) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    const result = await conn.call('dsh/sessions/wait', { sessionId, timeoutMs: 0 }, 10000).catch(() => null);
    status = result && result.status;
    if (result && result.idle && !result.status) return; // already answered
  }
}

function pruneImages() {
  const week = Date.now() - 7 * 24 * 3600 * 1000;
  for (const name of fs.readdirSync(AGENT_DIR)) {
    if (!/^thinread-ask-.*\.png$/.test(name)) continue;
    const file = path.join(AGENT_DIR, name);
    try { if (fs.statSync(file).mtimeMs < week) fs.unlinkSync(file); } catch {}
  }
}

async function send(requestFile) {
  const request = JSON.parse(fs.readFileSync(requestFile, 'utf8'));
  if (!request.file || !request.question) throw new Failure('the request names no file or question');
  fs.mkdirSync(AGENT_DIR, { recursive: true });
  pruneImages();

  const state = readState();
  const book = bookEntry(state, request.file);
  const conn = new Connection();
  await conn.open();
  try {
    const images = !!(conn.capabilities && conn.capabilities.promptCapabilities
      && conn.capabilities.promptCapabilities.image);
    let image = null;
    if (request.image) {
      // Keep a copy where the agent works, so it can look at it again later.
      const kept = path.join(AGENT_DIR, `thinread-ask-${Date.now()}.png`);
      fs.copyFileSync(request.image, kept);
      if (images) image = fs.readFileSync(kept).toString('base64');
    }

    const fresh = async () => {
      const created = await conn.call('session/new', { cwd: AGENT_DIR, mcpServers: [] });
      return created.sessionId;
    };
    let sessionId = !request.new_chat && book.current ? book.current : await fresh();

    const wanted = hash(instructionsOf(request));
    const blocks = () => {
      const given = book.instructed[sessionId];
      const introduce = given === wanted ? null
        : given || book.introduced.includes(sessionId) ? 'changed' : 'first';
      const list = [{ type: 'text', text: promptText(request, introduce, image !== null) }];
      debug(`instructions: ${introduce || 'already given'}; prompt starts: ${list[0].text.slice(0, 60).replace(/\n/g, ' ')}`);
      if (image) list.push({ type: 'image', mimeType: 'image/png', data: image });
      list.push({ type: 'resource_link', uri: `file://${request.file}`, name: path.basename(request.file) });
      return list;
    };

    let ack;
    try {
      ack = await conn.call('dsh/sessions/prompt', { sessionId, prompt: blocks() });
    } catch (error) {
      if (!missing(error)) throw error;
      // The book's chat was deleted in the harness: start another.
      sessionId = await fresh();
      ack = await conn.call('dsh/sessions/prompt', { sessionId, prompt: blocks() });
    }
    book.current = sessionId;
    if (!book.introduced.includes(sessionId)) book.introduced.push(sessionId);
    book.instructed[sessionId] = wanted;
    writeState(state);
    // Disconnecting before the turn runs would let the host unload the chat.
    await waitUntilRunning(conn, sessionId, ack && ack.status);
    const note = request.image && !image ? ' (without the image: the model takes none)' : '';
    process.stdout.write(`Sent to DeepSeek Harness${note}: continue in your browser\n`);
  } finally {
    await conn.close();
  }
}

/* ------------------------------------------------------------------ */
/* list and pin: read dsh's projection cache, not the server           */
/* ------------------------------------------------------------------ */

function sessionLogs() {
  const root = path.join(DSH_HOME, 'sessions');
  const logs = new Map();
  for (const dir of safeReaddir(root)) {
    for (const id of safeReaddir(path.join(root, dir))) {
      logs.set(id, path.join(root, dir, id, 'session.v4.jsonl.zstd'));
    }
  }
  return logs;
}

function safeReaddir(dir) {
  try { return fs.readdirSync(dir); } catch { return []; }
}

const mtime = (file) => { try { return fs.statSync(file).mtimeMs; } catch { return 0; } };

function chats() {
  const cache = path.join(DSH_HOME, 'storages/session_projcache/sessions');
  const logs = sessionLogs();
  const out = [];
  for (const name of safeReaddir(cache)) {
    const id = name.endsWith('.json') ? name.slice(0, -5) : null;
    if (!id || !logs.has(id)) continue;
    let record = {};
    try { record = JSON.parse(fs.readFileSync(path.join(cache, name), 'utf8')).record || {}; } catch {}
    const identity = record.identity || {};
    if (identity.parentSession) continue; // subagents
    const title = record.rows && record.rows.title && record.rows.title.val;
    out.push({
      id,
      title: typeof title === 'string' && title.trim() ? title.trim().replace(/\s+/g, ' ') : '(untitled)',
      active: Math.max(mtime(path.join(cache, name)), mtime(logs.get(id))),
    });
  }
  return out.sort((a, b) => b.active - a.active);
}

function ago(ms) {
  const s = (Date.now() - ms) / 1000;
  if (s < 60) return 'now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

// The book's chats first (current one on top), then other recent chats.
function list(file) {
  const book = readState().books[file] || { current: null, introduced: [] };
  const mine = new Set(book.introduced || []);
  const all = chats();
  const rank = (chat) => (chat.id === book.current ? 0 : mine.has(chat.id) ? 1 : 2);
  const rows = all
    .filter((chat) => rank(chat) < 2 || all.indexOf(chat) < 40)
    .sort((a, b) => rank(a) - rank(b) || b.active - a.active)
    .map((chat) => ({
      id: chat.id,
      title: chat.title,
      ago: ago(chat.active),
      current: chat.id === book.current,
      book: mine.has(chat.id),
    }));
  process.stdout.write(`${JSON.stringify(rows)}\n`);
}

function pin(file, id) {
  if (!id) throw new Failure('pin needs a chat id');
  const state = readState();
  bookEntry(state, file).current = id;
  writeState(state);
  process.stdout.write('This book now asks in the chosen chat\n');
}

/* ------------------------------------------------------------------ */

const [command, ...args] = process.argv.slice(2);
try {
  if (command === 'send' && args[0]) await send(args[0]);
  else if (command === 'list' && args[0]) list(path.resolve(args[0]));
  else if (command === 'pin' && args[0]) pin(path.resolve(args[0]), args[1]);
  else throw new Failure('usage: thinread-dsh-ask send REQUEST.json | list BOOK | pin BOOK SESSION');
  process.exit(0);
} catch (error) {
  process.stderr.write(`${error instanceof Failure ? error.message : `dsh-ask: ${error.stack || error}`}\n`);
  process.exit(1);
}
