# Changelog

## [0.44.1](https://github.com/CaoKha/overview-me/compare/v0.44.0...v0.44.1) (2026-12-24)


### Bug Fixes

* **deps:** bump the cargo group with 2 updates ([#188](https://github.com/CaoKha/overview-me/issues/188)) ([b6e789b](https://github.com/CaoKha/overview-me/commit/b6e789b55272693b85cf470e8722f55300b2bb74))

## [0.44.0](https://github.com/CaoKha/overview-me/compare/v0.43.0...v0.44.0) (2026-12-24)


### ⚠ BREAKING CHANGES

* an overview saved in the old format needs a rewrite, which the skills do on their next run. Before and After no longer sit side by side, and the chart beside the steps is gone.

### Features

* overview pages a newcomer can follow ([#190](https://github.com/CaoKha/overview-me/issues/190)) ([f6d9c10](https://github.com/CaoKha/overview-me/commit/f6d9c10545265d774bbfb2663d6cbb8b3108d690))

## [0.43.0](https://github.com/CaoKha/overview-me/compare/v0.42.1...v0.43.0) (2026-12-23)


### Features

* soften light mode in every palette ([#185](https://github.com/CaoKha/overview-me/issues/185)) ([9366483](https://github.com/CaoKha/overview-me/commit/93664832ca88d0e5a8dc360fdc21dbda14d509f7))
* switch a file name to its full path with a click ([#183](https://github.com/CaoKha/overview-me/issues/183)) ([ceb6e64](https://github.com/CaoKha/overview-me/commit/ceb6e64321be4815aecfe4d590f36661cf1782fd))
* walk a path explorer's path on a chart beside its steps ([#182](https://github.com/CaoKha/overview-me/issues/182)) ([37272af](https://github.com/CaoKha/overview-me/commit/37272afd8e172d8eb2bfc622ae1da68b913ba8c5))


### Bug Fixes

* make the light/dark switch work inside the claude.ai viewer ([#184](https://github.com/CaoKha/overview-me/issues/184)) ([8def9f7](https://github.com/CaoKha/overview-me/commit/8def9f77ae1f43b88725f0d267038c0ee907206a))

## [0.42.1](https://github.com/CaoKha/overview-me/compare/v0.42.0...v0.42.1) (2026-12-22)


### Bug Fixes

* cite each stop's code line in Read order ([#179](https://github.com/CaoKha/overview-me/issues/179)) ([2d9a0eb](https://github.com/CaoKha/overview-me/commit/2d9a0eb128d46c3606630a5b28b7e822376cbbe9))

## [0.42.0](https://github.com/CaoKha/overview-me/compare/v0.41.0...v0.42.0) (2026-12-20)


### Features

* light/dark switch, swatch palette picker and contrast-checked palettes ([#176](https://github.com/CaoKha/overview-me/issues/176)) ([641cffa](https://github.com/CaoKha/overview-me/commit/641cffaa2fe24877cc7c0385dacf43004ac5fdbb))

## [0.41.0](https://github.com/CaoKha/overview-me/compare/v0.40.0...v0.41.0) (2026-12-17)


### ⚠ BREAKING CHANGES

* maps with criteria, callouts or touchedByTest fail to parse. Run the skill again to write a new map.

### Features

* node chips open the stop's git diff ([#172](https://github.com/CaoKha/overview-me/issues/172)) ([b6a9fcf](https://github.com/CaoKha/overview-me/commit/b6a9fcff1e98001e2bbfd3e849086817c581a070))
* overviews keep only the summary, the flows and the reading order ([#175](https://github.com/CaoKha/overview-me/issues/175)) ([7290229](https://github.com/CaoKha/overview-me/commit/729022972ca511183c7ebe09ff7907a04aa5c61c))

## [0.40.0](https://github.com/CaoKha/overview-me/compare/v0.39.0...v0.40.0) (2026-12-15)


### ⚠ BREAKING CHANGES

* `snapshot` prints `head <sha>` and `files <n>` and exits 1 when the tree is clean. PR overview markdown must not contain Claims and proof, Read order or Watch out.
* the `extract`, `node`, `flow` and `render` commands are removed. Maps with `grouped`, `grouping` or edge `weight` no longer validate, and `@before`/`@after` flow directives are gone: flow blocks are inline JSON. Store cleanup moved from `extract` to `validate`.

### Features

* check map edges, flag indirect tests, list unmapped files, save store files ([#168](https://github.com/CaoKha/overview-me/issues/168)) ([87e254b](https://github.com/CaoKha/overview-me/commit/87e254bba4b6061d4eecd3e1c148fc1481a0609a))
* explorer block: pick the branch conditions, see the path in the flow ([#171](https://github.com/CaoKha/overview-me/issues/171)) ([c9043c1](https://github.com/CaoKha/overview-me/commit/c9043c1c62b21434ba6b3698d22435af1656b7af))
* run repeatable skill steps in the CLI; the page renders map sections ([#167](https://github.com/CaoKha/overview-me/issues/167)) ([7751083](https://github.com/CaoKha/overview-me/commit/77510831d9ee3bfcc4a31b4a093f4e3ca930960b))
* the model writes the change map and flows; the CLI checks and renders ([#165](https://github.com/CaoKha/overview-me/issues/165)) ([a1eb76c](https://github.com/CaoKha/overview-me/commit/a1eb76c335dbec181d840776f76ddda2b3df7732))


### Bug Fixes

* refuse references to blank lines; render the page where Claude Code can read it ([#169](https://github.com/CaoKha/overview-me/issues/169)) ([3c915c8](https://github.com/CaoKha/overview-me/commit/3c915c88353ecc75bab166019cd86377f68bde21))

## [0.39.0](https://github.com/CaoKha/overview-me/compare/v0.38.3...v0.39.0) (2026-12-09)


### ⚠ BREAKING CHANGES

* the fv-overview skill and `overview-me fv` are gone. The store cleanup skips folders, so old fv work folders stay; delete them with `rm -rf "$(git rev-parse --git-common-dir)"/overview-me/*.fv`.

### Features

* remove fv-overview and the `overview-me fv` command ([#162](https://github.com/CaoKha/overview-me/issues/162)) ([2e05de7](https://github.com/CaoKha/overview-me/commit/2e05de78c41be6d7739af43e90be5bdcfde2531d))

## [0.38.3](https://github.com/CaoKha/overview-me/compare/v0.38.2...v0.38.3) (2026-12-08)


### Bug Fixes

* keep detail panel scroll from chaining to the page; bump serde_json ([#160](https://github.com/CaoKha/overview-me/issues/160)) ([72929e2](https://github.com/CaoKha/overview-me/commit/72929e2b85803afbc611ddd4cfa99537a4a49ec9))

## [0.38.2](https://github.com/CaoKha/overview-me/compare/v0.38.1...v0.38.2) (2026-12-06)


### Bug Fixes

* review findings across extract, flow, validate, page and fv; drop the code review from the overview ([#158](https://github.com/CaoKha/overview-me/issues/158)) ([8b5bbb3](https://github.com/CaoKha/overview-me/commit/8b5bbb3f1789248d89174e61ff2dd33fc9f66240))

## [0.38.1](https://github.com/CaoKha/overview-me/compare/v0.38.0...v0.38.1) (2026-12-03)


### Bug Fixes

* **deps:** bump the cargo group with 2 updates ([#156](https://github.com/CaoKha/overview-me/issues/156)) ([dda1eb5](https://github.com/CaoKha/overview-me/commit/dda1eb506097622aee1be5e54b0811f836f0f00d))

## [0.38.0](https://github.com/CaoKha/overview-me/compare/v0.37.0...v0.38.0) (2026-12-02)


### Features

* **page:** After flow boxes open the base-to-head diff too ([#152](https://github.com/CaoKha/overview-me/issues/152)) ([c8f3c86](https://github.com/CaoKha/overview-me/commit/c8f3c862f86740b8406c6ddcd81eb8be8c725d3d))


### Refactoring

* drop duplicate helpers, hand-written defaults and a second map read ([#154](https://github.com/CaoKha/overview-me/issues/154)) ([8ac49be](https://github.com/CaoKha/overview-me/commit/8ac49bed002d2d57d3a9a2db1dc9ebc44fd0e593))

## [0.37.0](https://github.com/CaoKha/overview-me/compare/v0.36.0...v0.37.0) (2026-12-01)


### Features

* **page:** code panels show the file name, with the full path in a tooltip ([#150](https://github.com/CaoKha/overview-me/issues/150)) ([39f060f](https://github.com/CaoKha/overview-me/commit/39f060f2c847dc0fa1b9af3063c1620091e4d6f8))

## [0.36.0](https://github.com/CaoKha/overview-me/compare/v0.35.0...v0.36.0) (2026-12-01)


### ⚠ BREAKING CHANGES

* **fv:** fv extract needs an agent-written facts.json; built-in promise kinds are gone.

### Features

* **fv:** the agent writes the facts and promises; no hardcoded patterns ([#148](https://github.com/CaoKha/overview-me/issues/148)) ([08a4a02](https://github.com/CaoKha/overview-me/commit/08a4a02f26125217bc1941c09e8556e75858fca3))
* **page:** reference rows show the file name with a copy button ([#147](https://github.com/CaoKha/overview-me/issues/147)) ([5ecc4be](https://github.com/CaoKha/overview-me/commit/5ecc4be1a96734f15e4ecbef8403c480610e629e))

## [0.35.0](https://github.com/CaoKha/overview-me/compare/v0.34.0...v0.35.0) (2026-12-01)


### ⚠ BREAKING CHANGES

* **skills:** the ocr-overview skill is gone; pr-overview reviews the change itself.

### Features

* **fv:** a pass holds in the model; advisor reviews fills ([#144](https://github.com/CaoKha/overview-me/issues/144)) ([e6e8c26](https://github.com/CaoKha/overview-me/commit/e6e8c26b38964e1890166fdbddd07e02bbdb7aeb))
* **fv:** cap each group at 40 regions to fill ([#139](https://github.com/CaoKha/overview-me/issues/139)) ([98113be](https://github.com/CaoKha/overview-me/commit/98113be98cc40f6cb249bf48c3c073c5e4607c58))
* **fv:** fv check and fv render take --group ([#138](https://github.com/CaoKha/overview-me/issues/138)) ([4efdd3d](https://github.com/CaoKha/overview-me/commit/4efdd3dffdd9fa63961eb6a8534a124615767958))
* **fv:** write a replay schedule per violation ([#132](https://github.com/CaoKha/overview-me/issues/132)) ([6c07d40](https://github.com/CaoKha/overview-me/commit/6c07d409ecde888d22f268113cc50b63c41bc114))
* **skills:** fewer skills; pr-overview maps uncommitted work and ends with a review ([#145](https://github.com/CaoKha/overview-me/issues/145)) ([a4d86d0](https://github.com/CaoKha/overview-me/commit/a4d86d0387d9bb5b164099c0026c339c5baf54bb))


### Performance

* faster flow, extract, validate and render ([#142](https://github.com/CaoKha/overview-me/issues/142)) ([a57f444](https://github.com/CaoKha/overview-me/commit/a57f444fc0ae6c00da8e050e35a2d9cccddf489a))


### Refactoring

* share helpers, type fv kinds, drop dead code ([#143](https://github.com/CaoKha/overview-me/issues/143)) ([6ee2c85](https://github.com/CaoKha/overview-me/commit/6ee2c854e3cd1b880a43d02d3ac5419f6a430510))


### Documentation

* **skills:** skills run only when the user names them ([#146](https://github.com/CaoKha/overview-me/issues/146)) ([978092c](https://github.com/CaoKha/overview-me/commit/978092ca44212e08fb369fe0caad23c0cf9df5c1))


### Tests

* **fv:** cap tests pass --group's empty groups ([#141](https://github.com/CaoKha/overview-me/issues/141)) ([8c196eb](https://github.com/CaoKha/overview-me/commit/8c196eb04eead1d5e0d7cf16acb96561cff3d069))

## [0.34.0](https://github.com/CaoKha/overview-me/compare/v0.33.0...v0.34.0) (2026-12-01)


### Features

* **page:** open pages in Catppuccin Macchiato by default ([#130](https://github.com/CaoKha/overview-me/issues/130)) ([25ab00b](https://github.com/CaoKha/overview-me/commit/25ab00b0845bc1f52452132fa33739c51820e433))


### Bug Fixes

* **fv:** advice by limit kind, precise guard-coverage wording ([#128](https://github.com/CaoKha/overview-me/issues/128)) ([cda9a5c](https://github.com/CaoKha/overview-me/commit/cda9a5cd111fb8fa3e9b56c75e277bf733984f0d))


### Documentation

* **skills:** restore triggers the short descriptions dropped ([#129](https://github.com/CaoKha/overview-me/issues/129)) ([31321ff](https://github.com/CaoKha/overview-me/commit/31321ff8a9b3fe79ed96423dcfd79119ab8321ac))

## [0.33.0](https://github.com/CaoKha/overview-me/compare/v0.32.0...v0.33.0) (2026-11-30)


### Features

* **fv:** verdict for every promise, real-code replays, checker watchdog ([#124](https://github.com/CaoKha/overview-me/issues/124)) ([4c81e2b](https://github.com/CaoKha/overview-me/commit/4c81e2bc2ace168e34c3839219897b9249e593fc))


### Documentation

* **skills:** shorter, sharper skill descriptions ([#126](https://github.com/CaoKha/overview-me/issues/126)) ([5da2e2b](https://github.com/CaoKha/overview-me/commit/5da2e2baac2ad1d88f74ea97265a4df8efe6d174))

## [0.32.0](https://github.com/CaoKha/overview-me/compare/v0.31.0...v0.32.0) (2026-11-30)


### Features

* **fv:** model-check a PR's concurrency with a code-derived TLA+ skeleton ([#122](https://github.com/CaoKha/overview-me/issues/122)) ([f7da73b](https://github.com/CaoKha/overview-me/commit/f7da73b3c09161a7ea3afc65163ea43aff4b549f))

## [0.31.0](https://github.com/CaoKha/overview-me/compare/v0.30.0...v0.31.0) (2026-11-28)


### Features

* **ocr-overview:** always review in OCR delegate mode ([#120](https://github.com/CaoKha/overview-me/issues/120)) ([b97a7cd](https://github.com/CaoKha/overview-me/commit/b97a7cd1ccd5e278492c221787c46bb02e68cd42))

## [0.30.0](https://github.com/CaoKha/overview-me/compare/v0.29.0...v0.30.0) (2026-11-27)


### Features

* **flow:** group a lane's boxes by subfolder ([#118](https://github.com/CaoKha/overview-me/issues/118)) ([a570b75](https://github.com/CaoKha/overview-me/commit/a570b751853e708ed43d6bf21c5cfe197463fc29))
* **page:** serve the page on the tailnet with --serve ([#117](https://github.com/CaoKha/overview-me/issues/117)) ([c6a1c50](https://github.com/CaoKha/overview-me/commit/c6a1c5016c967fa8d5beecb2c472ef9a03c9e938))

## [0.29.0](https://github.com/CaoKha/overview-me/compare/v0.28.3...v0.29.0) (2026-11-27)


### Features

* feature-overview skill and a Features section in the codebase overview ([#115](https://github.com/CaoKha/overview-me/issues/115)) ([6c3198c](https://github.com/CaoKha/overview-me/commit/6c3198c0a168dcc9116e0333d59505f56b7b7cc2))

## [0.28.3](https://github.com/CaoKha/overview-me/compare/v0.28.2...v0.28.3) (2026-11-26)


### Bug Fixes

* **page:** dim the cited-line highlight in code previews ([#113](https://github.com/CaoKha/overview-me/issues/113)) ([d18353b](https://github.com/CaoKha/overview-me/commit/d18353b1d2414f53ad776b61a1dd078f9739842b))
* **page:** keep a node id highlighted while its panel is open ([#112](https://github.com/CaoKha/overview-me/issues/112)) ([0ffaae1](https://github.com/CaoKha/overview-me/commit/0ffaae1a85fe5bf9836e7aea99007dc22e069495))

## [0.28.2](https://github.com/CaoKha/overview-me/compare/v0.28.1...v0.28.2) (2026-11-26)


### Bug Fixes

* **deps:** bump clap from 4.6.7 to 4.6.8 in the cargo group ([#111](https://github.com/CaoKha/overview-me/issues/111)) ([8d3ec00](https://github.com/CaoKha/overview-me/commit/8d3ec00b8bdcc360b33e0766e63d7be4ac638e62))
* **page:** scroll every code preview to its cited lines when wrap is toggled ([#109](https://github.com/CaoKha/overview-me/issues/109)) ([f760d94](https://github.com/CaoKha/overview-me/commit/f760d94a9e6d93b156c98559f00e639efc992a06))


### Refactoring

* share duplicated CLI and page code ([#108](https://github.com/CaoKha/overview-me/issues/108)) ([179dbfe](https://github.com/CaoKha/overview-me/commit/179dbfe0a93da374eb254cc9af5f142bde286ed3))

## [0.28.1](https://github.com/CaoKha/overview-me/compare/v0.28.0...v0.28.1) (2026-11-25)


### Bug Fixes

* **page:** keep the scroll position when a node id's panel closes ([#106](https://github.com/CaoKha/overview-me/issues/106)) ([b8ebbb3](https://github.com/CaoKha/overview-me/commit/b8ebbb30af0ee59b6eaa8e401720f97f03d0f099))

## [0.28.0](https://github.com/CaoKha/overview-me/compare/v0.27.0...v0.28.0) (2026-11-25)


### Features

* **page:** open a box's files from its node id, rename Read first to Read order ([#104](https://github.com/CaoKha/overview-me/issues/104)) ([7556c5f](https://github.com/CaoKha/overview-me/commit/7556c5f86fa19d15ea2803a95205df49efd863bb))

## [0.27.0](https://github.com/CaoKha/overview-me/compare/v0.26.1...v0.27.0) (2026-11-24)


### Features

* **page:** color code previews with tree-sitter ([#102](https://github.com/CaoKha/overview-me/issues/102)) ([701de94](https://github.com/CaoKha/overview-me/commit/701de94dd4ca7a76dc646cc876ff3afa24ee6515))

## [0.26.1](https://github.com/CaoKha/overview-me/compare/v0.26.0...v0.26.1) (2026-11-24)


### Bug Fixes

* **page:** preview arrow references and box files without lines ([#100](https://github.com/CaoKha/overview-me/issues/100)) ([ace736f](https://github.com/CaoKha/overview-me/commit/ace736fc5b661ee6c9671b55dee5778ba347e2cb))

## [0.26.0](https://github.com/CaoKha/overview-me/compare/v0.25.0...v0.26.0) (2026-11-24)


### Features

* **page:** list a box's files under their folder path when the tree is off ([#98](https://github.com/CaoKha/overview-me/issues/98)) ([a40e3c1](https://github.com/CaoKha/overview-me/commit/a40e3c19cb6aa0fa9d92de16b12f2f3568c10f33))

## [0.25.0](https://github.com/CaoKha/overview-me/compare/v0.24.0...v0.25.0) (2026-11-24)


### Features

* **page:** add Catppuccin Macchiato and Frappé, Gruvbox, Rosé Pine and Solarized palettes ([#96](https://github.com/CaoKha/overview-me/issues/96)) ([b8e8ec6](https://github.com/CaoKha/overview-me/commit/b8e8ec6866e076cd67a7d186957d9df655a09826))

## [0.24.0](https://github.com/CaoKha/overview-me/compare/v0.23.0...v0.24.0) (2026-11-24)


### Features

* **page:** color palettes with a picker, Catppuccin and custom --theme files ([#93](https://github.com/CaoKha/overview-me/issues/93)) ([95c3882](https://github.com/CaoKha/overview-me/commit/95c3882cd693944e3cc7dfbf39e1b2421258cbc1))
* **page:** show the change's files in a code preview's folder tree ([#95](https://github.com/CaoKha/overview-me/issues/95)) ([da3d685](https://github.com/CaoKha/overview-me/commit/da3d68586ac727853ca69a1e1c89570f696f9109))

## [0.23.0](https://github.com/CaoKha/overview-me/compare/v0.22.0...v0.23.0) (2026-11-24)


### Features

* **page:** toggle a file range's preview in a box's file pane ([#91](https://github.com/CaoKha/overview-me/issues/91)) ([3efdda0](https://github.com/CaoKha/overview-me/commit/3efdda0a8e2e687461beafee1400f6a232022ca8))

## [0.22.0](https://github.com/CaoKha/overview-me/compare/v0.21.0...v0.22.0) (2026-11-24)


### Features

* **page:** show the change's other files in a box's folder tree ([#89](https://github.com/CaoKha/overview-me/issues/89)) ([71f4937](https://github.com/CaoKha/overview-me/commit/71f4937332e5d15dc50b29252e7d56a3bb9fc290))

## [0.21.0](https://github.com/CaoKha/overview-me/compare/v0.20.0...v0.21.0) (2026-11-24)


### Features

* **page:** resize the folder tree, link file ranges, drop Copy all ([#87](https://github.com/CaoKha/overview-me/issues/87)) ([f441ae8](https://github.com/CaoKha/overview-me/commit/f441ae8346f3df4940c8fccdbea0319dc9f54720))

## [0.20.0](https://github.com/CaoKha/overview-me/compare/v0.19.0...v0.20.0) (2026-11-24)


### Features

* **page:** show a box's files as a folder tree beside the code ([#85](https://github.com/CaoKha/overview-me/issues/85)) ([4c64949](https://github.com/CaoKha/overview-me/commit/4c64949425421c986b8f3dca61f9f209d02974dc))

## [0.19.0](https://github.com/CaoKha/overview-me/compare/v0.18.0...v0.19.0) (2026-11-23)


### Features

* **page:** diff changed Before boxes and give Before and After their own panels ([#82](https://github.com/CaoKha/overview-me/issues/82)) ([af9aa7e](https://github.com/CaoKha/overview-me/commit/af9aa7e531376b88aae670cf5443c1626b6cc1d6))


### Documentation

* describe the Before and After panels, Preview diff and findings on the flow ([#83](https://github.com/CaoKha/overview-me/issues/83)) ([f7e891c](https://github.com/CaoKha/overview-me/commit/f7e891c9eb9639aa0c3a44abb3135ecac37b99a5))

## [0.18.0](https://github.com/CaoKha/overview-me/compare/v0.17.0...v0.18.0) (2026-11-22)


### ⚠ BREAKING CHANGES

* a --rules file with a "lanes" key no longer parses. Move the store globs to "storeGlobs" and drop "lanes".

### Features

* draft flow lanes from the folder tree ([#81](https://github.com/CaoKha/overview-me/issues/81)) ([38d5eb0](https://github.com/CaoKha/overview-me/commit/38d5eb0f37d06ccf5b94e4d2f604fb3e5aec997b))
* **extract:** prune store files older than 30 days ([#78](https://github.com/CaoKha/overview-me/issues/78)) ([c67b0c1](https://github.com/CaoKha/overview-me/commit/c67b0c15dd352cad891b0f259c281bed43d7372f))


### Bug Fixes

* **render:** show each finding's full text in the Findings section ([#80](https://github.com/CaoKha/overview-me/issues/80)) ([21e5e75](https://github.com/CaoKha/overview-me/commit/21e5e756cf5c05e3c5f70c767acd8a076561ab1c))

## [0.17.0](https://github.com/CaoKha/overview-me/compare/v0.16.0...v0.17.0) (2026-11-22)


### Features

* **ocr-overview:** show OpenCodeReview findings on the flow ([#77](https://github.com/CaoKha/overview-me/issues/77)) ([dcefc06](https://github.com/CaoKha/overview-me/commit/dcefc06c0f1f3385b6312fab1a9f7171b74d096c))


### Refactoring

* **page:** split the page template into style and script files ([#75](https://github.com/CaoKha/overview-me/issues/75)) ([542fbdb](https://github.com/CaoKha/overview-me/commit/542fbdbec190c782a0514f3a2c484f068c91d30e))

## [0.16.0](https://github.com/CaoKha/overview-me/compare/v0.15.1...v0.16.0) (2026-11-20)


### Features

* **flow:** record where edges come from and keep hand edits on rerun ([#73](https://github.com/CaoKha/overview-me/issues/73)) ([87c1126](https://github.com/CaoKha/overview-me/commit/87c11263cde45a7a0671767e8a2d336384f622a4))
* **page:** copy button in the code preview panel ([#74](https://github.com/CaoKha/overview-me/issues/74)) ([5d3e6f7](https://github.com/CaoKha/overview-me/commit/5d3e6f7ff1b9daecc93e818c16225590e742f01f))


### Bug Fixes

* **flow:** label Before boxes with base code, not the new symbol ([#71](https://github.com/CaoKha/overview-me/issues/71)) ([c021a34](https://github.com/CaoKha/overview-me/commit/c021a34e95aa182ac1301c8457f748d0ae14e48c))

## [0.15.1](https://github.com/CaoKha/overview-me/compare/v0.15.0...v0.15.1) (2026-11-20)


### Bug Fixes

* **page:** open file previews at 480px instead of 320px ([#69](https://github.com/CaoKha/overview-me/issues/69)) ([888abdd](https://github.com/CaoKha/overview-me/commit/888abdd53694e3f14852622f3e8d8c64d9a5ab43))


### Documentation

* describe the panel's icon buttons and preview resize bar in the tutorial ([#68](https://github.com/CaoKha/overview-me/issues/68)) ([867e229](https://github.com/CaoKha/overview-me/commit/867e229455e856793fc5825b14699bde3c1760ce))

## [0.15.0](https://github.com/CaoKha/overview-me/compare/v0.14.0...v0.15.0) (2026-11-20)


### Features

* **page:** resize file previews from a bar under them ([#66](https://github.com/CaoKha/overview-me/issues/66)) ([57a9d6d](https://github.com/CaoKha/overview-me/commit/57a9d6d0b43c375b9fb340ffc752eaf4a1c91ca1))

## [0.14.0](https://github.com/CaoKha/overview-me/compare/v0.13.1...v0.14.0) (2026-11-20)


### Features

* **cli:** large-PR mode for extract, validate and render ([#65](https://github.com/CaoKha/overview-me/issues/65)) ([f9baad7](https://github.com/CaoKha/overview-me/commit/f9baad73168eab373f2524b8390d65016fc651cc))
* **page:** word wrap in code previews, one side panel, icon buttons ([#62](https://github.com/CaoKha/overview-me/issues/62)) ([150d997](https://github.com/CaoKha/overview-me/commit/150d99765c04225a9ea0d201c4008172ce05fa5f))


### Bug Fixes

* **page:** keep a code preview readable in a resized panel with many files ([#64](https://github.com/CaoKha/overview-me/issues/64)) ([c34c48d](https://github.com/CaoKha/overview-me/commit/c34c48d32c81f553fd8ff086b1ca35b8be5ecbee))

## [0.13.1](https://github.com/CaoKha/overview-me/compare/v0.13.0...v0.13.1) (2026-11-19)


### Bug Fixes

* **pi:** update the CLI on every skill run and tidy pi docs ([#60](https://github.com/CaoKha/overview-me/issues/60)) ([e766c44](https://github.com/CaoKha/overview-me/commit/e766c44b8ed42f53abb5abc6bec0f3cbac4d511a))

## [0.13.0](https://github.com/CaoKha/overview-me/compare/v0.12.1...v0.13.0) (2026-11-19)


### Features

* support pi as a second agent ([#58](https://github.com/CaoKha/overview-me/issues/58)) ([3fef872](https://github.com/CaoKha/overview-me/commit/3fef872442e9abc0830608ba6d0760b05cc7a749))

## [0.12.1](https://github.com/CaoKha/overview-me/compare/v0.12.0...v0.12.1) (2026-11-19)


### Bug Fixes

* **page:** keep the flow box below the section bar on phones ([#56](https://github.com/CaoKha/overview-me/issues/56)) ([3eddc3b](https://github.com/CaoKha/overview-me/commit/3eddc3b8d6fdb4e3f601e907646487d226455271))

## [0.12.0](https://github.com/CaoKha/overview-me/compare/v0.11.3...v0.12.0) (2026-11-19)


### Features

* **flow:** name flow lanes from rules or the path instead of "other" ([#54](https://github.com/CaoKha/overview-me/issues/54)) ([0ef2664](https://github.com/CaoKha/overview-me/commit/0ef2664d3984a641ee649c5633efd0a4c5f206c0))

## [0.11.3](https://github.com/CaoKha/overview-me/compare/v0.11.2...v0.11.3) (2026-11-18)


### Documentation

* add a demo GIF and explain why overview-me exists ([#52](https://github.com/CaoKha/overview-me/issues/52)) ([e22af70](https://github.com/CaoKha/overview-me/commit/e22af7032dc3d8abc71a60b1a1db4ff53a54e0a1))

## [0.11.2](https://github.com/CaoKha/overview-me/compare/v0.11.1...v0.11.2) (2026-11-18)


### Performance

* **cli:** read files through one git cat-file process ([#48](https://github.com/CaoKha/overview-me/issues/48)) ([4684d01](https://github.com/CaoKha/overview-me/commit/4684d0126a59a68da8698d6563b7634218fc6819))

## [0.11.1](https://github.com/CaoKha/overview-me/compare/v0.11.0...v0.11.1) (2026-11-18)


### Documentation

* rewrite the README and add a tutorial with screenshots ([#46](https://github.com/CaoKha/overview-me/issues/46)) ([1919c45](https://github.com/CaoKha/overview-me/commit/1919c457a053a2892c2a7a1d2b6f2ddd55cdaae5))

## [0.11.0](https://github.com/CaoKha/overview-me/compare/v0.10.0...v0.11.0) (2026-11-18)


### Features

* **page:** open every side panel on the right ([#43](https://github.com/CaoKha/overview-me/issues/43)) ([de5ca2a](https://github.com/CaoKha/overview-me/commit/de5ca2a498031be49d69bb891f0f0ee93014ce11))
* **page:** redesign the overview page and put Flow back after Entry points ([#45](https://github.com/CaoKha/overview-me/issues/45)) ([0f3ce45](https://github.com/CaoKha/overview-me/commit/0f3ce4565895f3a4c13db8f487f56ff801cc3619))

## [0.10.0](https://github.com/CaoKha/overview-me/compare/v0.9.0...v0.10.0) (2026-11-18)


### Features

* **page:** show the flow first and highlight previewed code in it ([#40](https://github.com/CaoKha/overview-me/issues/40)) ([aed9d0e](https://github.com/CaoKha/overview-me/commit/aed9d0e42cdaaef677e81486619942a7f8962263))


### Documentation

* retake the side panel screenshots without arrow labels ([#42](https://github.com/CaoKha/overview-me/issues/42)) ([30b6a20](https://github.com/CaoKha/overview-me/commit/30b6a205e95cca17ec5217a7db81e757736cecbe))

## [0.9.0](https://github.com/CaoKha/overview-me/compare/v0.8.1...v0.9.0) (2026-11-18)


### ⚠ BREAKING CHANGES

* **skills:** `/overview-me:folder-overview` is gone. Use

### Features

* **page:** preview cited code in the overview page ([#39](https://github.com/CaoKha/overview-me/issues/39)) ([0354100](https://github.com/CaoKha/overview-me/commit/0354100ea9157edba7a598cece380c092f2b78da))
* **skills:** remove folder-overview ([#37](https://github.com/CaoKha/overview-me/issues/37)) ([5bccd9f](https://github.com/CaoKha/overview-me/commit/5bccd9f867b5d19d12b2aeab30aea1418fc753bc))

## [0.8.1](https://github.com/CaoKha/overview-me/compare/v0.8.0...v0.8.1) (2026-11-18)


### Bug Fixes

* **flow:** link a reference only to the symbol its import points to ([#36](https://github.com/CaoKha/overview-me/issues/36)) ([0ce1394](https://github.com/CaoKha/overview-me/commit/0ce1394a765e2f415c7dc344afbc8893acce61d3))


### Documentation

* add architecture diagram screenshots to the README ([#34](https://github.com/CaoKha/overview-me/issues/34)) ([5733824](https://github.com/CaoKha/overview-me/commit/5733824b60add466bb0235caac0f789dbafa5f51))

## [0.8.0](https://github.com/CaoKha/overview-me/compare/v0.7.0...v0.8.0) (2026-11-17)


### Features

* **page:** show a clicked box's files in a side panel next to its diagram ([9b1c7dd](https://github.com/CaoKha/overview-me/commit/9b1c7dd0dcc5968bcb0327e6749e75c1626d4178))
* **rules:** treat Storybook stories as test files ([f4ed685](https://github.com/CaoKha/overview-me/commit/f4ed685a3d7404a8d54f4b6e49f0704718827128))


### Bug Fixes

* **page:** move focus into the side panel on keyboard pin and back on close ([24e77b2](https://github.com/CaoKha/overview-me/commit/24e77b272b82c25e7f51ebc79b7838c199d14c43))

## [0.7.0](https://github.com/CaoKha/overview-me/compare/v0.6.1...v0.7.0) (2026-11-17)


### Features

* **render:** show where it plugs in as a table ([fb783f7](https://github.com/CaoKha/overview-me/commit/fb783f7faf49c2814cabf427f0ccc715ce2bb7ef))
* **render:** split where it plugs in into affected and used tables ([8c556e7](https://github.com/CaoKha/overview-me/commit/8c556e79fa07f7486bb8a50bc72e602ea5169fc1))


### Documentation

* explain why overview-me uses a tool ([3e5250c](https://github.com/CaoKha/overview-me/commit/3e5250cbaef909c10c85584d2a0f98307e1c6d8f))

## [0.6.1](https://github.com/CaoKha/overview-me/compare/v0.6.0...v0.6.1) (2026-11-17)


### Documentation

* how to update the plugin ([643fbbd](https://github.com/CaoKha/overview-me/commit/643fbbd69dff90be1bda55e4ed373233d1341783))
* manual and automatic plugin updates ([2e44177](https://github.com/CaoKha/overview-me/commit/2e44177eb86e8eb48aaaaf0d07bcca139a7ec9cc))

## [0.6.0](https://github.com/CaoKha/overview-me/compare/v0.5.2...v0.6.0) (2026-11-17)


### ⚠ BREAKING CHANGES

* the facts file no longer holds the draft map; `extract` writes it to the map path and keeps an existing map for the same base unless `--fresh`.

### Features

* draw flows, render the page and find the base in the CLI ([12ebb0a](https://github.com/CaoKha/overview-me/commit/12ebb0a636970a13a08bff6b4ce24e34d1909f8a))


### Documentation

* **skills:** let the CLI draw flows and write the page ([71cbc9a](https://github.com/CaoKha/overview-me/commit/71cbc9a7a150f539648a2971d93ce7aa3c4c1a53))

## [0.5.2](https://github.com/CaoKha/overview-me/compare/v0.5.1...v0.5.2) (2026-11-14)


### Bug Fixes

* **skills:** keep overview skills from triggering on "review" ([ac78fc2](https://github.com/CaoKha/overview-me/commit/ac78fc2690211feeda81aebd98fcc55cefd31859))
* **skills:** PRs that are not checked out, folder overviews, branch-wide change overview ([322c3c9](https://github.com/CaoKha/overview-me/commit/322c3c9894eecda0bb78c72038889bffdae53861))


### Refactoring

* **skills:** move shared text into references/ ([1304bac](https://github.com/CaoKha/overview-me/commit/1304bac6d6cb13e90aba855acdf732432976f4fc))


### Documentation

* **skills:** add a terms section to pr-overview, drop hard-coded main ([2d7d07f](https://github.com/CaoKha/overview-me/commit/2d7d07fc581e8f8108de68421cf4c42af843fbe7))


### Tests

* **skills:** trigger tests for the overview skills ([076e7d2](https://github.com/CaoKha/overview-me/commit/076e7d2b4184353f9f38d7e5ebbf2e315108bd91))

## [0.5.1](https://github.com/CaoKha/overview-me/compare/v0.5.0...v0.5.1) (2026-11-13)


### Bug Fixes

* **page:** keep flow edge labels inside the diagram ([39169cd](https://github.com/CaoKha/overview-me/commit/39169cd275e24d5a2047aeced908fea5fd1f36d5))

## [0.5.0](https://github.com/CaoKha/overview-me/compare/v0.4.0...v0.5.0) (2026-11-13)


### Features

* **skills:** folder-overview for one package or folder ([565a1c8](https://github.com/CaoKha/overview-me/commit/565a1c8b0a42fb8e612ce9a0bafbf8d4ecd70331))

## [0.4.0](https://github.com/CaoKha/overview-me/compare/v0.3.0...v0.4.0) (2026-11-13)


### ⚠ BREAKING CHANGES

* remove the render subcommand

### Bug Fixes

* include qualified references in call edge imports ([c5c2620](https://github.com/CaoKha/overview-me/commit/c5c262094eb8d5ea5a8362183af63ea074542efe))
* include qualified references in call edge imports ([878c1eb](https://github.com/CaoKha/overview-me/commit/878c1ebcd38c3900204ddc7c357f6104d97873ed))
* **skills:** stop codebase-overview suggesting a --rules file ([d7833ba](https://github.com/CaoKha/overview-me/commit/d7833ba123b0b5687095a99e3617680eef9efb29))


### Code Refactoring

* remove the render subcommand ([79b8666](https://github.com/CaoKha/overview-me/commit/79b8666a95ead0df4f51fed01e7515fe9a2bfd4d))

## [0.3.0](https://github.com/CaoKha/overview-me/compare/v0.2.1...v0.3.0) (2026-11-12)


### Features

* parse Go files ([718c460](https://github.com/CaoKha/overview-me/commit/718c460f050a9de135f24370e9fac85e117e7648))
* parse Python files ([8bbcea1](https://github.com/CaoKha/overview-me/commit/8bbcea111dd99ea782b278550f445027d26bdd53))

## [0.2.1](https://github.com/CaoKha/overview-me/compare/v0.2.0...v0.2.1) (2026-11-12)


### Bug Fixes

* **skills:** valid YAML frontmatter in pr-overview description ([a6002e9](https://github.com/CaoKha/overview-me/commit/a6002e9aed8705b0de47efcd1e1127ec24947fe9))

## [0.2.0](https://github.com/CaoKha/overview-me/compare/v0.1.0...v0.2.0) (2026-11-12)


### ⚠ BREAKING CHANGES

* the binary is `overview-me` and maps live in .git/overview-me/ instead of .git/change-map/.

### Features

* change-map skill, rust cli and neovim plugin ([9cd7ba1](https://github.com/CaoKha/overview-me/commit/9cd7ba1f6b676e1037d43d68304bce82e913294d))
* feature-overview and codebase-overview skills ([979993b](https://github.com/CaoKha/overview-me/commit/979993b80710a02dcab5a151690cb72c1845b65a))
* **nvim:** open codebase overview in the browser ([223f734](https://github.com/CaoKha/overview-me/commit/223f734f2fab9ebddb917dd5f9da3f20328bfde1))
* overview-me plugin with HTML review pages ([8e20af3](https://github.com/CaoKha/overview-me/commit/8e20af37b70341f99e1f55eb783674f12f852a18))
* plugin installs its CLI; release binaries for macOS and Linux ([3a9d91a](https://github.com/CaoKha/overview-me/commit/3a9d91af61ad6380c04793c3d0eb56ad54827dcd))


### Bug Fixes

* align text under side-by-side Before/After flow diagrams ([d14910a](https://github.com/CaoKha/overview-me/commit/d14910a93a160871b14409ff7e7d0f39d0e91306))
* **nvim:** keep panel out of snacks sidebar equalize ([4177d5b](https://github.com/CaoKha/overview-me/commit/4177d5baab260ce57cbb3a0bd29401a44b585bed))
* **nvim:** keep panel out of snacks sidebar equalize ([d87dd2b](https://github.com/CaoKha/overview-me/commit/d87dd2bd9d2c0b216fd2b918f24876452f88cc02))
* resolve skill paths from CLAUDE_SKILL_DIR instead of a fixed checkout ([338f752](https://github.com/CaoKha/overview-me/commit/338f752069fc3c675330329882910a01a745ef02))
* resolve skill paths from CLAUDE_SKILL_DIR instead of a fixed checkout ([cf466b0](https://github.com/CaoKha/overview-me/commit/cf466b03fe52319eb9c6f20ac74902c36326c422))
* **skills:** valid YAML frontmatter in skill descriptions ([3ae21e5](https://github.com/CaoKha/overview-me/commit/3ae21e52c5782f43a63351cdd8615c240fcbd4dd))
