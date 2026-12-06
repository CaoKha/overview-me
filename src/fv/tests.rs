use super::*;
use crate::testutil::{TempRepo, check_schema};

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

/// A scheduled job settles pending charges older than a cutoff and credits a wallet; a request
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
export const settleJob = () => schedule('0 0 * * *', () => settleCharges(new Date()))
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
    let head = repo.commit("work");
    (repo, base, head)
}

fn spec_path(repo: &TempRepo, head: &str) -> PathBuf {
    repo.path()
        .join(".git/overview-me")
        .join(format!("{head}.fv"))
}

/// What an agent writes for the fixture's code at `head`: each `await tx.` line is a statement.
fn facts_of(repo: &TempRepo, base: &str, head: &str) -> serde_json::Value {
    let statements = |root: &str, path: &str, tx: &str| -> Vec<serde_json::Value> {
        let text = fs::read_to_string(repo.path().join(path)).expect("source");
        text.lines()
            .enumerate()
            .filter(|(_, l)| l.contains("await tx."))
            .enumerate()
            .map(|(k, (i, code))| {
                let line = i + 1;
                let (operation, word) = if code.contains(".select(") {
                    ("read", "from(")
                } else if code.contains(".update(") {
                    ("update", "update(")
                } else {
                    ("insert", "insert(")
                };
                let rest = &code[code.find(word).expect("table") + word.len()..];
                let mut s = serde_json::json!({
                    "id": format!("{root}#{}", k + 1), "path": path, "line": line, "end": line,
                    "symbol": root, "code": code, "table": &rest[..rest.find(')').expect("table")],
                    "operation": operation, "transaction": tx,
                });
                if code.contains(".for('update')") {
                    s["lock"] = serde_json::json!({"mode": "for update", "path": path, "line": line});
                }
                if operation == "update" && code.contains("eq(charges.status") {
                    s["recheck"] = serde_json::json!({"condition": "status = 'pending'", "path": path, "line": line});
                }
                s
            })
            .collect()
    };
    serde_json::json!({
        "base": base, "head": head,
        "processes": [
            {"root": "createCharge", "path": "src/charge.ts", "line": 2, "end": 5, "start": "request",
             "concurrent": true, "statements": statements("createCharge", "src/charge.ts", "charge")},
            {"root": "settleJob", "path": "src/job.ts", "line": 2, "end": 2, "start": "job",
             "concurrent": true, "retries": 1, "statements": statements("settleJob", "src/settle.ts", "settle")},
        ],
        "transactions": [
            {"id": "settle", "path": "src/settle.ts", "line": 4},
            {"id": "charge", "path": "src/charge.ts", "line": 3},
        ],
        "timestamps": [{"path": "src/schema.ts", "line": 6, "table": "charges", "column": "createdAt"}],
    })
}

fn write_facts(repo: &TempRepo, head: &str, facts: &serde_json::Value) -> PathBuf {
    let dir = spec_path(repo, head);
    fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("facts.json");
    fs::write(&path, facts.to_string()).expect("facts");
    path
}

fn load(repo: &TempRepo, base: &str, head: &str) -> Result<statement::Loaded> {
    let path = spec_path(repo, head).join("facts.json");
    statement::load(&Git::new(repo.path()), &path, base, head)
}

/// The fixture with its facts written and loaded.
fn loaded(tag: &str) -> (TempRepo, String, String, statement::Loaded) {
    let (repo, base, head) = fixture(tag);
    write_facts(&repo, &head, &facts_of(&repo, &base, &head));
    let facts = load(&repo, &base, &head).expect("facts hold");
    (repo, base, head, facts)
}

fn promise(name: &str, kind: PromiseKind, severity: Severity, text: &str) -> PlannedPromise {
    PlannedPromise {
        name: name.into(),
        kind,
        severity,
        text: text.into(),
    }
}

/// The promises the model declares for the fixture.
fn promises() -> Vec<PlannedPromise> {
    vec![
        promise(
            "SettleOnce",
            PromiseKind::Safety,
            Severity::Critical,
            "A pending charge is settled at most once.",
        ),
        promise(
            "BalanceMatches",
            PromiseKind::Safety,
            Severity::Critical,
            "The balance equals the settled charges.",
        ),
        promise(
            "CutoffCovers",
            PromiseKind::Safety,
            Severity::Low,
            "A finished run settled every committed charge older than its cutoff.",
        ),
    ]
}

/// The drafted plan of group `g1` with `promises` declared.
fn with_promises(facts: &statement::Loaded, head: &str, promises: Vec<PlannedPromise>) -> Plan {
    let mut plan = build(facts, head, &[]).remove(0).plan;
    plan.promises = promises;
    plan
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
        ("settleJob_1_readcharges_and2", r#"  /\ cutoff' = [cutoff EXCEPT ![p] = txStart[p]]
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
        ("SettleOnce", "  settles <= 1"),
        ("BalanceMatches", "  balance = settles"),
        ("CutoffCovers", r#"  \A p \in finished: (visible /\ createdAt < cutoff[p]) => status = "settled""#),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), format!("{v}\n")))
    .collect()
}

/// Extracts the fixture with its facts, declares the promises in the plan, extracts again and
/// fills the spec: what an agent does before `fv check`.
fn extracted_and_filled(tag: &str) -> (TempRepo, String, String) {
    let (repo, base, head) = fixture(tag);
    write_facts(&repo, &head, &facts_of(&repo, &base, &head));
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let map_path = root.join("fv-map.json");
    let mut map: FvMap = read_json(&map_path).expect("map");
    map.plans[0].promises = promises();
    write_json(&map_path, &map).expect("map");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let spec = root.join("g1/G1.tla");
    let filled = skeleton::fill(&fs::read_to_string(&spec).expect("spec"), &fills());
    fs::write(&spec, filled).expect("fill");
    (repo, base, head)
}

#[test]
fn schemas_are_up_to_date() {
    check_schema::<FvMap>("schema/fv-map.schema.json");
    check_schema::<statement::Facts>("schema/fv-facts.schema.json");
}

#[test]
fn facts_that_do_not_hold_at_head_are_rejected() {
    let (repo, base, head) = fixture("fv-facts");
    let good = facts_of(&repo, &base, &head);
    let problems = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut facts = good.clone();
        edit(&mut facts);
        write_facts(&repo, &head, &facts);
        load(&repo, &base, &head).err().map(|e| format!("{e:#}"))
    };
    assert_eq!(problems(&|_| {}), None);
    let code = problems(&|f| {
        f["processes"][1]["statements"][1]["code"] = "await tx.delete(charges)".into();
    })
    .expect("wrong code");
    assert!(
        code.contains("statement settleJob#2: its code is not lines 6-6 of src/settle.ts"),
        "{code}"
    );
    let missing = problems(&|f| f["processes"][0]["statements"][0]["end"] = 99.into())
        .expect("missing lines");
    assert!(
        missing.contains("statement createCharge#1: lines 4-99 are not in src/charge.ts"),
        "{missing}"
    );
    let id = problems(&|f| f["processes"][1]["statements"][2]["id"] = "settleJob#9".into())
        .expect("wrong id");
    assert!(id.contains("its id must be settleJob#3"), "{id}");
    let tx = problems(&|f| {
        f["processes"][0]["statements"][0]["transaction"] = "nowhere".into();
    })
    .expect("unknown transaction");
    assert!(tx.contains("transaction nowhere is not listed"), "{tx}");
    let lock = problems(&|f| f["processes"][1]["statements"][0]["lock"]["line"] = 7.into())
        .expect("lock elsewhere");
    assert!(
        lock.contains("its lock must cite one of its own lines"),
        "{lock}"
    );
    for table in [
        "\"public\".\"charges\"",
        "a\\b",
        "charges\nINJECTED",
        "tab\t",
        "nul\0x",
    ] {
        let quoted = problems(&|f| f["processes"][1]["statements"][0]["table"] = table.into())
            .expect("a quote, backslash or control character in a table");
        assert!(
            quoted.contains(
                "statement settleJob#1: table must not hold \", \\ or a control character"
            ),
            "{quoted}"
        );
    }
    let changed = problems(&|f| f["processes"][1]["statements"][0]["changed"] = true.into())
        .expect("the CLI owns changed");
    assert!(changed.contains("unknown field `changed`"), "{changed}");
}

#[test]
fn a_changed_writer_and_its_partner_make_one_group_with_no_promises() {
    let (_repo, _base, head, facts) = loaded("fv-build");
    let groups = build(&facts, &head, &[]);
    let again = build(&facts, &head, &[]);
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
        .map(|p| (p.cite.symbol.as_str(), p.copies, p.retries))
        .collect();
    assert_eq!(roots, [("createCharge", 1, 0), ("settleJob", 2, 1)]);
    assert!(g.plan.promises.is_empty() && g.promises.is_empty());
    assert!(
        g.problems.iter().any(|p| p.contains("no promise to check")),
        "{:?}",
        g.problems
    );
    let guards: Vec<_> = g.guards.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(guards, ["Lock_settleJob_1_readcharges_and2"]);
    assert!(g.skeleton.contains("settleJob_1_readcharges_and2(p) ==\n  /\\ pc[p] = \"settleJob_1_readcharges_and2\"\n  /\\ Lock_settleJob_1_readcharges_and2 => Free(\"charges\", p)"));
    assert!(
        g.skeleton.contains("\"settleJob\" :> 1"),
        "the retry is a bound"
    );
    assert!(g.skeleton.contains("MaxClock == 2"), "the clock column");
}

#[test]
fn validate_needs_a_declared_promise_and_a_skeleton_kept_and_filled() {
    let (repo, base, head, facts) = loaded("fv-validate");
    let root = spec_path(&repo, &head);
    let git = Git::new(repo.path());
    let map = FvMap {
        base,
        head: head.clone(),
        assumptions: Vec::new(),
        also: Vec::new(),
        plans: Vec::new(),
        replays: Vec::new(),
    };
    fs::create_dir_all(root.join("g1")).expect("dir");
    let unplanned = build(&facts, &head, &[]);
    fs::write(root.join(unplanned[0].spec()), &unplanned[0].skeleton).expect("write");
    assert!(
        validate(&git, &root, &unplanned, &map)
            .expect("validate")
            .iter()
            .any(|p| p.contains("plan g1: no promise to check"))
    );
    let groups = build(&facts, &head, &[with_promises(&facts, &head, promises())]);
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
    assert!(
        problems(&filled.replace("MaxClock == 2", "MaxClock == 1"))
            .iter()
            .any(|p| p.contains("outside the fill regions"))
    );
    assert!(
        problems(&filled.replace("settles <= 1", "TRUE"))
            .iter()
            .any(|p| p.contains("SettleOnce is TRUE"))
    );
    let bad = build(
        &facts,
        &head,
        &[with_promises(
            &facts,
            &head,
            vec![promise(
                "Not a name",
                PromiseKind::Safety,
                Severity::High,
                "",
            )],
        )],
    );
    let bad = &bad[0].problems;
    assert!(
        bad.iter().any(|p| p.contains("must be an identifier")),
        "{bad:?}"
    );
    assert!(bad.iter().any(|p| p.contains("critical or low")), "{bad:?}");
    assert!(
        bad.iter().any(|p| p.contains("needs one sentence")),
        "{bad:?}"
    );
    // A recheck that starts its own step is a guard, and its effect must use it.
    let mut split = with_promises(&facts, &head, promises());
    split
        .processes
        .iter_mut()
        .find(|p| p.root == "settleJob")
        .expect("settle job")
        .steps = vec![
        vec!["settleJob#1".into()],
        vec!["settleJob#2".into(), "settleJob#3".into()],
    ];
    let split = build(&facts, &head, &[split]);
    assert!(split[0].problems.is_empty(), "{:?}", split[0].problems);
    let guard = "Recheck_settleJob_2_updatecharges_and1";
    assert!(split[0].guards.iter().any(|g| g.name == guard));
    assert!(
        split[0]
            .skeleton
            .contains("its recheck `status = 'pending'`")
    );
    let mut step_fills = fills();
    step_fills.insert(
        "settleJob_2_updatecharges_and1".into(),
        format!("  /\\ UNCHANGED StateVars \\* ignores {guard}\n"),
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
            .any(|p| p.contains(&format!("must use {guard}"))),
        "a recheck named only in a comment does not count"
    );
}

#[test]
fn guards_off_configs_follow_each_promise_kind() {
    let (repo, base, head) = fixture("fv-kinds");
    let mut facts = facts_of(&repo, &base, &head);
    facts["transactions"][0]["lockTimeout"] =
        serde_json::json!({"path": "src/settle.ts", "line": 4});
    write_facts(&repo, &head, &facts);
    let facts = load(&repo, &base, &head).expect("facts hold");
    let plan = with_promises(
        &facts,
        &head,
        vec![
            promises().remove(0),
            promise(
                "WaitEnds",
                PromiseKind::Liveness,
                Severity::Low,
                "A run waiting for a lock stops waiting.",
            ),
        ],
    );
    let groups = build(&facts, &head, &[plan]);
    let g = &groups[0];
    assert!(g.problems.is_empty(), "{:?}", g.problems);
    assert!(g.skeleton.contains("Waiting(p) =="));
    assert!(
        g.skeleton.contains("WF_vars("),
        "a liveness promise adds fairness"
    );
    let configs = configs(&groups).expect("configs");
    let text = |file: &str| {
        configs
            .iter()
            .find(|c| c.file == file)
            .map(|c| c.text.as_str())
            .unwrap_or_else(|| panic!("no {file}"))
    };
    let lock = "Lock_settleJob_1_readcharges_and2";
    let timeout = "Timeout_settleJob_begin1";
    let safety = text("G1.no-guards.SettleOnce.cfg");
    assert!(
        safety.contains(&format!("{lock} = FALSE"))
            && safety.contains(&format!("{timeout} = TRUE"))
    );
    assert!(safety.contains("INVARIANT SettleOnce"));
    let liveness = text("G1.no-guards.WaitEnds.cfg");
    assert!(
        liveness.contains(&format!("{lock} = TRUE"))
            && liveness.contains(&format!("{timeout} = FALSE"))
    );
    assert!(liveness.contains("PROPERTY WaitEnds"));
    assert!(text("G1.WaitEnds.cfg").contains(&format!("{timeout} = TRUE")));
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
fn plans_merge_atomic_steps_and_reject_what_could_hide_a_race() {
    let (_repo, _base, head, facts) = loaded("fv-plan");
    let draft = with_promises(&facts, &head, promises());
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
    assert!(
        build(&facts, &head, std::slice::from_ref(&draft))[0]
            .problems
            .is_empty()
    );
    let with = |edit: &dyn Fn(&mut PlannedProcess)| {
        let mut plan = draft.clone();
        edit(
            plan.processes
                .iter_mut()
                .find(|p| p.root == "settleJob")
                .expect("settle job"),
        );
        build(&facts, &head, &[plan]).remove(0).problems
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

/// The fixture with `reads` more unlocked reads before the settle job's locking read.
fn large_fixture(tag: &str, reads: usize) -> (TempRepo, String, String) {
    let (repo, base, _) = fixture(tag);
    let extra = "    await tx.select().from(charges)\n".repeat(reads);
    let settle = fs::read_to_string(repo.path().join("src/settle.ts")).expect("settle");
    let settle = settle.replace("    const rows", &format!("{extra}    const rows"));
    repo.write("src/settle.ts", &settle);
    let head = repo.commit("add reads");
    write_facts(&repo, &head, &facts_of(&repo, &base, &head));
    (repo, base, head)
}

#[test]
fn a_plan_over_the_region_cap_needs_a_reason() {
    let (repo, base, head) = large_fixture("fv-too-big", 35);
    let facts = load(&repo, &base, &head).expect("facts hold");
    let mut plan = with_promises(&facts, &head, promises());
    let groups = build(&facts, &head, &[plan.clone()]);
    assert!(groups[0].too_big());
    assert!(
        groups[0]
            .problems
            .iter()
            .any(|p| p.contains("regions to fill, over the cap of 40")),
        "{:?}",
        groups[0].problems
    );
    plan.oversize = Some("The charge reads need separate steps.".into());
    let groups = build(&facts, &head, &[plan]);
    assert!(!groups[0].too_big());
    assert!(groups[0].problems.is_empty(), "{:?}", groups[0].problems);
}

#[test]
fn an_unnamed_liveness_violation_belongs_to_the_configs_property() {
    let config = Config {
        group: "g1".into(),
        module: "G1".into(),
        file: "G1.WaitEnds.cfg".into(),
        text: String::new(),
        promise: "WaitEnds".into(),
        mutation: false,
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
fn extract_without_facts_writes_the_change_context_and_a_template() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-context");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    extract(&git, &rules, &base, &head, None, false, &[]).expect("extract");
    let root = spec_path(&repo, &head);
    let context: serde_json::Value = read_json(&root.join("context.json")).expect("context");
    let symbols = context["symbols"].as_array().expect("symbols");
    let settle = symbols
        .iter()
        .find(|s| {
            s["symbol"]
                .as_str()
                .is_some_and(|n| n.contains("settleCharges"))
        })
        .expect("the changed function");
    assert_eq!(settle["sites"][0], "src/settle.ts:3-8", "{settle}");
    assert!(
        settle["calledBy"][0]
            .as_str()
            .is_some_and(|c| c.contains("settleJob at src/job.ts:2")),
        "{settle}"
    );
    assert!(!settle["hunks"].as_array().expect("hunks").is_empty());
    assert!(symbols.iter().any(|s| s["entryPoint"] == true));
    let facts: statement::Facts = read_json(&root.join("facts.json")).expect("template");
    assert!(facts.processes.is_empty() && facts.head == head);
    assert!(!root.join("fv-map.json").exists());
    extract(&git, &rules, &base, &head, None, false, &[]).expect("the template holds");
    let groups: serde_json::Value = read_json(&root.join("groups.json")).expect("groups");
    assert_eq!(groups["groups"], serde_json::json!([]));
}

#[test]
fn end_to_end_finds_the_cutoff_race_and_reuses_results() {
    if !checker_present() {
        return;
    }
    let (repo, _base, head) = extracted_and_filled("fv-e2e");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let root = spec_path(&repo, &head);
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
    assert_eq!(exit("g1/G1.SettleOnce.cfg"), Some(0));
    assert_eq!(exit("g1/G1.BalanceMatches.cfg"), Some(0));
    assert_eq!(
        exit("g1/G1.CutoffCovers.cfg"),
        Some(12),
        "a charge begun before the cutoff commits after the select"
    );
    assert_eq!(
        exit("g1/G1.no-guards.SettleOnce.cfg"),
        Some(12),
        "without the lock a charge settles twice"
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
    assert!(report.contains("| `CutoffCovers` · g1<br>") && report.contains("✗ violated, low"));
    assert!(report.contains("## Finding 1: CutoffCovers in g1\n\n**low** "));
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
        read_json(&root.join("g1/CutoffCovers.schedule.json")).expect("schedule");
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
            "group": "g1", "promise": "CutoffCovers", "trace": trace, "reproduced": reproduced,
            "test": "test/cutoff.test.ts:12", "command": "npm test -- cutoff"
        })
    };
    // A schedule of a trace that no longer exists is removed by the next render.
    fs::write(root.join("g1/Gone.schedule.json"), "{}").expect("stale schedule");
    let report = replayed(serde_json::json!([entry("000000000000", false)])).expect("render");
    assert!(!root.join("g1/Gone.schedule.json").exists());
    assert!(root.join("g1/CutoffCovers.schedule.json").exists());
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
    assert!(report.contains("## Model errors\n\n- `CutoffCovers` in g1 is violated in the model"));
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
fn from_carries_facts_promises_and_fills_and_marks_changed_lines() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = extracted_and_filled("fv-from");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let source = fs::read_to_string(repo.path().join("src/charge.ts")).expect("source");
    repo.write(
        "src/charge.ts",
        &format!(
            "// charges\n{}",
            source.replace(
                "{ amount, status: 'pending' }",
                "{ amount, status: 'pending', note: '' }",
            )
        ),
    );
    let next = repo.commit("change the insert");
    let err = extract(&git, &rules, &base, &next, Some(&head), false, &[])
        .expect_err("the changed insert no longer matches its facts");
    assert!(
        format!("{err:#}").contains("statement createCharge#1: its code is not lines 4-4"),
        "{err:#}"
    );
    // The carried facts moved the unchanged lines down by one; a changed line keeps its number.
    let path = spec_path(&repo, &next).join("facts.json");
    let mut facts: serde_json::Value = read_json(&path).expect("carried facts");
    assert_eq!(facts["processes"][0]["line"], 3);
    assert_eq!(facts["transactions"][1]["line"], 4);
    facts["processes"][0]["statements"][0]["line"] = 5.into();
    facts["processes"][0]["statements"][0]["end"] = 5.into();
    facts["processes"][0]["statements"][0]["code"] =
        "    await tx.insert(charges).values({ amount, status: 'pending', note: '' })".into();
    fs::write(&path, facts.to_string()).expect("facts");
    let prev_map = spec_path(&repo, &head).join("fv-map.json");
    let mut old: serde_json::Value = read_json(&prev_map).expect("previous map");
    old["assumptions"] = serde_json::json!([{
        "text": "one worker",
        "cite": { "path": "src/charge.ts", "line": 1 },
        "group": "g1"
    }]);
    fs::write(&prev_map, old.to_string()).expect("previous map");
    extract(&git, &rules, &base, &next, Some(&head), false, &[]).expect("extract --from");
    let map: FvMap = read_json(&spec_path(&repo, &next).join("fv-map.json")).expect("map");
    assert_eq!(map.plans[0].promises, promises(), "the promises carry over");
    let carried_assumption = &map.assumptions[0];
    assert_eq!(
        (
            carried_assumption.cite.line,
            carried_assumption.group.as_deref()
        ),
        (2, None),
        "the assumption carries over, moved with its line and unscoped"
    );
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
    assert_eq!(carried["SettleOnce"], fills()["SettleOnce"]);
}

#[test]
fn checking_one_group_keeps_the_others_results() {
    if !checker_present() {
        return;
    }
    let (repo, _base, head) = extracted_and_filled("fv-group");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let root = spec_path(&repo, &head);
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
    let kept = results["g1/G1.SettleOnce.cfg"].clone();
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
