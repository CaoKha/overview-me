//! `overview-me ref`: the default branch and the update status of an overview.

use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

use crate::{base::default_branch, git::Git, page::header_sha, validate::is_sha};

pub fn run(git: &Git, file: Option<&Path>) -> Result<()> {
    let _ = git.run(&["fetch", "--quiet", "origin"]);
    let branch = default_branch(git)?;
    let sha = git.rev(&branch)?;
    println!("ref {branch}\nsha {sha}");
    let Some(file) = file else { return Ok(()) };
    let text = match std::fs::read_to_string(file) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            println!("status new");
            return Ok(());
        }
        result => result.with_context(|| format!("reading {}", file.display()))?,
    };
    let Some(old) = text
        .lines()
        .nth(1)
        .and_then(header_sha)
        .filter(|s| is_sha(s))
    else {
        println!("status rebuild");
        return Ok(());
    };
    if old == sha {
        println!("status current");
    } else if git.run(&["merge-base", "--is-ancestor", old, &sha]).is_ok() {
        let changed = git.run(&["diff", "--name-only", "--no-renames", old, &sha, "--"])?;
        println!("status update\nold {old}");
        for path in changed.lines() {
            println!("changed {path}");
        }
    } else {
        println!("status rebuild\nold {old}");
    }
    Ok(())
}
