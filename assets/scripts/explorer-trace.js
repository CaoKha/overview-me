// Highlights an explorer's chosen path in its flow: the last flow above the explorer, or with a
// `side` input the last Before or After flow above it (`overview-me page` checks the steps against the same flow).
for (const explorer of explorers) {
  const above = flows.filter((f) => f.el.compareDocumentPosition(explorer.root) & Node.DOCUMENT_POSITION_FOLLOWING);
  const sided = explorer.spec.inputs.some((i) => i.name === 'side');
  explorer.onShow = (path) => {
    for (const f of above) f.trace(explorer, []);
    if (!path?.steps) return;
    const target = above.filter((f) => !sided || f.side === explorer.choice.side).at(-1);
    target?.trace(explorer, path.steps.map((s) => s.box));
  };
  explorer.show();
}
