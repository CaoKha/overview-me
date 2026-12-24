// One section per `##`, named by its heading for section-specific styles. Sections after the walk are
// for looking things up: they start closed, so the page opens short.
const walk = explorers[0]?.root;
for (const h2 of out.querySelectorAll('h2')) {
  const sec = el('section');
  sec.dataset.name = h2.textContent.trim().toLowerCase();
  const nodes = [];
  for (let n = h2.nextElementSibling; n && n.tagName !== 'H2'; n = n.nextElementSibling) nodes.push(n);
  h2.before(sec);
  if (walk && walk.compareDocumentPosition(sec) & Node.DOCUMENT_POSITION_FOLLOWING) {
    const details = el('details');
    const summary = el('summary');
    const body = el('div', 'details-body');
    summary.append(h2);
    body.append(...nodes);
    details.append(summary, body);
    sec.append(details);
  } else {
    sec.append(h2, ...nodes);
  }
}
