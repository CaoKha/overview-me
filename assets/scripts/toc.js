// Section bar: a link per section below the opening sentence and example; the last section whose top
// has passed the bar is current. A link to a closed section opens it.
const allSections = [...out.querySelectorAll('section')];
const sections = allSections.filter((sec) => !['in one sentence', 'example'].includes(sec.dataset.name));
if (sections.length > 1) {
  const toc = el('nav', 'toc');
  toc.setAttribute('aria-label', 'Sections');
  const track = el('div', 'toc-track');
  const links = sections.map((sec) => {
    sec.id = sec.dataset.name.replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
    const a = el('a', null, sec.querySelector('h2').textContent.trim());
    a.href = `#${sec.id}`;
    const details = sec.querySelector(':scope > details');
    if (details) a.addEventListener('click', () => { details.open = true; });
    track.append(a);
    return a;
  });
  toc.append(el('p', 'toc-title', 'On this page'), track);
  // After the header: the bar, then the sections. On a wide screen the bar becomes the left rail.
  const content = el('div', 'content');
  content.append(...allSections);
  out.append(toc, content);
  let current = -1;
  const rail = matchMedia('(min-width: 1200px)');
  const spy = () => {
    const line = rail.matches ? 120 : toc.getBoundingClientRect().bottom + 24;
    let i = 0;
    sections.forEach((sec, k) => { if (sec.getBoundingClientRect().top <= line) i = k; });
    if (innerHeight + scrollY >= document.documentElement.scrollHeight - 2) i = sections.length - 1;
    if (i === current) return;
    links[current]?.removeAttribute('aria-current');
    links[i].setAttribute('aria-current', 'true');
    current = i;
    if (!rail.matches) track.scrollTo({ left: links[i].offsetLeft - (track.clientWidth - links[i].offsetWidth) / 2 });
  };
  let queued = false;
  addEventListener('scroll', () => { if (!queued) { queued = true; requestAnimationFrame(() => { queued = false; spy(); }); } }, { passive: true });
  addEventListener('resize', spy);
  spy();
}
