# Design system

The overview page (`overview-me page`) takes every color from the tokens in
`assets/styles/tokens.css`. A palette swaps those tokens, so the whole page,
code highlighting and mermaid diagrams included, follows it.

## Rules

- No raw colors outside `assets/styles/tokens.css` and `assets/themes/`. Use `var(--token)`.
- Each color token is `light-dark(<light>, <dark>)`. `data-mode="light"` or `data-mode="dark"`
  on `<html>` picks the mode.
- Text meets WCAG AA (at least 4.5:1): `--fg`, `--accent`, `--muted` and `--link` on `--bg`,
  `--card` and `--popover`; `--fg` on `--secondary`; `--ok`, `--warn`, `--bad` and `--id` on
  `--card` and their own `-bg`; `--on-hl` on `--hl`; and `--hl` on `--card` and `--bg`.
  `builtin_palettes_meet_text_contrast` in `src/page.rs` checks Plain and every built-in palette.
- Light mode is soft, not white. The page is a mid tone and each layer above it is a little lighter:
  `--bg`, then `--card`, then `--popover`. `builtin_palettes_have_soft_light_surfaces` in `src/page.rs`
  caps their luminance at 0.75, 0.82 and 0.87 (white is 1). The three share one tint. Accents and text are
  low in saturation, so a filled button or a link never glares.

## Page layout

A page opens short, for a reader who does not know the code. From top to bottom:

1. **Opening sentence**: the largest text after the title. Its heading and the example's are only
   for screen readers.
2. **Picture**: the sentence as a row of 3 to 5 icons with an arrow between each, a column on a
   phone. Each icon sits in a circle tinted with `--hl`, or with `--ok` or `--bad` where the story
   goes right or wrong. The icons are Lucide's, by plain names, in `assets/icons.json`.
3. **Example**: two or three cards in a row, stacked on a phone. A Before card has a `--bad` border,
   an After card an `--ok` one.
4. **Walk**: a `--popover` card that sticks to the top while its diagram scrolls. It shows one step
   at a time. In the diagram the current box is filled with `--hl`, the boxes and arrows walked so
   far have an `--hl` line, and the rest is dimmed. Before and After share the place: only the
   chosen one shows.
5. **Look up**: every section after the walk is a `details` card that starts closed. A link to it
   from the section bar opens it.

A box says what it does in `--font-sans`, with its symbol in small `--font-mono` below.
`src/limits.rs` holds how much each part may say; `references/page-layout.md` tells the agent.

## Color tokens

| Token | Use |
|---|---|
| `--bg` | Page background |
| `--card` | Cards, tables, panels, code |
| `--popover` | Detail panel (with a shadow in light mode), inline code |
| `--border` | Borders and dividers |
| `--fg` | Body text |
| `--accent` | Secondary text, icons; attributes in code |
| `--muted` | Hints, comments, line numbers |
| `--edge` | Arrows in the flow diagram and the picture, resize handles |
| `--hl` | Highlight: focus rings, active controls, highlighted edges, the current step of the walk, the picture's icons |
| `--on-hl` | Text and icons on `--hl` |
| `--ok`, `--ok-bg` | Added, passing, a good end in the picture; strings in code |
| `--warn`, `--warn-bg` | Warnings, located flow boxes; functions and titles in code |
| `--bad`, `--bad-bg` | Removed, failing, a bad turn in the picture |
| `--id`, `--id-bg` | Node ids; numbers, constants and types in code |
| `--link` | Links; keywords in code, keys in data files |
| `--secondary` | Button fill, hovered and current tree rows |

## Theme

Light and dark are one token pair per color (`light-dark()`), so every palette and `--theme`
file has a light and a dark rendering.

- A pre-paint script in `assets/overview.html` picks the mode before first paint so the page
  never flashes the wrong one: `?theme=light|dark` in the URL wins, then the saved choice
  (`localStorage` `overview-me:theme`), then the host's `data-theme` on `<html>`, else the system
  preference. It sets `data-mode` on `<html>`, and `data-mode-picked` for the first two.
- `data-theme` belongs to the host: the page only reads it. The claude.ai artifact viewer sets it, with
  an inline `color-scheme`, after the page has loaded.
- The light/dark button in the page header flips the mode and saves the reader's choice. Until
  there is a saved choice (or a URL override), the page follows the host's `data-theme`, else live OS
  theme changes.
- Changing the mode dispatches `themechange` so mermaid diagrams redraw with the new resolved
  colors.

## Palettes

A palette is one rule that overrides any of the color tokens:

```css
:root[data-palette="ocean"] {
  --bg: light-dark(#F2F7FA, #0B1620);
  --card: light-dark(#FFFFFF, #10202D);
  --hl: light-dark(#0A6FA8, #5FC3F0);
}
```

Tokens it leaves out keep their value from `tokens.css`.

- Built-in palettes live in `assets/themes/` and are listed in `STYLE` in `src/page.rs`.
  Each pairs a light variant with a dark one, tuned from the official palette to meet the contrast
  and light mode rules above:

  | Palette | Light | Dark |
  |---|---|---|
  | `catppuccin` | Latte | Mocha |
  | `catppuccin-macchiato` | Latte | Macchiato |
  | `catppuccin-frappe` | Latte | Frappé |
  | `dracula` | Alucard | Dracula |
  | `gruvbox` | Gruvbox light | Gruvbox dark |
  | `nord` | Nord light | Nord dark |
  | `one-dark` | One Light | One Dark |
  | `rose-pine` | Dawn | Main |
  | `rose-pine-moon` | Dawn | Moon |
  | `solarized` | Solarized light | Solarized dark |
  | `tokyo-night` | Tokyo Night Day | Night |
- Add your own with `overview-me page <file.md> --theme ocean.css` (repeatable).
  The file is inlined into the page. A file holding `</style` is refused.
- A page opens in `catppuccin-macchiato` until the reader picks another palette. The pre-paint
  script applies the saved choice (`localStorage` `overview-me:palette`) before first paint.
- The palette menu button in the page header shows a swatch and the palette name. Its menu lists
  Plain (`tokens.css` alone) plus every `data-palette` name in the page's styles in CSS order,
  each with a swatch preview built from that rule's tokens, with dashes shown as spaces
  (`rose-pine-moon` reads Rose Pine Moon) and a check on the current choice. It supports keyboard
  navigation (arrows, Home/End, Escape, Tab) and saves the reader's choice in `overview-me:palette`.
  A saved name that is no longer on the page falls back to Plain.
