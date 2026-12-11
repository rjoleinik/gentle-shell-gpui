// Markdown as the desktop shows it: headings, lists (nested, numbered, task
// lists), tables, quotes, rules, fenced code (a mermaid flowchart drawn as a
// diagram), and inline code, bold, italics, strikethrough and links. It builds
// nodes, never HTML, so agent text can't become markup; links open only
// http(s) and mailto.

import { h, icon } from './dom.js';
import { mermaidDiagram, diagramView } from './surfaces.js';

const FENCE = /^\s{0,3}(`{3,}|~{3,})\s*([\w+#.-]*)/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/;
const QUOTE = /^\s{0,3}>\s?/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const TABLE_RULE = /^\s*\|?\s*:?-{1,}:?\s*(\|\s*:?-{1,}:?\s*)*\|?\s*$/;

const indentOf = (line) => line.replace(/\t/g, '    ').match(/^ */)[0].length;
const blank = (line) => !line.trim();

// Cells of a table row: split on `|` not escaped, the outer pipes dropped.
export function tableCells(line) {
  let row = line.trim();
  if (row.startsWith('|')) row = row.slice(1);
  if (row.endsWith('|') && !row.endsWith('\\|')) row = row.slice(0, -1);
  const cells = [];
  let cell = '';
  for (let i = 0; i < row.length; i++) {
    if (row[i] === '\\' && row[i + 1] === '|') {
      cell += '|';
      i++;
    } else if (row[i] === '|') {
      cells.push(cell.trim());
      cell = '';
    } else {
      cell += row[i];
    }
  }
  cells.push(cell.trim());
  return cells;
}

function isTableStart(lines, i) {
  return lines[i].includes('|') && i + 1 < lines.length && TABLE_RULE.test(lines[i + 1]) && lines[i + 1].includes('-');
}

function startsBlock(lines, i) {
  const line = lines[i];
  return FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line) || isTableStart(lines, i);
}

// The markdown `text` as block nodes.
export function markdown(text) {
  return blocks(String(text ?? '').replace(/\r\n?/g, '\n').split('\n'));
}

function blocks(lines) {
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (blank(line)) {
      i++;
      continue;
    }
    let m = FENCE.exec(line);
    if (m) {
      const fence = m[1];
      const lang = m[2].toLowerCase();
      const body = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith(fence)) body.push(lines[i++]);
      i++; // the closing fence
      out.push(codeBlock(body.join('\n'), lang));
      continue;
    }
    if ((m = HEADING.exec(line))) {
      const level = Math.min(m[1].length + 2, 6); // h1 is the screen's own title
      out.push(h(`h${level}`, { class: 'md-h' }, inline(m[2])));
      i++;
      continue;
    }
    if (RULE.test(line)) {
      out.push(h('hr', {}));
      i++;
      continue;
    }
    if (isTableStart(lines, i)) {
      const head = tableCells(line);
      const align = tableCells(lines[i + 1]).map((c) => (c.startsWith(':') && c.endsWith(':') ? 'center' : c.endsWith(':') ? 'right' : null));
      const rows = [];
      i += 2;
      while (i < lines.length && !blank(lines[i]) && lines[i].includes('|')) rows.push(tableCells(lines[i++]));
      out.push(table(head, rows, align));
      continue;
    }
    if (QUOTE.test(line)) {
      const inner = [];
      while (i < lines.length && !blank(lines[i]) && (QUOTE.test(lines[i]) || inner.length)) {
        if (!QUOTE.test(lines[i]) && startsBlock(lines, i)) break;
        inner.push(lines[i++].replace(QUOTE, ''));
      }
      out.push(h('blockquote', {}, blocks(inner)));
      continue;
    }
    if (ITEM.test(line)) {
      const [node, next] = list(lines, i);
      out.push(node);
      i = next;
      continue;
    }
    const para = [];
    while (i < lines.length && !blank(lines[i]) && !(para.length && startsBlock(lines, i))) para.push(lines[i++].trim());
    out.push(h('p', {}, inlineLines(para)));
  }
  return out;
}

// A list starting at `lines[start]`, and the line after it. Its items are
// the lines at its indent; deeper lines belong to the item above them.
function list(lines, start) {
  const first = ITEM.exec(lines[start]);
  const base = indentOf(first[1]);
  const ordered = /\d/.test(first[2]);
  const items = [];
  let i = start;
  while (i < lines.length) {
    const m = ITEM.exec(lines[i]);
    if (!m || indentOf(m[1]) !== base || /\d/.test(m[2]) !== ordered) {
      // A blank line followed by more of this list keeps it going.
      if (blank(lines[i])) {
        let j = i;
        while (j < lines.length && blank(lines[j])) j++;
        const again = j < lines.length && ITEM.exec(lines[j]);
        const deeper = j < lines.length && !again && indentOf(lines[j]) > base;
        if (j < lines.length && ((again && indentOf(again[1]) >= base) || deeper)) {
          if (items.length) items.at(-1).lines.push('');
          i = j;
          continue;
        }
      }
      break;
    }
    const body = [m[3]];
    const contentIndent = base + m[2].length + 1;
    i++;
    while (i < lines.length && !blank(lines[i])) {
      const next = ITEM.exec(lines[i]);
      if (next && indentOf(next[1]) <= base) break;
      if (!next && indentOf(lines[i]) <= base && startsBlock(lines, i)) break;
      body.push(lines[i].replace(/\t/g, '    ').slice(Math.min(contentIndent, indentOf(lines[i]))));
      i++;
    }
    items.push({ number: parseInt(m[2], 10), lines: body });
  }
  const attrs = ordered && items[0]?.number !== 1 ? { start: items[0].number } : {};
  const node = h(ordered ? 'ol' : 'ul', { class: 'md-list', ...attrs }, items.map(listItem));
  return [node, i];
}

function listItem({ lines }) {
  const task = /^\[([ xX])\]\s+/.exec(lines[0]);
  const text = task ? [lines[0].slice(task[0].length), ...lines.slice(1)] : lines;
  const content = blocks(text);
  // A tight item reads as a line, not a paragraph.
  const parts = content.length && content[0].tagName === 'P' ? [...content[0].childNodes, ...content.slice(1)] : content;
  if (!task) return h('li', {}, parts);
  const done = task[1] !== ' ';
  return h('li', { class: `task${done ? ' done' : ''}` },
    h('span', { class: `cb${done ? ' on' : ''}`, role: 'img', 'aria-label': done ? 'Done' : 'Not done' }, done ? icon('check') : null),
    h('span', {}, parts));
}

function table(head, rows, align) {
  const width = Math.max(head.length, ...rows.map((r) => r.length));
  const cell = (tag, text, i) => h(tag, align[i] ? { style: `text-align:${align[i]}` } : {}, inline(text ?? ''));
  return h('div', { class: 'tbl', role: 'region', 'aria-label': 'Table', tabindex: '0' },
    h('table', {},
      h('thead', {}, h('tr', {}, Array.from({ length: width }, (_, i) => cell('th', head[i], i)))),
      h('tbody', {}, rows.map((r) => h('tr', {}, Array.from({ length: width }, (_, i) => cell('td', r[i], i)))))));
}

// The code block's words, set by the page (`phone.ui.*`): without them it has
// no copy action, and a page that cannot write to the clipboard gets none either.
let copyWords = { copy: '', copied: '' };
export function setCopyLabels(next) {
  copyWords = { ...copyWords, ...next };
}

// A copy button only where the page can write to the clipboard: on an insecure
// origin (a host reached over plain http) it would fail silently.
function copyButton(code) {
  const canWrite = typeof navigator !== 'undefined' && typeof navigator.clipboard?.writeText === 'function';
  if (!copyWords.copy || !canWrite) return null;
  const button = h('button', { class: 'copy', type: 'button', 'aria-label': copyWords.copy, onclick: async () => {
    try {
      await navigator.clipboard.writeText(code);
    } catch {
      return;
    }
    button.className = 'copy done';
    button.setAttribute('aria-label', copyWords.copied);
    clearTimeout(button.timer);
    button.timer = setTimeout(() => {
      button.className = 'copy';
      button.setAttribute('aria-label', copyWords.copy);
    }, 1600);
    button.timer?.unref?.();
  } }, icon('copy', 'cp'), icon('check', 'ok'));
  return button;
}

function codeBlock(code, lang) {
  if (lang === 'mermaid') {
    const spec = mermaidDiagram(code);
    if (spec) return h('figure', { class: 'md-diagram' }, diagramView(spec), h('figcaption', {}, 'Mermaid diagram'));
  }
  const copy = copyButton(code);
  const head = lang || copy
    ? h('div', { class: 'ch' }, lang ? h('span', { class: 'lang' }, lang) : null, copy)
    : null;
  return h('div', { class: 'code' }, head, h('pre', {}, h('code', {}, code)));
}

// Lines of one paragraph: a line break where the agent broke the line.
function inlineLines(lines) {
  return lines.flatMap((line, i) => (i ? [h('br', {}), ...inline(line)] : inline(line)));
}

const SAFE_URL = /^(https?:\/\/|mailto:)/i;
export function safeUrl(url) {
  const trimmed = String(url || '').trim();
  return SAFE_URL.test(trimmed) ? trimmed : null;
}

const INLINE = new RegExp([
  /`([^`\n]+)`/.source, // 1 code
  /!?\[([^\]\n]+)\]\(([^)\s]+)(?:\s+"[^"\n]*")?\)/.source, // 2 text, 3 url
  /<(https?:\/\/[^>\s]+)>/.source, // 4 autolink
  /(https?:\/\/[^\s<]*[^\s<.,;:!?)\]'"])/.source, // 5 bare url
  /\*\*(?=\S)([^\n]*?\S)\*\*/.source, // 6 bold
  /__(?=\S)([^\n]*?\S)__/.source, // 7 bold
  /~~(?=\S)([^\n]*?\S)~~/.source, // 8 strike
  /\*(?=[^\s*])([^*\n]*?[^\s*])\*/.source, // 9 italic
  /(?<![\w])_(?=[^\s_])([^_\n]*?[^\s_])_(?![\w])/.source, // 10 italic
].join('|'), 'g');

// Inline markdown of one line, as nodes and strings.
export function inline(text) {
  const out = [];
  const src = String(text ?? '');
  const re = new RegExp(INLINE.source, 'g'); // its own: the parts recurse
  let last = 0;
  let m;
  while ((m = re.exec(src))) {
    if (m.index > last) out.push(src.slice(last, m.index));
    if (m[1] != null) out.push(h('code', {}, m[1]));
    else if (m[2] != null) out.push(link(m[3], inline(m[2])));
    else if (m[4] != null) out.push(link(m[4], m[4]));
    else if (m[5] != null) out.push(link(m[5], m[5]));
    else if (m[6] != null || m[7] != null) out.push(h('strong', {}, inline(m[6] ?? m[7])));
    else if (m[8] != null) out.push(h('del', {}, inline(m[8])));
    else out.push(h('em', {}, inline(m[9] ?? m[10])));
    last = re.lastIndex;
  }
  if (last < src.length) out.push(src.slice(last));
  return out;
}

function link(url, label) {
  const href = safeUrl(url);
  if (!href) return h('span', {}, label);
  return h('a', { href, target: '_blank', rel: 'noopener noreferrer' }, label);
}
