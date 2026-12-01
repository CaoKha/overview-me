use super::*;
use crate::testutil::{TempRepo, check_generated, check_schema};

fn checker_present() -> bool {
    use std::io::ErrorKind;
    use std::process::Command;
    match Command::new("everystate").arg("--version").output() {
        Ok(out) => {
            assert!(out.status.success(), "everystate --version failed");
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
            eprintln!("skipped: everystate is missing from PATH");
            false
        }
        Err(e) => panic!("everystate must be on PATH: {e}"),
    }
}

/// A cron job settles pending charges older than a cutoff and credits a wallet; another process
/// inserts charges stamped at its transaction start.
fn fixture(tag: &str) -> (TempRepo, String, String) {
    let repo = TempRepo::new(tag);
    repo.write(
        "src/schema.ts",
        "const app = pgSchema('app')
export const charges = app.table('charges', {
  id: serial('id'),
  status: text('status'),
  amount: integer('amount'),
  createdAt: timestamp('created_at').defaultNow(),
})
export const wallets = app.table('wallets', {
  balance: integer('balance'),
})
",
    );
    let base = repo.commit("schema");
    repo.write(
        "src/settle.ts",
        "import { charges, wallets } from './schema'
const isPending = (cutoff: Date) => and(eq(charges.status, 'pending'), lt(charges.createdAt, cutoff))
export const settleCharges = (cutoff: Date) =>
  postgres.transaction(async (tx) => {
    const rows = await tx.select().from(charges).where(isPending(cutoff)).for('update')
    await tx.update(charges).set({ status: 'settled' }).where(and(inArray(charges.id, ids(rows)), eq(charges.status, 'pending')))
    await tx.update(wallets).set({ balance: add(wallets.balance, total(rows)) })
  })
",
    );
    repo.write(
        "src/job.ts",
        "import { settleCharges } from './settle'
export const settleJob = () => cronJob({ cron: '0 0 * * *', run: () => settleCharges(new Date()).pipe(Effect.retry({ times: 1 })) })
",
    );
    repo.write(
        "src/charge.ts",
        "import { charges } from './schema'
export const createCharge = (amount: number) =>
  postgres.transaction(async (tx) => {
    await tx.insert(charges).values({ amount, status: 'pending' })
  })
",
    );
    repo.write("scripts/seed.ts", "export const seed = () => postgres.transaction(async (tx) => tx.update(charges).set({ status: 'settled' }))\n");
    let head = repo.commit("work");
    (repo, base, head)
}

/// What the model writes into the fixture's regions.
fn fills() -> BTreeMap<String, String> {
    [
        ("state", r#"VARIABLES status, createdAt, visible, staged, balance, settles, cutoff, picked, finished
StateVars == <<status, createdAt, visible, staged, balance, settles, cutoff, picked, finished>>
StateInit == /\ status = "none" /\ createdAt = 0 /\ visible = FALSE /\ staged = [p \in Procs |-> FALSE]
             /\ balance = 0 /\ settles = 0 /\ cutoff = [p \in Procs |-> 0] /\ picked = [p \in Procs |-> FALSE] /\ finished = {}
StateTypeOK == /\ status \in {"none", "pending", "settled"} /\ createdAt \in 0..MaxClock /\ visible \in BOOLEAN
               /\ staged \in [Procs -> BOOLEAN] /\ balance \in 0..3 /\ settles \in 0..3
               /\ cutoff \in [Procs -> 0..MaxClock] /\ picked \in [Procs -> BOOLEAN] /\ finished \subseteq Procs"#),
        ("createCharge_1_insertcharges", r#"  /\ status' = "pending" /\ createdAt' = txStart[p]
  /\ UNCHANGED <<visible, staged, balance, settles, cutoff, picked, finished>>"#),
        ("createCharge_commit1", r#"  /\ visible' = TRUE
  /\ UNCHANGED <<status, createdAt, staged, balance, settles, cutoff, picked, finished>>"#),
        ("createCharge_undo", r#"  /\ status' = IF visible THEN status ELSE "none"
  /\ UNCHANGED <<createdAt, visible, staged, balance, settles, cutoff, picked, finished>>"#),
        ("settleJob_1_selectcharges_and2", r#"  /\ cutoff' = [cutoff EXCEPT ![p] = txStart[p]]
  /\ LET pick == visible /\ status = "pending" /\ createdAt < txStart[p] IN
       /\ picked' = [picked EXCEPT ![p] = pick]
       /\ staged' = [staged EXCEPT ![p] = pick]
  /\ UNCHANGED <<status, createdAt, visible, balance, settles, finished>>"#),
        ("settleJob_commit1", r#"  /\ IF staged[p] THEN status' = "settled" /\ settles' = settles + 1 /\ balance' = balance + 1
                   ELSE UNCHANGED <<status, settles, balance>>
  /\ finished' = finished \cup {p}
  /\ staged' = [staged EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<createdAt, visible, cutoff, picked>>"#),
        ("settleJob_undo", r#"  /\ staged' = [staged EXCEPT ![p] = FALSE] /\ picked' = [picked EXCEPT ![p] = FALSE]
  /\ UNCHANGED <<status, createdAt, visible, balance, settles, cutoff, finished>>"#),
        ("SettledAtMostOnce", "  settles <= 1"),
        ("BalanceMatchesSettled", "  balance = settles"),
        ("WindowCovers", r#"  \A p \in finished: (visible /\ createdAt < cutoff[p]) => status = "settled""#),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), format!("{v}\n")))
    .collect()
}

fn spec_path(repo: &TempRepo, head: &str) -> PathBuf {
    repo.path()
        .join(".git/overview-me")
        .join(format!("{head}.fv"))
}

/// Add 30 steps to the fixture's 11 regions.
fn large_fixture(tag: &str) -> (TempRepo, String, String) {
    let (repo, base, _) = fixture(tag);
    let reads = "    await tx.select().from(charges)\n".repeat(30);
    let settle = fs::read_to_string(repo.path().join("src/settle.ts")).expect("settle");
    let settle = settle.replace("    const rows", &format!("{reads}    const rows"));
    repo.write("src/settle.ts", &settle);
    let head = repo.commit("add reads");
    (repo, base, head)
}

#[test]
fn extract_writes_spec_for_an_oversize_plan_without_a_reason() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = large_fixture("fv-too-big");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    assert!(root.join("g1/G1.tla").is_file());
    let map_path = root.join("fv-map.json");
    let map: FvMap = read_json(&map_path).expect("map");
    let groups = build(&git, &rules, &base, &head, &map.plans).expect("build");
    assert_eq!(
        validate(&git, &root, &groups, &map).expect("validate"),
        [
            r#"plan g1: 41 regions to fill, over the cap of 40: drop statements the promises do not read or merge steps the code makes atomic, then rerun fv extract; or set "oversize": "<reason>" in the plan"#
        ],
    );
    for command in [
        Command::Validate {
            map: map_path.clone(),
        },
        Command::Check {
            map: map_path.clone(),
            groups: Vec::new(),
        },
        Command::Render {
            map: map_path.clone(),
            fresh: false,
            groups: Vec::new(),
        },
    ] {
        assert!(!run(&git, &rules, command).expect("reject the plan"));
    }
}

#[test]
fn extract_writes_an_oversize_group_with_a_reason() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = large_fixture("fv-allow-oversize");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let extract = || extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    extract();
    let root = spec_path(&repo, &head);
    let map_path = root.join("fv-map.json");
    let mut map: FvMap = read_json(&map_path).expect("map");
    map.plans[0].oversize = Some("The charge reads need separate steps.".into());
    write_json(&map_path, &map).expect("map");
    extract();
    let spec = fs::read_to_string(root.join("g1/G1.tla")).expect("spec");
    assert_eq!(skeleton::regions(&spec).1.len(), MAX_HOLES + 1);
    let groups = build(&git, &rules, &base, &head, &map.plans).expect("build");
    assert!(groups[0].problems.is_empty(), "{:?}", groups[0].problems);
}

#[test]
fn schema_and_promise_reference_are_up_to_date() {
    check_schema::<FvMap>("schema/fv-map.schema.json");
    let mut md = String::from(
        "# fv-overview promise kinds\n\nGenerated from `fv-promises.json` by `cargo test` (`UPDATE_SCHEMA=1` rewrites it). `fv extract` suggests a promise when the group's code has its facts; the model writes its formula. `Terminates` is written by the CLI when a transaction has a lock timeout.\n\n| Promise | Severity | Suggested when | Promise text | Hint for the formula |\n| --- | --- | --- | --- | --- |\n",
    );
    for k in kinds().expect("kinds parse") {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            k.name,
            k.severity.label().to_lowercase(),
            k.when,
            k.text,
            k.hint
        ));
    }
    check_generated("references/fv-promises.md", &md);
}

#[test]
fn builds_the_same_skeleton_from_the_changed_processes() {
    let (repo, base, head) = fixture("fv-build");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let groups = build(&git, &rules, &base, &head, &[]).expect("build");
    let again = build(&git, &rules, &base, &head, &[]).expect("build");
    assert_eq!(groups.len(), 1);
    let g = &groups[0];
    assert_eq!(g.skeleton, again[0].skeleton);
    assert_eq!(
        serde_json::to_string(g).ok(),
        serde_json::to_string(&again[0]).ok()
    );
    let roots: Vec<_> = g
        .processes
        .iter()
        .map(|p| (p.source.cite.symbol.as_str(), p.copies, p.retries))
        .collect();
    assert_eq!(
        roots,
        [("createCharge", 1, 0), ("settleJob", 2, 1)],
        "the seed script is skipped"
    );
    let guards: Vec<_> = g.guards.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(guards, ["Lock_settleJob_1_selectcharges_and2",]);
    let promises: Vec<_> = g.promises.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        promises,
        ["SettledAtMostOnce", "BalanceMatchesSettled", "WindowCovers"]
    );
    // The helper-wrapped cutoff counts, and the step order follows the code.
    assert!(g.skeleton.contains("settleJob_1_selectcharges_and2(p) ==\n  /\\ pc[p] = \"settleJob_1_selectcharges_and2\"\n  /\\ Lock_settleJob_1_selectcharges_and2 => Free(\"charges\", p)"));
    assert!(
        g.skeleton.contains("\"settleJob\" :> 1"),
        "the cron retry is a bound"
    );
}

#[test]
fn validate_rejects_skeleton_edits_empty_regions_and_unused_rechecks() {
    let (repo, base, head) = fixture("fv-validate");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let groups = build(&git, &rules, &base, &head, &[]).expect("build");
    let root = spec_path(&repo, &head);
    fs::create_dir_all(root.join("g1")).expect("dir");
    let map = FvMap {
        base,
        head,
        assumptions: Vec::new(),
        also: Vec::new(),
        plans: Vec::new(),
        replays: Vec::new(),
    };
    let write = |text: &str| fs::write(root.join(groups[0].spec()), text).expect("write");
    let problems = |text: &str| {
        write(text);
        validate(&git, &root, &groups, &map).expect("validate")
    };
    let filled = skeleton::fill(&groups[0].skeleton, &fills());
    assert_eq!(problems(&filled), Vec::<String>::new());
    assert!(
        problems(&groups[0].skeleton)
            .iter()
            .any(|p| p.contains("region `state` is empty"))
    );
    let edited = filled.replace("MaxClock == 2", "MaxClock == 1");
    assert!(
        problems(&edited)
            .iter()
            .any(|p| p.contains("outside the fill regions"))
    );
    // A recheck that starts its own step is a guard, and its effect must use it.
    let mut split = groups[0].plan.clone();
    split
        .processes
        .iter_mut()
        .find(|p| p.root == "settleJob")
        .expect("settle job")
        .steps = vec![
        vec!["settleJob#1".into()],
        vec!["settleJob#2".into(), "settleJob#3".into()],
    ];
    let split = build(&git, &rules, &map.base, &map.head, &[split]).expect("build");
    assert!(split[0].problems.is_empty(), "{:?}", split[0].problems);
    assert!(
        split[0]
            .guards
            .iter()
            .any(|g| g.name == "Recheck_settleJob_2_updatecharges_and1")
    );
    let mut step_fills = fills();
    step_fills.insert(
        "settleJob_2_updatecharges_and1".into(),
        "  /\\ UNCHANGED StateVars \\* ignores Recheck_settleJob_2_updatecharges_and1\n".into(),
    );
    fs::write(
        root.join(split[0].spec()),
        skeleton::fill(&split[0].skeleton, &step_fills),
    )
    .expect("write");
    assert!(
        validate(&git, &root, &split, &map)
            .expect("validate")
            .iter()
            .any(|p| p.contains("must use Recheck_settleJob_2_updatecharges_and1")),
        "a recheck named only in a comment does not count"
    );
    assert!(
        problems(&filled.replace("settles <= 1", "TRUE"))
            .iter()
            .any(|p| p.contains("SettledAtMostOnce is TRUE"))
    );
}

#[test]
fn regions_round_trip() {
    let text = "a\n  \\* fill x: hint\n  body\n  \\* end x\nb\n";
    let (skeleton, fills) = skeleton::regions(text);
    assert_eq!(skeleton, "a\n  \\* fill x: hint\n  \\* end x\nb\n");
    assert_eq!(fills["x"], "  body\n");
    assert_eq!(skeleton::fill(&skeleton, &fills), text);
    assert!(!skeleton::filled("  \\* only a comment\n"));
}

#[test]
fn end_to_end_finds_the_cutoff_race_and_reuses_results() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-e2e");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let spec = root.join("g1/G1.tla");
    let filled = skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills());
    fs::write(&spec, filled).expect("fill");
    let map_path = root.join("fv-map.json");
    let check = || {
        run(
            &git,
            &rules,
            Command::Check {
                map: map_path.clone(),
                groups: Vec::new(),
            },
        )
        .expect("check")
    };
    assert!(check(), "no model error");
    let results: serde_json::Value = read_json(&root.join("results.json")).expect("results");
    let exit = |key: &str| results[key]["verdict"]["exit"].as_i64();
    assert_eq!(exit("g1/G1.SettledAtMostOnce.cfg"), Some(0));
    assert_eq!(exit("g1/G1.BalanceMatchesSettled.cfg"), Some(0));
    assert_eq!(
        exit("g1/G1.WindowCovers.cfg"),
        Some(12),
        "a charge begun before the cutoff commits after the select"
    );
    assert_eq!(
        exit("g1/G1.no-guards.SettledAtMostOnce.cfg"),
        Some(12),
        "without the lock and recheck a charge settles twice"
    );
    let bytes = fs::read(root.join("results.json")).expect("results");
    assert!(check());
    assert_eq!(
        fs::read(root.join("results.json")).expect("results"),
        bytes,
        "a rerun reuses every result"
    );
    assert!(
        run(
            &git,
            &rules,
            Command::Render {
                map: map_path.clone(),
                fresh: false,
                groups: Vec::new(),
            }
        )
        .expect("render")
    );
    let report = fs::read_to_string(root.join("report.md")).expect("report");
    assert!(report.contains("| `WindowCovers` · g1<br>") && report.contains("✗ violated, low"));
    assert!(report.contains("## Finding 1: WindowCovers in g1\n\n**low** "));
    assert!(
        report.contains("**The promise breaks here.**"),
        "the step that breaks the promise is marked"
    );
    assert!(report.contains("**Model only:** no run of the real code"));
    let trace = report
        .split("(`trace ")
        .nth(1)
        .and_then(|rest| rest.get(..12))
        .expect("trace id")
        .to_owned();
    // The replay schedule: every step in order, each wait point on a step of another process.
    let schedule: serde_json::Value =
        read_json(&root.join("g1/WindowCovers.schedule.json")).expect("schedule");
    assert_eq!(schedule["trace"], trace.as_str());
    let steps = schedule["steps"].as_array().expect("steps");
    assert!(
        !steps.is_empty()
            && !schedule["processes"]
                .as_array()
                .expect("processes")
                .is_empty()
    );
    assert_eq!(schedule["breaksAt"].as_u64(), Some(steps.len() as u64));
    // The fixture holds every model value, those no step changes included, and no bookkeeping.
    let start = schedule["start"].as_object().expect("start");
    let changed: std::collections::BTreeSet<&String> = steps
        .iter()
        .flat_map(|s| s["changes"].as_object().into_iter().flatten())
        .map(|(k, _)| k)
        .collect();
    assert!(start.keys().any(|k| !changed.contains(k)), "{start:?}");
    assert!(!start.contains_key("pc") && !start.contains_key("holder"));
    for step in steps {
        let n = step["n"].as_u64().expect("n");
        if let Some(w) = step["waitFor"].as_u64() {
            assert!(w < n, "{step}");
            assert_ne!(steps[w as usize - 1]["process"], step["process"], "{step}");
        }
        if step["kind"] == "statement" {
            assert!(
                step["code"][0]
                    .as_str()
                    .is_some_and(|c| c.starts_with("src/")),
                "{step}"
            );
        }
    }
    // A replay counts for the trace it followed; one of another trace is ignored.
    let replayed = |entries: serde_json::Value| {
        let mut map: serde_json::Value = read_json(&map_path).expect("map");
        map["replays"] = entries;
        fs::write(&map_path, map.to_string()).expect("map");
        run(
            &git,
            &rules,
            Command::Render {
                map: map_path.clone(),
                fresh: true,
                groups: Vec::new(),
            },
        )
        .map(|_| fs::read_to_string(root.join("report.md")).expect("report"))
    };
    let entry = |trace: &str, reproduced: bool| {
        serde_json::json!({
            "group": "g1", "promise": "WindowCovers", "trace": trace, "reproduced": reproduced,
            "test": "test/cutoff.test.ts:12", "command": "npm test -- cutoff"
        })
    };
    // A schedule of a trace that no longer exists is removed by the next render.
    fs::write(root.join("g1/Gone.schedule.json"), "{}").expect("stale schedule");
    let report = replayed(serde_json::json!([entry("000000000000", false)])).expect("render");
    assert!(!root.join("g1/Gone.schedule.json").exists());
    assert!(root.join("g1/WindowCovers.schedule.json").exists());
    assert!(report.contains("## Finding 1"), "a stale replay is ignored");
    let report = replayed(serde_json::json!([entry(&trace, true)])).expect("render");
    assert!(report.contains("**Reproduced** in the real code by test/cutoff.test.ts:12"));
    let report = replayed(serde_json::json!([entry(&trace, false)])).expect("render");
    assert!(
        !report.contains("## Finding 1"),
        "a refuted violation is no finding"
    );
    assert!(report.contains("⚠ model error: the real code holds"));
    assert!(report.contains("1 promise has no verdict yet."));
    assert!(report.contains("## Model errors\n\n- `WindowCovers` in g1 is violated in the model"));
    assert!(
        replayed(serde_json::json!([
            entry(&trace, false),
            entry(&trace, true)
        ]))
        .is_err(),
        "two replays of one trace are refused"
    );
}

#[test]
fn from_marks_only_fills_whose_cited_lines_changed() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-from");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let spec = spec_path(&repo, &head).join("g1/G1.tla");
    fs::write(
        &spec,
        skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills()),
    )
    .expect("fill");
    let source = fs::read_to_string(repo.path().join("src/charge.ts")).expect("source");
    repo.write(
        "src/charge.ts",
        &source.replace(
            "{ amount, status: 'pending' }",
            "{ amount, status: 'pending', note: '' }",
        ),
    );
    let next = repo.commit("change the insert");
    extract(&git, &rules, &base, &next, Some(&head), false, &[]).expect("extract --from");
    let text = fs::read_to_string(spec_path(&repo, &next).join("g1/G1.tla")).expect("spec");
    let (_, carried) = skeleton::regions(&text);
    let stale: Vec<_> = carried
        .iter()
        .filter(|(_, b)| b.contains(skeleton::STALE))
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(stale, ["createCharge_1_insertcharges"]);
    assert_eq!(
        carried["settleJob_commit1"],
        fills()["settleJob_commit1"],
        "other fills carry over"
    );
}

#[test]
fn plans_merge_atomic_steps_and_reject_what_could_hide_a_race() {
    let (repo, base, head) = fixture("fv-plan");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let groups = build(&git, &rules, &base, &head, &[]).expect("build");
    let draft = groups[0].plan.clone();
    let settle = draft
        .processes
        .iter()
        .find(|p| p.root == "settleJob")
        .expect("settle job");
    assert_eq!(
        settle.steps,
        [["settleJob#1", "settleJob#2", "settleJob#3"]],
        "lock, settle and credit are one step"
    );
    assert!(groups[0].problems.is_empty());
    let with = |edit: &dyn Fn(&mut PlannedProcess)| {
        let mut plan = draft.clone();
        edit(
            plan.processes
                .iter_mut()
                .find(|p| p.root == "settleJob")
                .expect("settle job"),
        );
        build(&git, &rules, &base, &head, &[plan])
            .expect("build")
            .remove(0)
            .problems
    };
    let split = with(&|p| {
        p.steps = vec![
            vec!["settleJob#1".into()],
            vec!["settleJob#2".into(), "settleJob#3".into()],
        ]
    });
    assert!(
        split.is_empty(),
        "splitting a step is always allowed: {split:?}"
    );
    let reordered = with(&|p| {
        p.steps = vec![
            vec!["settleJob#2".into(), "settleJob#1".into()],
            vec!["settleJob#3".into()],
        ]
    });
    assert!(
        reordered.iter().any(|e| e.contains("not consecutive")),
        "{reordered:?}"
    );
    let lock = with(&|p| {
        p.steps = vec![vec!["settleJob#2".into(), "settleJob#3".into()]];
        p.dropped
            .insert("settleJob#1".into(), "the lock does not matter".into());
    });
    assert!(
        lock.iter().any(|e| e.contains("cannot be dropped")),
        "{lock:?}"
    );
    let credit = with(&|p| {
        p.steps = vec![vec!["settleJob#1".into(), "settleJob#2".into()]];
        p.dropped
            .insert("settleJob#3".into(), "credits are fine".into());
    });
    assert!(
        credit.iter().any(|e| e.contains("cannot be dropped")),
        "the job runs twice, so its writes matter: {credit:?}"
    );
}

#[test]
fn an_unnamed_liveness_violation_belongs_to_the_configs_property() {
    let config = Config {
        group: "g1".into(),
        module: "G1".into(),
        file: "G1.Terminates.cfg".into(),
        text: String::new(),
        kind: ConfigKind::Main {
            promise: "Terminates".into(),
        },
    };
    let verdict: results::Verdict = serde_json::from_value(serde_json::json!({
        "exit": 13, "status": "liveness", "name": null, "distinct": 1, "generated": 1,
        "trace": [{"action": null, "state": {}}]
    }))
    .expect("verdict");
    assert!(
        verdict.valid_for(&config),
        "everystate names no property for a liveness violation"
    );
}

#[test]
fn checking_one_group_keeps_the_others_results() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-group");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let spec = root.join("g1/G1.tla");
    let filled = skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills());
    fs::write(&spec, filled).expect("fill");
    let map = root.join("fv-map.json");
    let check = |groups: Vec<String>| {
        run(
            &git,
            &rules,
            Command::Check {
                map: map.clone(),
                groups,
            },
        )
    };
    assert!(check(Vec::new()).expect("check"));
    // Another group's recorded result stays when only g1 is checked.
    let file = root.join("results.json");
    let mut results: serde_json::Value = read_json(&file).expect("results");
    let kept = results["g1/G1.SettledAtMostOnce.cfg"].clone();
    results["g9/G9.Other.cfg"] = kept;
    fs::write(&file, results.to_string()).expect("results");
    assert!(check(vec!["g1".into()]).expect("check g1"));
    let after: serde_json::Value = read_json(&file).expect("results");
    assert!(
        after.get("g9/G9.Other.cfg").is_some(),
        "the other group's result is kept"
    );
    assert!(
        check(vec!["g7".into()]).is_err(),
        "an unknown group is an error"
    );
}
