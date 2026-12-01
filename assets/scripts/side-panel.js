// One movable code panel per side.
const closePanel = { before: null, after: null };
const sidePanels = Object.fromEntries(['before', 'after'].map((side) => {
  const panel = el('div', `detail ${side}`);
  panel.hidden = true;
  panel.setAttribute('role', 'region');
  document.body.append(panel);
  panel.append(...panelResize(panel));
  const front = () => {
    for (const p of Object.values(sidePanels)) p.style.zIndex = p === panel ? '10' : '9';
  };
  panel.addEventListener('pointerdown', front);
  panel.addEventListener('focusin', front);
  return [side, panel];
}));
const panelHasFocus = (side) => sidePanels[side].contains(document.activeElement);
document.addEventListener('keydown', (ev) => {
  if (ev.key !== 'Escape') return;
  // A focused file name's tooltip goes first: Esc hides it, keeping the panel open and focus in it.
  const tip = document.activeElement?.closest('.detail .tip');
  if (tip) return tip.closest('.detail').querySelector('.close').focus();
  const side = Object.keys(sidePanels).find(panelHasFocus);
  if (side) closePanel[side]?.();
  else { closePanel.before?.(); closePanel.after?.(); }
});
// A phone has room for one sheet: shrinking the window closes the panel behind.
addEventListener('resize', () => {
  if (innerWidth > 640 || !closePanel.before || !closePanel.after) return;
  closePanel[sidePanels.before.style.zIndex === '10' ? 'after' : 'before']();
});
// A path shown as its file name. The full path is its native `title` on hover, and a tooltip on
// keyboard focus or on tap, where a `title` never shows.
function fileName(path) {
  const code = el('code', 'tip', path.replace(/^.*\/(?=.)/, ''));
  code.title = path;
  code.dataset.tip = path;
  code.tabIndex = 0;
  return code;
}
// Opens the side panel with `title` and its tools in the head (copy when there is a path, the
// folder tree toggle labelled `tree` when the tree can show more, wrap when it can show code, open
// when there is a link, close) and `body` below. `onClose` runs while the panel is still open. Returns the close
// button.
function showPanel({ before = false, label, title, path, href, tree, wrap, live, body, onClose }) {
  const side = before ? 'before' : 'after';
  closePanel[side]?.();
  const other = before ? 'after' : 'before';
  if (innerWidth <= 640) closePanel[other]?.();
  const panel = sidePanels[side];
  // Only a page that compares Before and After names the side.
  const sideName = (before || document.querySelector('.panel.before')) && (before ? 'Before' : 'After');
  panel.setAttribute('aria-label', sideName ? `${sideName}: ${label}` : label);
  panel.setAttribute('aria-live', live ? 'polite' : 'off');
  const head = el('div', 'detail-head');
  if (sideName) head.append(el('span', 'tag', sideName));
  head.append(...title);
  const tools = el('div', 'tools');
  if (path) {
    const b = iconButton(COPY, 'Copy path');
    b.addEventListener('click', () => copy(path, b, CHECK));
    tools.append(b);
  }
  const prefToggle = (icon, label, buttonClass, prefClass, key, onToggle) => {
    const b = iconButton(icon, label);
    b.classList.add(buttonClass);
    b.setAttribute('aria-pressed', String(document.documentElement.classList.contains(prefClass)));
    b.addEventListener('click', () => {
      const on = document.documentElement.classList.toggle(prefClass);
      document.querySelectorAll(`.detail .${buttonClass}`).forEach((b) => b.setAttribute('aria-pressed', String(on)));
      save(key, on ? '1' : '0');
      onToggle?.();
    });
    return b;
  };
  if (tree) tools.append(prefToggle(TREE, tree, 'tree-toggle', 'tree-all', treeAllKey));
  if (wrap) tools.append(prefToggle(WRAP, 'Wrap long lines', 'wrap-toggle', 'code-wrap', codeWrapKey, () => {
    document.querySelectorAll('.detail pre.code').forEach((pre) => scrollCode(pre));
  }));
  if (href) tools.append(openLink(href));
  if (tools.children.length) head.append(tools);
  const close = iconButton(CLOSE, 'Close (Esc)');
  close.classList.add('close');
  close.addEventListener('click', () => closePanel[side]?.());
  head.append(close);
  panel.append(head, ...body);
  panel.hidden = false;
  panel.style.zIndex = '10';
  sidePanels[other].style.zIndex = '9';
  closePanel[side] = () => {
    closePanel[side] = null;
    onClose();
    panel.hidden = true;
    head.remove();
    for (const part of body) part.remove();
  };
  return close;
}
