# overview-me

Review a PR with the code and its flow side by side.

overview-me is a set of agent skills for [Claude Code](https://claude.com/claude-code) and [pi](https://pi.dev). Ask your agent about a PR, your uncommitted changes, a feature or a whole codebase, and it writes a one-page overview you can click through.

![Click a box in the flow to see its files in a folder tree beside the code; click an eye icon to open that code and ring the flow boxes that hold it](docs/images/demo.gif)

## Why I made this

Reviewing code is hard. It is harder when you don't know the codebase.

**The code is far from the explanation.** Ask Claude to explain a PR and you get paths to the code, not the code. To read each one, you open another browser tab, find the line, then come back. overview-me puts the code next to the explanation: click a box in the flow, or the eye icon next to any `path:line`, and the code opens in a side panel. No tab switching. The Before and After flows have separate panels, so you can keep both open. A box's files open as a folder tree beside the code, and in a changed Before box the code is a diff of what the branch changed.

**A big PR doesn't fit in your head.** Halfway through, you forget where you came from and how the parts connect. The flow keeps the whole change on screen: how the code ran before, how it runs now, and which box the code you are reading belongs to.

**The facts must be right.** A CLI reads git and parses the code, so the same diff always gives the same map. Claude only writes the labels, and the CLI rejects the map until every changed line is in it and every cited test exists.

The [tutorial](docs/tutorial.md) walks through every feature with screenshots.

## Install

In Claude Code:

```
/plugin marketplace add CaoKha/overview-me
/plugin install overview-me@overview-me
```

In pi, in a terminal:

```sh
pi install git:github.com/CaoKha/overview-me
```

The first time a skill runs in pi, it downloads the CLI for your machine.

## Use

Ask in plain words, or run the command:

| Ask | Claude Code | pi | You get |
| --- | --- | --- | --- |
| "PR overview", "explain PR 3389" | `/overview-me:pr-overview` | `/skill:pr-overview` | the overview of the PR checked out |
| "overview of my changes" | `/overview-me:change-overview` | `/skill:change-overview` | the same, for your uncommitted files |
| "explain this codebase" | `/overview-me:codebase-overview` | `/skill:codebase-overview` | a map of the repo; PR overviews use it to place a change |
| "how does the flow diagram feature work?" | `/overview-me:feature-overview` | `/skill:feature-overview` | one feature traced from its entry points in a single flow |
| "show the bugs in this PR on the flow" | `/overview-me:ocr-overview` | `/skill:ocr-overview` | the PR overview with [OpenCodeReview](https://github.com/alibaba/open-code-review) findings on the flow boxes |
| "model-check this PR", "can these steps race?" | `/overview-me:fv-overview` | `/skill:fv-overview` | a TLA+ model of the steps the PR changes, written from the code and checked by everystate, with counterexamples in the code's terms |

In Claude Code the overview opens as a private Claude artifact; in pi and other agents it opens as an HTML file in your browser. In SSH sessions, `overview-me page <md> --serve` gives you a tailnet link that expires after 30 minutes.

The page follows your light or dark mode. A picker in its header switches the color palette: Catppuccin (Mocha, Macchiato, Frappé), Gruvbox, Rosé Pine (Main, Moon) and Solarized, each with a light variant. To add your own, see [palettes](DESIGN.md#palettes).

The findings skill needs the `ocr` CLI. See [how to read findings on the flow](docs/tutorial.md#6-read-findings-on-the-flow).

Install the `everystate` CLI with `npm install -g everystate` or `cargo install everystate`. See the [promise kinds](references/fv-promises.md) it checks.

### Recheck models in CI

At the end of a run, `fv-overview` offers to keep a model in your repo, under `fv/<name>/`. The `fv-ci` action checks every kept model again on each push and pull request:

```yaml
name: Living models
on: [push, pull_request]
permissions:
  contents: read
jobs:
  fv-ci:
    runs-on: ubuntu-latest # or macos-latest (Apple silicon)
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0 # fv ci compares each model with the commit it was verified at
          persist-credentials: false
      - uses: CaoKha/overview-me/fv-ci@vX.Y.Z # a release tag; the action installs that release
        # with:
        #   fail-stale: "true" # once the models are trusted: also fail when one is stale
```

The job fails when a promise that held is violated now, when a model's checks say nothing about the code (a model error), or when a model cannot be checked at all (a broken file, or missing history). A model whose code changed (stale) or whose plan no longer fits the code (out of date) is a warning, and it fails only with `fail-stale: "true"`. The job summary lists each model with its result. Refresh a stale model in the same change: run `fv-overview` on the PR, then `overview-me fv adopt --update`.

`fv ci` compares each model with the commit it was verified at, so it needs that commit. A squash merge drops it: after squash-merging a PR that adopted or updated a model, run `overview-me fv adopt --update` on the merged code once.

## Update

In Claude Code, in a terminal:

```sh
claude plugin marketplace update overview-me
claude plugin update overview-me@overview-me
```

The first command fetches the latest list of versions; the second installs the newest one. Then start a new Claude Code session: the new skills load, and the session downloads the CLI for the new version.

To update automatically, run `/plugin` in Claude Code, open the overview-me marketplace, and turn on auto-update.

In pi, run `pi update --extensions`. The next skill run downloads the CLI for the new version.

## Contribute

Working on overview-me itself? See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

- `ocr-overview` uses [OpenCodeReview](https://github.com/alibaba/open-code-review).
- `fv-overview` uses [everystate](https://github.com/mattzcarey/everystate) (MIT).
