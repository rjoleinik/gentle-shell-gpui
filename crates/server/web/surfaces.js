// The agent's generative UI on the phone: each `gentle_ui` surface (a
// diagram, sequence, data model, state machine, timeline, table, form,
// checklist, kanban board, chart, change review or html page) drawn for a
// narrow screen. Diagrams are laid out here in layers; wide ones scroll
// sideways and open full screen. A form, checklist or board sends the
// reader's edit back as the desktop does, a `/gentle-ui:event` message.

import { h, s } from './dom.js';

// The theme's named colors.
const COLORS = {
  blue: '#A9C7EE', green: '#B4E7C7', yellow: '#F2E28D', red: '#FF718F', purple: '#C9A7F0',
  teal: '#8FD6D0', pink: '#F095C8', gold: '#F2B86D', gray: '#A78E9B',
};
const color = (name, fallback = COLORS.pink) => COLORS[name] || fallback;

const KIND_NAMES = {
  diagram: 'Diagram', sequence: 'Sequence diagram', erd: 'Data model', state: 'State machine',
  timeline: 'Timeline', table: 'Table', form: 'Form', checklist: 'Checklist', kanban: 'Board',
  chart: 'Chart', review: 'Change review', html: 'Page',
};
export const kindName = (kind) => KIND_NAMES[kind] || 'Surface';

const arr = (v) => (Array.isArray(v) ? v : []);
const str = (v) => (v == null ? '' : typeof v === 'string' ? v : typeof v === 'number' || typeof v === 'boolean' ? String(v) : JSON.stringify(v));
const clip = (text, max) => (text.length > max ? `${text.slice(0, max - 1)}…` : text);
// The page's own words for a surface: the app hands its catalog reader in
// `ctx.ui`, and a text it has none for reads as its name, as in the app.
const word = (ctx, name, vars) => (typeof ctx.ui === 'function' ? ctx.ui(name, vars) : name);

// A `gentle_ui` result's surface: its id, version, kind, title and spec.
export function snapshotOf(details) {
  const id = typeof details?.id === 'string' ? details.id : '';
  if (!id) return null;
  return {
    id,
    version: Number(details.version) || 0,
    kind: typeof details.kind === 'string' ? details.kind : 'diagram',
    title: typeof details.title === 'string' ? details.title : '',
    spec: details.spec && typeof details.spec === 'object' ? details.spec : {},
    closed: details.closed === true,
  };
}

// The `/gentle-ui:event` message that tells the agent of the reader's edit.
export function eventMessage(snap, changes, summary, spec) {
  return `/gentle-ui:event ${JSON.stringify({ id: snap.id, version: snap.version, changes, summary, spec })}`;
}

// `snap` as a card. `ctx.send(changes, summary, spec)` sends an edit;
// `ctx.expand(title, build)` shows `build()` full screen.
export function surface(snap, ctx = {}) {
  const body = h('div', { class: `surf-body ${snap.kind}` });
  let view;
  try {
    view = render(snap, ctx);
  } catch {
    view = h('p', { class: 'line' }, 'This surface could not be drawn here.');
  }
  body.append(view);
  const wide = ['diagram', 'sequence', 'state', 'timeline', 'kanban', 'erd', 'html', 'chart'].includes(snap.kind);
  return h('figure', { class: `surface${snap.closed ? ' closed' : ''}` },
    h('figcaption', {},
      h('span', { class: 'kind' }, kindName(snap.kind)),
      h('span', { class: 'title' }, snap.title || kindName(snap.kind)),
      snap.closed ? h('span', { class: 'kind' }, 'Closed') : null,
      wide && ctx.expand ? h('button', {
        class: 'expand', type: 'button', 'aria-label': `Open ${snap.title || kindName(snap.kind)} full screen`,
        onclick: () => ctx.expand(snap.title || kindName(snap.kind), () => render(snap, ctx)),
      }, '⤢') : null),
    body);
}

function render(snap, ctx) {
  const spec = snap.spec || {};
  switch (snap.kind) {
    case 'diagram': return diagramView(spec);
    case 'state': return stateView(spec);
    case 'sequence': return sequenceView(spec);
    case 'erd': return erdView(spec);
    case 'timeline': return timelineView(spec);
    case 'table': return tableView(spec);
    case 'chart': return chartView(spec);
    case 'checklist': return checklistView(snap, ctx);
    case 'kanban': return kanbanView(snap, ctx);
    case 'form': return formView(snap, ctx);
    case 'review': return reviewView(snap, ctx);
    case 'html': return htmlView(spec);
    default: return h('pre', {}, JSON.stringify(spec, null, 2));
  }
}

// ---------------------------------------------------------------------------
// Layered layout, for diagrams and state machines

const NODE_H = 40;
const GAP_RANK = 64;
const GAP_NODE = 22;
const textWidth = (text, size = 13) => Math.ceil(text.length * size * 0.56);

// Places `nodes` ({id, w, h}) in layers along `edges` ({from, to}): a rank
// by the longest path from a source (cycles broken where found), an order in
// each rank by its neighbours above, and x/y for `direction` (TB or LR).
export function layered(nodes, edges, direction = 'TB') {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const out = new Map(nodes.map((n) => [n.id, []]));
  const into = new Map(nodes.map((n) => [n.id, []]));
  for (const e of edges) {
    if (!byId.has(e.from) || !byId.has(e.to) || e.from === e.to) continue;
    out.get(e.from).push(e.to);
    into.get(e.to).push(e.from);
  }
  // Back edges: those that close a cycle in a depth-first walk.
  const back = new Set();
  const seen = new Map(); // 1 visiting, 2 done
  const walk = (id) => {
    seen.set(id, 1);
    for (const to of out.get(id)) {
      if (seen.get(to) === 1) back.add(`${id}\n${to}`);
      else if (!seen.has(to)) walk(to);
    }
    seen.set(id, 2);
  };
  for (const n of nodes) if (!into.get(n.id).length && !seen.has(n.id)) walk(n.id);
  for (const n of nodes) if (!seen.has(n.id)) walk(n.id);
  const rank = new Map();
  const rankOf = (id, stack = new Set()) => {
    if (rank.has(id)) return rank.get(id);
    stack.add(id);
    let r = 0;
    for (const from of into.get(id)) {
      if (back.has(`${from}\n${id}`) || stack.has(from)) continue;
      r = Math.max(r, rankOf(from, stack) + 1);
    }
    stack.delete(id);
    rank.set(id, r);
    return r;
  };
  for (const n of nodes) rankOf(n.id);
  const ranks = [];
  for (const n of nodes) (ranks[rank.get(n.id)] ||= []).push(n);
  // Order each rank by the mean place of the nodes it comes from.
  const place = new Map();
  ranks.forEach((row, r) => {
    if (r > 0) {
      const mean = (n) => {
        const ups = into.get(n.id).filter((id) => place.has(id));
        return ups.length ? ups.reduce((a, id) => a + place.get(id), 0) / ups.length : Infinity;
      };
      row.sort((a, b) => mean(a) - mean(b));
    }
    row.forEach((n, i) => place.set(n.id, i));
  });
  const tb = direction !== 'LR';
  const across = (n) => (tb ? n.w : n.h);
  const along = (n) => (tb ? n.h : n.w);
  const rowSizes = ranks.map((row) => row.reduce((a, n) => a + across(n), 0) + GAP_NODE * (row.length - 1));
  const widest = Math.max(0, ...rowSizes);
  const depth = ranks.map((row) => Math.max(...row.map(along)));
  let offset = 0;
  ranks.forEach((row, r) => {
    let pos = (widest - rowSizes[r]) / 2;
    for (const n of row) {
      const a = pos + across(n) / 2;
      const b = offset + depth[r] / 2;
      n.x = tb ? a : b;
      n.y = tb ? b : a;
      pos += across(n) + GAP_NODE;
    }
    offset += depth[r] + GAP_RANK;
  });
  const total = offset - GAP_RANK;
  return { width: tb ? widest : total, height: tb ? total : widest, back };
}

// Where the line from `a`'s centre toward `b`'s centre leaves `a`'s box.
function edgePoint(a, b) {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  if (!dx && !dy) return { x: a.x, y: a.y };
  const sx = dx ? (a.w / 2) / Math.abs(dx) : Infinity;
  const sy = dy ? (a.h / 2) / Math.abs(dy) : Infinity;
  const t = Math.min(sx, sy);
  return { x: a.x + dx * t, y: a.y + dy * t };
}

const PAD = 16;

function svgFrame(width, height, label) {
  const svg = s('svg', {
    class: 'graph', viewBox: `${-PAD} ${-PAD} ${width + 2 * PAD} ${height + 2 * PAD}`,
    width: Math.ceil(width + 2 * PAD), height: Math.ceil(height + 2 * PAD), role: 'img', 'aria-label': label,
  });
  svg.append(s('defs', {},
    s('marker', { id: 'arrow', viewBox: '0 0 10 10', refX: 9, refY: 5, markerWidth: 7, markerHeight: 7, orient: 'auto-start-reverse' },
      s('path', { d: 'M0,0 L10,5 L0,10 z', class: 'arrowhead' })),
    s('marker', { id: 'arrow-open', viewBox: '0 0 10 10', refX: 9, refY: 5, markerWidth: 8, markerHeight: 8, orient: 'auto-start-reverse' },
      s('path', { d: 'M0,0 L10,5 L0,10', class: 'arrowline' }))));
  return svg;
}

function edgeLabel(svg, x, y, text) {
  if (!text) return;
  const t = clip(text, 28);
  const w = textWidth(t, 11) + 10;
  svg.append(s('rect', { x: x - w / 2, y: y - 9, width: w, height: 18, rx: 4, class: 'elabel-bg' }),
    s('text', { x, y: y + 4, 'text-anchor': 'middle', class: 'elabel' }, t));
}

// An edge from `a` to `b`, bowed `bend` px to its left: a pair of opposite
// edges bows apart, and a back edge out of the way of the forward ones.
function drawEdge(svg, a, b, { label = '', style = 'sync', tint, bend = 0 } = {}) {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = Math.hypot(dx, dy) || 1;
  const nx = (-dy / len) * bend;
  const ny = (dx / len) * bend;
  const p = edgePoint(a, { x: b.x + nx, y: b.y + ny });
  const q = edgePoint(b, { x: a.x + nx, y: a.y + ny });
  const cx = (p.x + q.x) / 2 + nx * 2;
  const cy = (p.y + q.y) / 2 + ny * 2;
  const d = bend ? `M${p.x},${p.y} Q${cx},${cy} ${q.x},${q.y}` : `M${p.x},${p.y} L${q.x},${q.y}`;
  svg.append(s('path', {
    d, class: `edge ${style}`, 'marker-end': style === 'async' ? 'url(#arrow-open)' : 'url(#arrow)',
    style: tint ? `stroke:${tint}` : null,
  }));
  // The curve's middle: halfway between the ends and the control point.
  edgeLabel(svg, (p.x + q.x) / 4 + cx / 2, (p.y + q.y) / 4 + cy / 2, label);
}

// How much each edge bows: apart from its opposite, or out of the way when
// it closes a cycle.
function bends(edges, back) {
  const pairs = new Set(edges.map((e) => `${e.from}\n${e.to}`));
  return (e) => (pairs.has(`${e.to}\n${e.from}`) ? 18 : back.has(`${e.from}\n${e.to}`) ? 34 : 0);
}

// A box with a label, and a second line below it.
function nodeBox(svg, n, { shape = 'box', tint, dashed = false, faded = false, strong = false, sub = '' } = {}) {
  const x = n.x - n.w / 2;
  const y = n.y - n.h / 2;
  const g = s('g', { class: `node${faded ? ' faded' : ''}${strong ? ' strong' : ''}` });
  const stroke = tint || null;
  const st = stroke ? `stroke:${stroke}` : null;
  if (shape === 'circle') {
    g.append(s('circle', { cx: n.x, cy: n.y, r: n.w / 2, class: 'shape fill', style: st }));
  } else if (shape === 'final') {
    g.append(s('circle', { cx: n.x, cy: n.y, r: n.w / 2, class: 'shape' }), s('circle', { cx: n.x, cy: n.y, r: n.w / 2 - 5, class: 'shape fill' }));
  } else if (shape === 'diamond') {
    g.append(s('path', { d: `M${n.x},${y} L${x + n.w},${n.y} L${n.x},${y + n.h} L${x},${n.y} z`, class: 'shape', style: st }));
  } else {
    g.append(s('rect', {
      x, y, width: n.w, height: n.h, rx: shape === 'db' ? 14 : shape === 'pill' ? n.h / 2 : 8,
      class: `shape${dashed ? ' dashed' : ''}${shape === 'note' ? ' note' : ''}`, style: st,
    }));
  }
  if (n.label) {
    const ty = sub ? n.y - 3 : n.y + 4;
    g.append(s('text', { x: n.x, y: ty, 'text-anchor': 'middle', class: 'nlabel' }, clip(n.label, 30)));
    if (sub) g.append(s('text', { x: n.x, y: n.y + 13, 'text-anchor': 'middle', class: 'nsub' }, clip(sub, 34)));
  }
  g.append(s('title', {}, [n.label, n.title].filter(Boolean).join(' — ')));
  svg.append(g);
}

function groupBoxes(svg, groups, nodes) {
  for (const group of arr(groups)) {
    const members = nodes.filter((n) => n.group === group.id);
    if (!members.length) continue;
    const x0 = Math.min(...members.map((n) => n.x - n.w / 2)) - 10;
    const y0 = Math.min(...members.map((n) => n.y - n.h / 2)) - 22;
    const x1 = Math.max(...members.map((n) => n.x + n.w / 2)) + 10;
    const y1 = Math.max(...members.map((n) => n.y + n.h / 2)) + 10;
    const tint = color(group.color, COLORS.gray);
    svg.append(s('rect', { x: x0, y: y0, width: x1 - x0, height: y1 - y0, rx: 10, class: 'group', style: `stroke:${tint}` }),
      s('text', { x: x0 + 8, y: y0 + 14, class: 'glabel', style: `fill:${tint}` }, clip(str(group.label), 32)));
  }
}

const NODE_TINT = { database: 'teal', queue: 'gold', cache: 'purple', client: 'blue', external: 'gray', storage: 'teal', function: 'green', note: 'yellow', service: 'pink' };

export function diagramView(spec) {
  const nodes = arr(spec.nodes).filter((n) => n && n.id != null).map((n) => {
    const label = str(n.label ?? n.id);
    const sub = str(n.tech || '');
    return { id: String(n.id), label, sub, group: n.group, kind: n.kind, status: n.status, tint: n.color, title: str(n.description || ''),
      w: Math.min(220, Math.max(96, textWidth(clip(label, 30)) + 28, sub ? textWidth(clip(sub, 34), 11) + 24 : 0)), h: sub ? NODE_H + 10 : NODE_H };
  });
  if (!nodes.length) return h('p', { class: 'line' }, 'An empty diagram.');
  const edges = arr(spec.edges).filter((e) => e && e.from != null && e.to != null).map((e) => ({ ...e, from: String(e.from), to: String(e.to) }));
  // Group boxes need room for their label above the first rank.
  const top = arr(spec.groups).length ? 14 : 0;
  const { width, height, back } = layered(nodes, edges, spec.direction === 'LR' ? 'LR' : 'TB');
  for (const n of nodes) n.y += top;
  const svg = svgFrame(width, height + top, 'Diagram');
  groupBoxes(svg, spec.groups, nodes);
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const bend = bends(edges, back);
  for (const e of edges) {
    const a = byId.get(e.from);
    const b = byId.get(e.to);
    if (a && b && a !== b) drawEdge(svg, a, b, { label: str(e.label || ''), style: e.style || 'sync', tint: e.color && color(e.color), bend: bend(e) });
  }
  for (const n of nodes) {
    nodeBox(svg, n, {
      shape: n.kind === 'database' || n.kind === 'storage' ? 'db' : n.kind === 'note' ? 'note' : n.kind === 'client' ? 'pill' : 'box',
      tint: n.status === 'risk' ? COLORS.red : color(n.tint || NODE_TINT[n.kind], COLORS.pink),
      dashed: n.kind === 'external' || n.status === 'planned', faded: n.status === 'deprecated', sub: n.sub,
    });
  }
  return h('div', { class: 'graph-wrap' }, svg);
}

function stateView(spec) {
  const states = arr(spec.states).filter((st) => st && st.id != null).map((st) => {
    const kind = st.kind || 'normal';
    const label = kind === 'initial' || kind === 'final' ? '' : str(st.label ?? st.id);
    const round = kind === 'initial' || kind === 'final';
    return { id: String(st.id), label, kind, group: st.group, tint: st.color, title: str(st.description || ''),
      w: round ? 22 : kind === 'choice' ? 36 : Math.min(200, Math.max(90, textWidth(clip(label, 30)) + 28)), h: round ? 22 : kind === 'choice' ? 36 : NODE_H };
  });
  if (!states.length) return h('p', { class: 'line' }, 'An empty state machine.');
  const transitions = arr(spec.transitions).filter((t) => t && t.from != null && t.to != null).map((t) => ({ ...t, from: String(t.from), to: String(t.to) }));
  const top = arr(spec.groups).length ? 14 : 0;
  const { width, height, back } = layered(states, transitions, spec.direction === 'LR' ? 'LR' : 'TB');
  for (const n of states) n.y += top;
  const svg = svgFrame(width, height + top, 'State machine');
  groupBoxes(svg, spec.groups, states);
  const byId = new Map(states.map((n) => [n.id, n]));
  const bend = bends(transitions, back);
  for (const t of transitions) {
    const a = byId.get(t.from);
    const b = byId.get(t.to);
    if (!a || !b) continue;
    const label = [t.event, t.guard ? `[${t.guard}]` : '', t.action ? `/ ${t.action}` : ''].filter(Boolean).join(' ');
    if (a === b) {
      const x = a.x + a.w / 2;
      svg.append(s('path', { d: `M${x},${a.y - 8} c 26,-18 26,34 0,16`, class: 'edge sync', 'marker-end': 'url(#arrow)' }));
      edgeLabel(svg, x + 30, a.y - 14, label);
    } else {
      drawEdge(svg, a, b, { label, bend: bend(t) });
    }
  }
  for (const n of states) {
    nodeBox(svg, n, {
      shape: n.kind === 'initial' ? 'circle' : n.kind === 'final' ? 'final' : n.kind === 'choice' ? 'diamond' : 'pill',
      tint: color(n.tint, COLORS.pink), strong: spec.current === n.id,
    });
  }
  return h('div', { class: 'graph-wrap' }, svg);
}

// A mermaid flowchart (`graph`/`flowchart`) as a diagram spec, or null.
export function mermaidDiagram(code) {
  const lines = String(code).split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('%%'));
  const head = /^(?:graph|flowchart)\s*(TB|TD|BT|LR|RL)?\s*;?$/i.exec(lines[0] || '');
  if (!head) return null;
  const nodes = new Map();
  const edges = [];
  const node = (raw) => {
    const m = /^([\w.-]+)\s*(?:\[\[?([^\]]*)\]\]?|\(\(?([^)]*)\)\)?|\{([^}]*)\}|>([^\]]*)\])?$/.exec(raw.trim());
    if (!m) return null;
    const label = (m[2] ?? m[3] ?? m[4] ?? m[5] ?? '').replace(/^"|"$/g, '');
    const kind = m[3] != null ? 'client' : m[4] != null ? 'function' : undefined;
    if (!nodes.has(m[1]) || label) nodes.set(m[1], { id: m[1], label: label || nodes.get(m[1])?.label || m[1], kind: kind ?? nodes.get(m[1])?.kind });
    return m[1];
  };
  const LINK = /\s*(-->|---|-.->|==>|--\s*[^-]+?\s*-->)\s*(?:\|([^|]*)\|)?\s*/;
  for (const line of lines.slice(1)) {
    if (/^(subgraph|end|style|classDef|class|click|linkStyle)\b/.test(line)) continue;
    const parts = line.replace(/;$/, '').split(LINK);
    if (parts.length === 1) {
      node(parts[0]);
      continue;
    }
    // [node, arrow, label, node, arrow, label, node, ...]
    let from = node(parts[0]);
    for (let i = 1; i + 2 < parts.length; i += 3) {
      const arrow = parts[i];
      const inlineLabel = /^--\s*(.+?)\s*-->$/.exec(arrow)?.[1];
      const to = node(parts[i + 2]);
      if (from && to) edges.push({ from, to, label: parts[i + 1] || inlineLabel || '', style: arrow.includes('.') ? 'async' : 'sync' });
      from = to;
    }
  }
  if (!nodes.size) return null;
  const dir = (head[1] || 'TB').toUpperCase();
  return { direction: dir === 'LR' || dir === 'RL' ? 'LR' : 'TB', nodes: [...nodes.values()], edges };
}

// ---------------------------------------------------------------------------
// Sequence diagram

function sequenceView(spec) {
  const messages = arr(spec.messages).filter((m) => m && m.from != null && m.to != null);
  const people = new Map();
  for (const p of arr(spec.participants)) if (p?.id != null) people.set(String(p.id), { id: String(p.id), label: str(p.label ?? p.id), tint: p.color });
  for (const m of messages) for (const id of [m.from, m.to]) if (!people.has(String(id))) people.set(String(id), { id: String(id), label: String(id) });
  const cols = [...people.values()];
  if (!cols.length) return h('p', { class: 'line' }, 'An empty sequence.');
  const colW = Math.max(110, ...cols.map((c) => textWidth(clip(c.label, 22)) + 24));
  const headH = 34;
  const rowH = 46;
  const at = new Map(cols.map((c, i) => [c.id, i * colW + colW / 2]));
  const width = cols.length * colW;
  const height = headH + 18 + messages.length * rowH + 10;
  const svg = svgFrame(width, height, 'Sequence diagram');
  for (const c of cols) {
    const x = at.get(c.id);
    svg.append(s('line', { x1: x, y1: headH, x2: x, y2: height, class: 'lifeline' }));
    nodeBox(svg, { x, y: headH / 2, w: colW - 16, h: headH, label: c.label }, { tint: color(c.tint, COLORS.pink) });
  }
  const rowY = (i) => headH + 18 + i * rowH + rowH / 2;
  for (const f of arr(spec.fragments)) {
    const index = (ref) => (typeof ref === 'number' ? ref - 1 : messages.findIndex((m) => m.id === ref));
    const a = index(f.from);
    const b = index(f.to);
    if (a < 0 || b < a) continue;
    const y0 = rowY(a) - rowH / 2 + 2;
    const y1 = rowY(b) + rowH / 2 - 2;
    svg.append(s('rect', { x: 4, y: y0, width: width - 8, height: y1 - y0, rx: 6, class: 'fragment' }),
      s('text', { x: 10, y: y0 + 12, class: 'glabel' }, `${f.kind || 'opt'}${f.label ? ` ${clip(str(f.label), 30)}` : ''}`));
    for (const e of arr(f.else)) {
      const at2 = index(e.at);
      if (at2 < 0) continue;
      const y = rowY(at2) - rowH / 2;
      svg.append(s('line', { x1: 4, y1: y, x2: width - 4, y2: y, class: 'fragment-else' }), s('text', { x: 10, y: y + 12, class: 'glabel' }, `else ${clip(str(e.label || ''), 30)}`));
    }
  }
  messages.forEach((m, i) => {
    const y = rowY(i);
    const x1 = at.get(String(m.from));
    const x2 = at.get(String(m.to));
    const kind = m.kind || (m.from === m.to ? 'self' : 'sync');
    const label = clip(str(m.label || ''), 34);
    if (x1 === x2 || kind === 'self') {
      svg.append(s('path', { d: `M${x1},${y - 8} h 28 v 16 h -26`, class: 'edge sync', 'marker-end': 'url(#arrow)' }));
      if (label) svg.append(s('text', { x: x1 + 34, y: y + 4, class: 'elabel' }, label));
    } else {
      svg.append(s('line', { x1, y1: y, x2: x2 + (x2 > x1 ? -2 : 2), y2: y, class: `edge ${kind === 'return' ? 'return' : kind === 'async' ? 'async' : 'sync'}`, 'marker-end': kind === 'async' ? 'url(#arrow-open)' : 'url(#arrow)' }));
      if (label) svg.append(s('text', { x: (x1 + x2) / 2, y: y - 6, 'text-anchor': 'middle', class: 'elabel' }, label));
    }
    if (m.note) svg.append(s('text', { x: Math.min(x1, x2) + 4, y: y + 16, class: 'nsub' }, clip(str(m.note), 40)));
  });
  return h('div', { class: 'graph-wrap' }, svg);
}

// ---------------------------------------------------------------------------
// Data model, as cards

function erdView(spec) {
  const tables = arr(spec.tables).filter((t) => t && t.id != null);
  const relations = arr(spec.relations).map((r) => `${str(r.from)} → ${str(r.to)}${r.cardinality ? ` (${r.cardinality})` : ''}${r.label ? ` · ${str(r.label)}` : ''}`);
  for (const t of tables) for (const c of arr(t.columns)) {
    const fk = typeof c.fk === 'string' ? c.fk : c.fk?.table ? `${c.fk.table}.${c.fk.column}` : '';
    if (fk) relations.push(`${t.id}.${c.name} → ${fk}`);
  }
  return h('div', { class: 'erd' },
    h('div', { class: 'erd-tables' }, tables.map((t) => h('section', { class: 'erd-table', style: t.color ? `border-color:${color(t.color)}` : null },
      h('h4', {}, str(t.name || t.id)),
      h('ul', {}, arr(t.columns).map((c) => h('li', {},
        h('span', { class: 'col' }, c.pk ? h('b', {}, '🔑 ') : null, str(c.name)),
        h('span', { class: 'type' }, [str(c.type || ''), c.nullable ? '?' : '', c.unique ? ' unique' : ''].join('')),
        c.fk ? h('span', { class: 'fk' }, `→ ${typeof c.fk === 'string' ? c.fk : `${c.fk.table}.${c.fk.column}`}`) : null))),
      t.note ? h('p', { class: 'note' }, str(t.note)) : null))),
    [...new Set(relations)].length ? h('ul', { class: 'erd-rel', 'aria-label': 'Relations' }, [...new Set(relations)].map((r) => h('li', {}, r))) : null);
}

// ---------------------------------------------------------------------------
// Timeline

const DAY = 86400000;
const dateOf = (text) => {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(String(text || ''));
  return m ? Date.UTC(+m[1], +m[2] - 1, +m[3]) : null;
};

export function timelineRows(spec) {
  return arr(spec.tasks).map((t) => {
    const start = dateOf(t.start);
    if (start == null) return null;
    const end = dateOf(t.end) ?? (Number(t.duration) > 0 ? start + (Number(t.duration) - 1) * DAY : start);
    let progress = Number(t.progress) || 0;
    if (progress > 1) progress /= 100;
    return { id: str(t.id), label: str(t.label || t.id), start, end: Math.max(start, end), progress: Math.min(1, Math.max(0, progress)), group: str(t.group || ''), milestone: Boolean(t.milestone), tint: t.color };
  }).filter(Boolean);
}

function timelineView(spec) {
  const rows = timelineRows(spec);
  if (!rows.length) return h('p', { class: 'line' }, 'An empty timeline.');
  const min = Math.min(...rows.map((r) => r.start));
  const max = Math.max(...rows.map((r) => r.end)) + DAY;
  const span = max - min;
  const pct = (t) => `${((t - min) / span) * 100}%`;
  const fmt = (t) => new Date(t).toLocaleDateString([], { month: 'short', day: 'numeric', timeZone: 'UTC' });
  const groups = [...new Set(rows.map((r) => r.group))];
  return h('div', { class: 'timeline' },
    h('div', { class: 'tl-scale' }, h('span', {}, fmt(min)), h('span', {}, fmt(max - DAY))),
    groups.map((g) => [
      g ? h('p', { class: 'tl-group' }, g) : null,
      rows.filter((r) => r.group === g).map((r) => h('div', { class: 'tl-row' },
        h('span', { class: 'tl-label', title: r.label }, r.label),
        h('span', { class: 'tl-track' },
          r.milestone
            ? h('span', { class: 'tl-milestone', style: `left:${pct(r.start)};background:${color(r.tint, COLORS.gold)}`, role: 'img', 'aria-label': `${r.label}, ${fmt(r.start)}` })
            : h('span', { class: 'tl-bar', style: `left:${pct(r.start)};width:${((r.end + DAY - r.start) / span) * 100}%;--c:${color(r.tint, COLORS.pink)}`, role: 'img', 'aria-label': `${r.label}, ${fmt(r.start)} to ${fmt(r.end)}, ${Math.round(r.progress * 100)}%` },
              h('span', { class: 'tl-fill', style: `width:${r.progress * 100}%` }))))),
    ]));
}

// ---------------------------------------------------------------------------
// Table

function cellView(value, type) {
  const text = str(value);
  if (type === 'status') return h('span', { class: `status-chip ${text.toLowerCase().replace(/[^a-z]+/g, '-')}` }, text);
  if (type === 'link' && /^https?:\/\//i.test(text)) return h('a', { href: text, target: '_blank', rel: 'noopener noreferrer' }, text);
  return text;
}

function tableView(spec) {
  const columns = arr(spec.columns).filter((c) => c && c.key != null);
  let rows = arr(spec.rows);
  if (spec.sort?.column) {
    const k = spec.sort.column;
    const dir = spec.sort.direction === 'desc' ? -1 : 1;
    rows = [...rows].sort((a, b) => {
      const x = a?.cells?.[k];
      const y = b?.cells?.[k];
      return (typeof x === 'number' && typeof y === 'number' ? x - y : str(x).localeCompare(str(y))) * dir;
    });
  }
  const ALIGN = new Set(['left', 'center', 'right']);
  const align = (c) => (ALIGN.has(c.align) ? c.align : c.type === 'number' ? 'right' : null);
  return h('div', { class: 'tbl', role: 'region', 'aria-label': 'Table', tabindex: '0' },
    h('table', {},
      h('thead', {}, h('tr', {}, columns.map((c) => h('th', { style: align(c) ? `text-align:${align(c)}` : null }, str(c.label || c.key))))),
      h('tbody', {}, rows.map((r) => h('tr', {}, columns.map((c) => h('td', { style: align(c) ? `text-align:${align(c)}` : null }, cellView(r?.cells?.[c.key], c.type))))))));
}

// ---------------------------------------------------------------------------
// Chart

function niceMax(v) {
  if (v <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(v));
  const n = v / p;
  return (n <= 1 ? 1 : n <= 2 ? 2 : n <= 5 ? 5 : 10) * p;
}
const SERIES = ['pink', 'blue', 'green', 'gold', 'purple', 'teal', 'red', 'yellow'];

function chartView(spec) {
  const type = spec.type || 'bar';
  const labels = arr(spec.labels).map(str);
  const series = arr(spec.series).filter((x) => x);
  const legend = h('ul', { class: 'legend' }, series.map((x, i) => h('li', {}, h('span', { class: 'sw', style: `background:${COLORS[SERIES[i % SERIES.length]]}` }), str(x.name))));
  if (type === 'pie' || type === 'donut') {
    const values = arr(series[0]?.values).map(Number).map((v) => (Number.isFinite(v) && v > 0 ? v : 0));
    const total = values.reduce((a, b) => a + b, 0) || 1;
    const svg = s('svg', { viewBox: '-110 -110 220 220', width: 220, height: 220, class: 'chart', role: 'img', 'aria-label': `${type} chart` });
    let angle = -Math.PI / 2;
    values.forEach((v, i) => {
      const sweep = (v / total) * Math.PI * 2;
      const a2 = angle + sweep;
      const large = sweep > Math.PI ? 1 : 0;
      const p = (a, r) => `${Math.cos(a) * r},${Math.sin(a) * r}`;
      const r = 100;
      const inner = type === 'donut' ? 58 : 0;
      const d = sweep >= Math.PI * 2 - 1e-6
        ? `M${p(0, r)} A${r},${r} 0 1 1 ${p(Math.PI, r)} A${r},${r} 0 1 1 ${p(0, r)} z`
        : `M${p(angle, r)} A${r},${r} 0 ${large} 1 ${p(a2, r)} ${inner ? `L${p(a2, inner)} A${inner},${inner} 0 ${large} 0 ${p(angle, inner)}` : 'L0,0'} z`;
      svg.append(s('path', { d, style: `fill:${COLORS[SERIES[i % SERIES.length]]}` }, s('title', {}, `${labels[i] || ''}: ${v}`)));
      angle = a2;
    });
    if (type === 'donut') svg.append(s('circle', { r: 56, class: 'donut-hole' }));
    return h('div', { class: 'chart-wrap' }, svg,
      h('ul', { class: 'legend' }, values.map((v, i) => h('li', {}, h('span', { class: 'sw', style: `background:${COLORS[SERIES[i % SERIES.length]]}` }), `${labels[i] || `#${i + 1}`} · ${Math.round((v / total) * 100)}%`))));
  }
  const W = Math.max(300, labels.length * (type === 'bar' ? Math.max(18, series.length * 12 + 8) : 28));
  const H = 180;
  const L = 36;
  const B = 34;
  const svg = s('svg', { viewBox: `0 0 ${W + L + 8} ${H + B + 8}`, width: W + L + 8, height: H + B + 8, class: 'chart', role: 'img', 'aria-label': `${type} chart` });
  const num = (v) => (Number.isFinite(Number(v)) ? Number(v) : 0);
  let max;
  if (type === 'scatter') {
    const pts = series.flatMap((x) => arr(x.points));
    const maxX = niceMax(Math.max(0, ...pts.map((p) => num(p?.[0]))));
    max = niceMax(Math.max(0, ...pts.map((p) => num(p?.[1]))));
    series.forEach((x, i) => arr(x.points).forEach((p) => svg.append(s('circle', { cx: L + (num(p?.[0]) / maxX) * W, cy: 4 + H - (num(p?.[1]) / max) * H, r: 4, style: `fill:${COLORS[SERIES[i % SERIES.length]]}` }))));
  } else {
    const stacked = Boolean(spec.stacked);
    const sums = labels.map((_, j) => series.reduce((a, x) => a + Math.max(0, num(arr(x.values)[j])), 0));
    max = niceMax(stacked ? Math.max(0, ...sums) : Math.max(0, ...series.flatMap((x) => arr(x.values).map(num))));
    const step = W / Math.max(1, labels.length);
    const y = (v) => 4 + H - (v / max) * H;
    if (type === 'bar') {
      const bw = stacked ? step * 0.6 : (step * 0.7) / Math.max(1, series.length);
      labels.forEach((_, j) => {
        let base = 0;
        series.forEach((x, i) => {
          const v = Math.max(0, num(arr(x.values)[j]));
          const x0 = L + j * step + step * (stacked ? 0.2 : 0.15) + (stacked ? 0 : i * bw);
          const top = y(base + v);
          svg.append(s('rect', { x: x0, y: top, width: Math.max(1, bw - 2), height: Math.max(0, y(base) - top), rx: 2, style: `fill:${COLORS[SERIES[i % SERIES.length]]}` }, s('title', {}, `${str(x.name)} · ${labels[j]}: ${v}`)));
          if (stacked) base += v;
        });
      });
    } else {
      series.forEach((x, i) => {
        const pts = labels.map((_, j) => `${L + j * step + step / 2},${y(num(arr(x.values)[j]))}`);
        const tint = COLORS[SERIES[i % SERIES.length]];
        if (type === 'area') svg.append(s('path', { d: `M${L + step / 2},${y(0)} L${pts.join(' L')} L${L + (labels.length - 0.5) * step},${y(0)} z`, style: `fill:${tint};opacity:.25` }));
        svg.append(s('polyline', { points: pts.join(' '), class: 'line-series', style: `stroke:${tint}` }));
      });
    }
    labels.forEach((label, j) => {
      if (labels.length > 12 && j % Math.ceil(labels.length / 12)) return;
      svg.append(s('text', { x: L + j * step + step / 2, y: H + 22, 'text-anchor': 'middle', class: 'axis' }, clip(label, 10)));
    });
  }
  for (const f of [0, 0.5, 1]) {
    const yy = 4 + H - f * H;
    svg.append(s('line', { x1: L, y1: yy, x2: L + W, y2: yy, class: 'grid' }),
      s('text', { x: L - 4, y: yy + 4, 'text-anchor': 'end', class: 'axis' }, `${+(max * f).toPrecision(3)}${spec.unit || ''}`));
  }
  return h('div', { class: 'chart-wrap' },
    h('div', { class: 'graph-wrap' }, svg),
    spec.xTitle || spec.yTitle ? h('p', { class: 'axis-titles' }, [spec.yTitle, spec.xTitle].filter(Boolean).map(str).join(' · ')) : null,
    series.length > 1 ? legend : null);
}

// ---------------------------------------------------------------------------
// Checklist, board and form: the reader's edits go back to the agent

const STATUS_MARK = { done: '✓', running: '◐', failed: '✕', skipped: '–', pending: '' };
const statusOf = (item) => item.status || (item.done ? 'done' : 'pending');

function checklistView(snap, ctx) {
  const spec = snap.spec;
  const toggle = (item, done) => {
    const next = structuredClone(spec);
    const visit = (items) => {
      for (const it of arr(items)) {
        if (it.id === item.id) {
          it.done = done;
          it.status = done ? 'done' : 'pending';
        }
        visit(it.items);
      }
    };
    visit(next.items);
    return ctx.send([{ op: 'toggle', item: item.id, done }], [`${done ? 'Checked' : 'Unchecked'} “${str(item.label)}”`], next);
  };
  const error = h('p', { class: 'err', role: 'alert' });
  // The agent answers an edit with the surface's next version; until then
  // the control waits, and a failed send gives it back.
  const sending = async (control, send) => {
    control.disabled = true;
    error.textContent = '';
    try {
      await send();
    } catch (err) {
      error.textContent = `Not sent: ${err.message}`;
      control.disabled = false;
    }
  };
  const row = (item) => {
    const status = statusOf(item);
    const done = status === 'done';
    const box = ctx.send
      ? h('button', { class: `ck ${status}`, type: 'button', role: 'checkbox', 'aria-checked': String(done), 'aria-label': str(item.label),
        onclick: (e) => sending(e.currentTarget, () => toggle(item, !done)) }, STATUS_MARK[status] || '')
      : h('span', { class: `ck ${status}`, role: 'img', 'aria-label': status }, STATUS_MARK[status] || '');
    return h('li', { class: status },
      h('div', { class: 'ck-row' }, box, h('span', { class: 'ck-label' }, str(item.label)), item.note ? h('span', { class: 'ck-note' }, str(item.note)) : null),
      arr(item.items).length ? h('ul', { class: 'checklist sub' }, arr(item.items).map(row)) : null);
  };
  const items = arr(spec.items);
  const all = items.flatMap((i) => [i, ...arr(i.items)]);
  const done = all.filter((i) => statusOf(i) === 'done').length;
  return h('div', {},
    h('p', { class: 'ck-count' }, `${done} of ${all.length} done`),
    h('ul', { class: 'checklist' }, items.map(row)),
    error);
}

function kanbanView(snap, ctx) {
  const spec = snap.spec;
  const columns = arr(spec.columns);
  const cards = arr(spec.cards);
  const move = (card, column) => {
    const next = structuredClone(spec);
    const moved = next.cards.find((c) => c.id === card.id);
    next.cards = next.cards.filter((c) => c.id !== card.id);
    moved.column = column.id;
    next.cards.push(moved);
    const order = next.cards.filter((c) => c.column === column.id).map((c) => c.id);
    const from = columns.find((c) => c.id === card.column);
    return ctx.send([{ op: 'order', column: column.id, cards: order }], [`Moved “${str(card.title)}” from ${str(from?.label || card.column)} to ${str(column.label || column.id)}`], next);
  };
  const error = h('p', { class: 'err', role: 'alert' });
  const board = h('div', { class: 'kanban' }, columns.map((col) => {
    const mine = cards.filter((c) => c.column === col.id);
    return h('section', { class: 'kb-col' },
      h('h4', {}, str(col.label || col.id), h('span', { class: 'count' }, col.limit ? `${mine.length}/${col.limit}` : String(mine.length))),
      h('ul', {}, mine.map((card) => h('li', { class: 'kb-card' },
        h('p', { class: 'kb-title' }, str(card.title)),
        card.description ? h('p', { class: 'kb-desc' }, str(card.description)) : null,
        h('p', { class: 'kb-meta' }, arr(card.tags).map((t) => h('span', { class: 'tag' }, str(t))), card.assignee ? h('span', { class: 'who' }, str(card.assignee)) : null),
        ctx.send && columns.length > 1 ? h('label', { class: 'kb-move' }, h('span', { class: 'sr' }, `Move ${str(card.title)} to`),
          h('select', { onchange: async (e) => {
            const select = e.target;
            const to = columns.find((c) => c.id === select.value);
            if (!to || to.id === card.column) return;
            select.disabled = true;
            error.textContent = '';
            try {
              await move(card, to);
            } catch (err) {
              error.textContent = `Not moved: ${err.message}`;
              select.value = card.column;
              select.disabled = false;
            }
          } }, columns.map((c) => h('option', { value: c.id, selected: c.id === card.column }, c.id === card.column ? `In ${str(c.label || c.id)}` : `Move to ${str(c.label || c.id)}`)))) : null))));
  }));
  return h('div', {}, board, error);
}

function formView(snap, ctx) {
  const spec = snap.spec;
  // What the reader sees is what is sent: each field's default stands until
  // changed.
  const values = {};
  for (const f of arr(spec.fields)) if (f && f.id != null && f.default !== undefined) values[f.id] = f.default;
  Object.assign(values, spec.values || {});
  const submitted = spec.submitted === true;
  const fields = arr(spec.fields).filter((f) => f && f.id != null);
  const error = h('p', { class: 'err', role: 'alert' });
  const control = (f) => {
    const id = `f-${snap.id}-${f.id}`;
    const value = values[f.id] ?? f.default;
    const set = (v) => { values[f.id] = v; };
    const disabled = submitted || !ctx.send;
    const opts = arr(f.options).map((o) => (typeof o === 'object' ? { value: str(o.value), label: str(o.label ?? o.value) } : { value: str(o), label: str(o) }));
    let input;
    switch (f.type) {
      case 'textarea':
        input = h('textarea', { id, rows: 3, placeholder: f.placeholder || '', disabled, oninput: (e) => set(e.target.value) }, str(value ?? ''));
        break;
      case 'select':
        input = h('select', { id, disabled, onchange: (e) => set(e.target.value) }, h('option', { value: '' }, '—'), opts.map((o) => h('option', { value: o.value, selected: str(value) === o.value }, o.label)));
        break;
      case 'radio':
        input = h('div', { role: 'radiogroup', 'aria-labelledby': `${id}-l` }, opts.map((o) => h('label', { class: 'opt' }, h('input', { type: 'radio', name: id, value: o.value, checked: str(value) === o.value, disabled, onchange: () => set(o.value) }), o.label)));
        break;
      case 'multiselect': {
        const chosen = new Set(arr(value).map(str));
        input = h('div', { role: 'group', 'aria-labelledby': `${id}-l` }, opts.map((o) => h('label', { class: 'opt' }, h('input', { type: 'checkbox', value: o.value, checked: chosen.has(o.value), disabled, onchange: (e) => {
          if (e.target.checked) chosen.add(o.value);
          else chosen.delete(o.value);
          set([...chosen]);
        } }), o.label)));
        break;
      }
      case 'checkbox':
        input = h('label', { class: 'opt' }, h('input', { id, type: 'checkbox', checked: value === true, disabled, onchange: (e) => set(e.target.checked) }), str(f.help || 'Yes'));
        break;
      case 'number': case 'slider':
        input = h('input', { id, type: f.type === 'slider' ? 'range' : 'number', min: f.min, max: f.max, step: f.step, value: value ?? '', disabled, oninput: (e) => set(e.target.value === '' ? null : Number(e.target.value)) });
        break;
      case 'date':
        input = h('input', { id, type: 'date', value: str(value ?? ''), disabled, oninput: (e) => set(e.target.value) });
        break;
      default:
        input = h('input', { id, type: 'text', placeholder: f.placeholder || '', value: str(value ?? ''), disabled, autocomplete: 'off', oninput: (e) => set(e.target.value) });
    }
    return h('div', { class: 'field' },
      f.type === 'checkbox' ? h('span', { class: 'flabel', id: `${id}-l` }, str(f.label)) : h('label', { class: 'flabel', for: id, id: `${id}-l` }, str(f.label), f.required ? ' *' : ''),
      input,
      f.help && f.type !== 'checkbox' ? h('p', { class: 'help' }, str(f.help)) : null);
  };
  const submit = h('button', { class: 'btn primary', type: 'submit', disabled: submitted || !ctx.send }, submitted ? 'Submitted' : str(spec.submitLabel || 'Submit'));
  return h('form', { class: 'gform', onsubmit: async (e) => {
    e.preventDefault();
    const missing = fields.find((f) => f.required && (values[f.id] == null || values[f.id] === '' || (Array.isArray(values[f.id]) && !values[f.id].length)));
    if (missing) {
      error.textContent = `${str(missing.label)} is required.`;
      return;
    }
    error.textContent = '';
    submit.disabled = true;
    try {
      await ctx.send([{ op: 'submit', values }], ['Submitted the form'], { ...spec, values, submitted: true });
      submit.textContent = 'Submitted';
    } catch (err) {
      error.textContent = err.message;
      submit.disabled = false;
    }
  } },
  spec.description ? h('p', { class: 'help' }, str(spec.description)) : null,
  fields.map(control),
  error,
  submit);
}

// ---------------------------------------------------------------------------
// Change review, and an html page in a sandbox

// Lines of `before` and `after` as a unified list: context, removed, added.
export function lineDiff(before, after) {
  const a = String(before ?? '').split('\n');
  const b = String(after ?? '').split('\n');
  if (a.length * b.length > 250000) return [...a.map((t) => ({ kind: 'del', text: t })), ...b.map((t) => ({ kind: 'add', text: t }))];
  const dp = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      out.push({ kind: 'ctx', text: a[i] });
      i++;
      j++;
    } else if (j < b.length && (i >= a.length || dp[i][j + 1] >= dp[i + 1][j])) {
      out.push({ kind: 'add', text: b[j++] });
    } else {
      out.push({ kind: 'del', text: a[i++] });
    }
  }
  return out;
}

const hunkLine = (line) => {
  if (typeof line === 'object' && line) return { kind: line.kind === 'add' ? 'add' : line.kind === 'del' ? 'del' : 'ctx', text: str(line.text) };
  const t = str(line);
  return { kind: t[0] === '+' ? 'add' : t[0] === '-' ? 'del' : 'ctx', text: t.slice(1) };
};

export function diffBlock(lines) {
  return h('ul', { class: 'diff u' }, lines.map((l) => h('li', { class: l.kind }, h('span', { class: 'sg' }, l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : ' '), h('span', {}, l.text))));
}

// The review the agent wrote: a closed card, or one it still owns, is
// read-only. On a live one the reader accepts the hunks they want and sends
// those decisions together, as the desktop sends them.
function reviewView(snap, ctx) {
  const spec = snap.spec || {};
  const files = arr(spec.files);
  const live = Boolean(ctx.send) && !snap.closed;
  const picked = new Set(); // the hunk ids the reader accepted
  const toggles = []; // their buttons, closed once the decisions are sent
  const error = h('p', { class: 'err', role: 'alert' });
  const send = h('button', { class: 'btn primary', type: 'button', disabled: true, onclick: () => decide() }, word(ctx, 'review_send'));

  // "hunk 2 of src/lib.rs" (the path alone for a file's only hunk): what the
  // desktop calls the hunk in the event's summary.
  const named = (file, at) => (arr(file.hunks).length === 1
    ? str(file.path) : `hunk ${at + 1} of ${str(file.path)}`);
  // Only a hunk the agent named can be decided back to it.
  const identified = (hunk) => typeof hunk.id === 'string' && hunk.id !== '';

  // What is sent: one decision per picked hunk, in reading order, and the
  // whole spec again with those decisions in it and nothing else touched.
  const batch = () => {
    const changes = [];
    const summary = [];
    const next = structuredClone(spec);
    files.forEach((file, f) => arr(file.hunks).forEach((hunk, at) => {
      if (!picked.has(hunk.id)) return;
      changes.push({ op: 'decide', hunk: hunk.id, decision: 'accepted' });
      summary.push(`accepted ${named(file, at)}`);
      const copy = next.files?.[f]?.hunks?.[at];
      if (copy) copy.decision = 'accepted';
    }));
    return { changes, summary, next };
  };

  const decide = async () => {
    if (!picked.size) return;
    const { changes, summary, next } = batch();
    error.textContent = '';
    send.disabled = true;
    try {
      await ctx.send(changes, summary, next);
      // The agent's next version is where a hunk reads as applied: until it
      // arrives the card waits, and a send that fails gives the picks back.
      send.textContent = word(ctx, 'review_sent');
      for (const toggle of toggles) toggle.disabled = true;
    } catch (err) {
      error.textContent = `Not sent: ${err.message}`;
      send.disabled = false;
    }
  };

  const toggle = (file, at, hunk) => {
    const button = h('button', {
      class: 'btn sec small hunk-decide', type: 'button', 'aria-pressed': 'false',
      'aria-label': word(ctx, 'review_accept_hunk', { n: at + 1, path: str(file.path) }),
      onclick: () => {
        const on = !picked.has(hunk.id);
        if (on) picked.add(hunk.id);
        else picked.delete(hunk.id);
        button.setAttribute('aria-pressed', String(on));
        button.textContent = on ? word(ctx, 'review_accepted') : word(ctx, 'review_accept');
        send.disabled = !picked.size;
      },
    }, word(ctx, 'review_accept'));
    toggles.push(button);
    return button;
  };

  return h('div', { class: 'review' },
    spec.summary ? h('p', { class: 'help' }, str(spec.summary)) : null,
    files.map((f) => {
      const hunks = arr(f.hunks);
      const body = hunks.length
        ? hunks.map((hk, at) => [hk.header ? h('p', { class: 'hunk-head' }, str(hk.header)) : null,
          hk.decision ? h('p', { class: `decision ${hk.decision}` }, str(hk.decision)) : null,
          diffBlock(arr(hk.lines).map(hunkLine)),
          hk.note ? h('p', { class: 'note' }, str(hk.note)) : null,
          live && identified(hk) && !hk.applied ? toggle(f, at, hk) : null])
        : diffBlock(lineDiff(f.before, f.after).filter((l, i, all) => l.kind !== 'ctx' || all.slice(Math.max(0, i - 2), i + 3).some((x) => x.kind !== 'ctx')));
      return h('details', { class: 'rv-file', open: true },
        h('summary', {}, h('span', { class: `rv-status ${f.status || 'modified'}` }, str(f.status || 'modified')), h('span', { class: 'rv-path' }, str(f.path))),
        body);
    }),
    live ? [error, send] : null);
}

// The page in an iframe with an opaque origin and no network: its scripts
// run, but reach neither the host's API nor anywhere else.
export function htmlDocument(spec) {
  const csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";
  const data = JSON.stringify(spec.data ?? null).replace(/</g, '\\u003c');
  return `<!doctype html><meta http-equiv="Content-Security-Policy" content="${csp}"><meta name="viewport" content="width=device-width,initial-scale=1"><script>window.gentleUi={data:${data}};</script>${str(spec.html)}`;
}

function htmlView(spec) {
  const height = Math.min(1200, Math.max(160, Number(spec.height) || 420));
  return h('iframe', {
    class: 'html-surface', sandbox: 'allow-scripts', referrerpolicy: 'no-referrer', title: 'Page from the agent',
    srcdoc: htmlDocument(spec), style: `height:${height}px`, loading: 'lazy',
  });
}
