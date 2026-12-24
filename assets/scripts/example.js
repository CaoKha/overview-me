// ```example blocks: one real input and what comes out, as cards. Built before `path:line` spans
// are processed, so a card's source gets a preview like the rest of the page.
for (const code of out.querySelectorAll('pre > code.language-example')) {
  const pre = code.parentElement;
  try {
    const cards = el('div', 'example');
    cards.append(...JSON.parse(code.textContent).map(exampleCard));
    pre.replaceWith(cards);
  } catch (err) {
    pre.replaceWith(el('p', 'flow-error', `Example not drawn: ${err.message}`));
  }
}

function exampleCard(spec) {
  const card = el('div', `example-card ${spec.side || ''}`.trim());
  // A Before card links and previews at the base commit.
  if (spec.side) card.dataset.side = spec.side;
  const tag = el('p', 'example-tag', `${spec.tag} `);
  tag.append(el('code', null, spec.at));
  card.append(tag);
  if (spec.image) {
    const img = el('img');
    // A Before picture that the PR adds is only at the head.
    img.src = (spec.side === 'before' && images[`${cfg.base}:${spec.image}`]) || images[`${cfg.head}:${spec.image}`];
    img.alt = spec.alt;
    card.append(img);
  } else {
    const pre = el('pre');
    pre.append(el('code', null, spec.code));
    card.append(pre);
  }
  if (spec.text) card.append(el('p', null, spec.text));
  return card;
}
