// Puts each walk above the flow it goes through and shows its steps there: the last flow above the
// block, or with a `side` input the last Before and After flows, one at a time
// (`overview-me page` checks the steps against the same flow).
for (const explorer of explorers) {
  const { root, sided, choice } = explorer;
  const above = flows.filter((f) => f.el.compareDocumentPosition(root) & Node.DOCUMENT_POSITION_FOLLOWING);
  const walked = sided
    ? ['before', 'after'].map((side) => above.filter((f) => f.side === side).at(-1)).filter(Boolean)
    : above.slice(-1);
  const section = root.closest('section') || out;
  // A Before panel can hold a line of text and no flow, when the flow is new.
  const panels = sided ? [...section.querySelectorAll('.panel')] : [];
  const first = panels[0] || walked.map((f) => f.el).find((flow) => section.contains(flow));
  first?.before(root);
  explorer.onShow = (boxes) => {
    for (const panel of panels) panel.hidden = !panel.classList.contains(choice.side);
    for (const f of walked) f.trace(explorer, !sided || f.side === choice.side ? boxes : []);
  };
  explorer.show();
}

// Turns the walks to one side, so a box there can be scrolled to.
function showSide(before) {
  const side = before ? 'before' : 'after';
  for (const explorer of explorers) {
    if (explorer.sided && explorer.choice.side !== side) explorer.choose('side', side);
  }
}

// The arrow keys turn the walk that has focus, or the first one when nothing has.
addEventListener('keydown', (ev) => {
  const by = { ArrowLeft: -1, ArrowRight: 1 }[ev.key];
  if (!by || ev.altKey || ev.ctrlKey || ev.metaKey || ev.shiftKey) return;
  const explorer = document.activeElement === document.body
    ? explorers[0]
    : explorers.find((e) => e.root.contains(document.activeElement));
  explorer?.go(by);
});
