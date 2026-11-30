#![cfg(unix)]

#[allow(dead_code, reason = "only the Git fixture is needed here")]
#[path = "../src/testutil.rs"]
mod testutil;

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use testutil::TempRepo;

#[test]
fn inferred_pr_maps_the_pushed_head_and_reports_fallback() {
    let source = TempRepo::new("base-pr-source");
    let base = source.commit("base");
    source.git(&["branch", "-M", "main"]);
    let pushed_base = source.commit("advance main");
    source.git(&["switch", "-qc", "feature"]);
    source.write("a.txt", "pushed\n");
    let pushed = source.commit("pushed");
    source.git(&[
        "clone",
        "-q",
        "--bare",
        "--single-branch",
        "--branch",
        "main",
        ".",
        "origin.git",
    ]);
    source.git(&[
        "--git-dir=origin.git",
        "update-ref",
        "refs/pull/1/head",
        &pushed,
    ]);

    let repo = TempRepo::new("base-pr-local");
    let origin = source.path().join("origin.git");
    repo.git(&[
        "remote",
        "add",
        "origin",
        origin.to_str().expect("origin path"),
    ]);
    repo.git(&["fetch", "-q", "origin", "main"]);
    repo.git(&["switch", "-qc", "feature", &base]);
    repo.write("a.txt", "local\n");
    let local = repo.commit("local");
    repo.write("a.txt", "uncommitted\n");

    source.write(
        "bin/gh",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{{\"number\":1,\"baseRefName\":\"main\",\"headRefOid\":\"{pushed}\"}}'\n"
        ),
    );
    fs::set_permissions(
        source.path().join("bin/gh"),
        fs::Permissions::from_mode(0o755),
    )
    .expect("make fake gh executable");
    let path = env::join_paths(
        std::iter::once(source.path().join("bin"))
            .chain(env::split_paths(&env::var_os("PATH").expect("PATH"))),
    )
    .expect("prepend fake gh to PATH");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_overview-me"))
            .current_dir(repo.path())
            .env("PATH", &path)
            .arg("base")
            .args(args)
            .output()
            .expect("run overview-me base")
    };

    let output = run(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "base {pushed_base}\nhead {pushed}\nmode pr\nagainst origin/main\npr 1\nlocal {local}\nlocal-base {base}\n"
        )
    );
    source.git(&[
        "--git-dir=origin.git",
        "update-ref",
        "-d",
        "refs/pull/1/head",
    ]);
    let output = run(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("base {base}\nhead {local}\nmode pr\nagainst origin/main\npr 1\nstale {pushed}\n")
    );
    assert!(!run(&["1"]).status.success());
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), local);
    assert_eq!(
        fs::read_to_string(repo.path().join("a.txt")).expect("read working file"),
        "uncommitted\n"
    );
}
