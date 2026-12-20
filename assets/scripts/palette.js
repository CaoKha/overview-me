// Reader preference for the color palette: every `:root[data-palette="<name>"]` rule on the page
// (assets/themes/ and `overview-me page --theme`) is a choice; Plain is tokens.css alone.
// The header menu button shows a swatch and the palette name, and the menu lists Plain plus every
// palette in CSS order. It saves the reader's pick in localStorage (overview-me:palette); a reader
// who never chose gets Catppuccin Macchiato. The pre-paint script in overview.html applies the
// saved palette before first paint.
const paletteKey = 'overview-me:palette';
const defaultPalette = 'catppuccin-macchiato';
const baseTokens = {};
const palettes = new Map();

// Copy a rule's custom properties, so each menu swatch previews the palette it names.
const addTokenProps = (target, style) => {
  for (let i = 0; i < style.length; i++) {
    const prop = style.item(i);
    if (prop.startsWith('--')) target[prop] = style.getPropertyValue(prop).trim();
  }
};
const scanPaletteRules = (rules) => {
  for (const rule of rules) {
    const selector = rule.selectorText || '';
    if (selector.trim() === ':root' || selector.trim() === 'html') addTokenProps(baseTokens, rule.style);
    for (const m of selector.matchAll(/data-palette="([^"]+)"/g)) {
      const props = palettes.get(m[1]) || {};
      addTokenProps(props, rule.style);
      palettes.set(m[1], props);
    }
    if (rule.cssRules) scanPaletteRules(rule.cssRules); // inside @media, @supports, @layer
  }
};
for (const sheet of document.styleSheets) {
  try { scanPaletteRules(sheet.cssRules); } catch {} // cross-origin sheets (Google Fonts) throw
}

const paletteLabel = (name) => (
  name ? name.replace(/(^|-)(.)/g, (_, dash, c) => (dash && ' ') + c.toUpperCase()) : 'Plain'
);

// A partial custom palette inherits tokens.css values it leaves out.
const renderPaletteSwatch = (swatch, name) => {
  swatch.removeAttribute('style');
  const tokens = Object.assign({}, baseTokens, palettes.get(name));
  for (const [prop, value] of Object.entries(tokens)) swatch.style.setProperty(prop, value);
};

// Apply the saved palette, or the default when the reader never chose. An unknown saved name
// falls back to Plain.
let currentPalette = saved(paletteKey);
if (currentPalette === null) currentPalette = defaultPalette;
if (currentPalette && !palettes.has(currentPalette)) currentPalette = '';
if (currentPalette) document.documentElement.dataset.palette = currentPalette;
else delete document.documentElement.dataset.palette;

if (palettes.size) {
  const controls = pageControls();
  const trigger = el('button', 'btn palette-trigger');
  trigger.type = 'button';
  trigger.title = 'Choose color palette';
  trigger.setAttribute('aria-haspopup', 'menu');
  trigger.setAttribute('aria-expanded', 'false');
  trigger.setAttribute('aria-controls', 'palette-menu');
  const triggerSwatch = el('span', 'palette-swatch');
  triggerSwatch.setAttribute('aria-hidden', 'true');
  const triggerLabel = el('span', 'palette-trigger-label');
  const chevron = el('span', 'palette-chevron');
  chevron.setAttribute('aria-hidden', 'true');
  chevron.innerHTML = CHEVRON;
  trigger.append(triggerSwatch, triggerLabel, chevron);

  const menu = el('div', 'palette-menu');
  menu.id = 'palette-menu';
  menu.hidden = true;
  menu.setAttribute('role', 'menu');
  menu.setAttribute('aria-label', 'Color palette');

  const options = new Map();
  for (const name of ['', ...palettes.keys()]) {
    const option = el('button', 'palette-option');
    option.type = 'button';
    option.dataset.paletteOption = name;
    option.setAttribute('role', 'menuitemradio');
    option.setAttribute('aria-checked', 'false');
    option.tabIndex = -1;
    const swatch = el('span', 'palette-swatch');
    swatch.setAttribute('aria-hidden', 'true');
    renderPaletteSwatch(swatch, name);
    const label = el('span', 'palette-option-label', paletteLabel(name));
    const check = el('span', 'palette-check');
    check.setAttribute('aria-hidden', 'true');
    check.innerHTML = CHECK;
    option.append(swatch, label, check);
    menu.append(option);
    options.set(name, option);
  }

  const setPalette = (name) => {
    currentPalette = name && palettes.has(name) ? name : '';
    if (currentPalette) document.documentElement.dataset.palette = currentPalette;
    else delete document.documentElement.dataset.palette;
    renderPaletteSwatch(triggerSwatch, currentPalette);
    const label = paletteLabel(currentPalette);
    triggerLabel.textContent = label;
    trigger.setAttribute('aria-label', `Color palette: ${label}`);
    for (const [other, option] of options) option.setAttribute('aria-checked', String(other === currentPalette));
  };

  const openMenu = (focusLast) => {
    menu.hidden = false;
    trigger.setAttribute('aria-expanded', 'true');
    const list = [...options.values()];
    const selected = list.find((option) => option.getAttribute('aria-checked') === 'true');
    const target = focusLast ? list[list.length - 1] : (selected || list[0]);
    target?.focus();
  };
  const closeMenu = (focusTrigger) => {
    if (menu.hidden) return;
    menu.hidden = true;
    trigger.setAttribute('aria-expanded', 'false');
    if (focusTrigger) trigger.focus();
  };

  setPalette(currentPalette);
  controls.append(trigger, menu);

  trigger.addEventListener('click', (ev) => {
    ev.stopPropagation();
    if (menu.hidden) openMenu(false);
    else closeMenu(false);
  });
  trigger.addEventListener('keydown', (ev) => {
    if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      ev.preventDefault();
      if (menu.hidden) openMenu(ev.key === 'ArrowUp');
    }
  });
  document.addEventListener('click', (ev) => {
    if (!menu.hidden && !menu.contains(ev.target) && !trigger.contains(ev.target)) closeMenu(false);
  });
  menu.addEventListener('click', (ev) => {
    const option = ev.target.closest('[data-palette-option]');
    if (!option || !menu.contains(option)) return;
    const name = option.dataset.paletteOption;
    setPalette(name);
    save(paletteKey, name);
    document.dispatchEvent(new Event('palettechange'));
    closeMenu(true);
  });
  menu.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape') { ev.preventDefault(); closeMenu(true); return; }
    if (ev.key === 'Tab') { closeMenu(false); return; }
    if (ev.ctrlKey || ev.altKey || ev.metaKey || ev.shiftKey) return;
    const list = [...options.values()];
    const active = list.indexOf(document.activeElement);
    switch (ev.key) {
      case 'ArrowDown':
        ev.preventDefault();
        list[(active + 1 + list.length) % list.length]?.focus();
        break;
      case 'ArrowUp':
        ev.preventDefault();
        list[(active - 1 + list.length) % list.length]?.focus();
        break;
      case 'Home':
        ev.preventDefault();
        list[0]?.focus();
        break;
      case 'End':
        ev.preventDefault();
        list[list.length - 1]?.focus();
        break;
    }
  });
}
