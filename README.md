# overview-me

Understand a PR, a feature or a codebase you have never seen, with the code beside its flow.

overview-me is a set of agent skills for [Claude Code](https://claude.com/claude-code) and [pi](https://pi.dev). Name a skill when you ask your agent about a PR, your uncommitted changes, a feature or a whole codebase, and it writes a one-page overview you can click through.

![A PR overview: one sentence, its picture and an example; then Next walks through the diagram step by step, Before shows how it ran before the PR, and a click on a box opens its code as a diff](docs/images/demo.gif)

## Why I made this

Reviewing code is hard. It is harder when you don't know the codebase.

**The code is far from the explanation.** Ask Claude to explain a PR and you get paths to the code, not the code. To read each one, you open another browser tab, find the line, then come back. overview-me puts the code next to the explanation: click a box in the flow, or the eye icon next to any `path:line`, and the code opens in a side panel. No tab switching. The Before and After flows have separate panels, so you can keep both open. A box's files open as a folder tree beside the code, and in a changed Before box the code is a diff of what the branch changed.

**A big PR doesn't fit in your head.** An agent's explanation is often a wall of text, and halfway through you forget how the parts connect. The page says one sentence, draws it as a small picture, shows one real example, then walks you through a diagram one step at a time: how the code ran before and how it runs now. The CLI refuses a page that says too much.

**The facts must be right.** Claude reads the diff and the code to write the change map and flow diagrams. The CLI checks them against git and rejects the map until it covers every changed line and every cited line exists.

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
| "use pr-overview", "use pr-overview to explain PR 3389" | `/overview-me:pr-overview` | `/skill:pr-overview` | the overview of the PR checked out, or of your uncommitted files |
| "use codebase-overview" | `/overview-me:codebase-overview` | `/skill:codebase-overview` | a map of the repo; PR overviews reuse its module names |
| "use feature-overview: how does the flow diagram feature work?" | `/overview-me:feature-overview` | `/skill:feature-overview` | one feature traced from its entry points in a single flow |

In Claude Code the overview opens as a private Claude artifact. In pi and other agents, `overview-me page <md> --open` opens the HTML in your browser. In SSH sessions or when the local browser command fails, it gives you a tailnet link that expires after 30 minutes.

The page follows your light or dark mode, and a button in its header switches it. A palette menu beside it changes the color palette: Catppuccin (Mocha, Macchiato, Frappé), Dracula, Gruvbox, Nord, One Dark, Rosé Pine (Main, Moon), Solarized and Tokyo Night, each with a light variant. To add your own, see [palettes](DESIGN.md#palettes).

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
