//! Thin wrapper over the `git` CLI.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, anyhow, bail, ensure};

/// Settings that change output we parse; forced on every call.
const IMMUNE_CONFIG: [&str; 10] = [
    "core.quotePath=false",
    "core.attributesFile=",
    "diff.renameLimit=1000",
    "diff.algorithm=myers",
    "diff.indentHeuristic=true",
    "diff.noprefix=false",
    "diff.mnemonicPrefix=false",
    "diff.interHunkContext=0",
    "diff.relative=false",
    "color.ui=false",
];

fn failed(args: &[&str], out: &Output) -> anyhow::Error {
    anyhow!(
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

pub struct Git {
    repo: PathBuf,
    /// One `git cat-file --batch` for every file read, started on first use: a `git show` per
    /// file costs a process start, which dominates on a large repo.
    blobs: Mutex<Option<Blobs>>,
}

/// A running `git cat-file --batch`, read one object at a time.
struct Blobs {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Blobs {
    /// The text of the blob `spec` (`rev:path`), or `None` when it is missing or not a file.
    fn read(&mut self, spec: &str) -> std::io::Result<Option<String>> {
        writeln!(self.stdin, "{spec}")?;
        self.stdin.flush()?;
        let mut header = String::new();
        if self.stdout.read_line(&mut header)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        // `<sha> <type> <size>` when found; otherwise `<spec> missing` and the like, where the
        // spec may hold spaces.
        let parts: Vec<&str> = header.trim_end().split(' ').collect();
        let found = parts.len() == 3 && parts[0].bytes().all(|b| b.is_ascii_hexdigit());
        let Some(size) = parts
            .get(2)
            .filter(|_| found)
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return Ok(None);
        };
        let mut body = vec![0; size + 1];
        self.stdout.read_exact(&mut body)?;
        body.pop();
        Ok((parts[1] == "blob").then(|| String::from_utf8_lossy(&body).into_owned()))
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Git {
    pub fn new(repo: &Path) -> Self {
        Self {
            repo: repo.to_path_buf(),
            blobs: Mutex::new(None),
        }
    }

    /// The text of `path` at `rev`, or `None` when it is missing or not a file.
    pub fn show(&self, rev: &str, path: &str) -> Option<String> {
        let spec = format!("{rev}:{path}");
        let fallback = || self.run(&["show", "--end-of-options", &spec]).ok();
        // The batch protocol is line based.
        if spec.contains('\n') {
            return fallback();
        }
        let mut blobs = self.blobs.lock().unwrap_or_else(PoisonError::into_inner);
        if blobs.is_none() {
            *blobs = self.start_blobs().ok();
        }
        match blobs.as_mut().map(|b| b.read(&spec)) {
            Some(Ok(text)) => text,
            // Not started, or it died: drop it and read this file the slow way.
            _ => {
                *blobs = None;
                fallback()
            }
        }
    }

    fn start_blobs(&self) -> Result<Blobs> {
        let mut child = self
            .command(&["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("running git cat-file")?;
        let stdin = child.stdin.take().context("git stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("git stdout")?);
        Ok(Blobs {
            child,
            stdin,
            stdout,
        })
    }

    /// The repository folder git runs in.
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.repo)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ATTR_NOSYSTEM", "1");
        // Output must not depend on the user's config: plain paths, a/ b/ prefixes, no merged hunks.
        for setting in IMMUNE_CONFIG {
            cmd.args(["-c", setting]);
        }
        cmd.args(args);
        cmd
    }

    /// Runs git and returns raw stdout.
    ///
    /// # Errors
    /// When git cannot start or exits non-zero; the error carries git's stderr.
    pub fn run_bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.run_bytes_env(&[], args)
    }

    /// Runs git with extra environment variables and returns raw stdout.
    ///
    /// # Errors
    /// See [`Git::run_bytes`].
    pub fn run_bytes_env(&self, envs: &[(&str, &str)], args: &[&str]) -> Result<Vec<u8>> {
        let out = self
            .command(args)
            .envs(envs.iter().copied())
            .output()
            .context("running git")?;
        if !out.status.success() {
            return Err(failed(args, &out));
        }
        Ok(out.stdout)
    }

    /// Runs git with extra environment variables and returns stdout as text.
    ///
    /// # Errors
    /// See [`Git::run_bytes`].
    pub fn run_env(&self, envs: &[(&str, &str)], args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run_bytes_env(envs, args)?).into_owned())
    }

    /// Runs git and returns stdout as text; invalid UTF-8 becomes U+FFFD instead of failing.
    ///
    /// # Errors
    /// See [`Git::run_bytes`].
    pub fn run(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run_bytes(args)?).into_owned())
    }

    /// Full sha of a revision.
    ///
    /// # Errors
    /// When the revision does not exist.
    pub fn rev(&self, rev: &str) -> Result<String> {
        Ok(self
            .run(&[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{rev}^{{commit}}"),
            ])?
            .trim()
            .to_owned())
    }

    pub(crate) fn merge_base(&self, a: &str, b: &str) -> Result<String> {
        Ok(self
            .run(&["merge-base", "--end-of-options", a, b])?
            .trim()
            .to_owned())
    }

    /// Where maps live: shared by every worktree of the repo.
    ///
    /// # Errors
    /// When the repo is not a git repository.
    pub fn store(&self) -> Result<PathBuf> {
        let common = self.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        Ok(Path::new(common.trim()).join("overview-me"))
    }

    /// Path of the map for `head`.
    ///
    /// # Errors
    /// See [`Git::store`] and [`Git::rev`].
    pub fn map_path(&self, head: &str) -> Result<PathBuf> {
        Ok(self.store()?.join(format!("{}.json", self.rev(head)?)))
    }

    /// Save a complete store file from stdin.
    pub fn save(&self, name: &str) -> Result<PathBuf> {
        let feature = name
            .strip_prefix("features/")
            .and_then(|slug| slug.strip_suffix(".md"))
            .is_some_and(|slug| {
                slug.split('-').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
            });
        let per_commit = name.split_once('.').is_some_and(|(sha, suffix)| {
            crate::validate::is_sha(sha) && matches!(suffix, "json" | "review.md")
        });
        ensure!(
            name == "codebase.md" || feature || per_commit,
            "invalid store name {name:?}"
        );

        let store = self.store()?;
        let features = store.join("features");
        let dirs = if feature {
            &[&store, &features][..]
        } else {
            &[&store][..]
        };
        for dir in dirs {
            match fs::create_dir(dir) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    if !fs::symlink_metadata(dir)?.is_dir() {
                        bail!("{} must be a directory", dir.display());
                    }
                }
                Err(err) => return Err(err).with_context(|| format!("creating {}", dir.display())),
            }
        }

        let path = store.join(name);
        let dir = if feature { &features } else { &store };
        let temp = dir.join(format!(".save-{}", std::process::id()));
        let mut file =
            fs::File::create_new(&temp).with_context(|| format!("creating {}", temp.display()))?;
        let copied = io::copy(&mut io::stdin().lock(), &mut file);
        drop(file);
        if let Err(err) = copied.and_then(|_| fs::rename(&temp, &path)) {
            let _ = fs::remove_file(&temp);
            return Err(err).with_context(|| format!("saving {}", path.display()));
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::Git;
    use crate::testutil::TempRepo;

    #[test]
    fn show_reads_files_through_one_batch() {
        let repo = TempRepo::new("show");
        repo.write("a.txt", "one\ntwo\n");
        repo.write("dir/with space.txt", "spaced");
        repo.write("empty.txt", "");
        let head = repo.commit("files");
        let git = Git::new(repo.path());
        assert_eq!(git.show(&head, "a.txt").as_deref(), Some("one\ntwo\n"));
        assert_eq!(git.show(&head, "missing.txt"), None);
        assert_eq!(git.show(&head, "dir"), None, "a folder is not a file");
        assert_eq!(
            git.show(&head, "dir/with space.txt").as_deref(),
            Some("spaced")
        );
        assert_eq!(git.show(&head, "missing 12 3.txt"), None);
        assert_eq!(git.show(&head, "empty.txt").as_deref(), Some(""));
        // The same process keeps answering after a miss.
        assert_eq!(git.show(&head, "a.txt").as_deref(), Some("one\ntwo\n"));
    }
}
