// Highlights an explorer's chosen path in its flow: the last flow above the explorer, or with a
// `side` input the last Before or After flow above it (`overview-me page` checks the steps against the same flow).
// Then draws the path's chart beside its steps.
for (const explorer of explorers) {
  const above = flows.filter((f) => f.el.compareDocumentPosition(explorer.root) & Node.DOCUMENT_POSITION_FOLLOWING);
  const sided = explorer.spec.inputs.some((i) => i.name === 'side');
  let closeFiles = null;
  explorer.onShow = (path, view) => {
    // The chart is redrawn for the new path, so the files of a box in the old one close with it.
    closeFiles?.();
    closeFiles = null;
    for (const f of above) f.trace(explorer, []);
    explorer.walk.querySelector('.explorer-figure')?.remove();
    explorer.walk.classList.remove('charted');
    if (!path?.steps) return;
    const target = above.filter((f) => !sided || f.side === explorer.choice.side).at(-1);
    target?.trace(explorer, path.steps.map((s) => s.box));
    if (target) closeFiles = walkPath(explorer.walk, target, path.steps, [...view.children]);
  };
  explorer.show();
}

// Draws the path's own boxes and arrows from `flow` beside its steps, and moves through them one step at a time.
function walkPath(walk, flow, steps, items) {
  const keys = steps.map((s) => s.box);
  const spec = {
    nodes: flow.spec.nodes,
    tiers: flow.spec.tiers.map((tier) => tier
      .map((lane) => ({ name: lane.name, ids: lane.ids.filter((k) => keys.includes(k)) }))
      .filter((lane) => lane.ids.length)).filter((tier) => tier.length),
    edges: flow.spec.edges.filter((e) => keys.includes(e[0]) && keys.includes(e[1])),
  };
  const button = (text, label) => {
    const b = el('button', 'btn', text);
    b.type = 'button';
    b.setAttribute('aria-label', label);
    return b;
  };
  const prev = button('← Prev', 'Previous step');
  const next = button('Next →', 'Next step');
  const count = el('span');
  count.setAttribute('aria-live', 'polite');
  const nav = el('div', 'explorer-nav');
  nav.append(prev, next, count);
  const arch = el('div', 'arch');
  const chart = el('div', 'explorer-chart');
  chart.append(arch);
  const figure = el('div', 'explorer-figure');
  // Its files open at the commit of the diagram's side, like those of the steps.
  if (flow.side) figure.dataset.side = flow.side;
  figure.append(nav, chart);
  walk.prepend(figure);
  walk.classList.add('charted');

  let current = 0;
  // A box the path visits twice goes to its next visit, unless the current step is already in it.
  const { boxes, edges, mark, unpin } = drawFlow(arch, spec, flow.before, (k) => {
    if (keys[current] === k) return;
    const later = keys.indexOf(k, current + 1);
    go(later >= 0 ? later : keys.indexOf(k));
  });
  for (const [k, box] of Object.entries(boxes)) {
    const visits = keys.flatMap((key, i) => (key === k ? [i + 1] : []));
    box.append(el('span', 'box-steps', visits.join(' · ')));
    box.setAttribute('aria-label', `Step ${visits.join(' and ')}, ${box.getAttribute('aria-label')}`);
  }
  // An arrow that skips a row would run behind the boxes in between: move the row it enters to the right.
  const rowOf = (k) => spec.tiers.findIndex((tier) => tier.some((lane) => lane.ids.includes(k)));
  const rows = arch.querySelectorAll('.tier');
  for (const [from, to] of edges) {
    if (Math.abs(rowOf(from) - rowOf(to)) > 1) rows[rowOf(to)].classList.add('aside');
  }
  // The arrow taken to step i: from the step before, else back along the arrow to it (a return),
  // else from the latest earlier step that has an arrow to this box. None when the flow draws none.
  const arrowTo = (i) => {
    const hop = (from, to) => edges.findIndex((e) => e[0] === from && e[1] === to);
    if (i === 0) return [-1, false];
    const forward = hop(keys[i - 1], keys[i]);
    if (forward >= 0) return [forward, false];
    const back = hop(keys[i], keys[i - 1]);
    if (back >= 0) return [back, true];
    for (let j = i - 2; j >= 0; j -= 1) {
      const earlier = hop(keys[j], keys[i]);
      if (earlier >= 0) return [earlier, false];
    }
    return [-1, false];
  };
  function select(i) {
    current = i;
    mark(keys[i], ...arrowTo(i));
    items.forEach((li, j) => {
      li.classList.toggle('current', j === i);
      if (j === i) li.setAttribute('aria-current', 'step');
      else li.removeAttribute('aria-current');
    });
    count.textContent = `Step ${i + 1} of ${steps.length}`;
    prev.disabled = i === 0;
    next.disabled = i === steps.length - 1;
    const box = boxes[keys[i]].getBoundingClientRect();
    const frame = chart.getBoundingClientRect();
    chart.scrollTop += box.top + box.height / 2 - frame.top - frame.height / 2;
  }
  function go(i) {
    select(i);
    items[i].scrollIntoView({ block: 'nearest' });
  }
  prev.addEventListener('click', () => go(current - 1));
  next.addEventListener('click', () => go(current + 1));
  items.forEach((li, i) => {
    li.querySelector(':scope > .step-num')?.remove();
    const num = el('button', 'step-num', li.classList.contains('stop') ? '✕' : String(i + 1));
    num.type = 'button';
    num.setAttribute('aria-label', `Go to step ${i + 1}`);
    li.prepend(num);
    // Links and previews in a step keep their own click.
    li.onclick = (ev) => { if (ev.target === num || !ev.target.closest('a, button, pre')) select(i); };
  });
  select(0);
  return unpin;
}
