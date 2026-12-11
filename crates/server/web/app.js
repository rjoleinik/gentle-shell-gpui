// Gentle Shell on the phone: the host's sessions across every machine, by
// state; a session's conversation; and new sessions. It speaks the host
// server's HTTP API: Server-Sent Events in (api/events, api/session) and JSON
// POSTs out (api/command, api/answer, api/open, api/bot-create), plus api/browse.
// Agent text is untrusted: it only ever reaches the page as text nodes.

import { h, append, icon, s } from './dom.js';
import { markdown, setCopyLabels } from './rich.js';
import { surface, snapshotOf, eventMessage, kindName, diffBlock } from './surfaces.js';

// Absent when the unit tests import the pure helpers below; they give their
// own with `useShell`.
let screen = globalThis.document?.getElementById('screen');
let banner = globalThis.document?.getElementById('banner');
export function useShell(root, bar) {
  screen = root;
  banner = bar;
}

// The phone's own words come from the catalog the host puts in the page
// (crates/core/locales, `phone.ui.*`); a text the catalog lacks reads as its key.
let words = null;
export function useTexts(catalog) {
  words = catalog;
  setCopyLabels({ copy: ui('copy_code'), copied: ui('copied') });
}
function ui(name, vars = {}) {
  const text = (words || botTexts)?.[`phone.ui.${name}`] ?? name;
  return Object.entries(vars).reduce((out, [k, v]) => out.replaceAll(`{${k}}`, String(v)), text);
}

// ---------------------------------------------------------------------------
// Formatting

function basename(path) {
  if (!path) return '';
  const trimmed = String(path).replace(/[\\/]+$/, '');
  return trimmed.split(/[\\/]/).pop() || trimmed || '/';
}

function clip(text, max) {
  const line = String(text);
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

function firstLine(text, max = 120) {
  return clip(String(text || '').trim().split('\n')[0] || '', max);
}

function plural(n, one, many = `${one}s`) {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

// A unix-ms time a Date can hold; anything else reads as an unknown time.
export function validTime(ms) {
  return typeof ms === 'number' && Number.isFinite(ms) && Math.abs(ms) <= 8.64e15;
}
const UNKNOWN_TIME = 'unknown time';

export function ago(ms) {
  if (!validTime(ms)) return UNKNOWN_TIME;
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 10) return 'now';
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const hours = Math.floor(m / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

function clock(ms) {
  if (!validTime(ms)) return UNKNOWN_TIME;
  const at = new Date(ms);
  const time = at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  if (at.toDateString() === new Date().toDateString()) return time;
  return `${at.toLocaleDateString([], { month: 'short', day: 'numeric' })} ${time}`;
}

function elapsed(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

// "Last seen 10:02", or nothing for a machine that never answered.
function lastSeen(machine) {
  return machine.lastSeen ? ui('last_seen', { time: clock(machine.lastSeen) }) : '';
}

// Said once: "Not reachable · Last seen 10:02", or just "Not reachable".
function unreachableText(machine) {
  return [ui('not_reachable'), lastSeen(machine)].filter(Boolean).join(' · ');
}

// A line of markdown as plain words, for a card's one line of text.
export function plainLine(text) {
  return String(text || '').trim().split('\n').map((l) => l.replace(/^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)/, '')
    .replace(/(\*\*|__|~~)(.+?)\1/g, '$2').replace(/[*`]/g, '').replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1').trim()).find(Boolean) || '';
}

// A folder or a path, its leaf strong and the rest quiet; cut at its start when long.
// `leaf` false shows only the folder it is in, for a row that names the leaf itself.
function pathView(path, leaf = true) {
  const trimmed = String(path).replace(/[\\/]+$/, '');
  const at = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  return h('span', { class: 'path', title: String(path) }, h('bdi', {}, trimmed.slice(0, at + 1), leaf ? h('b', {}, trimmed.slice(at + 1) || trimmed) : null));
}

const OS = { macos: 'macOS', darwin: 'macOS', linux: 'Linux', windows: 'Windows' };
function osName(os) {
  return OS[String(os || '').toLowerCase()] || os || '';
}
function osIcon(os) {
  const name = String(os || '').toLowerCase();
  if (name === 'windows') return 'desk';
  if (name === 'macos' || name === 'darwin') return 'laptop';
  return 'server';
}

// ---------------------------------------------------------------------------
// Host connection: the machines and their sessions

export const state = {
  machines: null, // null until the first `machines` event
  linked: false, // the events stream is open
  tried: false, // a connection attempt finished, either way
  openShown: false, // the Open group, folded until asked
  filter: null, // the machine the Inbox shows, or all
  latest: new Map(), // `${machine}\n${session}` -> {lead, code} seen in its records
};

const key = (machine, session) => `${machine}\n${session}`;
const sessionHref = (machine, session) =>
  `#/s/${encodeURIComponent(machine)}/${encodeURIComponent(session)}`;

function hostMachine() {
  return (state.machines || []).find((m) => m.host) || null;
}
function hostName() {
  return hostMachine()?.name || 'the host';
}
function findSession(machineId, sessionId) {
  const machine = (state.machines || []).find((m) => m.id === machineId) || null;
  const session = machine?.sessions?.find((s) => s.id === sessionId) || null;
  return { machine, session };
}

// One EventSource with automatic reconnection. The browser retries on its
// own after a dropped connection; when it gives up (an HTTP error), retry
// with backoff, and right away when the phone comes back online or to the
// foreground.
// `onLink(up, refusals)` counts the refusals since the stream last opened.
function stream(url, handlers, onLink) {
  let source = null;
  let timer = 0;
  let retry = 0;
  let refusals = 0;
  let stopped = false;
  const open = () => {
    clearTimeout(timer);
    if (stopped) return;
    source?.close();
    source = new EventSource(url);
    source.addEventListener('open', () => {
      retry = 0;
      refusals = 0;
      onLink(true, 0);
    });
    source.addEventListener('error', () => {
      const refused = source.readyState === EventSource.CLOSED;
      if (refused) refusals++;
      onLink(false, refusals);
      if (refused && !stopped) {
        timer = setTimeout(open, Math.min(15000, 1000 * 2 ** retry++));
      }
    });
    for (const [name, handle] of Object.entries(handlers)) {
      source.addEventListener(name, (event) => {
        let data;
        try {
          data = JSON.parse(event.data);
        } catch {
          return;
        }
        handle(data);
      });
    }
  };
  const revive = () => {
    if (!stopped && (!source || source.readyState === EventSource.CLOSED)) open();
  };
  open();
  return {
    revive,
    close() {
      stopped = true;
      clearTimeout(timer);
      source?.close();
    },
  };
}

// An inbox card's latest action holds only while its session keeps the state
// and since it was seen under.
function forgetStaleLatest(before, after) {
  const sessions = (list) => new Map((list || []).flatMap((m) => (m?.sessions || []).map((s) => [key(m.id, s.id), s])));
  const was = sessions(before);
  const now = sessions(after);
  for (const k of [...state.latest.keys()]) {
    const prev = was.get(k);
    const next = now.get(k);
    if (prev && (!next || next.state !== prev.state || next.since !== prev.since)) state.latest.delete(k);
  }
}

let events = null; // the host's machines stream, opened by boot()
function openEvents() {
  return stream(
    'api/events',
    {
      machines(list) {
        if (!Array.isArray(list)) return;
        forgetStaleLatest(state.machines, list);
        state.machines = list;
        state.linked = true;
        state.tried = true;
        showBanner();
        view?.machines?.(list);
      },
    },
    (up) => {
      const changed = state.linked !== up;
      state.linked = up;
      state.tried = true;
      showBanner();
      // What is on screen is the last the host said: redraw it dimmed and still.
      if (changed && state.machines) view?.machines?.(state.machines);
    },
  );
}

function reviveAll() {
  events?.revive();
  view?.revive?.();
}

// The host's link is down after it was tried: what the screens hold is stale.
const isStale = () => !state.linked && state.tried;

function showBanner() {
  let text = null;
  if (isStale()) {
    text = state.machines
      ? `Disconnected from ${hostName()}. Reconnecting…`
      : "Can't reach the host. Retrying…";
  } else if (view?.streamDown?.()) {
    text = 'Lost this session’s live updates. Reconnecting…';
  }
  banner.hidden = !text;
  banner.replaceChildren(...(text ? [icon('off'), h('span', {}, text)] : []));
  screen?.classList?.toggle('stale', isStale());
}

// ---------------------------------------------------------------------------
// POSTs and GETs, with the host's refusal as the error

async function request(url, body) {
  let response;
  try {
    response = await fetch(url, body === undefined
      ? { headers: { accept: 'application/json' } }
      : { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  } catch {
    throw new Error(`Couldn't reach ${hostName()}. Check the connection and try again.`);
  }
  let data = null;
  try {
    data = await response.json();
  } catch {
    // An empty or non-JSON body; the status says the rest.
  }
  if (!response.ok || data?.success === false || data?.error || data?.type === 'error') {
    const error = new Error(data?.error || data?.message || `${hostName()} answered ${response.status} ${response.statusText}`.trim());
    error.status = response.status;
    error.refused = response.ok && typeof data?.error === 'string';
    throw error;
  }
  return data;
}

// A Desktop request (`method`, `params`) to Gentle Shell's extension in a
// session: its `data`, or the extension's refusal as the error.
async function desktop(machine, session, method, params = {}) {
  const answer = await request('api/desktop', { machine, session, method, params });
  if (answer?.ok === false) throw new Error(answer.error?.message || answer.error?.code || `${method} failed`);
  return answer?.data ?? null;
}

// A bottom sheet over the screen (full screen with `full`), closed by its
// button, the backdrop or Escape. The page behind is inert and Tab stays in
// the sheet. It answers its close function.
let sheetOpen = null;
const FOCUSABLE = 'button, [href], input, textarea, select, [tabindex]:not([tabindex="-1"])';
export function openSheet(title, content, { full = false, footer = null } = {}) {
  sheetOpen?.();
  const back = h('div', { class: `sheet-back${full ? ' full' : ''}` });
  const body = h('div', { class: 'sheet-body' });
  append(body, content);
  const app = document.querySelector('.app');
  const behind = [...(app.children || [])].filter((el) => !el.inert);
  const close = () => {
    back.remove();
    document.removeEventListener('keydown', onKey);
    for (const el of behind) el.inert = false;
    if (sheetOpen === close) sheetOpen = null;
    opener?.focus?.();
  };
  const onKey = (event) => {
    if (event.key === 'Escape') {
      close();
    } else if (event.key === 'Tab') {
      const stops = [...back.querySelectorAll(FOCUSABLE)].filter((el) => !el.disabled && !el.hidden);
      if (!stops.length) return;
      const at = document.activeElement;
      if (event.shiftKey && (at === stops[0] || at === heading)) {
        event.preventDefault();
        stops.at(-1).focus();
      } else if (!event.shiftKey && at === stops.at(-1)) {
        event.preventDefault();
        stops[0].focus();
      }
    }
  };
  const opener = document.activeElement;
  const heading = h('h2', { tabindex: '-1' }, title);
  const shell = h('section', { class: 'sheet', role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
    h('span', { class: 'grab', 'aria-hidden': 'true' }),
    h('header', {}, heading, h('button', { class: 'iconbtn', type: 'button', 'aria-label': 'Close', onclick: close }, icon('x'))),
    body);
  // A sheet with a footer keeps its one action out of the scroll, as the
  // screen's own footer does.
  if (footer) shell.append(footer);
  back.append(shell);
  back.addEventListener('click', (e) => {
    if (e.target === back) close();
  });
  document.addEventListener('keydown', onKey);
  for (const el of behind) el.inert = true;
  app.append(back);
  heading.focus();
  sheetOpen = close;
  return { close, body };
}

// The magnifier a search row shows: the page's sprite has no search icon.
function magnifier() {
  return s('svg', { class: 'i', 'aria-hidden': 'true', viewBox: '0 0 24 24' },
    s('circle', { cx: '11', cy: '11', r: '7' }), s('path', { d: 'm16.5 16.5 4 4' }));
}

// A sheet's list with the search row on top: the reader types, the rows narrow
// as they go, and the count says how many are left in words. `groups` is
// [{label, rows}] where a row is {text, node}: a group keeps its header while
// one of its rows is shown, and a query that matches nothing is its own state.
function searchable({ search, noun, headline, every, groups }) {
  const input = h('input', { type: 'search', placeholder: search, 'aria-label': search, autocomplete: 'off' });
  const clear = h('button', { class: 'iconbtn', type: 'button', 'aria-label': 'Clear the search', hidden: true, onclick: reset }, icon('x'));
  const count = h('p', { class: 'count', role: 'status', 'aria-live': 'polite' });
  const asked = h('p', {});
  const empty = h('div', { class: 'no-match', hidden: true }, h('h3', {}, headline), asked,
    h('button', { class: 'btn', type: 'button', onclick: reset }, every));
  const blocks = groups.map((group) => {
    const list = h('ul', { class: 'opts' }, group.rows.map((row) => row.node));
    return { rows: group.rows, block: group.label ? h('div', { class: 'grp' }, h('h3', { class: 'eyebrow' }, group.label), list) : list };
  });
  const total = groups.reduce((sum, group) => sum + group.rows.length, 0);

  function draw() {
    const text = input.value.trim();
    const needle = text.toLowerCase();
    let shown = 0;
    for (const { block, rows } of blocks) {
      let here = 0;
      for (const row of rows) {
        const hit = !needle || row.text.toLowerCase().includes(needle);
        row.node.hidden = !hit;
        if (hit) here += 1;
      }
      shown += here;
      block.hidden = !here;
    }
    empty.hidden = !(needle && !shown);
    clear.hidden = !text;
    asked.textContent = `Nothing here is called “${text}”.`;
    count.textContent = needle ? `${shown} of ${total} ${noun} · matching “${text}”` : `${total} ${noun}`;
  }

  function reset() {
    input.value = '';
    draw();
    input.focus();
  }

  input.addEventListener('input', draw);
  draw();
  return [
    h('div', { class: 'find', role: 'search' }, h('label', {}, magnifier(), input), clear),
    count,
    blocks.map(({ block }) => block),
    empty,
  ];
}

// A picked or pasted image as a prompt's `images` carry it, base64. One
// larger than IMAGE_SIDE px a side, or heavier than 1.5 MB, is redrawn at
// most that size as JPEG; any other keeps its type and bytes.
const IMAGE_SIDE = 1600;
const IMAGE_TYPES = new Set(['image/png', 'image/jpeg', 'image/webp', 'image/gif']);
async function readImage(file) {
  if (!IMAGE_TYPES.has(file.type)) throw new Error(`${file.name || 'That file'} isn't a PNG, JPEG, WebP or GIF image.`);
  const dataUrl = (blob) => new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error('Couldn’t read the image.'));
    reader.readAsDataURL(blob);
  });
  let blob = file;
  let type = file.type;
  try {
    const bitmap = await createImageBitmap(file);
    const scale = Math.min(1, IMAGE_SIDE / Math.max(bitmap.width, bitmap.height));
    if (scale < 1 || file.size > 1.5e6) {
      const canvas = document.createElement('canvas');
      canvas.width = Math.round(bitmap.width * scale);
      canvas.height = Math.round(bitmap.height * scale);
      canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      type = 'image/jpeg';
      blob = await new Promise((resolve) => canvas.toBlob(resolve, type, 0.85));
    }
    bitmap.close?.();
  } catch {
    // A format the browser can't draw (an animated GIF): sent as it is.
  }
  const url = await dataUrl(blob);
  return { type: 'image', mimeType: type, data: url.slice(url.indexOf(',') + 1), url };
}

// Whether a subagent or a background process is still going.
const isLiveAgent = (a) => /run|queue|start|active/i.test(String(a?.status || ''));
const isLiveJob = (j) => /run/i.test(String(j?.status || ''));

const percentText = (p) => (typeof p === 'number' && Number.isFinite(p) ? `${Math.round(p)}%` : '—');
const money = (n) => (typeof n === 'number' && Number.isFinite(n) ? `$${n.toFixed(n < 1 ? 3 : 2)}` : '');
const count = (n) => (typeof n === 'number' && Number.isFinite(n) ? n.toLocaleString() : '—');

// ---------------------------------------------------------------------------
// Router

let view = null; // the current screen: {machines?, revive?, streamDown?, leave?}
let firstRoute = true;

// The hash's path segments; a malformed escape leads to the inbox.
export function routeParts(hash) {
  try {
    return String(hash).replace(/^#\/?/, '').split('/').filter(Boolean).map(decodeURIComponent);
  } catch {
    return [];
  }
}

function route() {
  view?.leave?.();
  view = null;
  const parts = routeParts(location.hash);
  if (parts[0] === 's' && parts.length === 3) view = conversation(parts[1], parts[2]);
  else if (parts[0] === 'machines') view = machinesScreen();
  else if (parts[0] === 'bots' && parts.length === 3 && botTexts) {
    view = botsScreen(screen, botTexts, { machine: parts[1], bot: parts[2] });
    view.machines(state.machines);
  } else if ((parts[0] === 'all-bots' || parts[0] === 'bots') && botTexts) {
    view = botsOverview(screen, botTexts);
    view.machines(state.machines);
  } else if (parts[0] === 'settings') view = settingsScreen();
  else if (parts[0] === 'stats') view = statsScreen();
  else view = inbox();
  screen.setAttribute('lang', parts[0] === 'bots' || parts[0] === 'all-bots' ? botLang : 'en');
  showBanner();
  if (!firstRoute) screen.querySelector('h1')?.focus();
  firstRoute = false;
}

function backLink() {
  return h('a', { class: 'back', href: '#/', 'aria-label': 'Back to Inbox' }, icon('back'));
}

function navbar(title) {
  return h('header', { class: 'navbar' }, backLink(), h('h1', { tabindex: '-1' }, title), h('span', { class: 'pad' }));
}

// Replace a region's children, keeping focus on the element with the same
// data-key when it is still there.
function refill(region, children) {
  const focused = document.activeElement?.closest?.('[data-key]');
  const keep = focused && region.contains(focused) ? focused.dataset.key : null;
  region.replaceChildren();
  append(region, children);
  if (keep) [...region.querySelectorAll('[data-key]')].find((el) => el.dataset.key === keep)?.focus();
}

function every(ms, fn) {
  const id = setInterval(fn, ms);
  return () => clearInterval(id);
}

// ---------------------------------------------------------------------------
// 1 · Inbox by state

const GROUPS = [
  { id: 'need', states: ['waiting'], icon: 'error' },
  { id: 'error', states: ['error'], icon: 'error' },
  { id: 'working', states: ['working'], icon: 'mark' },
  // A machine that does not answer: its sessions, dimmed and still.
  { id: 'offline', states: [], icon: 'off' },
  // Idle but still open: ready for a message, not over.
  { id: 'open', states: ['idle'], icon: 'inbox', collapsible: true },
];

// The inbox group of a session state; an unknown state counts as open.
export function groupOf(sessionState) {
  return GROUPS.find((g) => g.states.includes(sessionState))?.id || 'open';
}

const sinceOf = (session) => (validTime(session.since) ? session.since : 0);

const STATE_WORDS = {
  waiting: 'Waiting for you',
  working: 'Working…',
  idle: 'Open · ready for a message',
  error: 'Stopped with an error',
};

// A state as one pill, always a word as well as a mark. A group with no word
// of its own (a bot's resting assignment) draws no pill.
const TAGS = { need: 'tag_need', error: 'tag_error', working: 'tag_working', offline: 'tag_offline', open: 'tag_open' };
export function stateTag(group) {
  if (!TAGS[group]) return null;
  return h('span', { class: `st ${group}` }, h('span', { 'aria-hidden': 'true', class: 'mk' }, stateMark(group)), ui(TAGS[group]));
}

export function inbox() {
  const badge = h('span', { class: 'ct', hidden: true });
  const inboxLink = h('a', { class: 'tab', href: '#/', 'aria-current': 'page' }, ui('nav_inbox'), badge);
  const sub = h('span', { class: 'sub' });
  const filters = h('div', { class: 'flt', role: 'group', 'aria-label': ui('filter_label'), hidden: true });
  const list = h('div', { class: 'scroll' });
  screen.replaceChildren(
    h('header', { class: 'topbar' },
      h('h1', { tabindex: '-1' }, ui('nav_inbox'), sub),
      h('a', { class: 'pri', href: '#/machines', 'aria-label': ui('new_session') }, h('span', {}, icon('plus', 'm'), ui('new_session')))),
    h('nav', { class: 'seg', 'aria-label': ui('sections') }, inboxLink, sectionLinks(botTexts)),
    filters,
    h('main', { 'aria-label': 'Sessions by state' }, list),
  );

  const draw = () => {
    const stale = isStale();
    if (!state.machines) {
      badge.hidden = true;
      filters.hidden = true;
      sub.textContent = '';
      refill(list, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Loading sessions…'));
      return;
    }
    if (state.filter && !state.machines.some((m) => m.id === state.filter)) state.filter = null;
    const everything = [];
    for (const machine of state.machines) for (const session of machine.sessions || []) everything.push({ machine, session });
    const need = everything.filter((x) => x.session.state === 'waiting').length;
    const working = everything.filter((x) => x.session.state === 'working').length;
    badge.hidden = need === 0;
    badge.textContent = String(need);
    inboxLink.setAttribute('aria-label', need ? `${ui('nav_inbox')}, ${ui(need === 1 ? 'need_one' : 'need_many', { n: need })}` : ui('nav_inbox'));
    sub.textContent = [need ? ui(need === 1 ? 'need_one' : 'need_many', { n: need }) : '', working ? ui('working_n', { n: working }) : ''].filter(Boolean).join(' · ');

    // One machine, or all of them.
    filters.hidden = state.machines.length < 2;
    refill(filters, [
      filterButton(null, ui('filter_all'), null),
      ...state.machines.map((m) => filterButton(m.id, m.status === 'unreachable' ? `${m.name} · ${ui('group_offline')}` : m.name, m.status === 'unreachable' ? 'off' : 'on')),
    ]);
    const all = state.filter ? everything.filter((x) => x.machine.id === state.filter) : everything;

    if (state.machines.length === 0) {
      refill(list, h('div', { class: 'empty' },
        h('span', { class: 'tile' }, icon('server')),
        h('h2', {}, 'No machines yet'),
        h('p', {}, 'Add machines in Gentle Shell on a computer, in Settings › Remote access, then make one of them the host.')));
      return;
    }
    const groupFor = (x) => (x.machine.status === 'unreachable' ? 'offline' : groupOf(x.session.state));
    const sections = [];
    const active = all.filter((x) => ['need', 'error', 'working'].includes(groupFor(x))).length;
    if (active === 0) {
      sections.push(h('div', { class: 'empty' },
        h('span', { class: 'tile' }, icon('inbox')),
        h('h2', {}, 'Nothing needs you'),
        h('p', {}, 'Sessions that ask for you, work or finish on any machine show up here.')));
    }
    for (const group of GROUPS) {
      const items = all
        .filter((x) => groupFor(x) === group.id)
        .sort((a, b) => sinceOf(b.session) - sinceOf(a.session));
      if (!items.length) continue;
      const id = `group-${group.id}`;
      const label = h('span', { class: `eyebrow ${group.id}` }, ui(`group_${group.id}`));
      const count = h('span', { class: 'count' }, String(items.length));
      const cards = h('ul', { class: 'cards', id }, items.map((x) => h('li', {}, card(x, stale))));
      if (group.collapsible) {
        cards.hidden = !state.openShown;
        sections.push(h('h2', {}, h('button', {
          class: `shead ${group.id}`, 'aria-expanded': String(state.openShown), 'aria-controls': id, 'data-key': id,
          onclick: () => {
            state.openShown = !state.openShown;
            draw();
          },
        }, icon(group.icon, 'm'), label, count, icon('chev', 'tw'))), cards);
      } else {
        sections.push(h('h2', { class: `shead ${group.id}` }, icon(group.icon, 'm'), label, count), cards);
      }
    }
    refill(list, sections);
  };
  draw();
  const stopTick = every(30000, draw);
  return { machines: draw, leave: stopTick };
}

// One machine of the filter, or all (`id` null).
function filterButton(id, label, link) {
  return h('button', {
    class: 'fb', type: 'button', 'aria-pressed': String(state.filter === id), 'data-key': `filter-${id ?? 'all'}`,
    onclick: () => {
      state.filter = id;
      view?.machines?.(state.machines);
    },
  }, h('span', { class: link === 'off' ? 'off' : '' }, link === 'on' ? h('i', { class: 'dot' }) : link === 'off' ? icon('off', 'm') : null, label));
}

// The sections after Inbox, as text tabs; Bots needs the catalog's text.
export function sectionLinks(texts) {
  return [
    texts && h('a', { class: 'tab', href: '#/all-bots' }, texts['bots.title']),
    h('a', { class: 'tab', href: '#/machines', 'aria-label': ui('machines_label') }, ui('nav_machines')),
    h('a', { class: 'tab', href: '#/stats', 'aria-label': ui('stats_label') }, ui('nav_stats')),
    h('a', { class: 'tab', href: '#/settings' }, ui('nav_settings')),
  ].filter(Boolean);
}

function card({ machine, session }, stale = false) {
  const off = machine.status === 'unreachable';
  const group = off ? 'offline' : groupOf(session.state);
  const title = session.title?.trim() || basename(session.cwd) || 'Untitled session';
  const asleep = session.hibernated === true;
  // Working and Asleep are no longer current when the host goes quiet.
  const shown = stale && (group === 'working' || asleep) ? 'offline' : group;
  const line = actionLine(machine, session);
  return h('a', { class: `card ${group}${off ? ' off' : ''}`, href: sessionHref(machine.id, session.id), 'data-key': key(machine.id, session.id) },
    h('span', { class: 'ct' }, title),
    !session.since || off ? null
      : validTime(session.since) ? h('time', { class: 'tm time', datetime: new Date(session.since).toISOString() }, ago(session.since))
        : h('span', { class: 'tm time' }, UNKNOWN_TIME),
    h('span', { class: 'ca' }, off ? [lastSeen(machine), lastSeen(machine) ? ' · ' : '', line] : line),
    h('span', { class: 'chips' },
      session.cwd ? h('span', { class: 'chip', title: session.cwd }, icon('folder'), basename(session.cwd)) : null,
      h('span', { class: 'chip mac' }, icon(osIcon(machine.os)), machine.name),
      asleep && shown !== 'offline' ? h('span', { class: 'st' }, ui('tag_asleep')) : stateTag(shown)));
}

function stateMark(group, off) {
  if (off || group === 'offline') return icon('off', 'off', 'Not reachable');
  if (group === 'need') return h('span', { class: 'dot need', role: 'img', 'aria-label': 'Needs you' });
  if (group === 'error') return icon('error', 'error', 'Error');
  if (group === 'working') return icon('spin', 'spin', 'Working');
  return h('span', { class: 'dot open', role: 'img', 'aria-label': 'Open' });
}

function actionLine(machine, session) {
  if (session.state === 'error' && session.error) return firstLine(session.error, 160);
  const latest = state.latest.get(key(machine.id, session.id));
  if (latest) return [plainLine(latest.lead), latest.lead && latest.code ? ' ' : '', latest.code ? h('code', {}, latest.code) : ''];
  if (session.state === 'idle' && session.restored) return 'Restored after a restart';
  return STATE_WORDS[session.state] || session.state || '';
}

// ---------------------------------------------------------------------------
// 3 · Conversation

const TOOL_TITLES = { bash: 'Bash', edit: 'Edit', write: 'Write', read: 'Read', grep: 'Grep', find: 'Find', ls: 'List', todo: 'Todo' };
const TOOL_VERBS = { bash: 'Running', edit: 'Editing', write: 'Writing', read: 'Reading', grep: 'Searching', find: 'Finding', ls: 'Listing' };
const DIALOGS = new Set(['confirm', 'select', 'input', 'editor']);
const AGENT_WAKE = '[System-generated Gentle Agents notification, not written by the user]';
const PATH_TOOLS = new Set(['edit', 'write', 'read', 'ls']);
const OUTPUT_LINES = 400;
const GONE_AFTER = 3; // refused session streams before asking whether it still exists

function toolTitle(name) {
  if (TOOL_TITLES[name]) return TOOL_TITLES[name];
  const words = String(name || 'tool').replace(/_/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function toolSubject(name, args) {
  const a = args || {};
  const pick = (...keys) => keys.map((k) => a[k]).find((v) => typeof v === 'string' && v) || '';
  switch (name) {
    case 'bash': return firstLine(pick('command'));
    case 'edit': case 'write': case 'read': case 'ls': return pick('path');
    case 'grep': case 'find': return pick('pattern');
    case 'todo': return pick('action');
    default: return firstLine(pick('path', 'command', 'query', 'url', 'pattern', 'prompt', 'task'));
  }
}

// A tool call's one quiet line, like the desktop app's collapsed tool rows:
// the file name of a path, a command's or prompt's first line, a subagent's
// label.
export function toolLine(item) {
  const result = toolResult(item);
  if (item.kind === 'shell') return { name: 'Shell', subject: firstLine(item.command), result };
  const a = item.args || {};
  if (item.name === 'gentle_ui') {
    const kind = item.details?.kind || a.kind;
    const verb = { show: 'Shown', update: 'Updated', close: 'Closed' }[a.action];
    return {
      name: kindName(kind),
      subject: firstLine(item.details?.title || a.title || a.id || ''),
      result: item.status === 'done' && verb ? { text: verb } : result,
    };
  }
  const line = (v) => (typeof v === 'string' ? firstLine(v) : '');
  const subject = PATH_TOOLS.has(item.name) ? basename(toolSubject(item.name, a))
    : item.name === 'subagent_run' ? line(a.label) || line(a.prompt) || line(a.task) || line(a.agent)
      : toolSubject(item.name, a);
  return { name: toolTitle(item.name), subject, result };
}

function argsText(item) {
  if (item.kind === 'shell') return item.command;
  return Object.entries(item.args || {}).map(([k, v]) => {
    const text = typeof v === 'string' ? v : JSON.stringify(v, null, 2);
    return text.includes('\n') ? `${k}:\n${text}` : `${k}: ${text}`;
  }).join('\n');
}

function textOf(content) {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content.filter((b) => b?.type === 'text').map((b) => b.text || '').join('\n');
}

// A message's or tool result's images, as the desktop shows them: a PNG,
// JPEG, WebP or GIF with its base64 data; any other kind is left out.
function imagesOf(content) {
  return (Array.isArray(content) ? content : [])
    .filter((b) => b?.type === 'image' && IMAGE_TYPES.has(b.mimeType) && typeof b.data === 'string' && b.data)
    .map((b) => ({ mimeType: b.mimeType, data: b.data }));
}

function blocksOf(content) {
  if (typeof content === 'string') return [{ type: 'text', text: content }];
  return (Array.isArray(content) ? content : []).map((b) => ({ type: b?.type, text: b?.text || '' }));
}

function diffCounts(diff) {
  let added = 0;
  let removed = 0;
  for (const line of diff.split('\n')) {
    if (line.startsWith('+')) added++;
    else if (line.startsWith('-')) removed++;
  }
  return [added, removed];
}

// `cargo test` (summed over crates), `node --test`, or a line like
// `Tests: 1 failed, 40 passed` / `=== 20 passed in 1.2s ===`.
export function testSummary(output) {
  const cargo = [...output.matchAll(/test result: \w+\. (\d+) passed; (\d+) failed/g)];
  if (cargo.length) {
    const sum = (i) => cargo.reduce((n, m) => n + Number(m[i]), 0);
    return { passed: sum(1), failed: sum(2) };
  }
  const nodePass = /^# pass (\d+)/m.exec(output);
  const nodeFail = /^# fail (\d+)/m.exec(output);
  if (nodePass) return { passed: Number(nodePass[1]), failed: Number(nodeFail?.[1] || 0) };
  const line = output.split('\n').reverse().find((l) => /\b\d+ passed\b/i.test(l));
  if (!line) return null;
  return {
    passed: Number(/(\d+) passed/i.exec(line)[1]),
    failed: Number(/(\d+) failed/i.exec(line)?.[1] || 0),
  };
}

export function toolResult(tool) {
  if (tool.status === 'running') return { text: 'Running…' };
  const output = tool.output || '';
  const lines = output.split('\n').map((l) => l.trimEnd()).filter(Boolean);
  const failed = tool.status === 'failed';
  if (tool.name === 'bash' || tool.kind === 'shell') {
    const tests = testSummary(output);
    const code = tool.kind === 'shell'
      ? tool.exitCode
      : /(?:exited with code|exit code|exit status)\s*:?\s*(-?\d+)/i.exec(output)?.[1];
    const testText = tests ? `${tests.passed.toLocaleString()} passed · ${tests.failed.toLocaleString()} failed` : '';
    if (failed || (code != null && Number(code) !== 0)) {
      return { text: [code != null ? `Exit code ${code}` : 'Failed', testText].filter(Boolean).join(' · '), tone: 'bad' };
    }
    if (tests) return { text: testText, tone: tests.failed ? 'bad' : 'ok' };
    return { text: lines.length ? clip(lines.at(-1), 160) : 'Done' };
  }
  if (failed) return { text: clip(lines[0] || 'Failed', 160), tone: 'bad' };
  if (tool.name === 'edit' && typeof tool.details?.diff === 'string') {
    const [added, removed] = diffCounts(tool.details.diff);
    return { text: `Added ${plural(added, 'line')}, removed ${removed.toLocaleString()}` };
  }
  if (tool.name === 'write' && typeof tool.args?.content === 'string') {
    return { text: `Wrote ${plural(tool.args.content.split('\n').length, 'line')}` };
  }
  if (tool.name === 'read') return { text: `Read ${plural(output.split('\n').length, 'line')}` };
  return { text: clip(lines[0] || 'Done', 160) };
}

// Pi's edit diff: `+12 text`, `-3 text`, ` 4 context`, and `   ...` gaps.
export function diffRows(diff) {
  return diff.split('\n').filter((l) => l.length).map((line) => {
    const m = /^([+\- ])\s*(\d+)?\s?(.*)$/.exec(line);
    if (!m) return { kind: 'ctx', sign: ' ', num: '', text: line };
    const kind = m[1] === '+' ? 'add' : m[1] === '-' ? 'del' : m[2] ? 'ctx' : 'gap';
    return { kind, sign: m[1] === '-' ? '−' : m[1] === '+' ? '+' : ' ', num: m[2] || '', text: m[3] };
  });
}

// A git unified diff as rows: hunk heads, added, removed and context lines.
// Only the lines before the first hunk are the file's header: a removed
// line that reads `-- comment` stays.
export function unifiedRows(text) {
  const lines = String(text).split('\n');
  if (lines.at(-1) === '') lines.pop();
  const first = lines.findIndex((l) => l.startsWith('@@'));
  return (first < 0 ? lines : lines.slice(first)).map((l) => (l.startsWith('@@')
    ? { kind: 'gap', text: l }
    : { kind: l[0] === '+' ? 'add' : l[0] === '-' ? 'del' : 'ctx', text: l.slice(1) }));
}

// A changed file's diff as the sheet shows it: the diff, and a note when the
// computer cut it short. Never an empty node: `replaceChildren` would print it.
export function diffNodes(data) {
  return [unifiedDiff(data?.diff || ''), data?.truncated ? h('p', { class: 'line' }, 'The diff was cut short; see the rest on the computer.') : null].filter(Boolean);
}

function unifiedDiff(text) {
  const rows = unifiedRows(text);
  if (!rows.length) return h('p', { class: 'line' }, 'No difference.');
  return diffBlock(rows.slice(0, 3000));
}

// The profiles `get_config` answers: their names, the active one, and a
// short line for each (its orchestrator's model and effort).
export function profileList(answer) {
  // `get_config` answers the store's document as `value`.
  const doc = [answer?.value, answer?.data, answer?.document, answer]
    .find((d) => d && typeof d === 'object' && d.profiles && typeof d.profiles === 'object') || {};
  const profiles = doc.profiles || {};
  const names = Object.keys(profiles).sort((a, b) => a.localeCompare(b));
  const active = typeof doc.active === 'string' ? doc.active : null;
  const summary = (name) => {
    const p = profiles[name] || {};
    const agents = Object.keys(p).length;
    const o = p.orchestrator;
    const main = o && typeof o === 'object'
      ? [o.model, o.thinking].filter((x) => typeof x === 'string' && x).join(' · ')
      : 'keeps the session’s model';
    return [main, agents ? plural(agents, 'agent') : ''].filter(Boolean).join(' · ');
  };
  return { names, active, summary };
}

// Whose profiles the Profiles sheet shows: always those of the session's
// own machine, whose Gentle Shell answers, named when it isn't the host the
// phone talks to; and why it can't show them, naming that machine.
export function profilesOf(machine) {
  const there = machine && !machine.host ? machine.name : null;
  return {
    title: there ? `Profiles on ${there}` : 'Profiles',
    loading: there ? `Loading ${there}’s profiles…` : 'Loading profiles…',
    using: (name) => (there ? `Using “${name}” in this session on ${there}.` : `Using “${name}” in this session.`),
    failed: (message) => (there ? `${there} can’t show its profiles here: ${message}` : message),
    empty: there
      ? `No profiles on ${there} yet. Make them in Gentle Shell there.`
      : 'No profiles yet. Make them in Gentle Shell on a computer.',
  };
}

function diffList(rows, label) {
  return h('ul', { class: 'diff', 'aria-label': label },
    rows.map((r) => h('li', { class: r.kind }, h('span', { class: 'ln' }, r.num), h('span', { class: 'sg' }, r.sign), h('span', {}, r.text))));
}

function outputBlock(output) {
  if (!output || !output.trim()) return null;
  let lines = output.replace(/\n+$/, '').split('\n');
  const total = lines.length;
  let note = null;
  if (total > OUTPUT_LINES) {
    lines = lines.slice(-OUTPUT_LINES);
    note = h('p', { class: 'line' }, `Showing the last ${OUTPUT_LINES} of ${total.toLocaleString()} lines`);
  }
  return [note, h('pre', { 'aria-label': 'Output' }, lines.join('\n'))];
}

// The full arguments and output of an expanded tool call.
function toolDetail(item) {
  const diff = item.name === 'edit' && typeof item.details?.diff === 'string' ? diffRows(item.details.diff) : null;
  const input = argsText(item);
  return [
    input ? h('pre', { class: 'in', 'aria-label': 'Arguments' }, input) : null,
    diff ? diffList(diff, 'Diff') : outputBlock(item.output),
  ].flat().filter(Boolean);
}

// Collapsed to one line; a tap shows the arguments and output until tapped
// again. `expanded` holds the open calls' ids, so re-renders keep them open.
function toolRow(item, expanded, reveal) {
  const { name, subject, result } = toolLine(item);
  const key = item.id;
  const detail = h('div', { class: 'tool-detail', id: `tool-${key}` });
  const button = h('button', {
    class: 'tool-line', type: 'button', 'aria-expanded': 'false', 'aria-controls': `tool-${key}`,
    onclick: () => {
      const open = !expanded.has(key);
      show(open);
      if (open) reveal?.(detail);
    },
  },
  h('span', { class: 'b', 'aria-hidden': 'true' }, '●'),
  h('span', { class: 'name' }, name),
  subject ? h('span', { class: 'arg' }, subject) : null,
  h('span', { class: `res ${result.tone || ''}`.trim() }, result.text),
  h('span', { class: 'sr' }, `, ${item.status}`),
  icon('chev', 'tw'));
  function show(open) {
    if (open) expanded.add(key);
    else expanded.delete(key);
    button.setAttribute('aria-expanded', String(open));
    detail.hidden = !open;
    detail.replaceChildren(...(open ? toolDetail(item) : []));
  }
  const row = h('div', { class: `tool ${item.status}` }, button, imageStrip(item.images), detail);
  show(expanded.has(key));
  return row;
}

// Thumbnails of a message's or a tool's images; a tap shows one full size.
function imageStrip(images) {
  if (!images?.length) return null;
  return h('ul', { class: 'shots', 'aria-label': 'Images' }, images.map((img, i) => {
    const src = `data:${img.mimeType};base64,${img.data}`;
    const name = `Image ${i + 1}`;
    return h('li', {}, h('button', {
      class: 'shot', type: 'button', 'aria-label': `Open image ${i + 1}`,
      onclick: () => openSheet(name, h('img', { class: 'shot-full', src, alt: name }), { full: true }),
    }, h('img', { src, alt: name })));
  }));
}

// How the desktop shows an extension's message (`customType`, `details`):
// its title, a badge with its tone, and whether its text is markdown, read
// from the top, or read from the end (a job's output).
export function customLook(kind, details) {
  const d = details && typeof details === 'object' ? details : {};
  switch (kind) {
    case 'gentle-agents.result': {
      const a = d.gentleAgents || {};
      const status = typeof a.status === 'string' ? a.status : '';
      return { title: a.agent || 'Agent answer', badge: status.replace(/_/g, ' '), tone: !status || status === 'completed' ? 'ok' : 'bad', body: 'markdown' };
    }
    case 'gentle-agents.message':
    case 'gentle-agents.orchestrator-message': {
      const agent = d.gentleAgents?.agent;
      return { title: agent ? `Message from ${agent}` : 'Message', badge: '', tone: 'info', body: 'head' };
    }
    case 'gentle-jobs.notice': {
      const j = d.gentleJobs || {};
      const title = j.label || j.command || (j.kind === 'monitor' ? 'Monitor' : 'Background job');
      let tone = '';
      let badge = '';
      if (j.event !== 'events') {
        if (j.status === 'exited' && j.exitCode === 0) [tone, badge] = ['ok', 'Exit code 0'];
        else if (typeof j.exitCode === 'number') [tone, badge] = ['bad', `Exit code ${j.exitCode}`];
        else if (typeof j.status === 'string') [tone, badge] = ['bad', j.status.replace(/_/g, ' ')];
      }
      return { title, badge, tone, body: 'tail' };
    }
    case 'gentle-ui.event': return { title: 'Your edit', badge: '', tone: 'info', body: 'head' };
    case 'gentle-pi.review-preflight': return { title: 'Review preflight', badge: '', tone: 'info', body: 'head' };
    case 'gentle-pi.exploration-budget': return { title: 'Exploration budget', badge: '', tone: 'info', body: 'head' };
    case 'gentle-pi.verifier-settle-reminder': return { title: 'Verification reminder', badge: '', tone: 'warn', body: 'head' };
    default: return { title: kind || 'Note', badge: '', tone: '', body: 'head' };
  }
}

// An extension's message, folded like a tool call: its title, badge and
// first line; a tap shows all of it.
function customRow(item, expanded, reveal) {
  const look = customLook(item.customType, item.details);
  const key = item.id;
  const detail = h('div', { class: 'tool-detail', id: `tool-${key}` });
  const button = h('button', {
    class: 'tool-line', type: 'button', 'aria-expanded': 'false', 'aria-controls': `tool-${key}`,
    onclick: () => {
      const open = !expanded.has(key);
      show(open);
      if (open) reveal?.(detail);
    },
  },
  h('span', { class: `b ${look.tone}`, 'aria-hidden': 'true' }, '●'),
  h('span', { class: 'name' }, look.title),
  h('span', { class: 'arg' }, firstLine(item.text, 160)),
  look.badge ? h('span', { class: `res ${look.tone}` }, look.badge) : null,
  icon('chev', 'tw'));
  function show(open) {
    if (open) expanded.add(key);
    else expanded.delete(key);
    button.setAttribute('aria-expanded', String(open));
    detail.hidden = !open;
    if (!open) return detail.replaceChildren();
    if (look.body === 'markdown') return detail.replaceChildren(h('div', { class: 'md' }, markdown(item.text)));
    const lines = String(item.text).replace(/\n+$/, '').split('\n');
    const shown = look.body === 'tail' ? lines.slice(-OUTPUT_LINES) : lines.slice(0, OUTPUT_LINES);
    detail.replaceChildren(
      lines.length > OUTPUT_LINES ? h('p', { class: 'line' }, `${look.body === 'tail' ? 'The last' : 'The first'} ${OUTPUT_LINES} of ${lines.length.toLocaleString()} lines`) : null,
      h('pre', {}, shown.join('\n')));
  }
  const row = h('div', { class: 'tool custom' }, button, detail);
  show(expanded.has(key));
  return row;
}

// A `todo` call's plan: its tasks ({title, status, note}), or null.
export function todoTasks(tool) {
  const tasks = tool?.name === 'todo' ? tool.details?.gentleTodo?.tasks : null;
  if (!Array.isArray(tasks)) return null;
  return tasks.filter((x) => x && typeof x.title === 'string').map((x) => ({
    title: x.title,
    status: ['pending', 'in_progress', 'done', 'blocked', 'dropped'].includes(x.status) ? x.status : 'pending',
    note: typeof x.note === 'string' ? x.note : '',
  }));
}

// How far a plan is: done of the open ones, and the task in hand (the one in
// progress, else the first still to do).
export function todoProgress(tasks) {
  const counted = tasks.filter((x) => x.status !== 'dropped');
  const done = counted.filter((x) => x.status === 'done').length;
  const current = counted.find((x) => x.status === 'in_progress') || counted.find((x) => x.status === 'pending' || x.status === 'blocked') || null;
  return { done, total: counted.length, current };
}

// `ctx.surfaces` holds the surfaces by id, the latest version of each, and
// `ctx.surfaceCtx(snap)` what a surface sends the reader's edits with.
export function renderItem(item, expanded = new Set(), ctx = {}) {
  switch (item.kind) {
    case 'user':
      return h('div', { class: 'prompt' }, h('div', { class: 'prompt-body' }, h('span', {}, item.text), imageStrip(item.images)));
    case 'assistant': {
      const text = item.blocks.filter((b) => b.type === 'text').map((b) => b.text).join('\n\n').trim();
      if (!text && !item.error) return h('span', { hidden: true });
      return h('div', { class: 'say' }, h('div', { class: 'md' },
        text ? markdown(text) : null,
        item.error ? h('p', { class: 'fail' }, item.error) : null));
    }
    case 'tool':
      if (item.surface && ctx.surfaces?.get(item.surface)) {
        const { snap } = ctx.surfaces.get(item.surface);
        return h('div', { class: 'genui' }, surface(snap, ctx.surfaceCtx?.(snap) || {}));
      }
      return toolRow(item, expanded, ctx.reveal);
    case 'shell':
      return toolRow(item, expanded, ctx.reveal);
    case 'custom':
      return customRow(item, expanded, ctx.reveal);
    case 'notice':
      return h('p', { class: `line ${item.tone || ''}` }, item.text);
    case 'worked':
      return h('p', { class: 'worked' }, `Worked for ${elapsed(item.ms)}`);
    case 'trail':
      // What was decided, left where it was asked: "Approved · 11:06 npm publish".
      return h('div', { class: `trail${item.verb === 'denied' ? ' bad' : ''}`, role: 'status' },
        icon(item.verb === 'approved' || item.verb === 'answered' ? 'check' : 'x', 'm'),
        `${ui(item.verb)} · `,
        validTime(item.at) ? h('time', { class: 'time', datetime: new Date(item.at).toISOString() }, clock(item.at)) : null,
        item.subject ? [' ', h('code', {}, item.subject)] : null);
    default:
      return h('span', { hidden: true });
  }
}

// A session transcript, built from its snapshot and live records. The
// conversation screen renders `items` (re-rendering those in `dirty`, or all
// of them after `reset`); `session()` is its inbox entry and `onLatest(latest)`
// gets the latest action for the inbox card.
export function transcriptModel({ session = () => null, onLatest = () => {} } = {}) {
  const c = {
    items: [],
    tools: new Map(),
    streamIx: null,
    questions: new Map(), // id -> {req, busy, error, done, draft}
    working: false,
    startedAt: null,
    loaded: false,
    ended: null,
    model: null,
    queue: [],
    dirty: new Set(),
    reset: true,
    surfaces: new Map(), // id -> {snap, owner}: the latest of each surface, drawn at its first call
    todo: null, // the agent's plan, its latest `todo` call
    state: null, // what the snapshot said of the agent: model, thinking level
  };

  function push(item) {
    c.items.push(item);
    c.dirty.add(item);
    return item;
  }
  function touch(item) {
    c.dirty.add(item);
  }

  function closeStream() {
    const item = c.items[c.streamIx];
    if (item) {
      item.streaming = false;
      touch(item);
    }
    c.streamIx = null;
  }

  function settleTools() {
    for (const tool of c.tools.values()) {
      if (tool.status === 'running') {
        tool.status = 'failed';
        touch(tool);
      }
    }
  }

  function remember(latest) {
    if (latest) onLatest(latest);
  }

  // What a finished call changes beyond its own line: a surface drawn or
  // updated, the plan.
  function noteTool(tool) {
    if (tool.status !== 'done') return;
    if (tool.name === 'gentle_ui') {
      const snap = snapshotOf(tool.details);
      if (snap) {
        const known = c.surfaces.get(snap.id);
        if (!known) {
          c.surfaces.set(snap.id, { snap, owner: tool });
          tool.surface = snap.id;
        } else if (snap.version >= known.snap.version) {
          known.snap = snap;
          if (known.owner !== tool) touch(known.owner);
        }
      }
    }
    const tasks = todoTasks(tool);
    if (tasks) c.todo = tasks;
  }

  function toolLatest(name, args) {
    const verb = TOOL_VERBS[name];
    const subject = toolSubject(name, args);
    return verb ? { lead: verb, code: subject } : { lead: toolTitle(name), code: subject };
  }

  // Its place in the history names it, the same in every snapshot.
  function customItem(m) {
    return { kind: 'custom', id: `custom-${c.items.length}`, customType: m.customType || '', details: m.details || null, text: textOf(m.content) };
  }

  function userText(message) {
    const text = textOf(message.content);
    return text.startsWith(AGENT_WAKE) ? null : text;
  }

  function assistantError(message) {
    if (message.stopReason === 'error') return message.errorMessage || 'The provider returned an error';
    if (message.stopReason === 'aborted') return 'Aborted';
    return null;
  }

  // `kept` holds the questions from before a new snapshot: one still asked
  // keeps its sending/answered state and draft.
  function addQuestion(req, kept) {
    if (!req?.id || !DIALOGS.has(req.method) || c.questions.has(req.id)) return;
    const q = kept?.get(req.id);
    if (q) q.req = req;
    c.questions.set(req.id, q || { req, busy: false, error: '', done: false });
  }

  function loadSnapshot(snap) {
    c.items = [];
    c.tools.clear();
    c.streamIx = null;
    c.reset = true;
    c.dirty.clear();
    c.surfaces = new Map();
    c.todo = null;
    const messages = Array.isArray(snap?.messages) ? snap.messages : [];
    // A call with no result yet is still running while the agent streams.
    const streaming = Boolean(snap?.state?.isStreaming);
    const results = new Map();
    for (const m of messages) if (m?.role === 'toolResult') results.set(m.toolCallId, m);
    for (const m of messages) {
      switch (m?.role) {
        case 'user': {
          const text = userText(m);
          if (text != null) push({ kind: 'user', text, images: imagesOf(m.content) });
          break;
        }
        case 'assistant': {
          push({ kind: 'assistant', blocks: blocksOf(m.content), streaming: false, error: assistantError(m) });
          for (const block of Array.isArray(m.content) ? m.content : []) {
            if (block?.type !== 'toolCall') continue;
            const result = results.get(block.id);
            const tool = push({
              kind: 'tool', id: block.id, name: block.name, args: block.arguments || {},
              status: result ? (result.isError ? 'failed' : 'done') : streaming ? 'running' : 'failed',
              output: result ? textOf(result.content) : '',
              images: result ? imagesOf(result.content) : [],
              details: result?.details || null,
            });
            c.tools.set(block.id, tool);
            noteTool(tool);
          }
          break;
        }
        case 'bashExecution':
          // Its place in the history names it, the same in every snapshot.
          push({ kind: 'shell', id: `shell-${c.items.length}`, command: m.command || '', output: m.output || '', exitCode: m.exitCode ?? null, status: m.exitCode ? 'failed' : 'done' });
          break;
        case 'custom':
          if (m.display !== false && textOf(m.content).trim()) push(customItem(m));
          break;
        default:
          break;
      }
    }
    c.working = streaming;
    const entry = session();
    c.startedAt = c.working ? (entry?.state === 'working' && validTime(entry.since) && entry.since) || Date.now() : null;
    c.model = snap?.state?.model?.id || null;
    c.state = snap?.state || null;
    const kept = c.questions;
    c.questions = new Map();
    for (const q of Array.isArray(snap?.questions) ? snap.questions : []) addQuestion(q, kept);
    c.loaded = true;
    c.ended = null;
    // The latest action, for the inbox card.
    for (let i = c.items.length - 1; i >= 0; i--) {
      const item = c.items[i];
      if (item.kind === 'tool') {
        remember(toolLatest(item.name, item.args));
        break;
      }
      if (item.kind === 'assistant') {
        const text = item.blocks.filter((b) => b.type === 'text').map((b) => b.text).join(' ').trim();
        if (text) {
          remember({ lead: firstLine(text, 140) });
          break;
        }
      }
    }
    const open = [...c.questions.values()].at(-1);
    if (open) remember({ lead: open.req.title || open.req.message || 'Asks a question' });
  }

  // A question the reader answered leaves its decision in the transcript:
  // approved, denied, dismissed or answered, with the time.
  function answered(q, payload, at = Date.now()) {
    const r = q.req;
    const verb = payload?.cancelled ? 'dismissed' : r.method === 'confirm' ? (payload?.confirmed ? 'approved' : 'denied') : 'answered';
    const subject = r.method === 'confirm' ? r.message || r.title : payload?.value;
    return push({ kind: 'trail', verb, at, subject: subject ? firstLine(subject, 80) : '' });
  }

  function applyRecord(r) {
    switch (r?.type) {
      case 'agent_start':
        c.working = true;
        if (c.startedAt == null) c.startedAt = Date.now();
        break;
      case 'agent_end':
        c.working = false;
        break;
      case 'agent_settled':
        c.working = false;
        closeStream();
        settleTools();
        if (c.startedAt != null) push({ kind: 'worked', ms: Date.now() - c.startedAt });
        c.startedAt = null;
        break;
      case 'message_start': {
        const m = r.message || {};
        if (m.role === 'user') {
          const text = userText(m);
          if (text != null) push({ kind: 'user', text, images: imagesOf(m.content) });
        } else if (m.role === 'assistant') {
          closeStream();
          push({ kind: 'assistant', blocks: blocksOf(m.content), streaming: true, error: null });
          c.streamIx = c.items.length - 1;
        }
        break;
      }
      case 'message_update': {
        const update = r.assistantMessageEvent || {};
        if (c.streamIx == null) {
          // Attached mid-message: the snapshot didn't hold it yet.
          push({ kind: 'assistant', blocks: [], streaming: true, error: null });
          c.streamIx = c.items.length - 1;
        }
        const item = c.items[c.streamIx];
        const at = Number(update.contentIndex) || 0;
        // Blocks before this one that the stream hasn't described yet.
        while (item.blocks.length <= at) item.blocks.push({ type: 'pending', text: '' });
        const block = item.blocks[at];
        switch (update.type) {
          case 'text_start': item.blocks[at] = { type: 'text', text: '' }; break;
          case 'text_delta':
            if (block.type === 'text') block.text += update.delta || '';
            else item.blocks[at] = { type: 'text', text: update.delta || '' };
            break;
          case 'text_end': item.blocks[at] = { type: 'text', text: update.content || block.text || '' }; break;
          case 'thinking_start': case 'thinking_delta': case 'thinking_end': item.blocks[at] = { type: 'thinking', text: '' }; break;
          default: break;
        }
        touch(item);
        break;
      }
      case 'message_end': {
        const m = r.message || {};
        if (m.role === 'custom') {
          if (m.display !== false && textOf(m.content).trim()) push(customItem(m));
        } else if (m.role === 'assistant' && c.streamIx != null) {
          const item = c.items[c.streamIx];
          item.blocks = blocksOf(m.content);
          item.streaming = false;
          item.error = assistantError(m);
          touch(item);
          c.streamIx = null;
          const text = item.blocks.filter((b) => b.type === 'text').map((b) => b.text).join(' ').trim();
          if (text) remember({ lead: firstLine(text, 140) });
        }
        break;
      }
      case 'tool_execution_start': {
        // The snapshot may already hold this call, still running.
        const known = c.tools.get(r.toolCallId);
        if (known) {
          known.status = 'running';
          touch(known);
        } else {
          c.tools.set(r.toolCallId, push({ kind: 'tool', id: r.toolCallId, name: r.toolName, args: r.args || {}, status: 'running', output: '', images: [], details: null }));
        }
        remember(toolLatest(r.toolName, r.args));
        break;
      }
      case 'tool_execution_update': {
        const tool = c.tools.get(r.toolCallId);
        if (tool) {
          tool.output = textOf(r.partialResult?.content);
          touch(tool);
        }
        break;
      }
      case 'tool_execution_end': {
        const tool = c.tools.get(r.toolCallId);
        if (tool) {
          tool.status = r.isError ? 'failed' : 'done';
          tool.output = textOf(r.result?.content);
          tool.images = imagesOf(r.result?.content);
          tool.details = r.result?.details || null;
          touch(tool);
          noteTool(tool);
          if (r.isError) remember({ lead: `${toolTitle(tool.name)} failed`, code: toolSubject(tool.name, tool.args) });
        }
        break;
      }
      case 'extension_ui_request':
        if (DIALOGS.has(r.method)) {
          addQuestion(r);
          remember({ lead: r.title || r.message || 'Asks a question' });
        } else if (r.method === 'notify' && r.message) {
          push({ kind: 'notice', text: r.message, tone: r.notifyType === 'error' ? 'bad' : r.notifyType === 'warning' ? 'warn' : '' });
        }
        break;
      case 'queue_update':
        c.queue = [...(r.steering || []), ...(r.followUp || [])].map(String);
        break;
      case 'auto_retry_start':
        push({ kind: 'notice', tone: 'warn', text: `Retrying (${r.attempt || 0}/${r.maxAttempts || 0}): ${r.errorMessage || 'provider error'}` });
        break;
      case 'auto_retry_end':
        if (r.success === false) push({ kind: 'notice', tone: 'bad', text: r.finalError || 'Retries exhausted' });
        break;
      case 'compaction_start':
        push({ kind: 'notice', text: 'Compacting context…' });
        break;
      case 'extension_error':
        push({ kind: 'notice', tone: 'bad', text: `Extension error (${r.event || '?'}): ${r.error || ''}` });
        break;
      default:
        break;
    }
  }

  return { c, loadSnapshot, applyRecord, answered };
}

export function conversation(machineId, sessionId) {
  const meta = () => findSession(machineId, sessionId);
  const { c, loadSnapshot, applyRecord, answered } = transcriptModel({
    session: () => meta().session,
    onLatest: (latest) => state.latest.set(key(machineId, sessionId), latest),
  });
  Object.assign(c, {
    linked: true,
    sending: false,
    refusals: 0, // the host refused the stream this many times in a row
    gone: false, // and lists no such session
    asked: null, // the questions as last drawn
    stick: true, // the transcript follows its end until the reader scrolls up
  });
  const expanded = new Set(); // the tool calls the reader opened, by id
  const collapsedTools = new Set(); // the runs of calls the reader folded, by their first
  // The composer bar: what the agent runs with, and what the session's
  // Gentle Shell extension reports (null: not asked yet; `desktop` false:
  // the session has no extension that answers).
  const bar = { model: null, thinking: null, levels: null, percent: null, stats: null, agents: null, jobs: null, changes: null, profiles: null, profile: null };
  const images = []; // {type, mimeType, data, url} waiting to be sent
  const rctx = {
    get surfaces() { return c.surfaces; },
    reveal,
    surfaceCtx: (snap) => ({
      ui,
      send: (changes, summary, spec) => command({ type: 'prompt', message: eventMessage(snap, changes, summary, spec) }),
      expand: (title, build) => openSheet(title, build(), { full: true }),
    }),
  };
  const command = (cmd) => request('api/command', { machine: machineId, session: sessionId, command: cmd });
  const ask = (method, params) => desktop(machineId, sessionId, method, params);

  const title = h('h1', { tabindex: '-1' });
  const machineChip = h('span', { class: 'chip mac' });
  const tx = h('div', { class: 'tx', role: 'log', 'aria-label': 'Transcript' });
  const ended = h('section', { class: 'ended', role: 'status', hidden: true });
  const asks = h('section', { class: 'asks', 'aria-label': 'Questions from the agent' });
  // The working strip: only its words are a live region; the clock ticks outside it.
  const stripIcon = h('span', { 'aria-hidden': 'true' });
  const stripLabel = h('span', { role: 'status' });
  const elapsedText = h('span', { class: 'el' });
  const stripNow = h('span', { class: 'now' });
  const strip = h('div', { class: 'strip', hidden: true }, stripIcon, stripLabel, elapsedText, stripNow);
  const stopError = h('p', { class: 'err', role: 'alert' });
  const queued = h('ul', { class: 'queued', 'aria-label': 'Queued messages' });
  const input = h('textarea', { id: 'composer', rows: '1', placeholder: 'Message the agent…', autocomplete: 'off', oninput: () => {
    grow();
    drawAct();
  }, onpaste: paste, onkeydown: (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      send();
    }
  } });
  const picker = h('input', { type: 'file', accept: 'image/png,image/jpeg,image/webp,image/gif', multiple: true, hidden: true, onchange: (e) => {
    addImages([...e.target.files]);
    e.target.value = '';
  } });
  const attachButton = h('button', { class: 'attach', type: 'button', 'aria-label': 'Attach images', onclick: () => picker.click() }, icon('clip'));
  const thumbs = h('ul', { class: 'thumbs', 'aria-label': 'Images to send' });
  const chips = h('div', { class: 'cbar', role: 'toolbar', 'aria-label': ui('bar_label'), onscroll: edge });
  const more = h('span', { class: 'more', 'aria-hidden': 'true' });
  const todoBar = h('button', { class: 'todo-pill', type: 'button', hidden: true, onclick: showTodo });
  // One action: Send, or Stop while the agent works and nothing is typed.
  const act = h('button', { class: 'act', type: 'submit', 'aria-label': 'Send', onclick: (e) => {
    if (act.dataset.mode === 'stop') {
      e.preventDefault();
      stop();
    }
  } }, icon('up'));
  const sendError = h('p', { class: 'err', role: 'alert' });
  const form = h('form', { class: 'composer', onsubmit: (e) => {
    e.preventDefault();
    send();
  } }, thumbs, h('div', { class: 'box' }, h('label', { class: 'sr', for: 'composer' }, 'Message to the agent'), input,
    h('div', { class: 'ft' }, attachButton, chips, more, act)), sendError, picker);

  const detailsButton = h('button', { class: 'iconbtn', type: 'button', 'aria-label': ui('details_label'), onclick: showDetails }, icon('more'));
  screen.replaceChildren(
    h('header', { class: 'convhead' }, backLink(), h('div', { class: 'tw' }, title, machineChip), detailsButton),
    strip,
    h('main', {}, tx, ended, asks, todoBar, h('div', { class: 'stopwrap' }, stopError), queued, form),
  );
  tx.append(h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Loading the conversation…'));
  const follow = () => {
    if (c.stick) tx.scrollTop = tx.scrollHeight;
  };
  function reveal(first, last = first) {
    const viewport = tx.getBoundingClientRect();
    const top = first.getBoundingClientRect().top;
    const bottom = last.getBoundingClientRect().bottom;
    const delta = top < viewport.top || bottom - top > viewport.bottom - viewport.top
      ? top - viewport.top : Math.max(0, bottom - viewport.bottom);
    if (!delta) return;
    tx.scrollTop += delta;
    c.stick = tx.scrollHeight - tx.scrollTop - tx.clientHeight < 80;
  }
  tx.addEventListener('scroll', () => {
    c.stick = tx.scrollHeight - tx.scrollTop - tx.clientHeight < 80;
  });
  // A question card, the keyboard or a new line resizing the transcript.
  const resized = new ResizeObserver(() => {
    follow();
    edge();
  });
  resized.observe(tx);

  function grow() {
    input.style.height = 'auto';
    input.style.height = `${input.scrollHeight}px`;
  }

  // How many options of the bar are out of sight, and the fade that says so.
  function edge() {
    const right = chips.scrollLeft + chips.clientWidth;
    const hidden = [...chips.children].filter((el) => el.offsetLeft + el.offsetWidth > right + 1).length;
    chips.classList?.toggle('end', hidden === 0);
    more.textContent = hidden ? `+${hidden}` : '';
  }

  // -- model

  const isWorking = () => (c.loaded ? c.working : meta().session?.state === 'working');

  // -- view

  let frame = 0;
  function schedule() {
    if (!frame) frame = requestAnimationFrame(flush);
  }

  // Consecutive tool calls are one tight group: their position says where its
  // card starts and ends, and a line above counts them.
  function groupTools() {
    for (const el of [...tx.children]) if (el.className === 'steps') el.remove();
    const has = (el, name) => String(el.className).split(' ').includes(name);
    const rows = [...tx.children].filter((el) => !el.hidden);
    for (let i = 0; i < rows.length; i++) {
      if (!has(rows[i], 'tool')) continue;
      let end = i;
      while (end + 1 < rows.length && has(rows[end + 1], 'tool')) end++;
      const run = rows.slice(i, end + 1);
      run.forEach((el, n) => el.setAttribute('data-pos', run.length === 1 ? 'only' : n === 0 ? 'first' : n === run.length - 1 ? 'last' : 'mid'));
      if (run.length > 1) {
        const running = run.filter((el) => has(el, 'running')).length;
        const done = run.filter((el) => has(el, 'done')).length;
        const id = run[0].querySelector('.tool-detail')?.id || '';
        const shut = collapsedTools.has(id);
        for (const el of run) el.classList.toggle('collapsed', shut);
        run[0].before(h('button', {
          class: 'steps', type: 'button', 'aria-expanded': String(!shut),
          onclick: () => {
            const opened = collapsedTools.delete(id);
            if (!opened) collapsedTools.add(id);
            groupTools();
            if (opened) reveal(run[0], run.at(-1));
          },
        }, h('span', { class: 'lbl' }, ui('steps', { n: run.length }), ' ',
        h('span', { class: 'm' }, `· ${ui('steps_done', { n: done })}${running ? ` · ${ui('steps_running', { n: running })}` : ''}`)),
        icon('chev', 'tw m')));
      }
      i = end;
    }
  }

  function flush() {
    frame = 0;
    if (c.reset) {
      c.stick = true;
      tx.replaceChildren();
      for (const item of c.items) tx.append((item.el = renderItem(item, expanded, rctx)));
      if (c.loaded && !c.items.length && !c.ended) tx.append(h('p', { class: 'line first' }, 'No messages yet. Write the first one below.'));
      c.reset = false;
    } else {
      tx.querySelector(':scope > .line.first')?.remove();
      for (const item of c.dirty) {
        const node = renderItem(item, expanded, rctx);
        if (item.el?.isConnected) {
          item.el.replaceWith(node);
        } else {
          tx.append(node);
        }
        item.el = node;
      }
    }
    c.dirty.clear();
    groupTools();
    drawChrome();
  }

  function drawHeader() {
    const { machine, session } = meta();
    const name = session?.title?.trim() || basename(session?.cwd) || 'Session';
    title.textContent = name;
    title.title = name;
    document.title = `${name} · Gentle Shell`;
    machineChip.hidden = !machine;
    machineChip.replaceChildren(icon(osIcon(machine?.os), 'm'), machine?.name || '');
  }

  // The reader's way out of a session that is over: a new one in its folder.
  async function startAgain(button, error) {
    const { machine, session } = meta();
    if (!machine || !session?.cwd) return;
    button.disabled = true;
    error.textContent = '';
    try {
      const data = await request('api/open', { machine: machine.id, cwd: session.cwd });
      if (!data?.session) throw new Error(`${machine.name} didn't say which session it started.`);
      location.hash = sessionHref(machine.id, data.session);
    } catch (err) {
      error.textContent = `Couldn't start a session: ${err.message}`;
      button.disabled = false;
    }
  }

  // What the card above the composer says: the session is over, or its
  // machine is out of reach. Rebuilt only when what it says changes.
  function drawEnded() {
    const { machine, session } = meta();
    const off = machine?.status === 'unreachable';
    const failed = session?.state === 'error';
    const reason = typeof c.ended === 'string' ? c.ended.charAt(0).toUpperCase() + c.ended.slice(1) : '';
    const signature = JSON.stringify([c.ended, c.gone, off, failed, machine?.name, machine?.status, session?.cwd, machine?.lastSeen]);
    ended.hidden = !(c.ended || off) || c.gone;
    if (signature === c.endedSignature) return;
    c.endedSignature = signature;
    ended.className = `ended${c.ended && failed ? ' error' : ''}`;
    if (c.ended) {
      const error = h('p', { class: 'err', role: 'alert' });
      const again = session?.cwd && machine?.status === 'connected'
        ? h('button', { class: 'btn primary', type: 'button', onclick: (e) => startAgain(e.currentTarget, error) },
          icon('plus', 'm'), ui('ended_new', { folder: basename(session.cwd) }))
        : null;
      ended.replaceChildren();
      append(ended, [h('h2', {}, failed ? icon('error') : null, ui(failed ? 'ended_error' : 'ended_title')),
        reason ? h('p', {}, reason) : null, again, error]);
    } else if (off) {
      ended.replaceChildren(
        h('h2', {}, icon('off'), ui('unreachable_title', { machine: machine.name })),
        h('p', {}, `${unreachableText(machine)}. ${ui('unreachable_body')}`));
    }
  }

  function drawChrome() {
    drawHeader();
    const { machine } = meta();
    const off = machine?.status === 'unreachable';
    const over = Boolean(c.ended) || c.gone;
    const working = isWorking() && !over;
    const waits = [...c.questions.values()].some((q) => !q.done);
    // Working, or a question waiting: the screen says what it is about to do.
    // Not once the session is over: the card above the composer says why.
    strip.hidden = !working && !(waits && !over);
    strip.classList.toggle('waits', waits);
    const mark = waits ? 'needs' : 'working';
    if (stripIcon.dataset.mark !== mark) {
      stripIcon.dataset.mark = mark;
      stripIcon.replaceChildren(waits ? icon('error', 'm') : icon('spin', 'spin m'));
    }
    const label = ui(waits ? 'strip_needs' : 'strip_working');
    if (stripLabel.textContent !== label) stripLabel.textContent = label;
    const running = [...c.tools.values()].reverse().find((t) => t.status === 'running');
    stripNow.textContent = waits ? ui('strip_waiting_answer') : running ? toolLine(running).subject : '';
    tick();
    tx.setAttribute('aria-busy', String(working));

    drawEnded();

    // Redraw the questions only when one changed, so typing an answer keeps
    // its field while records stream in.
    const asked = JSON.stringify([...c.questions.values()].map((q) => [q.req.id, q.busy, q.done, q.error]));
    if (asked !== c.asked) {
      c.asked = asked;
      refill(asks, [...c.questions.values()].map(askCard));
    }
    refill(queued, c.queue.map((text) => h('li', {}, `Queued · ${firstLine(text, 120)}`)));
    drawTodo();
    drawBar();

    input.disabled = over || off;
    form.hidden = over;
    if (over) todoBar.hidden = true;
    attachButton.disabled = over || off;
    input.placeholder = waits ? ui('composer_waits') : working ? 'Steer the agent…' : 'Message the agent…';
    drawAct();
    follow();
  }

  function drawAct() {
    const { machine } = meta();
    const blocked = Boolean(c.ended) || c.gone || machine?.status === 'unreachable';
    const empty = !input.value.trim() && !images.length;
    const working = isWorking() && !blocked;
    // Approve and Deny are the screen's one primary while a question waits.
    const waits = [...c.questions.values()].some((q) => !q.done);
    const mode = working && empty && !waits ? 'stop' : 'send';
    if (act.dataset.mode !== mode) {
      act.dataset.mode = mode;
      act.replaceChildren(...(mode === 'stop' ? [icon('stop', 'fill')] : [icon('up')]));
    }
    act.disabled = mode === 'send' && (blocked || c.sending);
    act.classList.toggle('idle', mode === 'send' && empty);
    act.setAttribute('aria-label', mode === 'stop' ? 'Stop the agent' : working ? 'Send to the running agent' : 'Send');
  }

  function tick() {
    elapsedText.textContent = isWorking() && c.startedAt ? elapsed(Date.now() - c.startedAt) : '';
  }

  function askCard(q) {
    const r = q.req;
    const id = `ask-${r.id}`;
    const disabled = q.busy || q.done;
    const answer = (payload) => sendAnswer(q, payload);
    const { machine, session } = meta();
    let body;
    if (r.method === 'confirm') {
      body = [
        r.message ? h('div', { class: 'cmd' }, r.message) : null,
        h('div', { class: 'acts' },
          h('button', { class: 'btn sec', type: 'button', disabled, 'data-key': `${id}-deny`, onclick: () => answer({ confirmed: false }) }, 'Deny'),
          h('button', { class: 'btn primary', type: 'button', disabled, 'data-key': `${id}-ok`, onclick: () => answer({ confirmed: true }) }, 'Approve')),
      ];
    } else if (r.method === 'select') {
      body = [
        r.message ? h('p', { class: 'msg' }, r.message) : null,
        h('div', { class: 'choices' }, (r.options || []).map((option, i) => {
          const label = typeof option === 'string' ? option : option?.label ?? String(option);
          return h('button', { class: 'btn sec', type: 'button', disabled, 'data-key': `${id}-${i}`, onclick: () => answer({ value: label }) }, label, icon('chev', 'go'));
        })),
        h('button', { class: 'ghost dismiss', type: 'button', disabled, 'data-key': `${id}-x`, onclick: () => answer({ cancelled: true }) }, 'Dismiss'),
      ];
    } else {
      const field = r.method === 'editor'
        ? h('textarea', { id: `${id}-v`, disabled }, r.prefill || '')
        : h('input', { id: `${id}-v`, type: 'text', placeholder: r.placeholder || '', disabled, autocomplete: 'off' });
      field.dataset.key = `${id}-v`;
      if (q.draft != null) field.value = q.draft;
      field.addEventListener('input', () => { q.draft = field.value; });
      body = h('form', { class: 'choices', onsubmit: (e) => {
        e.preventDefault();
        answer({ value: field.value });
      } },
      h('label', { class: 'sr', for: `${id}-v` }, r.title || 'Answer'),
      field,
      h('div', { class: 'acts' },
        h('button', { class: 'btn sec', type: 'button', disabled, 'data-key': `${id}-x`, onclick: () => answer({ cancelled: true }) }, 'Cancel'),
        h('button', { class: 'btn primary', type: 'submit', disabled, 'data-key': `${id}-ok` }, 'Send')));
    }
    return h('article', { class: 'ask', 'aria-labelledby': `${id}-q` },
      h('p', { class: 'qh' }, icon('error', 'm'), [ui('question'), basename(session?.cwd), machine?.name].filter(Boolean).join(' · ')),
      h('h2', { class: 'q', id: `${id}-q` }, r.title || (r.method === 'confirm' ? 'Allow this?' : 'The agent asks')),
      body,
      h('p', { class: 'outcome', role: 'status' }, q.busy ? 'Sending…' : q.done ? 'Answered. Waiting for the agent…' : ''),
      h('p', { class: 'err', role: 'alert' }, q.error));
  }

  // -- actions

  async function sendAnswer(q, payload) {
    q.busy = true;
    q.error = '';
    drawChrome();
    try {
      await request('api/answer', { machine: machineId, session: sessionId, id: q.req.id, ...payload });
      q.done = true;
      answered(q, payload);
      schedule();
    } catch (error) {
      q.error = `${error.message} Your answer wasn't recorded; you can try again.`;
    }
    q.busy = false;
    drawChrome();
  }

  async function send() {
    const text = input.value.trim();
    if ((!text && !images.length) || c.sending || input.disabled) return;
    const steer = isWorking();
    c.sending = true;
    sendError.textContent = '';
    drawChrome();
    const sent = images.slice();
    const cmd = { type: steer ? 'steer' : 'prompt', message: text };
    if (sent.length) cmd.images = sent.map(({ type, mimeType, data }) => ({ type, mimeType, data }));
    try {
      await command(cmd);
      if (input.value.trim() === text) input.value = '';
      images.splice(0, images.length, ...images.filter((x) => !sent.includes(x)));
      drawThumbs();
      grow();
    } catch (error) {
      sendError.textContent = error.message;
    }
    c.sending = false;
    drawChrome();
  }

  async function stop() {
    act.disabled = true;
    stopError.textContent = '';
    try {
      await request('api/command', { machine: machineId, session: sessionId, command: { type: 'abort' } });
    } catch (error) {
      stopError.textContent = `Couldn't stop it: ${error.message}`;
    }
    drawAct();
  }

  // -- closing

  function askClose() {
    const { machine, session } = meta();
    const name = session?.title?.trim() || basename(session?.cwd) || ui('this_session');
    const error = h('p', { class: 'err', role: 'alert' });
    const go = h('button', { class: 'btn danger', type: 'button', onclick: async () => {
      go.disabled = true;
      error.textContent = '';
      try {
        await request('api/close', { machine: machineId, session: sessionId });
        sheet.close();
        location.hash = '#/';
      } catch (err) {
        error.textContent = err.message;
        go.disabled = false;
      }
    } }, ui('close_confirm'));
    const sheet = openSheet(ui('close_title'), [
      h('p', { class: 'msg' }, ui('close_body', { name, machine: machine?.name || ui('its_machine') })),
      h('div', { class: 'acts' }, h('button', { class: 'btn sec', type: 'button', onclick: () => sheet.close() }, ui('cancel')), go),
      error,
    ]);
  }

  // The header's one quiet button: where this session is, and the way to close it.
  function showDetails() {
    const { machine, session } = meta();
    const model = bar.model || c.state?.model;
    const row = (label, value) => (value ? h('div', { class: 'kv' }, h('span', {}, label), h('b', {}, value)) : null);
    const sheet = openSheet(ui('details_title'), [
      h('div', { class: 'kvs' },
        row(ui('details_machine'), machine?.name),
        row(ui('details_folder'), session?.cwd ? pathView(session.cwd) : ''),
        row(ui('details_model'), model ? model.name || model.id : '')),
      c.ended || c.gone ? null
        : h('button', { class: 'btn sec warn', type: 'button', onclick: () => {
          sheet.close();
          askClose();
        } }, ui('close_session')),
    ]);
  }

  // -- images

  async function addImages(files) {
    sendError.textContent = '';
    for (const file of files) {
      try {
        images.push(await readImage(file));
      } catch (error) {
        sendError.textContent = error.message;
      }
    }
    drawThumbs();
  }

  function paste(e) {
    const files = [...(e.clipboardData?.items || [])].filter((x) => x.kind === 'file' && x.type.startsWith('image/')).map((x) => x.getAsFile()).filter(Boolean);
    if (!files.length) return;
    // Text copied with an image (a page, a sheet) still pastes as text.
    if (!e.clipboardData.getData('text/plain')) e.preventDefault();
    addImages(files);
  }

  function drawThumbs() {
    refill(thumbs, images.map((img, i) => h('li', {},
      h('img', { src: img.url, alt: `Image ${i + 1}` }),
      h('button', { class: 'x', type: 'button', 'aria-label': `Remove image ${i + 1}`, onclick: () => {
        images.splice(i, 1);
        drawThumbs();
      } }, icon('x')))));
    thumbs.hidden = !images.length;
  }

  // -- plan

  function drawTodo() {
    if (!c.todo?.length) {
      todoBar.hidden = true;
      return;
    }
    const { done, total, current } = todoProgress(c.todo);
    todoBar.hidden = false;
    todoBar.replaceChildren(icon('list'), h('span', { class: 'n' }, `${done}/${total}`), h('span', { class: 't' }, current ? current.title : 'All done'), icon('chev', 'go'));
    todoBar.setAttribute('aria-label', `Plan: ${done} of ${total} done${current ? `, now: ${current.title}` : ''}. Show the plan`);
  }

  function showTodo() {
    const mark = { done: '✓', in_progress: '◐', blocked: '!', dropped: '–', pending: '' };
    openSheet('Plan', h('ol', { class: 'plan' }, (c.todo || []).map((x) => h('li', { class: x.status },
      h('span', { class: 'ck' }, mark[x.status] || ''),
      h('span', { class: 'pt' }, x.title, x.note ? h('span', { class: 'pn' }, x.note) : null),
      h('span', { class: 'ps' }, x.status.replace('_', ' '))))));
  }

  // -- the composer bar

  function chip(iconName, text, label, onclick, tone = '') {
    return h('button', { class: `chip-btn ${tone}`.trim(), type: 'button', 'aria-label': label, onclick },
      h('span', { class: 'pill' }, icon(iconName), h('span', {}, text)));
  }

  function drawBar() {
    const model = bar.model || c.state?.model;
    const thinking = bar.thinking ?? c.state?.thinkingLevel;
    const items = [];
    if (model) items.push(chip('brain', model.name || model.id, `Model: ${model.name || model.id}. Change it`, showModels));
    if (thinking) items.push(chip('gauge', thinking, `Effort: ${thinking}. Change it`, showLevels));
    items.push(chip('gauge', percentText(bar.percent), `Context used: ${percentText(bar.percent)}. Session stats`, showStats, bar.percent >= 80 ? 'warn' : ''));
    {
      items.push(chip('profile', bar.profile || 'Profile', 'Profiles', showProfiles));
      const running = (bar.agents || []).filter(isLiveAgent).length;
      items.push(chip('agents', bar.agents ? `${running || bar.agents.length}` : '…', `Subagents: ${bar.agents ? bar.agents.length : 'loading'}`, showAgents, running ? 'live' : ''));
      const jobsRunning = (bar.jobs || []).filter(isLiveJob).length;
      items.push(chip('jobs', bar.jobs ? `${jobsRunning || bar.jobs.length}` : '…', `Background processes: ${bar.jobs ? bar.jobs.length : 'loading'}`, showJobs, jobsRunning ? 'live' : ''));
      const files = bar.changes?.files || [];
      const added = files.reduce((a, f) => a + (Number(f.added) || 0), 0);
      const deleted = files.reduce((a, f) => a + (Number(f.deleted) || 0), 0);
      items.push(chip('diff', bar.changes ? (files.length ? `${files.length} · +${added} −${deleted}` : '0') : '…', `Changes: ${files.length} files`, showChanges));
    }
    const focused = document.activeElement?.closest?.('.cbar') ? [...chips.children].indexOf(document.activeElement) : -1;
    chips.replaceChildren(...items);
    if (focused >= 0) chips.children[focused]?.focus();
    edge();
  }

  async function refreshAgent() {
    try {
      const st = (await command({ type: 'get_state' }))?.data;
      if (st) {
        bar.model = st.model || bar.model;
        bar.thinking = st.thinkingLevel || bar.thinking;
      }
    } catch { /* the snapshot's state stands */ }
    try {
      const stats = (await command({ type: 'get_session_stats' }))?.data;
      bar.stats = stats || null;
      bar.percent = stats?.contextUsage?.percent ?? bar.percent;
    } catch { /* no stats */ }
    drawBar();
  }

  // A read that fails keeps what was last read: the chip stays, and its
  // sheet says why when opened.
  let desktopBusy = false;
  async function refreshDesktop() {
    if (desktopBusy || c.ended || c.gone) return;
    desktopBusy = true;
    const read = (method, params) => ask(method, params).catch(() => undefined);
    const agents = await read('list_subagents');
    if (agents !== undefined) bar.agents = Array.isArray(agents?.agents) ? agents.agents : [];
    const jobs = await read('list_jobs');
    if (jobs !== undefined) bar.jobs = Array.isArray(jobs?.jobs) ? jobs.jobs : [];
    const changes = await read('get_changes');
    if (changes !== undefined) bar.changes = changes || { files: [], roots: [] };
    const profiles = await read('get_config', { store: 'profiles' });
    if (profiles !== undefined) {
      bar.profiles = profileList(profiles);
      bar.profile = bar.profiles.active || bar.profile;
    }
    desktopBusy = false;
    drawBar();
  }

  function refreshAll() {
    refreshAgent();
    refreshDesktop();
  }

  async function showModels() {
    const sheet = openSheet('Model', h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading models…'));
    try {
      const models = (await command({ type: 'get_available_models' }))?.data?.models || [];
      const current = bar.model || c.state?.model;
      const providers = [...new Set(models.map((m) => m.provider))];
      const row = (m) => {
        const on = current?.id === m.id && current?.provider === m.provider;
        return {
          // The search reads all three: what it is called, its id and its provider.
          text: [m.name, m.id, m.provider].filter(Boolean).join(' '),
          node: h('li', {}, h('button', {
            class: `opt compact${on ? ' on' : ''}`, type: 'button',
            onclick: async (e) => {
              e.currentTarget.disabled = true;
              try {
                await command({ type: 'set_model', provider: m.provider, modelId: m.id });
                bar.model = m;
                sheet.close();
                refreshAgent();
              } catch (error) {
                refill(sheet.body, h('p', { class: 'err' }, error.message));
              }
            },
          }, h('span', { class: 'ol' }, h('b', {}, m.name || m.id), h('span', { class: 'd' }, [m.contextWindow ? `${Math.round(m.contextWindow / 1000)}k context` : '', m.reasoning ? 'reasoning' : '', Array.isArray(m.input) && m.input.includes('image') ? 'images' : ''].filter(Boolean).join(' · '))),
          on ? icon('check', 'go') : null)),
        };
      };
      refill(sheet.body, models.length ? searchable({
        search: 'Search models', noun: 'models', headline: 'No model matches', every: 'Show every model',
        groups: providers.map((provider) => ({
          label: PROVIDER_NAMES[provider] || models.find((m) => m.provider === provider)?.providerName || provider,
          rows: models.filter((m) => m.provider === provider).map(row),
        })),
      }) : []);
    } catch (error) {
      refill(sheet.body, h('p', { class: 'err' }, error.message));
    }
  }

  async function showLevels() {
    let levels = bar.levels;
    if (!levels) {
      try {
        levels = (await command({ type: 'get_available_thinking_levels' }))?.data?.levels;
      } catch { /* the defaults */ }
      levels = Array.isArray(levels) && levels.length ? levels : ['off', 'minimal', 'low', 'medium', 'high'];
      bar.levels = levels;
    }
    const current = bar.thinking ?? c.state?.thinkingLevel;
    const sheet = openSheet('Effort', h('div', { class: 'levels', role: 'group', 'aria-label': 'Effort' }, levels.map((level) => h('button', {
      type: 'button', 'aria-pressed': String(level === current),
      onclick: async () => {
        try {
          await command({ type: 'set_thinking_level', level });
          bar.thinking = level;
          sheet.close();
          drawBar();
        } catch (error) {
          sheet.body.append(h('p', { class: 'err' }, error.message));
        }
      },
    }, level))));
  }

  async function showStats() {
    await refreshAgent();
    const st = bar.stats || {};
    const tokens = st.tokens || {};
    const usage = st.contextUsage || {};
    const row = (k, v) => (v === '' || v == null ? null : h('div', { class: 'kv' }, h('span', {}, k), h('b', {}, v)));
    const sheet = openSheet('Session', [
      h('div', { class: 'meter', role: 'meter', 'aria-valuenow': String(Math.round(usage.percent || 0)), 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-label': 'Context used' },
        h('span', { style: `width:${Math.min(100, usage.percent || 0)}%` })),
      h('div', { class: 'kvs' },
        row('Context', usage.tokens != null ? `${count(usage.tokens)} of ${count(usage.contextWindow)} tokens · ${percentText(usage.percent)}` : percentText(usage.percent)),
        row('Input', count(tokens.input)), row('Output', count(tokens.output)),
        row('Cache read', count(tokens.cacheRead)), row('Cache write', count(tokens.cacheWrite)),
        row('Cost', money(st.cost)),
        row('Messages', st.totalMessages != null ? count(st.totalMessages) : ''),
        row('Tool calls', st.toolCalls != null ? count(st.toolCalls) : '')),
      h('button', { class: 'btn sec', type: 'button', onclick: async (e) => {
        e.currentTarget.disabled = true;
        e.currentTarget.textContent = 'Compacting…';
        try {
          await command({ type: 'compact' });
          sheet.close();
          refreshAgent();
        } catch (error) {
          sheet.body.append(h('p', { class: 'err' }, error.message));
        }
      } }, 'Compact the context now'),
    ]);
  }

  async function showProfiles() {
    const of = profilesOf(meta().machine);
    const sheet = openSheet(of.title, h('p', { class: 'loading' }, icon('spin', 'spin'), of.loading));
    const failed = (error) => h('p', { class: 'err' }, of.failed(error.message));
    try {
      const list = profileList(await ask('get_config', { store: 'profiles' }));
      bar.profiles = list;
      const apply = async (name, confirmation) => {
        const result = await ask('apply_profile', confirmation ? { profile: name, mode: 'session', confirmation } : { profile: name, mode: 'session' });
        const confirm = result?.status === 'confirmation_required' ? result.confirmation : null;
        if (confirm?.token && !confirmation) {
          refill(sheet.body, [
            h('p', { class: 'msg' }, h('b', {}, confirm.title || 'Apply this profile?'), h('br', {}), confirm.message || ''),
            h('div', { class: 'acts' },
              h('button', { class: 'btn sec', type: 'button', onclick: () => sheet.close() }, 'Cancel'),
              h('button', { class: 'btn primary', type: 'button', onclick: () => apply(name, confirm.token).catch((error) => sheet.body.append(failed(error))) }, 'Apply')),
          ]);
          return;
        }
        // `applied` or `not_applied`, with the notes that say why.
        const applied = result?.status !== 'not_applied';
        if (applied) bar.profile = name;
        const notes = result?.notes || [];
        refill(sheet.body, [
          h('p', { class: 'msg' }, applied ? of.using(name) : `“${name}” was not applied.`),
          notes.map((n) => h('p', { class: `line ${n.level === 'warning' ? 'warn' : ''}` }, n.text)),
        ]);
        refreshAgent();
        drawBar();
      };
      const row = (name) => ({
        // The search reads the name and the summary the row already shows.
        text: `${name} ${list.summary(name)}`,
        node: h('li', {}, h('button', {
          class: `opt compact${name === list.active ? ' on' : ''}`, type: 'button',
          onclick: () => apply(name).catch((error) => sheet.body.append(failed(error))),
        }, h('span', { class: 'ol' }, h('b', {}, name), h('span', { class: 'd' }, list.summary(name))), name === list.active ? icon('check', 'go') : null)),
      });
      refill(sheet.body, list.names.length
        ? searchable({
          search: 'Search profiles', noun: 'profiles', headline: 'No profile matches', every: 'Show every profile',
          groups: [{ rows: list.names.map(row) }],
        })
        : h('p', { class: 'hint' }, of.empty));
    } catch (error) {
      refill(sheet.body, failed(error));
    }
  }

  async function showAgents() {
    const sheet = openSheet('Subagents', h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading…'));
    const draw = async () => {
      try {
        const agents = (await ask('list_subagents'))?.agents || [];
        bar.agents = agents;
        drawBar();
        refill(sheet.body, agents.length ? h('ul', { class: 'runs' }, agents.map((a) => {
          const live = isLiveAgent(a);
          return h('li', { class: live ? 'live' : '' },
            h('div', { class: 'rh' }, h('b', {}, a.agent || a.id), h('span', { class: `st ${live ? 'working' : a.status === 'failed' ? 'error' : 'on'}` }, a.status)),
            h('p', { class: 'd' }, [a.lastStep?.label || a.lastStep?.text || a.label, a.activeTool ? `running ${a.activeTool}` : ''].filter(Boolean).join(' · ')),
            h('p', { class: 'meta' }, [a.model, a.thinking, a.turns != null ? `${a.turns} turns` : '', a.toolCalls != null ? `${a.toolCalls} tools` : '', money(a.usage?.cost)].filter(Boolean).join(' · ')),
            live ? h('button', { class: 'btn sec small warn', type: 'button', onclick: async (e) => {
              e.currentTarget.disabled = true;
              try {
                await ask('cancel_subagent', { id: a.id });
              } catch (error) {
                sheet.body.append(h('p', { class: 'err' }, error.message));
              }
              draw();
            } }, 'Cancel') : null);
        })) : h('p', { class: 'hint' }, 'No subagents in this session.'));
      } catch (error) {
        refill(sheet.body, h('p', { class: 'err' }, error.message));
      }
    };
    draw();
  }

  async function showJobs() {
    const sheet = openSheet('Background processes', h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading…'));
    const draw = async () => {
      try {
        const jobs = (await ask('list_jobs'))?.jobs || [];
        bar.jobs = jobs;
        drawBar();
        refill(sheet.body, jobs.length ? h('ul', { class: 'runs' }, jobs.map((j) => {
          const live = isLiveJob(j);
          const out = h('div', { class: 'tool-detail', hidden: true });
          return h('li', { class: live ? 'live' : '' },
            h('div', { class: 'rh' }, h('b', {}, j.label || j.id), h('span', { class: `st ${live ? 'working' : j.exitCode && j.exitCode !== 0 ? 'error' : 'on'}` }, j.exitCode != null && !live ? `${j.status} · ${typeof j.exitCode === 'object' ? JSON.stringify(j.exitCode) : j.exitCode}` : j.status)),
            h('p', { class: 'meta' }, [validTime(j.startedAt) ? `started ${ago(j.startedAt)} ago` : '', validTime(j.endedAt) ? `ended ${ago(j.endedAt)} ago` : ''].filter(Boolean).join(' · ')),
            h('div', { class: 'acts' },
              h('button', { class: 'btn sec small', type: 'button', onclick: async () => {
                out.hidden = !out.hidden;
                if (out.hidden) return;
                out.replaceChildren(h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading output…'));
                try {
                  const data = await ask('get_job_output', { id: j.id });
                  out.replaceChildren(h('pre', {}, String(data?.output ?? data?.text ?? '').split('\n').slice(-OUTPUT_LINES).join('\n') || '(no output)'));
                } catch (error) {
                  out.replaceChildren(h('p', { class: 'err' }, error.message));
                }
              } }, 'Output'),
              live ? h('button', { class: 'btn sec small warn', type: 'button', onclick: async (e) => {
                e.currentTarget.disabled = true;
                try {
                  await ask('cancel_job', { id: j.id });
                } catch (error) {
                  sheet.body.append(h('p', { class: 'err' }, error.message));
                }
                draw();
              } }, 'Stop') : null),
            out);
        })) : h('p', { class: 'hint' }, 'No background processes in this session.'));
      } catch (error) {
        refill(sheet.body, h('p', { class: 'err' }, error.message));
      }
    };
    draw();
  }

  async function showChanges() {
    const sheet = openSheet('Changes', h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading changes…'));
    try {
      const changes = (await ask('get_changes')) || { roots: [], files: [] };
      bar.changes = changes;
      drawBar();
      const roots = new Map((changes.roots || []).map((r) => [r.id, r.label]));
      const files = changes.files || [];
      if (!files.length) {
        refill(sheet.body, h('p', { class: 'hint' }, 'No uncommitted changes.'));
        return;
      }
      refill(sheet.body, [
        [...new Set(files.map((f) => f.root))].map((root) => [
          roots.size > 1 ? h('h3', { class: 'eyebrow' }, roots.get(root) || root) : null,
          h('ul', { class: 'changes' }, files.filter((f) => f.root === root).map((f) => {
            const diff = h('div', { class: 'tool-detail', hidden: true });
            const button = h('button', { class: 'tool-line', type: 'button', 'aria-expanded': 'false', onclick: async () => {
              const open = diff.hidden;
              diff.hidden = !open;
              button.setAttribute('aria-expanded', String(open));
              if (!open || diff.childNodes.length) return;
              diff.append(h('p', { class: 'loading' }, icon('spin', 'spin'), 'Loading the diff…'));
              try {
                const data = await ask('get_change_diff', { root: f.root, path: f.path });
                diff.replaceChildren(...diffNodes(data));
              } catch (error) {
                diff.replaceChildren(h('p', { class: 'err' }, error.message));
              }
            } },
            h('span', { class: `cst ${f.status}` }, (f.status || 'modified')[0].toUpperCase()),
            h('span', { class: 'name' }, basename(f.path)),
            h('span', { class: 'arg' }, f.path.includes('/') ? f.path.slice(0, f.path.lastIndexOf('/')) : ''),
            h('span', { class: 'res' }, h('span', { class: 'ok' }, `+${f.added || 0}`), ' ', h('span', { class: 'bad' }, `−${f.deleted || 0}`)),
            icon('chev', 'tw'));
            return h('li', { class: 'tool' }, button, diff);
          })),
        ]),
        changes.truncated ? h('p', { class: 'line' }, `Showing the first ${files.length} changed files.`) : null,
      ]);
    } catch (error) {
      refill(sheet.body, h('p', { class: 'err' }, error.message));
    }
  }

  // -- live stream

  const live = stream(
    `api/session?machine=${encodeURIComponent(machineId)}&session=${encodeURIComponent(sessionId)}`,
    {
      snapshot(snap) {
        loadSnapshot(snap);
        schedule();
        refreshAll();
      },
      record(r) {
        if (!c.loaded) return;
        applyRecord(r);
        schedule();
        if (r?.type === 'agent_settled' || r?.type === 'compaction_end') refreshAll();
        else if (r?.type === 'tool_execution_end' && /^(subagent|job|bash)/.test(c.tools.get(r.toolCallId)?.name || '')) refreshDesktop();
      },
      resolved(data) {
        c.questions.delete(data?.id);
        drawChrome();
      },
      ended(data) {
        c.ended = data?.reason || true;
        c.working = false;
        live.close();
        c.linked = true;
        showBanner();
        // The host may end a stream before any conversation came: nothing is
        // loading any more, the card above the composer says why.
        if (!c.loaded) {
          c.loaded = true;
          c.reset = true;
        }
        schedule();
        drawChrome();
      },
    },
    (up, refusals) => {
      c.linked = up;
      c.refusals = refusals;
      showBanner();
      checkGone();
    },
  );

  // The host keeps refusing this session's stream and its machine, connected,
  // doesn't list it: say so instead of loading forever.
  function checkGone() {
    if (c.gone || c.ended || c.refusals < GONE_AFTER || !state.linked || !state.machines) return;
    const { machine, session } = meta();
    if (session || (machine && machine.status !== 'connected')) return;
    live.close();
    c.linked = true;
    showBanner();
    if (c.loaded) {
      c.ended = true;
    } else {
      c.gone = true;
      tx.replaceChildren(h('div', { class: 'empty' },
        h('span', { class: 'tile' }, icon('inbox')),
        h('h2', {}, 'This session isn’t there'),
        h('p', {}, `It ended, or it was closed on ${machine?.name || 'its machine'}.`),
        h('a', { class: 'btn', href: '#/' }, icon('back'), 'Back to Inbox')));
    }
    drawChrome();
  }

  drawChrome();
  drawThumbs();
  const stopTick = every(1000, tick);
  // While the agent works, its subagents and processes change on their own.
  const stopPoll = every(20000, () => {
    if (isWorking() && document.visibilityState === 'visible') refreshDesktop();
  });
  return {
    machines() {
      drawChrome();
      checkGone();
    },
    revive: () => live.revive(),
    streamDown: () => !c.linked,
    leave() {
      live.close();
      stopTick();
      stopPoll();
      sheetOpen?.();
      resized.disconnect();
      cancelAnimationFrame(frame);
      document.title = 'Gentle Shell';
    },
  };
}

// ---------------------------------------------------------------------------
// 4 · Machines and a new session

// The folder above `path` (POSIX or Windows), or null at a root.
export function parentPath(path) {
  const trimmed = String(path || '').replace(/[\\/]+$/, '');
  if (!trimmed || /^[A-Za-z]:$/.test(trimmed)) return null;
  const at = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  if (at < 0) return null;
  const parent = trimmed.slice(0, at);
  const sep = trimmed[at];
  if (!parent) return sep; // `/a` -> `/`
  return /^[A-Za-z]:$/.test(parent) ? parent + sep : parent; // `C:\a` -> `C:\`
}

// `name` inside `path`, with the separator `path` already uses.
export function joinPath(path, name) {
  const base = String(path || '');
  if (/[\\/]$/.test(base)) return base + name;
  const sep = base.match(/[\\/]/g)?.at(-1) || '/';
  return `${base}${sep}${name}`;
}

function machineStatus(machine) {
  if (machine.status === 'connected') return { text: 'Online', tone: 'on', icon: 'check' };
  if (machine.status === 'connecting') return { text: 'Connecting…', tone: 'wait', icon: 'spin' };
  return { text: unreachableText(machine), tone: 'off', icon: 'off' };
}

function sessionCounts(machine) {
  const sessions = machine.sessions || [];
  const working = sessions.filter((s) => s.state === 'working').length;
  const need = sessions.filter((s) => s.state === 'waiting').length;
  const parts = [];
  if (working) parts.push(`${working} working`);
  if (need) parts.push(`${need} ${need === 1 ? 'needs' : 'need'} you`);
  if (!parts.length) parts.push(plural(sessions.length, 'session'));
  return parts.join(', ');
}

function machinesScreen() {
  const pick = { machine: null, path: null, entries: null, loading: false, error: '', opening: false, openError: '', seq: 0 };
  let left = false; // the screen was left: ignore what still comes back
  const machineList = h('div', {});
  const folders = h('div', {});
  const startButton = h('button', { class: 'btn primary', type: 'button', onclick: start });
  const openError = h('p', { class: 'err', role: 'alert' });
  screen.replaceChildren(
    navbar('Machines'),
    h('main', {}, h('div', { class: 'scroll split' }, machineList, folders), h('div', { class: 'foot' }, openError, startButton)),
  );

  const selected = () => (state.machines || []).find((m) => m.id === pick.machine) || null;

  function choose(machine) {
    if (machine.status !== 'connected' || machine.id === pick.machine) return;
    pick.machine = machine.id;
    pick.path = null;
    pick.entries = null;
    browse('');
    draw();
  }

  async function browse(path) {
    const seq = ++pick.seq;
    pick.loading = true;
    pick.error = '';
    drawFolders();
    drawFoot();
    try {
      const data = await request(`api/browse?machine=${encodeURIComponent(pick.machine)}&path=${encodeURIComponent(path)}`);
      if (seq !== pick.seq) return;
      pick.path = data.path;
      pick.entries = Array.isArray(data.entries) ? data.entries : [];
    } catch (error) {
      if (seq !== pick.seq) return;
      pick.error = error.message;
    }
    pick.loading = false;
    drawFolders();
    drawFoot();
  }

  async function start() {
    const machine = selected();
    if (!machine || !pick.path || pick.loading || pick.opening) return;
    pick.opening = true;
    openError.textContent = '';
    drawFoot();
    try {
      const data = await request('api/open', { machine: machine.id, cwd: pick.path });
      if (left) return;
      if (!data?.session) throw new Error(`${machine.name} didn't say which session it started.`);
      location.hash = sessionHref(machine.id, data.session);
      return;
    } catch (error) {
      if (left) return;
      openError.textContent = `Couldn't start a session: ${error.message}`;
    }
    pick.opening = false;
    drawFoot();
  }

  function radioKeys(event) {
    const radios = [...machineList.querySelectorAll('[role=radio]:not(:disabled)')];
    const at = radios.indexOf(document.activeElement);
    if (at < 0) return;
    const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const next = radios[(at + step + radios.length) % radios.length];
    next.focus();
    next.click();
  }

  function drawMachines() {
    if (!state.machines) {
      refill(machineList, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Loading machines…'));
      return;
    }
    if (!pick.machine || selected()?.status !== 'connected') {
      const first = [...state.machines].sort((a, b) => Number(b.host) - Number(a.host)).find((m) => m.status === 'connected');
      if (first && first.id !== pick.machine) {
        pick.machine = first.id;
        pick.path = null;
        pick.entries = null;
        browse('');
      }
    }
    const items = state.machines.map((machine) => {
      const status = machineStatus(machine);
      const descId = `m-${machine.id}-d`;
      const checked = machine.id === pick.machine;
      const selectable = machine.status === 'connected';
      return h('li', {}, h('button', {
        class: 'opt', type: 'button', role: 'radio', 'aria-checked': String(checked), disabled: !selectable,
        tabindex: checked || (!pick.machine && selectable) ? '0' : '-1', 'aria-describedby': descId, 'data-key': `m-${machine.id}`,
        onclick: () => choose(machine),
      },
      h('span', { class: 'oi' }, icon(machine.status === 'unreachable' ? 'off' : osIcon(machine.os))),
      h('span', { class: 'ol' },
        h('b', {}, machine.name, machine.host ? h('span', { class: 'tag' }, 'Host') : null),
        h('span', { id: descId }, [osName(machine.os), status.text, machine.status === 'connected' ? sessionCounts(machine) : null].filter(Boolean).join(' · '))),
      h('span', { class: 'radio' })));
    });
    refill(machineList, [
      h('h2', { class: 'label eyebrow', id: 'start-on' }, 'Start a session on'),
      state.machines.length
        ? h('ul', { class: 'opts', role: 'radiogroup', 'aria-labelledby': 'start-on', onkeydown: radioKeys }, items)
        : h('p', { class: 'hint' }, 'No machines yet. Add them in Gentle Shell on a computer: Settings › Remote access.'),
      state.machines.length && !state.machines.some((m) => m.status === 'connected')
        ? h('p', { class: 'hint' }, 'No machine is connected right now. Sessions can start once one is back.')
        : null,
    ]);
  }

  function drawFolders() {
    const machine = selected();
    if (!machine) {
      refill(folders, []);
      return;
    }
    const parent = parentPath(pick.path);
    const dirs = (pick.entries || [])
      .filter((e) => e?.dir && e.name && !e.name.startsWith('.'))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
    // A recent folder that the list below already shows is not shown twice.
    const inList = new Set(dirs.map((e) => joinPath(pick.path || '', e.name)));
    const recent = [...new Set((machine.sessions || []).map((s) => s.cwd).filter(Boolean))].filter((cwd) => !inList.has(cwd)).slice(0, 5);
    const children = [
      h('h2', { class: 'label eyebrow', id: 'folder-on' }, `Folder on ${machine.name}`),
      h('div', { class: 'where-row' },
        pick.path ? pathView(pick.path) : h('span', { class: 'path' }, '~'),
        h('button', { class: 'btn sec small', type: 'button', disabled: !parent || pick.loading, 'data-key': 'up', onclick: () => browse(parent) }, icon('up'), 'Up')),
    ];
    if (recent.length) {
      children.push(h('h2', { class: 'label eyebrow' }, ui('recent')),
        h('ul', { class: 'opts', 'aria-label': 'Recent folders' }, recent.map((cwd) => h('li', {}, h('button', {
          class: 'opt compact', type: 'button', 'data-key': `r-${cwd}`, onclick: () => browse(cwd),
        }, h('span', { class: 'oi' }, icon('folder')), h('span', { class: 'ol' }, h('b', {}, basename(cwd)), pathView(cwd, false)), icon('chev', 'go'))))));
    }
    if (pick.loading) {
      children.push(h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Reading the folder…'));
    } else if (pick.error) {
      children.push(h('p', { class: 'err', role: 'alert' }, `Couldn't read the folder: ${pick.error}`),
        h('button', { class: 'btn sec small', type: 'button', onclick: () => browse(pick.path || '') }, 'Try again'));
    } else if (pick.entries) {
      children.push(h('h2', { class: 'label eyebrow' }, ui('in_folder', { folder: basename(pick.path) })), dirs.length
        ? h('ul', { class: 'opts', 'aria-label': `Folders in ${basename(pick.path)}` }, dirs.map((entry) => h('li', {}, h('button', {
          class: 'opt compact', type: 'button', 'data-key': `f-${entry.name}`, onclick: () => browse(joinPath(pick.path, entry.name)),
        }, h('span', { class: 'oi' }, icon('folder')), h('span', { class: 'ol' }, h('b', {}, entry.name, entry.repo ? h('span', { class: 'tag' }, 'Repo') : null)), icon('chev', 'go')))))
        : h('p', { class: 'hint' }, 'No folders inside this one.'));
    }
    refill(folders, children);
  }

  function drawFoot() {
    const machine = selected();
    const ready = machine?.status === 'connected' && pick.path && !pick.loading;
    startButton.disabled = !ready || pick.opening;
    startButton.textContent = pick.opening
      ? 'Starting…'
      : ready ? `Start in ${basename(pick.path)}` : 'Start a session';
  }

  function draw() {
    drawMachines();
    drawFolders();
    drawFoot();
  }
  draw();
  return {
    machines: draw,
    leave() {
      left = true;
      pick.seq++;
    },
  };
}

// ---------------------------------------------------------------------------
// Private bots: one bot's assignments on its owning machine, as Inbox cards.

// The language the catalog answers in; screens in it say so (`lang`), so a
// screen reader pronounces them right.
let botLang = 'en';
const botTexts = (() => {
  const source = globalThis.document?.getElementById('bot-text');
  // An installed app may still have the older shell cached during an update.
  if (!source) return null;
  const catalogs = JSON.parse(source.textContent);
  const language = navigator.language.toLowerCase().split('-')[0];
  if (catalogs[language]) botLang = language;
  return { ...catalogs.en, ...catalogs[language] };
})();

// The code block's copy action, in the page's own words.
setCopyLabels({ copy: ui('copy_code'), copied: ui('copied') });

// Deliberately page-memory only: private text never goes in browser storage.
const pendingBots = new Map(); // key(machine, bot) -> the submission not yet confirmed
const startingBots = new Map(); // [machine, bot, assignment] -> its start in flight
const newSubmissionId = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) => n.toString(16).padStart(2, '0')).join('');
const queuedFor = (item, bot) => item?.botId === bot && item.state === 'queued' &&
  typeof item.id === 'string' && typeof item.submissionId === 'string' && typeof item.text === 'string';
const RUN_STATES = new Set(['queued', 'notDelivered', 'unconfirmed', 'delivered']);
// A run as the server reports it: a start's answer, or a list row's summary.
const validRun = (run) => RUN_STATES.has(run?.state) && typeof run.sessionAvailable === 'boolean' &&
  (run.sessionId === null ? !run.sessionAvailable : typeof run.sessionId === 'string' && /^[0-9a-f]{16}$/.test(run.sessionId));
// A row's one short label: a delivered run says what its live session does
// now; idle only says it rests, never that the work succeeded.
const runLabel = (run) => run.state !== 'delivered'
  ? { queued: 'queued', notDelivered: 'not_delivered', unconfirmed: 'unconfirmed' }[run.state]
  : !run.sessionAvailable ? 'session_unavailable'
    : ['working', 'waiting', 'idle'].includes(run.activity) ? run.activity : 'delivered';
// That label as a row shows it; the catalog can be older than the script.
const assignmentLabel = (texts, run) => (validRun(run) && texts[`bots.status.${runLabel(run)}`]) ||
  texts['phone.bots.assignment_recorded'] || texts['phone.bots.queued'];

// An assignment as a card shows it: its group on the bot screen, the Inbox
// mark (`need`, `working`, `error`, `open`, or `off`) and one status line.
// Its session in the machines stream wins over the list's activity, so the
// card follows the session without reading the list again.
function assignmentState(texts, run, live) {
  if (!validRun(run)) return { group: 'rest', mark: 'open', line: assignmentLabel(texts, run) };
  const activity = ['working', 'waiting', 'idle'].includes(live?.state) ? live.state : run.activity;
  const label = runLabel({ ...run, activity });
  const line = [texts[`bots.status.${label}`] || assignmentLabel(texts, run), run.reason, !run.sessionAvailable && run.unavailableReason]
    .filter((text) => typeof text === 'string' && text).join(' · ');
  if (label === 'waiting') return { group: 'need', mark: 'need', line };
  if (label === 'working') return { group: 'working', mark: 'working', line };
  if (run.state === 'queued') return { group: 'waiting', mark: 'open', line };
  if (run.state === 'notDelivered') return { group: 'waiting', mark: 'error', line };
  return { group: 'rest', mark: label === 'session_unavailable' ? 'off' : 'open', line };
}

// Only queued work, or work that failed before a session was reserved.
const startable = (run) => validRun(run) && (run.state === 'queued' || (run.state === 'notDelivered' && run.sessionId === null));

// One start per assignment at a time, whichever screen asked: its failure as
// {key, detail}, or null once the server confirmed it.
function startBot(target) {
  const id = JSON.stringify([target.machine, target.botId, target.assignmentId]);
  if (!startingBots.has(id)) {
    startingBots.set(id, (async () => {
      try {
        const data = await request('api/bot-assignment-run', target);
        if (data?.machine !== target.machine || data.botId !== target.botId || data.assignmentId !== target.assignmentId ||
            !validRun(data)) throw new Error();
        return null;
      } catch (error) {
        const key = error.status === 501 ? 'run_unsupported'
          : error.refused || [400, 403, 404, 415].includes(error.status) ? 'start_refused' : 'start_unconfirmed';
        return { key, detail: error.refused ? error.message : '' };
      } finally {
        startingBots.delete(id);
      }
    })());
  }
  return startingBots.get(id);
}

// Weekdays as the server numbers them (0 is Sunday), shown Monday first.
const WEEK = [1, 2, 3, 4, 5, 6, 0];
const isTime = (time) => typeof time === 'string' && /^([01]\d|2[0-3]):[0-5]\d$/.test(time);

// `days` in words: every day, or Monday-first names with runs of three or more as ranges.
function daysText(days, t) {
  if (!days || days.length === 7) return t('daily_every_day');
  const runs = [];
  for (const day of WEEK.filter((day) => days.includes(day))) {
    const last = runs.at(-1);
    if (last && WEEK.indexOf(day) === WEEK.indexOf(last.at(-1)) + 1) last.push(day);
    else runs.push([day]);
  }
  const name = (day) => t(`day_${day}`);
  return runs.flatMap((run) => run.length >= 3 ? [`${name(run[0])}–${name(run.at(-1))}`] : run.map(name)).join(', ');
}

// The bot's one scheduled rule. Its work key stays internal: a new rule uses
// `daily`, an edit keeps the key read so the server keeps its schedule. A
// server that reports its `clock` takes a time and weekdays on that clock;
// a rule without them runs at 00:00 UTC and keeps doing so until either changes.
// A bot's daily rule as the server reports it: nothing, or a work key and text
// with an optional machine time and ascending weekdays.
const validDays = (days) => Array.isArray(days) && days.length > 0 &&
  days.every((day, i) => Number.isInteger(day) && day >= 0 && day < 7 && (i === 0 || days[i - 1] < day));
function validDaily(daily) {
  return daily === null || (typeof daily?.workKey === 'string' && typeof daily.text === 'string' &&
    Object.keys(daily).every((name) => ['workKey', 'text', 'time', 'days'].includes(name)) &&
    (daily.time === undefined || isTime(daily.time)) && (daily.days === undefined || (daily.time !== undefined && validDays(daily.days))));
}

function botDailyPanel(root, target, t, field) {
  const path = 'api/bot-daily';
  const valid = validDaily;
  const validClock = (clock) => clock === undefined ||
    (isTime(clock?.time) && Number.isInteger(clock.utcOffsetMinutes) && Object.keys(clock).length === 2);
  let active = true;
  let busy = false;
  let rule;
  let clock;
  let chosen = new Set();
  const input = h('textarea', { rows: 3, maxlength: 8192, oninput: draw });
  const time = h('input', { type: 'time', oninput: draw });
  const dayButtons = WEEK.map((day) => h('button', { type: 'button', class: 'chip-btn', 'aria-pressed': 'false', onclick: () => {
    if (!chosen.delete(day)) chosen.add(day);
    draw();
  } }, h('span', { class: 'pill' }, t(`day_${day}`))));
  const now = h('p', { class: 'hint' });
  const schedule = h('div', { class: 'bot-history' }, field(t('daily_time'), time),
    h('div', { class: 'bot-days', role: 'group', 'aria-label': t('daily_days') }, dayButtons), now);
  const save = h('button', { type: 'button', class: 'btn primary', onclick: () => send(false) }, t('daily_save'));
  const off = h('button', { type: 'button', class: 'btn sec small', onclick: () => send(true) }, t('daily_turn_off'));
  const note = h('div', { class: 'hint bot-work', role: 'status' });
  const when = h('p', { class: 'hint' }, t('daily_hint'));
  root.replaceChildren(when, note, field(t('daily_text'), input), schedule, save, off);
  schedule.hidden = true;

  function draw() {
    input.disabled = time.disabled = busy || rule === undefined;
    save.disabled = busy || rule === undefined || !input.value.trim() || (!!clock && (!isTime(time.value) || !chosen.size));
    off.hidden = !rule;
    off.disabled = busy;
    schedule.hidden = !clock;
    WEEK.forEach((day, i) => {
      dayButtons[i].setAttribute('aria-pressed', String(chosen.has(day)));
      dayButtons[i].className = chosen.has(day) ? 'chip-btn live' : 'chip-btn';
      dayButtons[i].disabled = busy || rule === undefined;
    });
  }

  function show(data) {
    if (data?.machine !== target.machine || data.botId !== target.botId || !valid(data.daily) || !validClock(data.clock)) throw new Error();
    rule = data.daily;
    clock = data.clock ?? clock;
    input.value = rule?.text ?? '';
    time.value = rule?.time ?? (rule ? '00:00' : '09:00');
    chosen = new Set(rule?.days ?? WEEK);
    note.textContent = t(rule ? 'daily_on' : 'daily_off');
    when.textContent = !clock || (rule && !rule.time) ? t('daily_hint')
      : rule ? t('daily_when').replace('{days}', daysText(rule.days, t)).replace('{time}', rule.time) : '';
    when.hidden = !when.textContent;
    if (clock) {
      const minutes = Math.abs(clock.utcOffsetMinutes);
      const pad = (n) => String(n).padStart(2, '0');
      const offset = `${clock.utcOffsetMinutes < 0 ? '-' : '+'}${pad(Math.floor(minutes / 60))}:${pad(minutes % 60)}`;
      now.textContent = t('daily_clock').replace('{time}', clock.time).replace('{offset}', offset);
    }
  }

  function failed(error) {
    note.replaceChildren(h('p', {}, t(error.status === 501 ? 'daily_unavailable' : error.refused ? 'daily_refused' : 'daily_failed')),
      ...(error.refused ? [h('p', {}, error.message)] : []));
  }

  async function load() {
    busy = true;
    note.textContent = t('daily_loading');
    draw();
    try {
      const data = await request(`${path}?${new URLSearchParams(target)}`);
      if (active) show(data);
    } catch (error) {
      if (active) failed(error);
    }
    busy = false;
    if (active) draw();
  }

  async function send(turnOff) {
    const text = input.value;
    if (!active || busy || (!turnOff && save.disabled)) return;
    if (!turnOff && (text.includes('\0') || new TextEncoder().encode(text).length > 8192)) {
      note.textContent = t('text_limit');
      return;
    }
    const daily = { workKey: rule?.workKey ?? 'daily', text };
    // A rule at 00:00 UTC stays one until its time or days change.
    const unchanged = rule && !rule.time && time.value === '00:00' && chosen.size === 7;
    if (clock && !unchanged) Object.assign(daily, { time: time.value, days: [...chosen].sort((a, b) => a - b) });
    busy = true;
    note.textContent = t('submitting');
    draw();
    try {
      const data = await request(path, { ...target, daily: turnOff ? null : daily });
      if (active) show(data);
    } catch (error) {
      if (active) failed(error);
    }
    busy = false;
    if (active) draw();
  }

  return { load, close() { active = false; root.replaceChildren(); } };
}

// Deleting the selected bot: one button, then a confirmation in place. The
// server removes the bot's own records and never a session's conversation;
// it says why when it refuses. `target()` is the selected {machine, botId}.
export function botDeleteControl(t, target, deleted) {
  const root = h('div', { class: 'bot-history' });
  let at = '';
  const show = (...nodes) => root.replaceChildren(...nodes);
  const idle = (...before) => show(...before, h('button', { type: 'button', class: 'btn sec warn', onclick: () => ask() }, t('delete')));
  const ask = () => show(h('p', { class: 'hint' }, t('delete_warning')),
    h('button', { type: 'button', class: 'btn danger small', onclick: remove }, t('delete_confirm')),
    h('button', { type: 'button', class: 'btn sec small', onclick: () => idle() }, t('delete_cancel')));

  async function remove() {
    const { machine, botId } = target();
    const key = `${machine} ${botId}`;
    show(h('p', { class: 'hint', role: 'status' }, t('deleting')));
    try {
      const data = await request('api/bot-delete', { machine, botId });
      if (data?.machine !== machine || data.botId !== botId || data.deleted !== true) throw new Error();
    } catch (error) {
      if (at !== key) return;
      const why = error.status === 501 ? t('delete_unavailable') : error.refused ? error.message : t('delete_failed');
      idle(h('p', { class: 'err', role: 'alert' }, why));
      return;
    }
    // The server confirmed: it is deleted, whatever the follow-up does.
    if (at !== key) return;
    show(h('p', { class: 'hint', role: 'status' }, t('deleted')));
    try {
      await deleted();
    } catch {
      // A failed reload does not undo the deletion; the Bots tab reads again.
    }
  }

  return {
    el: root,
    sync() {
      const { machine, botId } = target();
      const key = botId ? `${machine} ${botId}` : '';
      if (key === at) return;
      at = key;
      root.hidden = !key;
      if (key) idle();
      else show();
    },
  };
}

// The Bots tab's own form: a folder as the reader knows it, and the sheet
// that makes a private bot.

// A folder as the reader knows it: `~` for the machine's home, the rest after
// it; anything else stays whole.
function fromHome(path, home) {
  const base = String(home || '').replace(/[\\/]+$/, '');
  const full = String(path || '');
  if (!base || !full.startsWith(base)) return full;
  const rest = full.slice(base.length);
  if (!rest) return '~';
  return /^[\\/]/.test(rest) ? `~${rest}` : full;
}

// The form that makes a private bot, from the Bots tab: the machine it lives
// on, a folder picked from that machine's own list, its name and what it is
// for. The machine's own rule decides what a valid bot is (`BotSpec::parse`),
// so all four are required and Create waits until they are there. A refusal
// says why above the buttons and keeps everything the reader typed.
function newBotSheet(texts, machines) {
  const t = (name) => texts[`phone.bots.${name}`] ?? name;
  const bytes = (text) => new TextEncoder().encode(text).length;
  const connected = (machines || []).filter((machine) => machine.status === 'connected');
  const pick = {
    machine: (connected.find((machine) => machine.host) || connected[0])?.id ?? null, // the host if it is here
    home: '', // where an empty browse lands: that machine's home
    folder: '',
    path: null,
    entries: null,
    browsing: false,
    loading: false,
    folderError: '',
    name: '',
    instructions: '',
    sending: false,
    error: '',
    seq: 0, // the last browse asked for: an older answer is dropped
  };
  const selected = () => connected.find((machine) => machine.id === pick.machine) || null;
  // The machine's rules: words and bytes under its limits, no control
  // characters in a name and no NUL in instructions.
  const nameOk = () => pick.name.trim() !== '' && bytes(pick.name) <= 128 && !/[\u0000-\u001f\u007f]/.test(pick.name);
  const instructionsOk = () => pick.instructions.trim() !== '' &&
    bytes(pick.instructions) <= 8192 && !pick.instructions.includes('\0');
  const ready = () => !!selected() && !!pick.folder && nameOk() && instructionsOk();

  const machineList = h('div', {});
  const folderText = h('bdi', {}); // `bdi`: the path keeps its own reading order inside a cut-at-the-start span
  const folderPath = h('span', { class: 'path' }, folderText);
  const changeFolder = h('button', { class: 'btn sec small', type: 'button', onclick: () => browse('') }, t('new_folder_change'));
  const nameInput = h('input', { type: 'text', autocomplete: 'off', oninput: () => {
    pick.name = nameInput.value;
    drawFoot();
  } });
  const instructionsInput = h('textarea', { rows: '4', oninput: () => {
    pick.instructions = instructionsInput.value;
    drawFoot();
  } });
  const form = h('div', { class: 'gform' },
    h('div', { class: 'field' }, h('span', { class: 'eyebrow', id: 'new-bot-machine' }, t('new_machine')), machineList),
    h('div', { class: 'field' }, h('span', { class: 'flabel' }, t('folder')),
      h('span', { class: 'folderrow' }, icon('folder'), folderPath, changeFolder)),
    h('label', { class: 'field' }, h('span', { class: 'flabel' }, t('new_name')), nameInput),
    h('label', { class: 'field' }, h('span', { class: 'flabel' }, t('new_instructions')), instructionsInput),
    h('p', { class: 'hint' }, t('new_hint')));
  const browseView = h('div', { class: 'gform' });
  const content = h('div', {});

  const errorLine = h('p', { class: 'err', role: 'alert' });
  const createLabel = h('span', {}, t('new_create'));
  const createButton = h('button', { class: 'btn primary', type: 'button', onclick: create }, icon('check'), createLabel);
  const footer = h('div', { class: 'foot' }, errorLine, createButton,
    h('button', { class: 'btn sec', type: 'button', onclick: () => shut() }, t('new_cancel')));
  const { close: shut } = openSheet(t('new_title'), content, { full: true, footer });

  function drawMachines() {
    const rows = (machines || []).map((machine) => {
      const status = machineStatus(machine);
      const checked = machine.id === pick.machine;
      const selectable = machine.status === 'connected';
      return h('li', {}, h('button', {
        class: 'opt', type: 'button', role: 'radio', 'aria-checked': String(checked), disabled: !selectable,
        onclick: () => choose(machine),
      },
      h('span', { class: 'oi' }, icon(machine.status === 'unreachable' ? 'off' : osIcon(machine.os))),
      h('span', { class: 'ol' },
        h('b', {}, machine.name, machine.host ? h('span', { class: 'tag' }, 'Host') : null),
        h('span', {}, [osName(machine.os), status.text, machine.status === 'connected' ? sessionCounts(machine) : null].filter(Boolean).join(' · '))),
      h('span', { class: 'radio' })));
    });
    refill(machineList, machines?.length
      ? h('ul', { class: 'opts', role: 'radiogroup', 'aria-labelledby': 'new-bot-machine' }, rows)
      : h('p', { class: 'hint' }, t('new_no_machines')));
  }

  function drawFolder() {
    folderText.textContent = pick.folder ? fromHome(pick.folder, pick.home) : t('new_no_folder');
    changeFolder.disabled = !selected();
  }

  // The same folder browser the Machines screen uses: the machine's folders,
  // the parent above them, and the folder the reader is in as the choice.
  function drawBrowse() {
    const machine = selected();
    const parent = parentPath(pick.path);
    const dirs = (pick.entries || [])
      .filter((entry) => entry?.dir && entry.name && !entry.name.startsWith('.'))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
    const on = t('new_folder_on').replace('{machine}', machine?.name || '');
    const children = [
      h('h2', { class: 'label eyebrow' }, on),
      h('div', { class: 'where-row' },
        h('span', { class: 'path' }, h('bdi', {}, pick.path ? fromHome(pick.path, pick.home) : '~')),
        h('button', { class: 'btn sec small', type: 'button', disabled: !parent || pick.loading, onclick: () => browse(parent) },
          icon('up'), t('new_folder_up'))),
    ];
    if (pick.loading) {
      children.push(h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), t('new_folder_loading')));
    } else if (pick.folderError) {
      children.push(h('p', { class: 'err', role: 'alert' }, [t('new_folder_failed'), pick.folderError].filter(Boolean).join(' ')),
        h('button', { class: 'btn sec small', type: 'button', onclick: () => browse(pick.path || '') }, t('new_folder_retry')));
    } else if (pick.entries) {
      children.push(dirs.length
        ? h('ul', { class: 'opts', 'aria-label': on }, dirs.map((entry) => h('li', {}, h('button', {
          class: 'opt compact', type: 'button', onclick: () => browse(joinPath(pick.path || '', entry.name)),
        }, h('span', { class: 'oi' }, icon('folder')),
        h('span', { class: 'ol' }, h('b', {}, entry.name, entry.repo ? h('span', { class: 'tag' }, 'Repo') : null)), icon('chev', 'go')))))
        : h('p', { class: 'hint' }, t('new_folder_empty')));
    }
    children.push(h('button', {
      class: 'btn primary', type: 'button', disabled: pick.loading || !pick.folder,
      onclick: () => {
        pick.browsing = false;
        draw();
      },
    }, t('new_folder_use')));
    refill(browseView, children);
  }

  function drawFoot() {
    createButton.disabled = pick.sending || !ready();
    createLabel.textContent = pick.sending ? t('new_creating') : t('new_create');
    errorLine.textContent = pick.error;
  }

  function draw() {
    footer.hidden = pick.browsing;
    if (pick.browsing) {
      refill(content, browseView);
      drawBrowse();
    } else {
      refill(content, form);
      drawMachines();
      drawFolder();
    }
    drawFoot();
  }

  function choose(machine) {
    if (machine.status !== 'connected' || machine.id === pick.machine) return;
    pick.machine = machine.id;
    // A folder is on one machine: another machine starts without one.
    pick.folder = '';
    pick.home = '';
    pick.path = null;
    pick.entries = null;
    pick.folderError = '';
    pick.seq++;
    drawMachines();
    drawFolder();
    drawFoot();
  }

  async function browse(path) {
    if (!pick.machine) return;
    const seq = ++pick.seq;
    pick.browsing = true;
    pick.loading = true;
    pick.folderError = '';
    draw();
    try {
      const data = await request(`api/browse?machine=${encodeURIComponent(pick.machine)}&path=${encodeURIComponent(path)}`);
      if (seq !== pick.seq) return;
      if (typeof data?.path !== 'string') throw new Error();
      pick.path = data.path;
      // Browsing picks the folder, as on the Machines screen; an empty path
      // asks for the home, which is what the form shows as `~`.
      if (!path) pick.home = data.path;
      pick.folder = data.path;
      pick.entries = Array.isArray(data.entries) ? data.entries : [];
    } catch (error) {
      if (seq !== pick.seq) return;
      pick.folderError = error.message;
    }
    pick.loading = false;
    draw();
  }

  async function create() {
    const machine = selected();
    if (!machine || !ready() || pick.sending) return;
    pick.sending = true;
    pick.error = '';
    drawFoot();
    let bot;
    try {
      const data = await request('api/bot-create', { machine: machine.id, name: pick.name, cwd: pick.folder, instructions: pick.instructions });
      if (data?.machine !== machine.id || typeof data.bot?.id !== 'string' || !/^[0-9a-f]{16}$/.test(data.bot.id)) throw new Error();
      bot = data.bot;
    } catch (error) {
      pick.error = error.refused || [400, 404, 501].includes(error.status) ? error.message : t('new_failed');
      pick.sending = false;
      drawFoot();
      return;
    }
    shut();
    location.hash = `#/bots/${encodeURIComponent(machine.id)}/${bot.id}`;
  }

  draw();
}

// The Bots tab: each connected machine's bots and what their latest
// assignment is doing, as Inbox cards. It only reads; a card opens that
// bot's screen, and its one action makes a new one.
export function botsOverview(root, texts) {
  const t = (name) => texts[`phone.bots.${name}`];
  const asked = new Map(); // connected machine id -> {bots: null while reading, failed}
  let machines = null;
  let left = false;
  const body = h('div', { class: 'scroll' });
  const newBot = h('button', { class: 'btn primary', type: 'button', onclick: () => newBotSheet(texts, machines) },
    icon('plus'), t('new_title') || 'New bot');
  root.replaceChildren(navbar(texts['bots.title']), h('main', {}, body), h('div', { class: 'foot' }, newBot));

  async function read(machine) {
    const entry = { bots: null, failed: false };
    asked.set(machine.id, entry);
    const id = encodeURIComponent(machine.id);
    const current = () => !left && asked.get(machine.id) === entry;
    try {
      const data = await request(`api/bots?machine=${id}`);
      if (!current()) return;
      if (data?.machine !== machine.id || !Array.isArray(data.bots) ||
          !data.bots.every((bot) => typeof bot?.id === 'string' && typeof bot.name === 'string')) throw new Error();
      entry.bots = await Promise.all(data.bots.map(async (bot) => {
        try {
          const list = await request(`api/bot-assignments?machine=${id}&botId=${encodeURIComponent(bot.id)}`);
          if (list?.machine !== machine.id || list.botId !== bot.id || !Array.isArray(list.assignments) ||
              !list.assignments.every((item) => queuedFor(item, bot.id))) throw new Error();
          const last = list.assignments.at(-1);
          return { ...bot, last, run: last && list.runs?.[last.id] };
        } catch {
          return { ...bot, failed: true };
        }
      }));
    } catch (error) {
      // Without private bots (501) or gone (404), a machine is left out.
      entry.bots = [];
      entry.failed = error.status !== 501 && error.status !== 404;
    }
    if (current()) draw();
  }

  function botCard(machine, bot) {
    const live = machine.sessions?.find((s) => s.id === bot.run?.sessionId);
    const { mark, line } = bot.failed ? { mark: 'off', line: t('history_failed') }
      : !bot.last ? { mark: 'open', line: t('history_empty') } : assignmentState(texts, bot.run, live);
    return h('a', {
      class: `card ${mark}`, href: `#/bots/${encodeURIComponent(machine.id)}/${encodeURIComponent(bot.id)}`, 'data-key': key(machine.id, bot.id),
    }, h('span', { class: 'ct' }, bot.name), h('span', { class: 'ca' }, line),
    h('span', { class: 'chips' }, h('span', { class: 'chip mac' }, icon(osIcon(machine.os)), machine.name), mark === 'open' ? null : stateTag(mark === 'off' ? 'offline' : mark)));
  }

  function draw() {
    newBot.disabled = !machines;
    if (!machines) {
      refill(body, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), texts['bots.loading']));
      return;
    }
    const groups = machines.flatMap((machine) => {
      const entry = asked.get(machine.id);
      if (!entry?.failed && !entry?.bots?.length) return [];
      return [h('h2', { class: 'shead' }, h('span', { class: 'eyebrow' }, machine.name),
        entry.failed ? null : h('span', { class: 'count' }, String(entry.bots.length))), entry.failed
        ? h('p', { class: 'hint' }, texts['bots.list_failed'])
        : h('ul', { class: 'cards' }, entry.bots.map((bot) => h('li', {}, botCard(machine, bot))))];
    });
    if ([...asked.values()].some((entry) => !entry.bots)) {
      groups.push(h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), texts['bots.loading']));
    } else if (!groups.length) {
      groups.push(h('div', { class: 'empty' }, h('span', { class: 'tile' }, icon('agents')), h('h2', {}, t('overview_empty')), h('p', {}, t('overview_create'))));
    }
    refill(body, groups);
  }

  return {
    machines(list) {
      machines = list;
      const connected = (list || []).filter((machine) => machine.status === 'connected');
      for (const id of asked.keys()) if (!connected.some((machine) => machine.id === id)) asked.delete(id);
      for (const machine of connected) if (!asked.has(machine.id)) read(machine);
      draw();
    },
    leave() {
      left = true;
    },
  };
}

// The bot screen's groups, in the Inbox's order: what needs the owner first.
const BOT_GROUPS = ['need', 'working', 'waiting', 'rest'];
const BOT_MARKS = { need: 'error', working: 'mark', waiting: 'clock', rest: 'check' };

// One bot of one machine (`target` {machine, bot}, from `#/bots/<machine>/<bot>`):
// its assignments as Inbox cards grouped by state, newest first, and a
// composer that queues new work and starts it. The list reads itself again
// when that machine's sessions change, when the app comes back, and after
// every action; never twice at once. The gear opens what is not daily use.
export function botsScreen(root, texts, target) {
  const t = (name) => texts[`phone.bots.${name}`];
  const field = (label, input) => h('label', { class: 'field' }, h('span', { class: 'flabel' }, label), input);
  const machineId = target.machine;
  const botId = target.bot;
  const scope = key(machineId, botId);
  let machine = null; // as the machines stream last listed it
  let listed = false; // the stream listed the machines at least once
  let seen; // that machine's status and sessions as last seen
  let bot = null; // {id, name} once its machine lists it
  let botState = 'idle'; // loading, ready, gone, missing, unsupported or failed
  let items = null; // the assignments as last read, oldest first
  let runs = {};
  let listError = '';
  let daily = { state: 'idle', rule: null }; // what it does every day, for the row on top
  let doneShown = false; // the Done group, folded until asked
  let reading = false;
  let again = false;
  let left = false;
  let settings = null; // the open settings' daily panel
  let followedSubmission = null;
  const notes = new Map(); // assignment id -> why its start did not go through
  const expanded = new Set(); // cards whose whole text the reader opened
  const followed = new Set(); // starts this screen waits for

  const reachable = () => machine?.status === 'connected';
  const ready = () => reachable() && botState === 'ready';

  const title = h('h1', { tabindex: '-1' });
  const chips = h('span', { class: 'chips' });
  const gear = h('button', { class: 'iconbtn', type: 'button', 'aria-label': t('settings'), onclick: openSettings }, icon('gear'));
  const header = h('header', { class: 'convhead' },
    h('a', { class: 'back', href: '#/all-bots', 'aria-label': t('back') }, icon('back')),
    h('div', { class: 'tw' }, title, chips), gear);
  const notice = h('div', {});
  const list = h('div', { class: 'scroll col bot-list' });
  const input = h('textarea', { id: 'bot-composer', rows: '1', autocomplete: 'off', maxlength: 8192, oninput: () => {
    input.style.height = 'auto';
    input.style.height = `${input.scrollHeight}px`;
    drawComposer();
  }, onkeydown: (e) => {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      send();
    }
  } });
  const sendButton = h('button', { class: 'act', type: 'submit', 'aria-label': t('send') }, icon('up'));
  const sendNote = h('p', { class: 'err', role: 'alert' });
  const form = h('form', { class: 'composer bot', onsubmit: (e) => {
    e.preventDefault();
    return send();
  } }, h('div', { class: 'box' }, h('label', { class: 'sr', for: 'bot-composer' }, t('compose_label')), input, sendButton), sendNote);
  const main = h('main', {}, notice, list, form);
  root.replaceChildren(header, main);

  // An unconfirmed submission of this bot, from before the screen was left.
  const waiting = pendingBots.get(scope);
  if (waiting) {
    input.value = waiting.text;
    if (waiting.sending) followSubmission(waiting);
    else sendNote.textContent = t('unconfirmed');
  }

  async function loadBot() {
    botState = 'loading';
    draw();
    try {
      const data = await request(`api/bots?machine=${encodeURIComponent(machineId)}`);
      if (left) return;
      if (data?.machine !== machineId || !Array.isArray(data.bots) ||
          !data.bots.every((entry) => typeof entry?.id === 'string' && typeof entry.name === 'string')) throw new Error();
      bot = data.bots.find((entry) => entry.id === botId) || null;
      botState = bot ? 'ready' : 'gone';
    } catch (error) {
      if (left) return;
      // 404: the hub no longer knows the machine.
      botState = error.status === 501 ? 'unsupported' : error.status === 404 ? 'missing' : 'failed';
    }
    draw();
    reload();
  }

  // One read at a time; whatever asks meanwhile gets one more read after it.
  function reload() {
    if (left || !ready()) return;
    if (reading) {
      again = true;
      return;
    }
    reading = true;
    readList().finally(() => {
      reading = false;
      if (again) {
        again = false;
        reload();
      }
    });
  }

  async function readList() {
    try {
      const data = await request(`api/bot-assignments?machine=${encodeURIComponent(machineId)}&botId=${encodeURIComponent(botId)}`);
      if (left) return;
      if (data?.machine !== machineId || data.botId !== botId || !Array.isArray(data.assignments) ||
          !data.assignments.every((item) => queuedFor(item, botId))) throw new Error();
      items = data.assignments;
      runs = data.runs && typeof data.runs === 'object' ? data.runs : {};
      listError = '';
      // The list confirms a submission whose answer was lost.
      const attempt = pendingBots.get(scope);
      if (attempt && !attempt.sending && items.some((item) => item.submissionId === attempt.submissionId)) {
        pendingBots.delete(scope);
        if (input.value === attempt.text) input.value = '';
        sendNote.textContent = '';
      }
    } catch (error) {
      if (left) return;
      listError = error.status === 501 ? texts['bots.unavailable'] : error.status === 404 ? t('machine_unavailable') : t('history_failed');
    }
    draw();
  }

  function start(assignmentId) {
    if (startingBots.has(JSON.stringify([machineId, botId, assignmentId]))) return;
    notes.delete(assignmentId);
    const started = startBot({ machine: machineId, botId, assignmentId });
    draw();
    return follow(assignmentId, started);
  }

  // Once a start settles, its card says why it failed, and the list is read again.
  function follow(assignmentId, started) {
    if (followed.has(assignmentId)) return started;
    followed.add(assignmentId);
    return started.then((failure) => {
      followed.delete(assignmentId);
      if (left) return;
      if (failure) notes.set(assignmentId, [t(failure.key), failure.detail].filter(Boolean).join(' '));
      reload();
    });
  }

  function card(item) {
    const run = runs[item.id];
    const live = validRun(run) ? machine?.sessions?.find((s) => s.id === run.sessionId) : null;
    const { mark, line } = assignmentState(texts, run, live);
    const queued = run?.state === 'queued';
    const href = validRun(run) && run.sessionAvailable ? sessionHref(machineId, run.sessionId) : null;
    const open = expanded.has(item.id);
    const text = href ? h('span', { class: 'ct clamp' }, item.text)
      : h('button', { class: open ? 'ct' : 'ct clamp', type: 'button', 'aria-expanded': String(open), 'data-key': `text-${item.id}`, onclick: () => {
        const now = !expanded.delete(item.id);
        if (now) expanded.add(item.id);
        text.className = now ? 'ct' : 'ct clamp';
        text.setAttribute('aria-expanded', String(now));
      } }, item.text);
    const starting = startingBots.get(JSON.stringify([machineId, botId, item.id]));
    if (starting) follow(item.id, starting);
    const note = notes.get(item.id);
    // The state as one word: queued work says so with a clock, in the info tone,
    // instead of repeating it in the line below.
    const tag = queued ? h('span', { class: 'st info' }, icon('clock', 'm'), texts['bots.status.queued'])
      : mark === 'open' ? null : stateTag(mark === 'off' ? 'offline' : mark);
    const time = validTime(live?.since)
      ? h('time', { class: 'tm time', datetime: new Date(live.since).toISOString() }, ago(live.since))
      : null;
    let action = null;
    if (startable(run) && !href) {
      action = h('button', { class: 'btn sec small start', type: 'button', 'data-key': `start-${item.id}`, onclick: () => start(item.id) },
        starting ? t('starting') : t('start'));
      action.disabled = !!starting || !reachable();
    } else if (href && mark === 'need') {
      // The card is the link, so Reply is a mark of where the press goes, not a
      // second control: a button inside a link would be unreachable by keyboard.
      action = h('span', { class: 'btn sec small reply', 'aria-hidden': 'true' }, t('reply'));
    }
    // Beside a time the tag waits in the meta row; on its own it sits top-right.
    const meta = [time ? tag : null, action].filter(Boolean);
    return h(href ? 'a' : 'div', { class: `card ${mark}`, href, 'data-key': href ? item.id : null },
      text,
      time || tag,
      queued && !note ? null : h('span', { class: 'ca' }, note ? `${line} · ${note}` : line),
      meta.length ? h('span', { class: 'chips' }, meta) : null);
  }

  // The bot's scheduled work, read once for its summary row: the row opens the
  // settings that can change it.
  async function readDaily() {
    if (daily.state !== 'idle') return;
    daily = { state: 'loading', rule: null };
    try {
      const data = await request(`api/bot-daily?${new URLSearchParams({ machine: machineId, botId })}`);
      if (left) return;
      if (data?.machine !== machineId || data.botId !== botId || !validDaily(data.daily)) throw new Error();
      daily = { state: 'ready', rule: data.daily };
    } catch {
      if (left) return;
      daily = { state: 'failed', rule: null };
    }
    draw();
  }

  function dailyRow() {
    if (!ready() || daily.state !== 'ready') return null;
    const rule = daily.rule;
    const when = !rule ? t('daily_none')
      : rule.time ? t('daily_at').replace('{days}', daysText(rule.days, t)).replace('{time}', rule.time)
        : t('daily_every_day');
    return h('button', { class: 'daily', type: 'button', 'data-key': 'daily', onclick: openSettings },
      h('span', { class: 'rb' }, h('span', { class: 'ct' }, t('daily')), h('span', { class: 'ca' }, when)),
      icon('chev', 'tw'));
  }

  function draw() {
    title.textContent = bot?.name || texts['bots.title'];
    refill(chips, [h('span', { class: 'chip mac' }, icon(osIcon(machine?.os)), machine?.name || machineId)]);
    gear.disabled = !bot;
    const problem = (listed && !reachable()) || botState === 'missing' ? t('machine_unavailable')
      : botState === 'unsupported' ? texts['bots.unavailable']
        : botState === 'gone' ? t('gone')
          : botState === 'failed' ? texts['bots.list_failed'] : '';
    refill(notice, problem ? h('p', { class: 'notice', role: 'status' }, icon('off'), h('span', {}, problem)) : null);
    const top = dailyRow();
    if (!items) {
      const loading = !listed || (reachable() && (botState === 'loading' || (botState === 'ready' && !listError)));
      refill(list, [top, loading ? h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), t('history_loading'))
        : listError ? h('p', { class: 'hint', role: 'status' }, listError) : null]);
    } else if (!items.length) {
      refill(list, [top, h('div', { class: 'empty' }, h('p', {}, t('empty')))]);
    } else {
      const shown = items.map((item) => ({ item, group: assignmentState(texts, runs[item.id], machine?.sessions?.find((s) => s.id === runs[item.id]?.sessionId)).group }));
      refill(list, [top, listError ? h('p', { class: 'hint', role: 'status' }, listError) : null, ...BOT_GROUPS.flatMap((group) => {
        const rows = shown.filter((x) => x.group === group).reverse();
        if (!rows.length) return [];
        const id = `bot-group-${group}`;
        const cards = h('ul', { class: 'cards', id }, rows.map(({ item }) => h('li', {}, card(item))));
        const label = h('span', { class: `eyebrow ${group}` }, t(`group_${group}`));
        const count = h('span', { class: 'count' }, String(rows.length));
        if (group !== 'rest') return [h('h2', { class: `shead ${group}` }, icon(BOT_MARKS[group], 'm'), label, count), cards];
        // Done work is folded into a row of its own, as the Inbox folds Open.
        cards.hidden = !doneShown;
        return [h('h2', {}, h('button', {
          class: 'shead rest', type: 'button', 'aria-expanded': String(doneShown), 'aria-controls': id, 'data-key': id,
          onclick: () => {
            doneShown = !doneShown;
            draw();
          },
        }, icon(BOT_MARKS[group], 'm'), label, count, icon('chev', 'tw'))), cards];
      })]);
    }
    if (ready() && daily.state === 'idle') readDaily();
    drawComposer();
  }

  function drawComposer() {
    const attempt = pendingBots.get(scope);
    input.disabled = !ready();
    input.readOnly = !!attempt?.sending;
    input.setAttribute('placeholder', bot ? t('compose').replace('{}', bot.name) : '');
    sendButton.disabled = !ready() || !!attempt?.sending || !input.value?.trim();
    sendButton.setAttribute('aria-label', attempt?.sending ? t('submitting') : t('send'));
  }

  // Queue the text, then start it. A submission the server didn't confirm
  // keeps its id: sending the same text again retries it, so the server
  // records it once; other text is new work.
  async function send() {
    if (sendButton.disabled) return;
    const text = input.value;
    if (text.includes('\0') || new TextEncoder().encode(text).length > 8192) {
      sendNote.textContent = t('text_limit');
      return;
    }
    const previous = pendingBots.get(scope);
    const retry = previous?.text === text ? previous : null;
    const attempt = retry ?? { text, submissionId: newSubmissionId() };
    attempt.sending = true;
    pendingBots.set(scope, attempt);
    followSubmission(attempt);
    sendNote.textContent = '';
    drawComposer();
    let status;
    let assignment;
    try {
      const data = await request('api/bot-assignments', { machine: machineId, botId, submissionId: attempt.submissionId, text });
      if (data?.machine !== machineId || !queuedFor(data.assignment, botId) || data.assignment.submissionId !== attempt.submissionId) throw new Error();
      assignment = data.assignment;
      pendingBots.delete(scope);
    } catch (error) {
      if (!retry && (error.refused || [400, 403, 413, 415, 501].includes(error.status))) {
        status = error.status === 501 ? 'unavailable' : 'refused';
        pendingBots.delete(scope);
      } else {
        status = 'unconfirmed';
      }
    }
    attempt.sending = false;
    // Queued work starts right away, also when its screen was left meanwhile.
    const started = assignment && startBot({ machine: machineId, botId, assignmentId: assignment.id });
    attempt.settled?.(status, assignment, started);
    await started;
  }

  // A submission can outlive its screen. Only the screen currently showing
  // that bot gets its outcome.
  function followSubmission(attempt) {
    if (followedSubmission?.settled === finishSubmission) delete followedSubmission.settled;
    followedSubmission = attempt;
    if (attempt) attempt.settled = finishSubmission;
  }

  function finishSubmission(status, assignment, started) {
    followSubmission(null);
    if (assignment) {
      input.value = '';
      sendNote.textContent = '';
      reload();
      follow(assignment.id, started);
    } else {
      sendNote.textContent = status === 'unavailable' ? texts['bots.unavailable'] : t(status);
    }
    drawComposer();
  }

  // Settings: what is not daily use, in its own view over the bot's.
  function openSettings() {
    if (!bot || settings) return;
    const daily = h('div', { class: 'gform' });
    const heading = h('h1', { tabindex: '-1' }, t('settings_title'));
    // Once deleted, the Bots tab reads the machine again; nothing here depends on that read.
    // Its page replaces this bot's in the history: Back never reopens a bot the machine no longer lists.
    const removal = t('delete') && botDeleteControl(t, () => ({ machine: machineId, botId }), () => { location.replace('#/all-bots'); });
    root.replaceChildren(
      h('header', { class: 'navbar' }, h('button', { class: 'back', type: 'button', 'aria-label': bot.name, onclick: closeSettings }, icon('back')), heading, h('span', { class: 'pad' })),
      h('main', {}, h('div', { class: 'scroll bot-scroll' }, h('section', { class: 'bot-history' },
        ...[['folder', bot.cwd], ['instructions', bot.instructions]].flatMap(([name, value]) => typeof value === 'string' && value
          ? [h('h2', { class: 'label eyebrow' }, t(name)), h('p', { class: 'bot-readonly' }, value)] : []),
        h('h2', { class: 'label eyebrow' }, t('daily')), daily, removal?.el))));
    removal?.sync();
    heading.focus();
    settings = botDailyPanel(daily, { machine: machineId, botId }, t, field);
    return settings.load();
  }

  function closeSettings() {
    settings?.close();
    settings = null;
    daily = { state: 'idle', rule: null }; // it may have changed there
    root.replaceChildren(header, main);
    draw();
    title.focus();
  }

  draw();
  return {
    machines(machines) {
      if (left) return;
      listed = !!machines;
      machine = (machines || []).find((m) => m.id === machineId) || null;
      const now = JSON.stringify([machine?.status, (machine?.sessions || []).map((s) => [s.id, s.state, s.since])]);
      const changed = now !== seen;
      seen = now;
      if (reachable()) {
        if (botState === 'idle' || (changed && botState === 'failed')) loadBot();
        else if (changed) reload();
      }
      draw();
    },
    revive() {
      if (!reachable()) return;
      if (botState === 'failed') loadBot();
      else reload();
    },
    leave() {
      left = true;
      followSubmission(null);
      settings?.close();
    },
  };
}

// ---------------------------------------------------------------------------
// Stats: what each machine's subscriptions have left, and its recent usage

// When a usage window starts over: unix seconds or ms.
function resetText(at) {
  if (typeof at !== 'number' || !Number.isFinite(at)) return '';
  const ms = at < 1e12 ? at * 1000 : at;
  const s = Math.round((ms - Date.now()) / 1000);
  if (s <= 0) return 'resets now';
  const d = Math.floor(s / 86400);
  const hours = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `resets in ${d ? `${d}d ${hours}h` : hours ? `${hours}h ${m}m` : `${m}m`}`;
}

export function usageRows(data) {
  return (Array.isArray(data?.providers) ? data.providers : []).map((p) => ({
    provider: String(p.provider || ''),
    plan: typeof p.plan === 'string' ? p.plan : '',
    status: String(p.status || ''),
    fetchedAt: p.fetchedAt,
    limits: (Array.isArray(p.limits) ? p.limits : []).map((l) => ({
      name: String(l.name || ''),
      reached: l.limitReached === true,
      windows: (Array.isArray(l.windows) ? l.windows : []).map((w) => ({
        label: String(w.label || ''),
        percent: Math.max(0, Math.min(100, Number(w.usedPercent) || 0)),
        reset: resetText(w.resetAt),
      })),
    })),
  }));
}

const PROVIDER_NAMES = { anthropic: 'Claude', openai: 'OpenAI', 'openai-codex': 'ChatGPT (Codex)', google: 'Gemini', 'google-gemini-cli': 'Gemini CLI', 'github-copilot': 'GitHub Copilot', xai: 'Grok' };

function statsScreen() {
  const body = h('div', { class: 'scroll grid2' });
  const asked = new Map(); // machine id -> {loading, error, usage, stats, session}
  let left = false;
  screen.replaceChildren(navbar('Stats'), h('main', {}, body));

  async function load(machine, refresh = false) {
    const session = (machine.sessions || []).find((x) => x.state === 'working') || (machine.sessions || [])[0];
    if (!session) return;
    const entry = { loading: true, error: '', usage: asked.get(machine.id)?.usage || null, stats: asked.get(machine.id)?.stats || null, session: session.id };
    asked.set(machine.id, entry);
    draw();
    try {
      if (refresh) await desktop(machine.id, session.id, 'refresh_subscription_usage', {});
      entry.usage = usageRows(await desktop(machine.id, session.id, 'get_subscription_usage', {}));
      entry.stats = await desktop(machine.id, session.id, 'get_usage_stats', {}).catch(() => null);
    } catch (error) {
      entry.error = error.message;
    }
    entry.loading = false;
    if (!left) draw();
  }

  function usageCard(p) {
    return h('section', { class: 'usage' },
      h('h3', {}, PROVIDER_NAMES[p.provider] || p.provider, p.plan ? h('span', { class: 'tag' }, p.plan) : null),
      p.status && !/^(ok|ready|fresh)$/i.test(p.status) ? h('p', { class: 'line warn' }, p.status) : null,
      p.limits.map((l) => h('div', { class: 'limit' },
        (l.name && l.name !== (PROVIDER_NAMES[p.provider] || p.provider)) || l.reached
          ? h('p', { class: 'lname' }, l.name, l.reached ? h('span', { class: 'tag bad' }, 'Limit reached') : null) : null,
        l.windows.map((w) => h('div', { class: 'win' },
          h('div', { class: 'wl' }, h('span', {}, w.label), h('b', {}, `${Math.round(w.percent)}% used`)),
          h('div', { class: `meter${w.percent >= 90 ? ' bad' : w.percent >= 70 ? ' warn' : ''}`, role: 'meter', 'aria-valuenow': String(Math.round(w.percent)), 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-label': `${w.label} used` }, h('span', { style: `width:${w.percent}%` })),
          w.reset ? h('p', { class: 'meta' }, `${Math.round(100 - w.percent)}% left · ${w.reset}`) : null)))));
  }

  function statsCard(stats, project) {
    const totals = stats?.totals;
    if (!totals || typeof totals !== 'object') return null;
    const row = (k, v) => h('div', { class: 'kv' }, h('span', {}, k), h('b', {}, v));
    const days = Array.isArray(stats.byDay) ? stats.byDay.slice(-14) : [];
    const most = Math.max(1, ...days.map((d) => Number(d.tokens) || 0));
    const models = Array.isArray(stats.byModel) ? stats.byModel.slice(0, 6) : [];
    return h('section', { class: 'usage' },
      h('h3', {}, ui('stats_project', { project: project || ui('this_project'), range: stats.range === 'all' ? ui('range_all') : ui('range_last', { range: stats.range || '7d' }) })),
      h('div', { class: 'kvs' },
        row('Cost', money(Number(totals.cost)) || '$0'),
        row('Tokens', count(totals.totalTokens)),
        row('Input · output', `${count(totals.inputTokens)} · ${count(totals.outputTokens)}`),
        row('Cache read · write', `${count(totals.cacheReadTokens)} · ${count(totals.cacheWriteTokens)}`),
        row('Sessions · messages', `${count(totals.sessions)} · ${count(totals.messages)}`)),
      days.length ? [h('div', { class: 'days', role: 'img', 'aria-label': 'Tokens by day' }, days.map((d, i) => h('span', { class: `day${i === days.length - 1 ? ' today' : ''}`, title: `${d.day}: ${count(d.tokens)} tokens`, style: `height:${Math.max(4, ((Number(d.tokens) || 0) / most) * 100)}%` }))),
        h('div', { class: 'axis-days', 'aria-hidden': 'true' }, h('span', {}, String(days[0].day || '').slice(5)), h('span', {}, ui('today')))] : null,
      models.length ? h('ul', { class: 'models' }, models.map((m) => h('li', {}, h('span', {}, m.model), h('b', {}, `${Math.round((Number(m.share) || 0) > 1 ? Number(m.share) : (Number(m.share) || 0) * 100)}% · ${money(Number(m.cost)) || count(m.tokens)}`)))) : null);
  }

  function draw() {
    if (!state.machines) {
      refill(body, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Loading…'));
      return;
    }
    refill(body, state.machines.map((machine) => {
      const entry = asked.get(machine.id);
      const sessions = machine.sessions || [];
      let content;
      if (machine.status !== 'connected') content = h('p', { class: 'hint' }, unreachableText(machine));
      else if (!sessions.length) content = h('p', { class: 'hint' }, 'Open a session on it to read its subscriptions.');
      else if (!entry || (entry.loading && !entry.usage)) content = h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Reading its subscriptions…');
      else if (entry.error && !entry.usage) content = [h('p', { class: 'err' }, entry.error), h('button', { class: 'btn sec small', type: 'button', onclick: () => load(machine) }, 'Try again')];
      else {
        content = [
          entry.usage.length ? entry.usage.map(usageCard) : h('p', { class: 'hint' }, 'No subscription usage reported.'),
          statsCard(entry.stats, basename(sessions.find((x) => x.id === entry.session)?.cwd)),
          h('button', { class: 'btn sec small', type: 'button', disabled: entry.loading, onclick: () => load(machine, true) }, entry.loading ? 'Refreshing…' : 'Refresh'),
        ];
      }
      return h('section', {}, h('h2', { class: 'label eyebrow mhead' }, icon(osIcon(machine.os)), machine.name), h('div', { class: 'sgroup stats' }, content));
    }));
    for (const machine of state.machines) {
      if (machine.status === 'connected' && machine.sessions?.length && !asked.has(machine.id)) load(machine);
    }
  }
  draw();
  return { machines: draw, leave() { left = true; } };
}

// ---------------------------------------------------------------------------
// Settings: the host and its machines; notifications come later

function settingsScreen() {
  const body = h('div', { class: 'scroll split' });
  screen.replaceChildren(navbar('Settings'), h('main', {}, body));
  const draw = () => {
    if (!state.machines) {
      refill(body, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Loading…'));
      return;
    }
    const row = (machine) => {
      const status = machineStatus(machine);
      return h('div', { class: 'srow' },
        h('span', { class: 'ci' }, icon(osIcon(machine.os))),
        h('b', {}, machine.name, machine.host ? h('span', { class: 'tag' }, 'Host') : null),
        h('span', { class: 'd' }, [osName(machine.os), sessionCounts(machine)].filter(Boolean).join(' · ')),
        h('span', { class: `st ${status.tone}` }, icon(status.icon, status.tone === 'wait' ? 'spin' : ''), status.tone === 'off' ? ui('not_reachable') : status.text));
    };
    refill(body, [
      h('div', {},
        h('h2', { class: 'label eyebrow' }, 'Machines'),
        h('div', { class: 'sgroup' }, state.machines.length
          ? state.machines.map(row)
          : h('p', { class: 'hint' }, 'No machines yet. Add them in Gentle Shell on a computer: Settings › Remote access.')),
        hostMachine() ? h('p', { class: 'hint' }, ui('host_note', { host: hostMachine().name })) : null),
      h('div', {}, h('h2', { class: 'label eyebrow' }, 'Notifications'), notes),
    ]);
  };
  // Notifications on this phone: the host pushes a session's title and
  // state when it needs you, stops with an error or finishes.
  const notes = h('div', { class: 'sgroup' });
  const push = { status: null, busy: false, error: '', note: '' };
  async function readPush() {
    try {
      push.status = await pushStatus();
    } catch (error) {
      push.status = { supported: true, error: error.message };
    }
    drawNotes();
  }
  async function act(fn) {
    push.busy = true;
    push.error = '';
    push.note = '';
    drawNotes();
    try {
      push.note = (await fn()) || '';
    } catch (error) {
      push.error = error.message;
    }
    push.busy = false;
    await readPush();
  }
  function drawNotes() {
    const st = push.status;
    if (!st) {
      refill(notes, h('p', { class: 'loading', role: 'status' }, icon('spin', 'spin'), 'Checking this phone…'));
      return;
    }
    if (!st.supported) {
      refill(notes, h('div', { class: 'unsupported' }, icon('bell'), h('b', {}, ui('push_unsupported_title')),
        h('p', {}, 'This browser can’t receive notifications here. On Android use Chrome; on an iPhone, add this page to the Home Screen first.')));
      return;
    }
    const on = Boolean(st.subscribed);
    refill(notes, [
      h('button', { class: 'srow', type: 'button', role: 'switch', 'aria-checked': String(on), disabled: push.busy, 'data-key': 'push',
        onclick: () => act(on ? pushOff : pushOn) },
      h('span', { class: 'ci' }, icon('bell')),
      h('b', {}, 'Notify this phone'),
      h('span', { class: 'd' }, st.permission === 'denied' ? 'Blocked in the browser’s site settings' : 'When a session needs you, stops with an error or finishes. Only its title and state; Approve or Deny right from the notification.'),
      h('span', { class: `toggle${on ? ' on' : ''}`, 'aria-hidden': 'true' })),
      on ? h('button', { class: 'btn sec small', type: 'button', disabled: push.busy, onclick: () => act(pushTest) }, 'Send a test') : null,
      push.note ? h('p', { class: 'hint', role: 'status' }, push.note) : null,
      push.error || st.error ? h('p', { class: 'err', role: 'alert' }, push.error || st.error) : null,
    ]);
  }
  draw();
  readPush();
  return { machines: draw };
}

// The base64url `key` as the bytes `subscribe` takes.
function keyBytes(key) {
  const text = atob(key.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (key.length % 4)) % 4));
  return Uint8Array.from(text, (c) => c.charCodeAt(0));
}

function pushReady() {
  return 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window && window.isSecureContext;
}

// Whether this phone is subscribed with the host's current key.
async function pushStatus() {
  if (!pushReady()) return { supported: false };
  const registration = await navigator.serviceWorker.ready;
  const subscription = await registration.pushManager.getSubscription();
  const info = await request(`api/push${subscription ? `?endpoint=${encodeURIComponent(subscription.endpoint)}` : ''}`);
  return { supported: true, permission: Notification.permission, subscription, key: info.key, subscribed: Boolean(subscription && info.subscribed) };
}

async function pushOn() {
  const permission = await Notification.requestPermission();
  if (permission !== 'granted') throw new Error('Notifications are blocked for this site. Allow them in the browser’s site settings, then try again.');
  const { key } = await request('api/push');
  const registration = await navigator.serviceWorker.ready;
  const wanted = keyBytes(key);
  let subscription = await registration.pushManager.getSubscription();
  const current = subscription?.options?.applicationServerKey;
  // A subscription made for another host key can't be used: start over.
  if (subscription && current && !new Uint8Array(current).every((b, i) => b === wanted[i])) {
    await subscription.unsubscribe();
    subscription = null;
  }
  subscription ||= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: wanted });
  await request('api/push', { subscribe: subscription.toJSON() });
  return 'This phone will be notified.';
}

async function pushOff() {
  const registration = await navigator.serviceWorker.ready;
  const subscription = await registration.pushManager.getSubscription();
  if (subscription) {
    await request('api/push', { unsubscribe: subscription.endpoint });
    await subscription.unsubscribe();
  }
  return 'Notifications are off on this phone.';
}

async function pushTest() {
  const registration = await navigator.serviceWorker.ready;
  const subscription = await registration.pushManager.getSubscription();
  if (!subscription) throw new Error('This phone isn’t subscribed.');
  await request('api/push', { test: subscription.endpoint });
  return 'The push service took it: it should arrive in a few seconds.';
}

// ---------------------------------------------------------------------------

function boot() {
  events = openEvents();
  for (const name of ['online', 'focus']) window.addEventListener(name, reviveAll);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') reviveAll();
  });
  window.addEventListener('hashchange', route);
  route();
  if ('serviceWorker' in navigator && window.isSecureContext) {
    navigator.serviceWorker.register('sw.js').catch(() => {});
    // A notification tapped while the app is open opens its session here.
    navigator.serviceWorker.addEventListener('message', (event) => {
      if (typeof event.data?.open === 'string') location.href = event.data.open;
    });
  }
}

if (globalThis.document) boot();
