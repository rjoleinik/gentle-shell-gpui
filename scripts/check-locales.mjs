// The interface catalogs stay in step with each other and with the code.
//
// `crates/core/locales/en.json` is the source of truth for the keys; every other
// language file must hold exactly the same set, with no empty text. Then the
// keys the app asks for are checked against the catalogs, so a typo fails here
// instead of drawing a raw key in front of a user (the catalog's fallback only
// covers a language that is missing a text, not a key nobody wrote).
//
// It also fails on hardcoded user-visible text: a string literal handed straight
// to a text sink (`.label("…")`, `.child("…")`, `.tooltip("…")`, …) instead of
// `language::text(cx, "…")`, and a dialog's buttons or a toast's text handed a
// `label()`-style call that cooks the English itself (umbrella issue #856). What
// is allowed to stay a literal (brands, commands, key names, untranslatable text,
// and the known untranslated debt) lives in `scripts/locale-literals.allow.json`;
// see the comment in `checkLiterals`.
//
// Run it with `node scripts/check-locales.mjs [ROOT]`; CI runs it on every pull
// request. ROOT defaults to the current directory (the tests pass a temp tree).

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LOCALES = "crates/core/locales";
const DEFAULT = "en";
const SOURCE_ROOTS = ["crates/app/src", "crates/core/src"];
export const ALLOW_FILE = "scripts/locale-literals.allow.json";

/** Every `.json` in the locales folder, keyed by its language code. */
function readCatalogs(root, problems) {
  const catalogs = {};
  const dir = join(root, LOCALES);
  for (const name of readdirSync(dir).sort()) {
    if (!name.endsWith(".json")) continue;
    const code = name.slice(0, -".json".length);
    const path = join(LOCALES, name);
    const parsed = JSON.parse(readFileSync(join(root, path), "utf8"));
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      problems.push(`${path} is not a JSON object of key → text`);
    }
    catalogs[code] = parsed;
  }
  if (!catalogs[DEFAULT]) problems.push(`${LOCALES}/${DEFAULT}.json is missing`);
  return catalogs;
}

function checkParity(catalogs, problems) {
  if (!catalogs[DEFAULT]) return 0;
  const english = Object.keys(catalogs[DEFAULT]);
  const englishSet = new Set(english);
  for (const [code, catalog] of Object.entries(catalogs)) {
    const keys = new Set(Object.keys(catalog));
    for (const key of english) {
      if (!keys.has(key)) problems.push(`${code}.json is missing \`${key}\``);
    }
    for (const key of keys) {
      if (!englishSet.has(key)) {
        problems.push(`${code}.json holds \`${key}\`, which ${DEFAULT}.json does not`);
      }
      const text = catalog[key];
      if (typeof text !== "string") problems.push(`${code}.json: \`${key}\` is not text`);
      // A value that is only a space is legitimate (a separator that one language
      // needs and another does not); the catalog treats only "" as missing.
      else if (text === "") problems.push(`${code}.json: \`${key}\` is empty`);
    }
  }
  return english.length;
}

/** Every `.rs` file under `dir`, recursively (`dir` may not exist). */
function* files(dir) {
  if (!existsSync(dir)) return;
  for (const entry of readdirSync(dir).sort()) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) yield* files(path);
    else if (path.endsWith(".rs")) yield path;
  }
}

/** The source files the checks read: every `.rs` under the source roots, as `/` paths. */
function sourceFiles(root) {
  const out = [];
  for (const sourceRoot of SOURCE_ROOTS) {
    for (const path of files(join(root, sourceRoot))) {
      out.push(relative(root, path).split("\\").join("/"));
    }
  }
  return out;
}

/** The literal keys the code asks `language::text` for. */
function literalKeys(root, paths) {
  const asked = new Map();
  for (const path of paths) {
    const source = readFileSync(join(root, path), "utf8");
    for (const match of source.matchAll(/language::text\(\s*[^,]+,\s*"([^"]+)"/g)) {
      asked.set(match[1], path);
    }
  }
  return asked;
}

function checkAskedKeys(catalogs, asked, problems) {
  const english = catalogs[DEFAULT] ?? {};
  for (const [key, path] of asked) {
    if (!(key in english)) {
      problems.push(`${path} asks for \`${key}\`, which ${DEFAULT}.json does not have`);
    }
  }
  return asked.size;
}

// ---------------------------------------------------------------------------
// Hardcoded text
// ---------------------------------------------------------------------------

/** Method sinks: `.name("literal")`; the literal is the first argument. */
const METHOD_SINKS = [
  "label",
  "child",
  "tooltip",
  "title",
  "placeholder",
  "description",
  // A dialog's buttons and its message, and a notice's text.
  "ok_text",
  "cancel_text",
  "message",
];
/** Function sinks whose first argument is the text. */
const FUNCTION_SINKS = [
  "PopupMenuItem::new",
  "MenuItem::action",
  "ui::chip",
  "ui::section_label",
  "ui::kbd",
  "ui::tooltip",
  "ui::shimmer",
];
/** Toast constructors: `Notification::info("literal")`, the literal is the message. */
const NOTIFICATION_SINKS = ["info", "warning", "success", "error"];

/**
 * Sinks whose first argument is judged, not only read for a literal: a dialog's
 * buttons and a toast's text must come from the catalog.
 *
 * A literal in one of these is caught by the scan above. What it cannot see is a
 * `label()`-style call that cooks the English somewhere else, so the checker
 * passed while the dialog showed untranslated text (#856). These sinks get the
 * extra rule in `englishText`.
 */
const STRICT_ARGUMENT_SINKS = [
  { name: ".ok_text(", re: /\.ok_text\(/g },
  { name: ".cancel_text(", re: /\.cancel_text\(/g },
  ...NOTIFICATION_SINKS.map((name) => ({
    name: `Notification::${name}(`,
    re: new RegExp(`(?<!\\w)Notification::${name}\\(`, "g"),
  })),
];

/** Calls that cook English text instead of asking the catalog. */
const ENGLISH_TEXT_CALLS = ["label", "title", "name", "display", "to_string"];

/** Rust source as token ranges: comments blanked, string contents hidden. */
function lex(source) {
  const strings = new Map(); // start offset of the opening quote → end offset (exclusive)
  const chars = source.split("");
  const blank = (from, to) => {
    for (let i = from; i < to; i++) if (chars[i] !== "\n") chars[i] = " ";
  };
  const hide = (from, to) => {
    // Keep the quotes, hide what is inside, so braces in text never count.
    for (let i = from + 1; i < to - 1; i++) if (chars[i] !== "\n") chars[i] = "_";
  };
  let i = 0;
  const n = source.length;
  while (i < n) {
    const c = source[i];
    const next = source[i + 1];
    if (c === "/" && next === "/") {
      let end = source.indexOf("\n", i);
      if (end < 0) end = n;
      blank(i, end);
      i = end;
    } else if (c === "/" && next === "*") {
      let depth = 1;
      let j = i + 2;
      while (j < n && depth > 0) {
        if (source[j] === "/" && source[j + 1] === "*") (depth++, (j += 2));
        else if (source[j] === "*" && source[j + 1] === "/") (depth--, (j += 2));
        else j++;
      }
      blank(i, j);
      i = j;
    } else if (c === "r" && /^r#*"/.test(source.slice(i, i + 40)) && !/[\w]/.test(source[i - 1] ?? "")) {
      const hashes = /^r(#*)"/.exec(source.slice(i, i + 40))[1].length;
      const open = i + 1 + hashes;
      const close = source.indexOf(`"${"#".repeat(hashes)}`, open + 1);
      const end = (close < 0 ? n : close + 1 + hashes);
      strings.set(open, end);
      hide(open, end);
      i = end;
    } else if (c === '"') {
      let j = i + 1;
      while (j < n && source[j] !== '"') j += source[j] === "\\" ? 2 : 1;
      const end = Math.min(j + 1, n);
      strings.set(i, end);
      hide(i, end);
      i = end;
    } else if (c === "'") {
      // A char literal ('a', '\n', '{', '😀') or a lifetime ('a).
      if (next === "\\") {
        const close = source.indexOf("'", i + 3);
        const end = close < 0 ? i + 1 : close + 1;
        hide(i, end);
        i = end;
      } else {
        const width = (source.codePointAt(i + 1) ?? 0) > 0xffff ? 2 : 1;
        if (source[i + 1 + width] === "'") {
          hide(i, i + 2 + width);
          i += 2 + width;
        } else i++;
      }
    } else i++;
  }
  return { masked: chars.join(""), strings };
}

/** Offset ranges covered by `#[cfg(test)]` items. */
function testRanges(masked) {
  const ranges = [];
  if (/#!\[cfg\(\s*test\s*\)\]/.test(masked)) return [[0, masked.length]];
  for (const m of masked.matchAll(/#\[cfg\(\s*test\s*\)\]/g)) {
    let depth = 0;
    let i = m.index + m[0].length;
    for (; i < masked.length; i++) {
      const c = masked[i];
      if (c === "(" || c === "[") depth++;
      else if (c === ")" || c === "]") depth--;
      else if (depth === 0 && (c === ";" || c === "{")) break;
    }
    if (masked[i] === "{") {
      let braces = 0;
      for (; i < masked.length; i++) {
        if (masked[i] === "{") braces++;
        else if (masked[i] === "}" && --braces === 0) break;
      }
    }
    ranges.push([m.index, i + 1]);
  }
  return ranges;
}

/** The text a Rust string literal holds (escapes resolved far enough to judge it). */
function unescape(raw) {
  return raw
    .replace(/\\\r?\n\s*/g, "")
    .replace(/\\u\{([0-9a-fA-F]+)\}/g, (_, hex) => String.fromCodePoint(parseInt(hex, 16)))
    .replace(/\\(.)/gs, (_, ch) => ({ n: "\n", t: "\t", r: "\r", 0: "\0" })[ch] ?? ch);
}

/**
 * Whether a literal is not translatable text: nothing a catalog could hold.
 * `allow` supplies the brands and the exact commands/key names.
 */
function isException(text, allow) {
  if (allow.commands.includes(text.trim())) return true;
  // `{name}` placeholders and brand names are not text to translate.
  let rest = text.replace(/\{[^{}]*\}/g, " ");
  for (const brand of allow.brands) {
    const escaped = brand.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    rest = rest.replace(new RegExp(`(?<!\\p{L})${escaped}(?!\\p{L})`, "gu"), " ");
  }
  // Punctuation, digits, symbols and whitespace only.
  if (!/\p{L}/u.test(rest)) return true;
  const word = text.trim();
  // A command, flag, path, URL, glob or key syntax carries no sentence.
  if (/^[-/~.$@#]/.test(word) || /:\/\/|::|--|\\|^\w+(\.\w+)+$/.test(word)) return true;
  if (!/\s/.test(word) && /[/=<>*]/.test(word)) return true;
  return false;
}

function lineOf(source, offset) {
  let line = 1;
  for (let i = 0; i < offset; i++) if (source[i] === "\n") line++;
  return line;
}

/**
 * The offsets of the first argument of a call whose `(` ends at `from`, in
 * masked source (`from` at the end of the opening `(`).
 */
function firstArgument(masked, from) {
  let depth = 0;
  for (let i = from; i < masked.length; i++) {
    const c = masked[i];
    if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      if (depth === 0) return [from, i];
      depth--;
    } else if (c === "," && depth === 0) return [from, i];
  }
  return [from, masked.length];
}

/** A first argument without its outer `&`, `&mut` and trailing `.clone()`/`.into()`. */
function bareArgument(argument) {
  let text = argument.trim().replace(/\s+/g, " ");
  for (;;) {
    const before = text;
    text = text
      .replace(/^&\s*(?:mut\s+)?/, "")
      .replace(/\.\s*(?:clone|into)\s*\(\s*\)$/, "")
      .trim();
    if (text === before) return text;
  }
}

/**
 * The `label()`-style expression a first argument hands over, or null.
 *
 * Only the shapes the checker is sure about: the argument itself is a
 * `.label()`/`.title()`/`.name()`/`.display()`/`.to_string()` call, a path
 * function with one of those names (`Choice::label(…)`), or the same called
 * bare. A `label_key()` is a catalog key and stays allowed, and anything else
 * (a variable, a field, `language::text(…)`, a placeholder-only `format!(…)`)
 * is left alone: this rule catches a known hole, it does not prove every
 * argument.
 */
function englishText(argument) {
  const text = bareArgument(argument);
  for (const name of ENGLISH_TEXT_CALLS) {
    if (new RegExp(`\\.\\s*${name}\\s*\\(\\s*\\)\\s*$`).test(text)) return text;
    if (new RegExp(`\\b[A-Za-z_]\\w*::${name}\\s*\\(`).test(text)) return text;
    if (new RegExp(`^${name}\\s*\\(`).test(text)) return text;
  }
  return null;
}

/** Every text-sink literal in one source file that is not an exception. */
function scanSource(source, path, allow) {
  const { masked, strings } = lex(source);
  const skipped = testRanges(masked);
  const found = [];
  const sinks = [
    ...METHOD_SINKS.map((name) => ({
      name: `.${name}(`,
      re: new RegExp(`\\.${name}\\(\\s*(?:format!\\(\\s*)?"`, "g"),
    })),
    ...FUNCTION_SINKS.map((name) => ({
      name: `${name}(`,
      re: new RegExp(`(?<![\\w:])${name.replace(/[.:]/g, "\\$&")}\\(\\s*(?:format!\\(\\s*)?"`, "g"),
    })),
    // `Notification::info("text")`, also under the path spelled out in full
    // (`gpui_kit::component::notification::Notification::success(…)`).
    ...NOTIFICATION_SINKS.map((name) => ({
      name: `Notification::${name}(`,
      re: new RegExp(`(?<!\\w)Notification::${name}\\(\\s*(?:format!\\(\\s*)?"`, "g"),
    })),
    // `ui::hint([keys], "text")`: the text is the second argument.
    { name: "ui::hint(", re: /(?<![\w:])ui::hint\(\s*\[[^\]]*\]\s*,\s*"/g },
    // `ui::key_button(id, "text")`: the text is the second argument.
    { name: "ui::key_button(", re: /(?<![\w:])ui::key_button\(\s*[^,()]+,\s*"/g },
  ];
  for (const { name, re } of sinks) {
    for (const m of masked.matchAll(re)) {
      const quote = m.index + m[0].length - 1;
      const end = strings.get(quote);
      if (end === undefined) continue;
      if (skipped.some(([from, to]) => quote >= from && quote < to)) continue;
      const raw = source.slice(quote + 1, end - 1);
      const literal = unescape(raw);
      if (isException(literal, allow)) continue;
      found.push({ file: path, line: lineOf(source, quote), literal, sink: name });
    }
  }
  for (const { name, re } of STRICT_ARGUMENT_SINKS) {
    for (const m of masked.matchAll(re)) {
      if (skipped.some(([from, to]) => m.index >= from && m.index < to)) continue;
      const [from, to] = firstArgument(masked, m.index + m[0].length);
      if (englishText(masked.slice(from, to)) === null) continue;
      const expression = source.slice(from, to).trim().replace(/\s+/g, " ");
      const start = from + masked.slice(from, to).search(/\S/);
      found.push({ file: path, line: lineOf(source, start), literal: expression, sink: name, label: true });
    }
  }
  return found.sort((a, b) => a.line - b.line);
}

/** Files whose literals are never checked: test code. */
function isTestFile(path) {
  return /(^|\/)tests\//.test(path) || /(^|\/)tests\.rs$/.test(path) || /_tests\.rs$/.test(path);
}

function readAllow(root, problems) {
  const path = join(root, ALLOW_FILE);
  const empty = { brands: [], commands: [], untranslatable: [], known_untranslated: [] };
  if (!existsSync(path)) {
    problems.push(`${ALLOW_FILE} is missing`);
    return empty;
  }
  const allow = { ...empty, ...JSON.parse(readFileSync(path, "utf8")) };
  for (const list of ["untranslatable", "known_untranslated"]) {
    for (const entry of allow[list]) {
      if (typeof entry.file !== "string" || typeof entry.literal !== "string") {
        problems.push(`${ALLOW_FILE}: every \`${list}\` entry needs a "file" and a "literal"`);
      } else if (list === "untranslatable" && !entry.reason) {
        problems.push(`${ALLOW_FILE}: \`${entry.file}\` "${entry.literal}" needs a "reason"`);
      }
    }
  }
  return allow;
}

/**
 * Fail on hardcoded user-visible text, with a ratchet.
 *
 * `scripts/locale-literals.allow.json` holds:
 * - `brands`: names that are never translated (stripped before judging a literal).
 * - `commands`: exact literals that are commands, flags or key names.
 * - `untranslatable`: `{file, literal, reason}` for text that legitimately stays as is.
 * - `known_untranslated`: `{file, literal}` for real English text still to translate.
 *   The list can only shrink: an entry whose literal no longer exists fails the check.
 *
 * An entry covers every occurrence of that literal in that file. Its `literal` is
 * the text itself, or, for a `label()`-style argument, the expression as written
 * (`LastTabClose::CloseWorkspace.label()`).
 * Returns `{ findings, count }`; `problems` receives the messages.
 */
export function checkLiterals(root, problems, paths = sourceFiles(root)) {
  const allow = readAllow(root, problems);
  const listed = new Map(); // "file\0literal" → entry
  for (const list of ["untranslatable", "known_untranslated"]) {
    for (const entry of allow[list]) listed.set(`${entry.file}\0${entry.literal}`, entry);
  }
  const used = new Set();
  const findings = [];
  for (const path of paths) {
    if (isTestFile(path)) continue;
    const source = readFileSync(join(root, path), "utf8");
    for (const found of scanSource(source, path, allow)) {
      const key = `${found.file}\0${found.literal}`;
      if (listed.has(key)) used.add(key);
      else findings.push(found);
    }
  }
  for (const f of findings) {
    const where = `${f.file}:${f.line}`;
    if (f.label) {
      problems.push(
        `${where}: hardcoded text via ${JSON.stringify(f.literal)} in ${f.sink}…); ` +
          `a label() call carries English, so no catalog can translate it: use ` +
          `language::text(cx, "…") and add the key to every file in ${LOCALES}/`,
      );
    } else {
      problems.push(
        `${where}: hardcoded text ${JSON.stringify(f.literal)} in ${f.sink}…); ` +
          `use language::text(cx, "…") and add the key to every file in ${LOCALES}/`,
      );
    }
  }
  for (const [key, entry] of listed) {
    if (!used.has(key)) {
      problems.push(
        `${ALLOW_FILE}: the entry for ${entry.file} ${JSON.stringify(entry.literal)} no longer ` +
          `matches any text in the code; delete it from the list.`,
      );
    }
  }
  return { findings, count: used.size + findings.length };
}

/** Run every check against the tree at `root`; returns the problems and a summary. */
export function run(root) {
  const problems = [];
  const catalogs = readCatalogs(root, problems);
  const keys = checkParity(catalogs, problems);
  const paths = sourceFiles(root);
  const asked = checkAskedKeys(catalogs, literalKeys(root, paths), problems);
  const literals = checkLiterals(root, problems, paths);
  return { problems, keys, asked, literals, catalogs };
}

function main() {
  const root = resolve(process.argv[2] ?? ".");
  const { problems, keys, asked, literals, catalogs } = run(root);
  if (problems.length > 0) {
    console.error(`The interface check failed (${problems.length}):`);
    for (const problem of problems) console.error(`  ${problem}`);
    console.error(
      "\nCatalogs: add, rename or delete the key in every language at once, or fix the key the code asks for." +
        `\nHardcoded text: draw it with language::text(cx, "…"). Only a brand, a command, a key name or text ` +
        `that must stay as is belongs in ${ALLOW_FILE}, with a reason.`,
    );
    process.exit(1);
  }
  const languages = Object.keys(catalogs).sort().join(", ");
  console.log(
    `Catalogs in step: ${keys} keys in ${languages}; ${asked} keys asked for by the code, all present; ` +
      `${literals.count} allowed literals, none new.`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
