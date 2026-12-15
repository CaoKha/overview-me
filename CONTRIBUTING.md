# Contributing

## Try local changes

Start Claude from your clone:

```sh
OVERVIEW_ME_FROM_SOURCE=1 claude --plugin-dir .
```

Claude then loads the skills from your clone instead of the installed plugin, and builds the `overview-me` CLI from your code at session start. No push needed.

## Security checks

The Security workflow runs on every PR, on `main` and weekly:

- `cargo deny check` checks crates for advisories, licenses and sources (rules in `deny.toml`). A new license fails it until you add it there.
- [zizmor](https://docs.zizmor.sh) checks the workflows. Pin every action to a commit SHA; Dependabot keeps the pins current.
- CodeQL checks the Rust code. Results are in the repo's Security tab.

## Publish a new version

Users only get new skills and a new CLI with a new version and GitHub release. [Release Please](https://github.com/googleapis/release-please) does both from the commit messages, so use conventional commits (`fix:` for a patch, `feat:` for a minor while below 1.0, `feat!:` for a breaking change).

1. Merge to `main`. Release Please opens or updates a `chore(main): release X.Y.Z` PR that bumps `Cargo.toml`, `Cargo.lock`, `.claude-plugin/plugin.json` and `package.json` and writes `CHANGELOG.md`.
2. Merge that PR when you want to release. Release Please tags `vX.Y.Z` and creates the GitHub release, then the Release workflow builds the CLI for macOS and Linux and attaches it.
3. Claude Code users run `/plugin marketplace update overview-me` (or turn on auto-update for the marketplace); their next session downloads the new CLI. pi users run `pi update --extensions`; the next skill run downloads the new CLI.

The Release workflow also runs when you push a `v*` tag by hand; the tag must match the versions in `Cargo.toml`, `.claude-plugin/plugin.json` and `package.json`.

## CLI

```sh
overview-me base [<pr>]                             # base and head of the PR or branch
overview-me validate <map.json>                     # exit 1 on any problem
overview-me page <file.md> [--out page.html] [--unpushed] [--theme theme.css] [--open | --serve]
overview-me snapshot                                # snapshot head and file count, exit 1 if clean
overview-me path                                    # create the store and print the map path for HEAD
overview-me save <name>                             # write a store file from stdin and print its path
overview-me ref [--file <md>]                       # default branch, sha and optional update status
```

## How it works

- Claude reads the diff and the code, writes the change map, and puts the flow diagrams inline in the overview markdown. `validate` checks the map against git. Every changed line, deleted file and move must belong to exactly one stop, every test cited as proof must be a real test at that line, and every callout must point at a line inside its stop.
- Tests never become stops. A criterion counts as tested only when it names the tests that prove it.
- Maps live in `$(git rev-parse --git-common-dir)/overview-me/<head-sha>.json`, outside the repo and shared by all worktrees. The same store holds PR overviews at `<head-sha>.review.md`, the codebase overview at `codebase.md`, and feature overviews at `features/<slug>.md`. `validate` deletes per-SHA store files older than 30 days and keeps the map being checked, files for its head, `codebase.*` and `features/`.
- `page` checks flow blocks, explorer blocks, line citations, node ids and citations in open questions. It renders HTML next to the markdown by default, using `assets/overview.html` and the styles and scripts compiled into the binary. See `assets/README.md`.
- Test paths come from `rules.json` and can be overridden with `--rules`.
- Skills live in `skills/<name>/SKILL.md`. Text that more than one skill needs is in `references/` (the CLI, showing the page, `flow` and `explorer` blocks, filling the change map), so change it there once.

## Limits

- The CLI checks that flow citations resolve. Claude checks that each arrow describes a relationship the code shows.
- Needs git 2.30 or later.
