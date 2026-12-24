// Shared by every file: the config, embedded code, diffs and pictures, the markdown rendered into <main>, and
// DOM helpers. forge: https web URL of the repo or null; sha: commit of the `path:line` references
// or null (then read from "sha <40 hex>" in the header line); base: commit for references under
// Before; head: commit for previews, including when unpushed. nodeDiffs: a PR map's stops by id,
// `{ symbol, caption, files: [{ path, from?, hunks: [{ old, new, lines, hl? }] | null }] }`.
// images: the example cards' pictures as data URLs, by `<commit>:<path>`.
const cfg = JSON.parse(document.getElementById('config').textContent);
const codeFiles = JSON.parse(document.getElementById('code').textContent);
const nodeDiffs = JSON.parse(document.getElementById('diffs').textContent);
const images = JSON.parse(document.getElementById('images').textContent);
const md = document.getElementById('md').textContent.replace(/<\\(\/script|!--)/gi, '<$1');
const out = document.getElementById('out');
out.innerHTML = marked.parse(md);

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};
const shortSha = (s) => s.replace(/\b([0-9a-f]{10})[0-9a-f]{30}\b/g, '$1…');
// The nearest Before or After panel, or explorer path on a side, decides links and previews.
const isBefore = (node) => {
  const side = node.closest('.panel, [data-side]');
  return !!side && (side.classList.contains('before') || side.dataset.side === 'before');
};
// Reader preferences. localStorage throws when the browser blocks it: then nothing is kept.
const saved = (key) => {
  try { return localStorage.getItem(key); } catch { return null; }
};
// Stores `value`, or removes the key when it is null.
const save = (key, value) => {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {}
};
const previewRev = (before) => cfg.base && before ? cfg.base : cfg.head || sha;
// The header's reader controls (palette and light/dark): one row under the title facts.
const pageControls = () => {
  let controls = out.querySelector('.page-controls');
  if (!controls) {
    controls = el('div', 'page-controls');
    (out.querySelector('header') || out).append(controls);
  }
  return controls;
};
