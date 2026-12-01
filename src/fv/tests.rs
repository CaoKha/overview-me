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
        ("createCharge_insertcharges", r#"  /\ status' = "pending" /\ createdAt' = txStart[p]
  /\ UNCHANGED <<visible, staged, balance, settles, cutoff, picked, finished>>"#),
        ("createCharge_commit1", r#"  /\ visible' = TRUE
  /\ UNCHANGED <<status, createdAt, staged, balance, settles, cutoff, picked, finished>>"#),
        ("createCharge_undo", r#"  /\ status' = IF visible THEN status ELSE "none"
  /\ UNCHANGED <<createdAt, visible, staged, balance, settles, cutoff, picked, finished>>"#),
        ("settleJob_selectcharges_updatecharges_updatewallets", r#"  /\ cutoff' = [cutoff EXCEPT ![p] = txStart[p]]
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

#[test]
fn schema_and_promise_reference_are_up_to_date() {
    check_schema::<FvMap>("schema/fv-map.schema.json");
    check_schema::<super::living::Model>("schema/fv-model.schema.json");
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
    assert_eq!(
        guards,
        ["Lock_settleJob_selectcharges_updatecharges_updatewallets",]
    );
    let promises: Vec<_> = g.promises.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        promises,
        ["SettledAtMostOnce", "BalanceMatchesSettled", "WindowCovers"]
    );
    // The helper-wrapped cutoff counts, and the step order follows the code.
    assert!(g.skeleton.contains("settleJob_selectcharges_updatecharges_updatewallets(p) ==\n  /\\ pc[p] = \"settleJob_selectcharges_updatecharges_updatewallets\"\n  /\\ Lock_settleJob_selectcharges_updatecharges_updatewallets => Free(\"charges\", p)"));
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
            .any(|g| g.name == "Recheck_settleJob_updatecharges_updatewallets")
    );
    let mut step_fills = fills();
    step_fills.insert(
        "settleJob_updatecharges_updatewallets".into(),
        "  /\\ UNCHANGED StateVars \\* ignores Recheck_settleJob_updatecharges_updatewallets\n"
            .into(),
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
            .any(|p| p.contains("must use Recheck_settleJob_updatecharges_updatewallets")),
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
    let report = replayed(serde_json::json!([entry("000000000000", false)])).expect("render");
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
    assert_eq!(stale, ["createCharge_insertcharges"]);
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
        [[
            "settleJob#select:charges",
            "settleJob#update:charges",
            "settleJob#update:wallets"
        ]],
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
fn plans_keep_their_statements_when_code_is_added_before_them() {
    let (repo, base, head) = fixture("fv-stable-ids");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let plan = build(&git, &rules, &base, &head, &[]).expect("build")[0]
        .plan
        .clone();
    // A new read at the top of the settle transaction shifts every position after it.
    let source = fs::read_to_string(repo.path().join("src/settle.ts")).expect("source");
    repo.write(
        "src/settle.ts",
        &source.replace(
            "    const rows = await tx.select()",
            "    const cap = await tx.select().from(wallets)\n    const rows = await tx.select()",
        ),
    );
    let next = repo.commit("read the wallets first");
    let groups = build(&git, &rules, &base, &next, &[plan]).expect("build");
    assert_eq!(
        groups[0].problems,
        ["plan g1: settleJob#select:wallets is neither planned nor dropped"],
        "the planned statements still resolve; only the new one needs a decision"
    );
}

#[test]
fn a_new_push_keeps_the_edited_plan() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-carry-plan");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let map_path = spec_path(&repo, &head).join("fv-map.json");
    let mut map: FvMap = read_json(&map_path).expect("map");
    // The model drops a promise the draft suggested.
    let kept = map.plans[0].promises.len() - 1;
    map.plans[0].promises.truncate(kept);
    let edited = map.plans[0].clone();
    write_json(&map_path, &map).expect("map");
    let source = fs::read_to_string(repo.path().join("src/settle.ts")).expect("source");
    repo.write("src/settle.ts", &format!("{source}\n// a comment\n"));
    let next = repo.commit("touch settle");
    extract(&git, &rules, &base, &next, Some(&head), false, &[]).expect("extract --from");
    let carried: FvMap = read_json(&spec_path(&repo, &next).join("fv-map.json")).expect("map");
    assert_eq!(
        carried.plans[0], edited,
        "the edited plan carries to the new head"
    );
}

#[test]
fn a_statement_dropped_under_both_ids_is_dropped_twice() {
    let (repo, base, head) = fixture("fv-dropped-twice");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let mut plan = build(&git, &rules, &base, &head, &[]).expect("build")[0]
        .plan
        .clone();
    let create = plan
        .processes
        .iter_mut()
        .find(|p| p.root == "createCharge")
        .expect("create charge");
    create.steps.clear();
    for id in ["createCharge#insert:charges", "createCharge#1"] {
        create.dropped.insert(id.into(), "test".into());
    }
    let groups = build(&git, &rules, &base, &head, &[plan]).expect("build");
    assert!(
        groups[0]
            .problems
            .iter()
            .any(|p| p.contains("createCharge#1 is dropped twice")
                || p.contains("createCharge#insert:charges is dropped twice")),
        "{:?}",
        groups[0].problems
    );
}

#[test]
fn a_split_group_starts_afresh_and_old_positions_become_stable_ids() {
    let set = |items: &[&str]| -> std::collections::BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    };
    // One old group split into two: neither new group may take its plan and fills.
    let old = vec![("g1".to_owned(), set(&["a.ts::job", "b.ts::run"]))];
    let new = vec![
        ("g1".to_owned(), set(&["a.ts::job"])),
        ("g2".to_owned(), set(&["b.ts::run"])),
    ];
    assert!(super::pair_up(&new, &old).is_empty());
    // An unchanged group pairs with itself.
    let same = vec![("g1".to_owned(), set(&["a.ts::job", "b.ts::run"]))];
    assert_eq!(super::pair_up(&same, &old)["g1"], "g1");
    // `job#2` in an older map is the second update of accounts at the previous head.
    let sts = vec![
        (
            "job#1".to_owned(),
            "update".to_owned(),
            "accounts".to_owned(),
        ),
        (
            "job#2".to_owned(),
            "update".to_owned(),
            "accounts".to_owned(),
        ),
    ];
    assert_eq!(super::stable_rest(&sts, "2"), "update:accounts#2");
    assert_eq!(super::stable_rest(&sts, "1"), "update:accounts");
    assert_eq!(
        super::stable_rest(&sts, "update:accounts"),
        "update:accounts"
    );
}

#[test]
fn adopt_keeps_a_checked_group_in_the_repo() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-adopt");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let spec = root.join("g1/G1.tla");
    let filled = skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills());
    fs::write(&spec, filled).expect("fill");
    let map = root.join("fv-map.json");
    assert!(
        run(
            &git,
            &rules,
            Command::Check {
                map: map.clone(),
                groups: Vec::new()
            }
        )
        .expect("check")
    );
    let adopt = |update: bool, accept: &[&str], retire: &[&str]| {
        run(
            &git,
            &rules,
            Command::Adopt {
                map: map.clone(),
                group: "g1".into(),
                name: "charge-settlement".into(),
                update,
                accept: accept.iter().map(|s| (*s).to_owned()).collect(),
                retire: retire.iter().map(|s| (*s).to_owned()).collect(),
            },
        )
    };
    // A first adoption never replaces a spec that is already there.
    let taken = repo.path().join("fv/charge-settlement");
    fs::create_dir_all(&taken).expect("dir");
    fs::write(taken.join("ChargeSettlement.tla"), "mine").expect("spec");
    let err = adopt(false, &["WindowCovers=why"], &[]).expect_err("spec in the way");
    assert!(err.to_string().contains("is not part of a model"), "{err}");
    fs::remove_file(taken.join("ChargeSettlement.tla")).expect("remove");
    // WindowCovers is violated in this fixture: it needs an accepted reason.
    let err = adopt(false, &[], &[]).expect_err("unaccepted violation");
    assert!(
        err.to_string()
            .contains("violated, not accepted: WindowCovers"),
        "{err}"
    );
    assert!(adopt(false, &["WindowCovers=the sweep reruns hourly"], &[]).expect("adopt"));
    let dir = repo.path().join("fv/charge-settlement");
    let model: serde_json::Value = read_json(&dir.join("model.json")).expect("model");
    assert_eq!(model["verifiedAt"], head.as_str());
    assert_eq!(model["accepted"]["WindowCovers"], "the sweep reruns hourly");
    assert_eq!(model["plan"]["group"], "charge-settlement");
    let tla = fs::read_to_string(dir.join("ChargeSettlement.tla")).expect("spec");
    assert!(tla.contains("MODULE ChargeSettlement"));
    assert_eq!(model["base"], base.as_str());
    assert_eq!(model["group"], "g1");
    assert!(model["cites"].as_object().is_some_and(|c| !c.is_empty()));
    assert!(
        model["plan"]["processes"].to_string().contains("#update:"),
        "steps are saved with stable ids"
    );
    // A passing promise cannot be accepted, and other files in the folder are left alone.
    let err = adopt(true, &["SettledAtMostOnce=why"], &[]).expect_err("not violated");
    assert!(err.to_string().contains("not violated"), "{err}");
    fs::write(dir.join("Notes.tla"), "notes").expect("other file");
    // A second adopt replaces only with --update.
    assert!(adopt(false, &[], &[]).is_err());
    assert!(adopt(true, &[], &[]).expect("update keeps the accepted reason"));
    // A promise leaves the model only by being retired.
    let mut m: serde_json::Value = read_json(&map).expect("map");
    let promises = m["plans"][0]["promises"].as_array_mut().expect("promises");
    promises.retain(|p| p != "BalanceMatchesSettled");
    fs::write(&map, m.to_string()).expect("map");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    assert!(
        run(
            &git,
            &rules,
            Command::Check {
                map: map.clone(),
                groups: Vec::new()
            }
        )
        .expect("check")
    );
    let err = adopt(true, &[], &[]).expect_err("dropped promise");
    assert!(
        err.to_string().contains("--retire BalanceMatchesSettled"),
        "{err}"
    );
    assert!(
        adopt(
            true,
            &[],
            &["BalanceMatchesSettled=covered by the ledger model"]
        )
        .expect("retire")
    );
    let model: serde_json::Value = read_json(&dir.join("model.json")).expect("model");
    assert_eq!(
        model["retired"]["BalanceMatchesSettled"],
        "covered by the ledger model"
    );
    assert!(
        dir.join("Notes.tla").exists(),
        "adopt writes only its own files"
    );
    // An adopt killed mid-swap left the old folder aside and its lock file behind: the next
    // adopt is not blocked, puts the model back and updates it.
    let aside = repo.path().join("fv/.charge-settlement.prev");
    fs::rename(&dir, &aside).expect("interrupt");
    assert!(
        adopt(true, &[], &[]).expect("recover"),
        "recovery through adopt"
    );
    assert!(dir.join("model.json").exists() && !aside.exists());
}

#[test]
fn a_whole_tree_build_finds_every_process() {
    // fv ci's fallback when the changes since a model's base no longer reach its processes.
    let (repo, _, head) = fixture("fv-empty-base");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let empty = git
        .run(&["hash-object", "-t", "tree", "/dev/null"])
        .expect("empty tree");
    let groups = build(&git, &rules, empty.trim(), &head, &[]).expect("build");
    assert!(groups.iter().any(|g| {
        g.candidates
            .iter()
            .any(|c| c.origin.ends_with("::settleJob"))
    }));
}

#[test]
fn ci_rechecks_a_living_model_on_later_commits() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-ci");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let spec = root.join("g1/G1.tla");
    let filled = skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills());
    fs::write(&spec, filled).expect("fill");
    let map = root.join("fv-map.json");
    let check = Command::Check {
        map: map.clone(),
        groups: Vec::new(),
    };
    assert!(run(&git, &rules, check).expect("check"));
    let adopt = Command::Adopt {
        map,
        group: "g1".into(),
        name: "charge-settlement".into(),
        update: false,
        accept: vec!["WindowCovers=the sweep reruns hourly".into()],
        retire: Vec::new(),
    };
    assert!(run(&git, &rules, adopt).expect("adopt"));
    repo.commit("keep the model");
    let ci = |fail_stale: bool| run(&git, &rules, Command::Ci { fail_stale }).expect("ci");
    // Unchanged code: every promise holds or is accepted.
    assert!(ci(true), "the adopted model holds");
    // A committed spec that lost a fill is broken, not out of date: the run fails.
    let spec_path = repo
        .path()
        .join("fv/charge-settlement/ChargeSettlement.tla");
    let spec = fs::read_to_string(&spec_path).expect("spec");
    let (_, regions) = skeleton::regions(&spec);
    let mut emptied = regions.clone();
    emptied.insert("state".into(), String::new());
    fs::write(
        &spec_path,
        skeleton::fill(&skeleton::regions(&spec).0, &emptied),
    )
    .expect("empty");
    repo.commit("lose the state fill");
    assert!(!ci(false), "a broken committed spec fails");
    fs::write(&spec_path, &spec).expect("restore");
    repo.commit("restore the spec");
    // A changed line in a modelled step: stale, a warning unless --fail-stale.
    let source = fs::read_to_string(repo.path().join("src/settle.ts")).expect("source");
    repo.write(
        "src/settle.ts",
        &source.replace(
            "set({ status: 'settled' })",
            "set({ status: 'settled', note: '' })",
        ),
    );
    repo.commit("touch the settle update");
    assert!(ci(false), "stale only warns");
    assert!(!ci(true), "--fail-stale fails on a stale step");
    // A violation nobody accepts is a regression: the run fails.
    let model_path = repo.path().join("fv/charge-settlement/model.json");
    let kept = fs::read_to_string(&model_path).expect("model");
    let mut model: serde_json::Value = serde_json::from_str(&kept).expect("json");
    model.as_object_mut().expect("object").remove("accepted");
    fs::write(&model_path, model.to_string()).expect("model");
    // Only what is committed counts.
    assert!(ci(false), "an uncommitted edit does not change the verdict");
    repo.commit("withdraw the waiver");
    assert!(!ci(false), "an unaccepted violation fails");
    fs::write(&model_path, kept).expect("restore");
    repo.commit("restore the waiver");
    // Dropping the row lock breaks the plan itself: the model is out of date, a warning until
    // someone refreshes it, and a failure with --fail-stale.
    let source = fs::read_to_string(repo.path().join("src/settle.ts")).expect("source");
    repo.write("src/settle.ts", &source.replace(".for('update')", ""));
    repo.commit("drop the lock");
    assert!(ci(false));
    assert!(!ci(true));
}
