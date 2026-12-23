// Light and dark. The page's mode is `data-mode` on the root, set before first paint by the script in
// overview.html: the reader's pick (URL `?theme=`, then the saved choice), else the host's data-theme,
// else the system preference. The header button picks the other mode and saves it in localStorage
// (overview-me:theme). Without a pick the page follows the host and live OS theme changes. A host can
// set data-theme at any time, so it is only read here. A change dispatches themechange for redraws that
// read resolved colors (mermaid).
const themeKey = 'overview-me:theme';
{
  const root = document.documentElement;
  const media = matchMedia('(prefers-color-scheme: light)');
  let picked = 'modePicked' in root.dataset ? root.dataset.mode : null;
  const resolve = () => {
    const host = root.dataset.theme;
    return picked || (host === 'light' || host === 'dark' ? host : media.matches ? 'light' : 'dark');
  };

  const controls = pageControls();
  const toggle = el('button', 'btn theme-toggle');
  toggle.type = 'button';
  const icon = el('span', 'theme-icon');
  icon.setAttribute('aria-hidden', 'true');
  const label = el('span', 'theme-label');
  toggle.append(icon, label);
  controls.append(toggle);

  const render = () => {
    const theme = root.dataset.mode;
    const next = theme === 'dark' ? 'light' : 'dark';
    icon.innerHTML = theme === 'dark' ? MOON : SUN;
    label.textContent = theme === 'dark' ? 'Dark' : 'Light';
    toggle.title = `Switch to ${next} theme`;
    toggle.setAttribute('aria-label', `Theme: ${theme}. Switch to ${next} theme`);
  };
  const update = () => {
    const mode = resolve();
    if (mode === root.dataset.mode) return;
    root.dataset.mode = mode;
    render();
    document.dispatchEvent(new Event('themechange'));
  };
  render();
  update();
  toggle.addEventListener('click', () => {
    picked = root.dataset.mode === 'light' ? 'dark' : 'light';
    save(themeKey, picked);
    update();
  });
  media.addEventListener?.('change', update);
  new MutationObserver(update).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
}
