// Reader preference for light and dark. The pre-paint script in overview.html resolves the
// initial theme before first paint: URL `?theme=`, then the saved choice, then the host's
// data-theme, else the system preference. The header button flips light and dark, saves the
// choice in localStorage (overview-me:theme), and the page dispatches themechange for redraws that
// read resolved colors (mermaid). Without a saved choice, URL override or host value, the page
// follows live OS theme changes.
const themeKey = 'overview-me:theme';
{
  const root = document.documentElement;
  const media = matchMedia('(prefers-color-scheme: light)');
  const systemTheme = () => (media.matches ? 'light' : 'dark');
  if (root.dataset.theme !== 'light' && root.dataset.theme !== 'dark') {
    root.dataset.theme = systemTheme();
    root.dataset.themeSource = 'system';
  } else if (!root.dataset.themeSource) {
    root.dataset.themeSource = 'system';
  }

  const controls = pageControls();
  const toggle = el('button', 'btn theme-toggle');
  toggle.type = 'button';
  const icon = el('span', 'theme-icon');
  icon.setAttribute('aria-hidden', 'true');
  const label = el('span', 'theme-label');
  toggle.append(icon, label);
  controls.append(toggle);

  const render = () => {
    const theme = root.dataset.theme === 'light' ? 'light' : 'dark';
    const next = theme === 'dark' ? 'light' : 'dark';
    icon.innerHTML = theme === 'dark' ? MOON : SUN;
    label.textContent = theme === 'dark' ? 'Dark' : 'Light';
    toggle.title = `Switch to ${next} theme`;
    toggle.setAttribute('aria-label', `Theme: ${theme}. Switch to ${next} theme`);
  };
  const apply = (theme) => {
    root.dataset.theme = theme;
    render();
    document.dispatchEvent(new Event('themechange'));
  };
  render();
  toggle.addEventListener('click', () => {
    const next = root.dataset.theme === 'light' ? 'dark' : 'light';
    root.dataset.themeSource = 'saved';
    apply(next);
    save(themeKey, next);
  });
  media.addEventListener?.('change', (ev) => {
    if (root.dataset.themeSource !== 'system') return;
    apply(ev.matches ? 'light' : 'dark');
  });
}
