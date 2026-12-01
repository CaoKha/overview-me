# overview-me

Review a PR with the code and its flow side by side.

overview-me is a set of agent skills for [Claude Code](https://claude.com/claude-code) and [pi](https://pi.dev). Name a skill when you ask your agent about a PR, your uncommitted changes, a feature or a whole codebase, and it writes a one-page overview you can click through.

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

Name the skill in your request, or run its command. A skill runs only when you name it:

| Ask | Claude Code | pi | You get |
| --- | --- | --- | --- |
| "use pr-overview", "use pr-overview to explain PR 3389" | `/overview-me:pr-overview` | `/skill:pr-overview` | the overview of the PR checked out, or of your uncommitted files, ending with a review of the change pinned on the flow |
| "use codebase-overview" | `/overview-me:codebase-overview` | `/skill:codebase-overview` | a map of the repo; PR overviews use it to place a change |
| "use feature-overview: how does the flow diagram feature work?" | `/overview-me:feature-overview` | `/skill:feature-overview` | one feature traced from its entry points in a single flow |
| "use fv-overview on this PR" | `/overview-me:fv-overview` | `/skill:fv-overview` | a TLA+ model of the steps the PR changes, written from the code and checked by everystate, with counterexamples in the code's terms |

In Claude Code the overview opens as a private Claude artifact; in pi and other agents it opens as an HTML file in your browser. In SSH sessions, `overview-me page <md> --serve` gives you a tailnet link that expires after 30 minutes.

The page follows your light or dark mode. A picker in its header switches the color palette: Catppuccin (Mocha, Macchiato, Frappé), Gruvbox, Rosé Pine (Main, Moon) and Solarized, each with a light variant. To add your own, see [palettes](DESIGN.md#palettes).

The PR overview ends with a review of the change by your agent's own model, and pins each finding on the flow box that holds its code. See [how to read findings on the flow](docs/tutorial.md#6-read-findings-on-the-flow).

Install the `everystate` CLI with `npm install -g everystate` or `cargo install everystate`. Your agent writes the facts and the promises; see the [facts file](references/cli.md#the-facts-file).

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

- `pr-overview` reviews the change with `code-review-and-quality` from Addy Osmani's [agent-skills](https://github.com/addyosmani/agent-skills) (MIT).
- `fv-overview` uses [everystate](https://github.com/mattzcarey/everystate) (MIT).
