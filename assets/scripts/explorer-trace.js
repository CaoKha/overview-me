// Puts the walk above the flow it goes through and shows its steps there: the last flow above the
// block, or with a `side` input the last Before and After flows, one at a time. `overview-me page`
// allows one walk and checks its steps against the same flow.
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
    for (const f of walked) {
      f.trace(explorer, !sided || f.side === choice.side ? boxes : []);
      // On a narrow screen the diagram scrolls sideways: bring the current box in.
      const box = f.el.querySelector('.box.now')?.getBoundingClientRect();
      if (!box) continue;
      const scroll = f.el.querySelector('.arch-scroll');
      const frame = scroll.getBoundingClientRect();
      scroll.scrollLeft += box.left + box.width / 2 - frame.left - frame.width / 2;
    }
  };
  // The arrow keys turn the walk, unless the focus is somewhere that has its own use for them.
  addEventListener('keydown', (ev) => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[ev.key];
    if (!by || ev.altKey || ev.ctrlKey || ev.metaKey || ev.shiftKey) return;
    const focus = document.activeElement;
    if (focus === document.body || [root, ...walked.map((f) => f.el)].some((e) => e.contains(focus))) explorer.go(by);
  });
  explorer.show();
}

// Turns the walk to one side, so a box there can be scrolled to.
function showSide(before) {
  const side = before ? 'before' : 'after';
  for (const explorer of explorers) {
    if (explorer.sided && explorer.choice.side !== side) explorer.choose('side', side);
  }
}
