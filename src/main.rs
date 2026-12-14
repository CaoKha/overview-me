//! overview-me: spec-linked maps of a change, for reviewing agent-written code.
//! Claude writes the map and flow diagrams. The CLI checks them against git and renders the page.

mod base;
mod facts;
mod git;
mod highlight;
mod map;
mod page;
mod rules;
mod scope;
mod serve;
mod snapshot;
mod symbols;
#[cfg(test)]
mod testutil;
mod validate;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::git::Git;
use crate::rules::Rules;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Repository to read (any worktree).
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    /// Test path rules; defaults to the built-in rules.json.
    #[arg(long, global = true)]
    rules: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the base and head of the change: a PR (by number or link, or the checked-out
    /// branch's), else the branch against the default branch.
    Base {
        /// PR number or link; default: the checked-out branch's PR.
        pr: Option<String>,
    },
    /// Check a map against the schema and git; exits 1 on problems.
    Validate { map: PathBuf },
    /// Write a store markdown file (PR, codebase or feature overview) as an HTML page; exits 1 on an
    /// invalid flow block.
    Page {
        md: PathBuf,
        /// Page to write instead of <md> with an .html extension.
        #[arg(long)]
        out: Option<PathBuf>,
        /// The head is not on the remote: link only Before references (at the base commit).
        #[arg(long)]
        unpushed: bool,
        /// A palette stylesheet to add to the page's palette picker; repeatable. See DESIGN.md.
        #[arg(long = "theme", value_name = "CSS")]
        themes: Vec<PathBuf>,
        /// Serve the page on your tailnet for 30 minutes and print its URL.
        #[arg(long)]
        serve: bool,
    },
    #[command(hide = true)]
    ServeDetached { html: PathBuf },
    /// Print a commit holding HEAD plus all uncommitted and untracked files (HEAD when clean),
    /// made without touching the branch, the index or the files.
    Snapshot,
    /// Print where the map for HEAD lives: <git-common-dir>/overview-me/<head-sha>.json.
    Path {
        #[arg(long, default_value = "HEAD")]
        head: String,
    },
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    let git = Git::new(&cli.repo);
    match cli.command {
        Command::Base { pr } => base::run(&git, pr.as_deref())?,
        Command::Validate { map } => {
            let rules = Rules::load(cli.rules.as_deref())?;
            if !validate::run(&git, &rules, &map)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Page {
            md,
            out,
            unpushed,
            themes,
            serve,
        } => {
            let html = page::run(&git, &md, out, unpushed, &themes)?;
            println!("{}", html.display());
            if serve {
                println!("{}", serve::start(&html)?);
            }
        }
        Command::ServeDetached { html } => serve::run(&html)?,
        Command::Snapshot => println!("{}", snapshot::run(&git)?),
        Command::Path { head } => println!("{}", git.map_path(&head)?.display()),
    }
    Ok(ExitCode::SUCCESS)
}
