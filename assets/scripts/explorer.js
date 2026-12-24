// ```explorer blocks, the walk: one row of options per input, and the path that matches the chosen
// options, read one step at a time. Built before node ids and `path:line` spans are processed, so
// its steps get chips and previews like the rest of the page. explorer-trace.js shows the steps in
// the flow.
const explorers = [];
for (const code of out.querySelectorAll('pre > code.language-explorer')) {
  const pre = code.parentElement;
  try {
    const explorer = buildExplorer(JSON.parse(code.textContent), explorers.length);
    pre.replaceWith(explorer.root);
    explorers.push(explorer);
  } catch (err) {
    pre.replaceWith(el('p', 'flow-error', `Walk not drawn: ${err.message}`));
  }
}

function buildExplorer({ inputs = [], paths }, index) {
  if (!Array.isArray(inputs) || !Array.isArray(paths)) throw new Error('needs "paths"');
  const root = el('div', 'explorer');
  const choice = {};
  let at = 0;
  const buttons = [];
  inputs.forEach((input, i) => {
    const group = el('div', 'explorer-input');
    group.setAttribute('role', 'group');
    const legend = el('span', 'explorer-legend', input.label || input.name);
    legend.id = `explorer-${index}-input-${i}`;
    group.setAttribute('aria-labelledby', legend.id);
    const options = el('div', 'explorer-options');
    for (const [key, label] of Object.entries(input.options)) {
      const b = el('button', 'btn', label);
      b.type = 'button';
      b.addEventListener('click', () => explorer.choose(input.name, key));
      buttons.push({ b, input: input.name, key });
      options.append(b);
    }
    choice[input.name] = Object.keys(input.options)[0];
    group.append(legend, options);
    root.append(group);
  });
  // The step on show and, at the end of the path, its outcome.
  const reading = el('div', 'explorer-reading');
  reading.setAttribute('aria-live', 'polite');
  const views = paths.map((path) => {
    const view = path.unreachable ? el('p', null, path.unreachable) : el('ol', 'steps explorer-steps');
    (path.steps || []).forEach((step, i) => {
      const li = el('li', step.stop ? 'stop' : null);
      li.dataset.step = i + 1;
      li.append(`${step.text}${step.n ? ` (${step.n})` : ''} `, el('code', null, step.at));
      if (step.stop) li.append(el('span', 'sr-only', '(the path stops here)'));
      view.append(li);
    });
    // Steps on the Before side link and preview at the base commit.
    if (path.when?.side) view.dataset.side = path.when.side;
    return view;
  });
  const outcome = el('p', 'explorer-outcome');
  reading.append(...views, outcome);
  const dots = el('div', 'explorer-dots');
  dots.setAttribute('aria-hidden', 'true');
  const stepButton = (text, by) => {
    const b = el('button', 'btn', text);
    b.type = 'button';
    b.addEventListener('click', () => explorer.go(by));
    return b;
  };
  const back = stepButton('Back', -1);
  const next = stepButton('Next', 1);
  next.classList.add('next');
  const nav = el('div', 'explorer-nav');
  nav.append(dots, back, next);
  root.append(reading, nav);
  const current = () => paths.findIndex((p) => Object.entries(p.when || {}).every(([k, v]) => choice[k] === v));
  const explorer = {
    root,
    sided: inputs.some((i) => i.name === 'side'),
    choice,
    // Called with the boxes walked so far, the current one last.
    onShow: null,
    choose(input, key) {
      choice[input] = key;
      at = 0;
      explorer.show();
    },
    go(by) {
      const last = (paths[current()]?.steps?.length || 1) - 1;
      at = Math.min(Math.max(at + by, 0), last);
      explorer.show();
    },
    show() {
      for (const { b, input, key } of buttons) b.setAttribute('aria-pressed', String(choice[input] === key));
      const i = current();
      const path = paths[i];
      const steps = path?.steps || [];
      const last = at >= steps.length - 1;
      views.forEach((view, j) => { view.hidden = j !== i; });
      [...views[i]?.children || []].forEach((li, j) => { li.hidden = j !== at; });
      outcome.textContent = !path ? 'No path for these options.' : path.unreachable ? 'Not reachable.' : last ? path.outcome || '' : '';
      dots.replaceChildren(...steps.map((_, j) => el('i', j <= at ? 'done' : null)));
      nav.hidden = steps.length < 2;
      // Not `disabled`: that drops the keyboard focus at the first and last step.
      back.setAttribute('aria-disabled', String(at === 0));
      next.setAttribute('aria-disabled', String(last));
      explorer.onShow?.(steps.slice(0, at + 1).map((s) => s.box));
    },
  };
  return explorer;
}
