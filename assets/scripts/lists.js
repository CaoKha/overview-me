// fv findings: a "Finding …" section is one card. Its leading **severity** becomes a chip that
// colors the card's edge, and its numbered steps read as a compact trace.
for (const sec of out.querySelectorAll('section')) {
  if (!sec.dataset.name.startsWith('finding ')) continue;
  const card = el('div', 'fv-finding');
  card.append(...[...sec.children].filter((c) => c.tagName !== 'H2'));
  sec.append(card);
  const lead = card.querySelector('p > strong:first-child');
  const kind = lead && lead.parentElement.firstChild === lead && SEVERITY_KIND[lead.textContent.trim().toLowerCase()];
  if (kind) {
    lead.replaceWith(el('span', `chip callout ${kind}`, lead.textContent.trim()));
    card.classList.add(kind);
  }
}
// Lists: numbered lists are steps, except Read order; Entry points, Watch out, Open questions and Gaps are cards.
const listKind = { 'entry points': 'cards', 'watch out': 'cards', 'open questions': 'cards', gaps: 'cards', findings: 'cards', violations: 'cards', 'read order': 'read', 'read first': 'read' };
for (const list of out.querySelectorAll('section ul, section ol')) {
  if (list.parentElement.closest('li')) continue;
  if (list.closest('.fv-finding')) {
    list.classList.add('trace');
    continue;
  }
  const kind = listKind[list.closest('section').dataset.name];
  if (list.tagName === 'OL') list.classList.add(kind === 'read' ? 'read' : 'steps');
  else if (kind === 'cards') list.classList.add('cards');
}
for (const li of out.querySelectorAll('ol.steps > li, ol.read > li')) {
  const d = el('div');
  d.append(...li.childNodes);
  li.append(d);
}

// Watch out: a callout's leading **Tag** becomes a chip, colored by how much it can hurt.
const calloutKind = { breaking: 'bad', security: 'bad', migration: 'warn', race: 'warn', perf: 'warn', subtle: 'note' };
for (const li of out.querySelectorAll('section[data-name="watch out"] ul.cards > li')) {
  const first = li.firstElementChild;
  if (!first || first.tagName !== 'STRONG' || li.firstChild !== first) continue;
  const kind = calloutKind[first.textContent.trim().toLowerCase()];
  if (!kind) continue;
  const chip = el('span', `chip callout ${kind}`, first.textContent.trim());
  first.replaceWith(chip);
}
// Findings and fv violations: a leading **Severity** becomes a chip; critical and high are red.
for (const li of out.querySelectorAll('section[data-name="findings"] ul.cards > li, section[data-name="violations"] ul.cards > li')) {
  const first = li.firstElementChild;
  if (!first || first.tagName !== 'STRONG' || li.firstChild !== first) continue;
  const kind = SEVERITY_KIND[first.textContent.trim().toLowerCase()];
  if (kind) first.replaceWith(el('span', `chip callout ${kind}`, first.textContent.trim()));
}
