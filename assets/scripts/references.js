// `path:line` code spans in the text: a forge link and a preview button. The span shows only
// `file:line`; the full path is in its tooltip, the link and the preview panel.
for (const code of out.querySelectorAll(':not(pre) > code')) {
  const ref = code.textContent;
  if (!/:\d+(-\d+)?$/.test(ref)) continue;
  const before = isBefore(code);
  const preview = codePreview(ref, previewRev(before));
  const href = forgeHref(ref, code);
  const name = ref.replace(/^.*\//, '');
  if (name !== ref) {
    code.textContent = name;
    code.title = ref;
  }
  let reference = code;
  if (href) {
    const a = el('a');
    a.href = href;
    a.target = '_blank';
    a.rel = 'noopener';
    code.replaceWith(a);
    a.append(code);
    reference = a;
  }
  if (preview) {
    const button = iconButton(EYE, 'Preview');
    button.className = 'peek';
    button.setAttribute('aria-label', `Preview ${ref}`);
    button.setAttribute('aria-expanded', 'false');
    button.addEventListener('click', () => showCode(ref, preview, href, button, before));
    reference.after(button);
  }
}
