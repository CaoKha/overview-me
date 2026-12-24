// ```picture blocks: the opening sentence as a row of icons with short captions. ICONS is
// assets/icons.json: name to SVG shapes.
for (const code of out.querySelectorAll('pre > code.language-picture')) {
  const pre = code.parentElement;
  try {
    const row = el('ul', 'picture');
    row.append(...JSON.parse(code.textContent).map(({ icon, text, tone }) => {
      const scene = el('li', tone);
      const art = el('span', 'picture-art');
      art.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[icon]}</svg>`;
      scene.append(art, el('p', null, text));
      return scene;
    }));
    pre.replaceWith(row);
  } catch (err) {
    pre.replaceWith(el('p', 'flow-error', `Picture not drawn: ${err.message}`));
  }
}
