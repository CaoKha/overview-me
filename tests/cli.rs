#[allow(dead_code, reason = "only the Git fixture is needed here")]
#[path = "../src/testutil.rs"]
mod testutil;

use std::process::{Command, Output};

use testutil::TempRepo;

fn cli(repo: &TempRepo, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_overview-me"))
        .current_dir(repo.path())
        .args(args)
        .output()
        .expect("run overview-me")
}

fn stdout(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8 stdout")
}

#[cfg(unix)]
#[test]
fn wrapper_prints_installer_stderr_only_when_the_binary_is_missing() {
    use std::fs::{Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new("cli-wrapper");
    repo.write(
        "scripts/overview-me",
        include_str!("../scripts/overview-me"),
    );
    let installer = repo.path().join("scripts/ensure-cli.sh");
    repo.write(
        "scripts/ensure-cli.sh",
        "#!/usr/bin/env bash\necho installer-stdout\necho installer-stderr >&2\nexit 1\n",
    );
    set_permissions(installer, Permissions::from_mode(0o755)).expect("make installer executable");
    let run = || {
        Command::new("bash")
            .arg(repo.path().join("scripts/overview-me"))
            .output()
            .expect("run wrapper")
    };
    let failure = run();
    assert_eq!(failure.status.code(), Some(127));
    assert!(failure.stdout.is_empty());
    assert_eq!(
        failure.stderr,
        b"installer-stderr\noverview-me: the CLI could not be installed\n"
    );

    repo.write("bin/overview-me", "#!/usr/bin/env bash\necho cli-stdout\n");
    set_permissions(
        repo.path().join("bin/overview-me"),
        Permissions::from_mode(0o755),
    )
    .expect("make CLI executable");
    let success = run();
    assert!(success.stderr.is_empty());
    assert_eq!(stdout(success), "cli-stdout\n");
}

#[test]
fn path_creates_the_store() {
    let repo = TempRepo::new("cli-path");
    let head = repo.commit("initial");
    let store = repo.path().join(".git/overview-me");
    assert!(!store.exists());
    let path = stdout(cli(&repo, &["path"]));
    assert!(store.is_dir());
    let store = store.canonicalize().expect("resolve store");
    assert_eq!(
        path,
        format!("{}\n", store.join(format!("{head}.json")).display())
    );
}

#[test]
fn save_writes_store_files_from_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let repo = TempRepo::new("cli-save");
    let head = repo.commit("initial");
    let store = repo.path().join(".git/overview-me");
    for name in [
        format!("{head}.json"),
        format!("{head}.review.md"),
        "codebase.md".into(),
        "features/review-flow.md".into(),
        "features/review-flow.md".into(),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_overview-me"))
            .current_dir(repo.path())
            .args(["save", &name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("run save");
        let body = format!("saved {name}\n");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(body.as_bytes())
            .expect("write stdin");
        let output = stdout(child.wait_with_output().expect("save output"));
        let path = store.join(name);
        assert_eq!(
            output.trim_end(),
            path.canonicalize()
                .expect("resolve file")
                .to_str()
                .expect("path text")
        );
        assert_eq!(
            std::fs::read_to_string(path).expect("read saved file"),
            body
        );
    }
}

#[test]
fn save_refuses_names_outside_the_store_formats() {
    let repo = TempRepo::new("cli-save-invalid");
    for name in [
        "../x",
        "/tmp/codebase.md",
        "features/../codebase.md",
        "features/Bad_Slug.md",
        "short.json",
        "0123456789ABCDEF0123456789ABCDEF01234567.json",
    ] {
        let output = cli(&repo, &["save", name]);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("invalid store name"));
    }
    assert!(!repo.path().join(".git/overview-me").exists());
}

#[test]
fn validate_lists_files_outside_map_coverage() {
    let repo = TempRepo::new("cli-omitted");
    repo.write(".gitattributes", "generated.txt -diff\n");
    let base = repo.commit("base");
    repo.write("tests/a.rs", "#[test]\nfn smoke() {}\n");
    repo.write("logo.bin", "\0\x01\x02");
    repo.write("generated.txt", "generated\n");
    let head = repo.commit("head");
    repo.write("map.json", &format!(
        r#"{{"version":1,"base":"{base}","head":"{head}","criteria":[],"nodes":[],"edges":[],"tour":[]}}"#
    ));
    let output = stdout(cli(&repo, &["validate", "map.json"]));
    assert_eq!(
        output,
        "ok: 0 nodes, 0 tour stops, 0 criteria, 0 hunks covered\n\
         not in the map: 1 test file (tests/a.rs)\n\
         not in the map: 1 binary file (logo.bin)\n\
         not in the map: 1 generated file (generated.txt)\n"
    );
}

#[test]
fn ref_reports_overview_status_and_changed_paths() {
    let repo = TempRepo::new("cli-ref");
    repo.git(&["config", "diff.renames", "true"]);
    repo.write("auth/route.js", "export const route = true;\n");
    let old = repo.commit("initial");
    repo.git(&["branch", "-M", "main"]);
    std::fs::create_dir(repo.path().join("billing")).expect("create billing directory");
    repo.git(&["mv", "auth/route.js", "billing/route.js"]);
    repo.write("one.txt", "a\n");
    repo.write("two words.txt", "b\n");
    let head = repo.commit("advance main");
    repo.git(&["switch", "-qc", "feature", &old]);
    let divergent = repo.commit("feature work");

    let prefix = format!("ref main\nsha {head}\n");
    assert_eq!(stdout(cli(&repo, &["ref"])), prefix);
    let run = || stdout(cli(&repo, &["ref", "--file", "codebase.md"]));
    assert_eq!(run(), format!("{prefix}status new\n"));
    let write = |sha: &str| repo.write("codebase.md", &format!("# T\nmain · sha {sha} · date\n"));
    write(&head);
    assert_eq!(run(), format!("{prefix}status current\n"));
    write(&old);
    assert_eq!(
        run(),
        format!(
            "{prefix}status update\nold {old}\nchanged auth/route.js\nchanged billing/route.js\nchanged one.txt\nchanged two words.txt\n"
        )
    );
    for sha in [divergent, "1".repeat(40)] {
        write(&sha);
        assert_eq!(run(), format!("{prefix}status rebuild\nold {sha}\n"));
    }
}

#[test]
fn ref_rebuilds_an_overview_without_a_valid_header_sha() {
    let repo = TempRepo::new("cli-ref-invalid-header");
    let head = repo.commit("initial");
    repo.git(&["branch", "-M", "main"]);
    for text in ["# T\n", "# T\nmain · sha invalid · date\n"] {
        repo.write("codebase.md", text);
        assert_eq!(
            stdout(cli(&repo, &["ref", "--file", "codebase.md"])),
            format!("ref main\nsha {head}\nstatus rebuild\n")
        );
    }
}

#[test]
fn snapshot_reports_clean_and_dirty_trees() {
    let repo = TempRepo::new("cli-snapshot");
    let head = repo.commit("initial");
    let clean = cli(&repo, &["snapshot"]);
    assert_eq!(clean.status.code(), Some(1));
    assert!(clean.stdout.is_empty());
    assert_eq!(clean.stderr, b"nothing uncommitted\n");

    repo.write("new/a.txt", "a\n");
    repo.write("new/b.txt", "b\n");
    repo.git(&["add", "new/a.txt"]);
    let output = stdout(cli(&repo, &["snapshot"]));
    let sha = output
        .strip_prefix("head ")
        .and_then(|text| text.strip_suffix("\nfiles 2\n"))
        .expect("snapshot head and two files");
    assert_eq!(sha, repo.git(&["rev-parse", sha]));
    assert_eq!(repo.git(&["rev-parse", &format!("{sha}^")]), head);
}

#[test]
fn page_uses_custom_test_rules() {
    let repo = TempRepo::new("cli-page-rules");
    repo.write("app.js", "export const app = () => 1;\n");
    let base = repo.commit("base");
    repo.write("app.js", "export const app = () => 2;\n");
    repo.write("checks.js", "test('smoke', () => {});\n");
    let head = repo.commit("head");
    repo.write("custom-rules.json", r#"{"testGlobs":["checks.js"]}"#);
    repo.write(
        &format!("{head}.json"),
        &serde_json::json!({
            "version": 1, "base": base, "head": head,
            "criteria": [{
                "id": "REF-1", "text": "Update app", "status": "implemented",
                "tests": [{"file": "checks.js", "line": 1, "name": "smoke"}]
            }],
            "nodes": [{
                "id": "N1", "symbol": "app", "lane": "code", "risk": "skim",
                "caption": "Update the result", "criteria": ["REF-1"], "touchedByTest": false,
                "sites": [{"file": "app.js", "start": 1, "end": 1}]
            }],
            "edges": [], "tour": ["N1"]
        })
        .to_string(),
    );
    let md = format!("{head}.review.md");
    repo.write(&md, "# T\n");
    let out = stdout(cli(&repo, &["--rules", "custom-rules.json", "page", &md]));
    let html = std::fs::read_to_string(repo.path().join(out.trim_end())).expect("read page");
    assert!(html.contains("Not in the map: 1 test file (checks.js)"));
    assert!(html.contains("`checks.js:1` smoke (indirect)"));
}

#[test]
fn page_open_and_serve_conflict() {
    let repo = TempRepo::new("cli-page-open");
    let out = cli(&repo, &["page", "codebase.md", "--open", "--serve"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr.contains("'--open' cannot be used with '--serve'"),
        "{stderr}"
    );
}
