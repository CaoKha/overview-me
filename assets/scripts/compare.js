// "### Before …" and "### After …": a panel each, with what follows up to the next heading. A walk
// with a `side` input shows one of them at a time.
for (const h of out.querySelectorAll('h3')) {
  const m = h.textContent.match(/^(before|after)\b/i);
  if (!m) continue;
  const kind = m[1].toLowerCase();
  const nodes = [h];
  for (let n = h.nextElementSibling; n && !/^H[1-3]$/.test(n.tagName); n = n.nextElementSibling) nodes.push(n);
  const panel = el('div', `panel ${kind}`);
  h.before(panel);
  panel.append(...nodes);
  h.innerHTML = h.innerHTML.replace(/^(before|after)\b\s*[:—-]?\s*/i, '');
  h.prepend(el('span', `chip ${kind === 'before' ? 'bad' : 'ok'}`, kind));
}
