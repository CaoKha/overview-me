//! overview-me: spec-linked maps of a change, for reviewing agent-written code.
//! Claude writes the map and flow diagrams. The CLI checks them against git and renders the page.

mod base;
mod example;
mod explorer;
mod facts;
mod git;
mod highlight;
mod limits;
mod map;
mod page;
mod picture;
mod reference;
mod rules;
mod scope;
mod serve;
mod snapshot;
mod stop_line;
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
    /// Print the default branch and its sha, and check an existing overview against it.
    Ref {
        #[arg(long)]
        file: Option<PathBuf>,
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
        /// Open the page in a local browser, or serve it on your tailnet.
        #[arg(long, conflicts_with = "serve")]
        open: bool,
    },
    #[command(hide = true)]
    ServeDetached { html: PathBuf },
    /// Print the snapshot commit and file count without touching the branch, index or files.
    /// Exits 1 when nothing is uncommitted.
    Snapshot,
    /// Create the store and print where the map for HEAD lives.
    Path {
        #[arg(long, default_value = "HEAD")]
        head: String,
    },
    /// Read stdin and save it under the given name in the store.
    Save { name: String },
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    let git = Git::new(&cli.repo);
    match cli.command {
        Command::Base { pr } => base::run(&git, pr.as_deref())?,
        Command::Ref { file } => reference::run(&git, file.as_deref())?,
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
            open,
        } => {
            let rules = Rules::load(cli.rules.as_deref())?;
            let html = page::run(&git, &rules, &md, out, unpushed, &themes)?;
            if open && page::open(&html) {
                println!("opened {}", html.display());
            } else {
                println!("{}", html.display());
                if serve || open {
                    println!("{}", serve::start(&html)?);
                }
            }
        }
        Command::ServeDetached { html } => serve::run(&html)?,
        Command::Snapshot => {
            let Some((head, files)) = snapshot::run(&git)? else {
                eprintln!("nothing uncommitted");
                return Ok(ExitCode::FAILURE);
            };
            println!("head {head}\nfiles {files}");
        }
        Command::Path { head } => {
            let path = git.map_path(&head)?;
            if let Some(store) = path.parent() {
                std::fs::create_dir_all(store)?;
            }
            println!("{}", path.display());
        }
        Command::Save { name } => println!("{}", git.save(&name)?.display()),
    }
    Ok(ExitCode::SUCCESS)
}
