// ```explorer blocks: one row of options per input; the path that matches the chosen options is
// listed as steps. Built before node ids and `path:line` spans are processed, so its steps get
// chips and previews like the rest of the page. explorer-trace.js draws the path's chart beside the
// steps and highlights the path in its flow.
const explorers = [];
for (const code of out.querySelectorAll('pre > code.language-explorer')) {
  const pre = code.parentElement;
  try {
    const explorer = buildExplorer(JSON.parse(code.textContent), explorers.length);
    pre.replaceWith(explorer.root);
    explorers.push(explorer);
  } catch (err) {
    pre.replaceWith(el('p', 'flow-error', `Path explorer not drawn: ${err.message}`));
  }
}

function buildExplorer(spec, index) {
  if (!Array.isArray(spec?.inputs) || !Array.isArray(spec.paths)) throw new Error('needs "inputs" and "paths"');
  const root = el('div', 'explorer');
  const choice = {};
  const buttons = [];
  spec.inputs.forEach((input, i) => {
    const group = el('div', 'explorer-input');
    group.setAttribute('role', 'group');
    const legend = el('span', 'explorer-legend', input.label || input.name);
    legend.id = `explorer-${index}-input-${i}`;
    group.setAttribute('aria-labelledby', legend.id);
    const options = el('div', 'explorer-options');
    for (const [key, label] of Object.entries(input.options)) {
      const b = el('button', 'btn', label);
      b.type = 'button';
      b.addEventListener('click', () => { choice[input.name] = key; explorer.show(); });
      buttons.push({ b, input: input.name, key });
      options.append(b);
    }
    choice[input.name] = Object.keys(input.options)[0];
    group.append(legend, options);
    root.append(group);
  });
  const outcome = el('p', 'explorer-outcome');
  outcome.setAttribute('aria-live', 'polite');
  const walk = el('div', 'explorer-walk');
  const body = el('div', 'explorer-body');
  walk.append(body);
  root.append(outcome, walk);
  const views = spec.paths.map((path) => {
    if (path.unreachable) return el('p', 'explorer-unreachable', path.unreachable);
    const list = el('ol', 'steps explorer-steps');
    for (const step of path.steps) {
      const li = el('li', step.stop ? 'stop' : null);
      li.append(`${step.text}${step.n ? ` (${step.n})` : ''} `, el('code', null, step.at));
      if (step.stop) li.append(el('span', 'sr-only', '(the path stops here)'));
      list.append(li);
    }
    return list;
  });
  views.forEach((view, i) => {
    view.hidden = true;
    // Steps on the Before side link and preview at the base commit.
    const side = spec.paths[i].when?.side;
    if (side === 'before' || side === 'after') view.dataset.side = side;
    body.append(view);
  });
  const explorer = {
    root,
    walk,
    spec,
    choice,
    onShow: null,
    show() {
      for (const { b, input, key } of buttons) b.setAttribute('aria-pressed', String(choice[input] === key));
      const i = spec.paths.findIndex((p) => Object.entries(p.when || {}).every(([k, v]) => choice[k] === v));
      views.forEach((view, j) => { view.hidden = j !== i; });
      const path = spec.paths[i];
      outcome.textContent = !path ? 'No path for these options.' : path.unreachable ? 'Not reachable.' : path.outcome || '';
      explorer.onShow?.(path, views[i]);
    },
  };
  return explorer;
}
