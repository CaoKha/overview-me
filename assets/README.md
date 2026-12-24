# Page assets

`overview-me page` builds one self-contained HTML page from these files. `src/page.rs` compiles them into the binary.

- `overview.html`: the page shell, with `{{PLACEHOLDER}}` slots that `src/page.rs` fills and the pre-paint script that applies the saved light/dark choice and palette.
- `themes/`: built-in color palettes, joined right after `styles/tokens.css`. See `DESIGN.md`.
- `styles/`: the stylesheet, one file per part of the page. They are joined into one `<style>` in the order `STYLES` in `src/page.rs` lists.
- `icons.json`: the icons a `picture` block can use, as name to SVG shapes, in name order. `src/page.rs` puts them in the script as `ICONS`, with `icons.LICENSE`. List a new one in `references/page-layout.md` too; a test checks this.
- `scripts/`: the page script, one file per feature. They are joined into one `<script type="module">` in the order `SCRIPTS` in `src/page.rs` lists.

## Rules

- Script files share one scope. Do not use `import` or `export`. A file can use what an earlier file declares.
- Code that runs at load must come after the `const` and `let` values it reads. Functions can be anywhere.
- CSS order matters when two rules have the same specificity. A later file wins.
- Put a part's phone rules (`@media (max-width: 640px)`) in that part's file.
- To add a file, add it to `STYLES` or `SCRIPTS` in `src/page.rs`.
