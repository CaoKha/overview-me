// Lists: numbered lists are steps, except Read order.
for (const list of out.querySelectorAll('section ol')) {
  if (list.parentElement.closest('li')) continue;
  list.classList.add(list.closest('section').dataset.name === 'read order' ? 'read' : 'steps');
}
for (const li of out.querySelectorAll('ol.steps > li, ol.read > li')) {
  const d = el('div');
  d.append(...li.childNodes);
  li.append(d);
}

