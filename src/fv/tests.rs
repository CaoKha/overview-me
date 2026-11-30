use super::*;
use crate::testutil::TempRepo;

fn catalogue() -> Catalogue {
    Catalogue::load().expect("catalogue parses")
}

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

fn fixture(tag: &str) -> (TempRepo, String, String) {
    let repo = TempRepo::new(tag);
    repo.write(
        "src/schema.ts",
        r#"export const charges = pgTable('charges', {
  createdAt: timestamp('created_at', { withTimezone: true })
    .defaultNow(),
  requestKey: text('request_key').unique(),
})
"#,
    );
    let base = repo.commit("schema");
    repo.write(
        "src/worker.ts",
        r#"import { charges, wallets } from './schema'
export function settleCharges(cutoff: Date) {
  return postgres.transaction(async tx => {
    const rows = await tx.select()
      .from(charges)
      .where(and(eq(charges.status, 'pending'), lt(charges.createdAt, cutoff)))
      .for("update")
    for (const row of rows) {
      await tx.update(charges)
        .set({ status: 'settled' })
        .where(and(eq(charges.id, row.id), eq(charges.status, 'pending')))
      await tx.update(wallets).set({ balance: add(wallets.balance, row.amount) })
    }
  })
}
"#,
    );
    repo.write(
        "src/job.ts",
        r#"import { settleCharges as sweep } from './worker.js'
export const schedule = cronJob(() =>
  sweep(new Date()).pipe(
    Effect.retry({ times: 1 }),
  ))
"#,
    );
    repo.write(
        "src/writer.ts",
        r#"export function createCharge(requestKey: string) {
  return requireTransaction(tx =>
    tx.insert(charges).values({ requestKey }).onConflictDoNothing())
}
"#,
    );
    repo.write(
        "src/other.ts",
        "export const other = () => requireTransaction(() => 0)\n",
    );
    repo.write(
        "src/timeout.ts",
        "export const timeout = () => withScopedTxLockTimeout('5s')\n",
    );
    repo.write(
        "src/worker.test.ts",
        "const ignored = () => withTxLockTimeout()\n",
    );
    let head = repo.commit("workers");
    (repo, base, head)
}

#[test]
fn schema_file_is_up_to_date() {
    let generated = serde_json::to_string_pretty(&schemars::schema_for!(FvMap))
        .expect("schema serializes")
        + "\n";
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/schema/fv-map.schema.json");
    if std::env::var_os("UPDATE_SCHEMA").is_some() {
        fs::write(path, &generated).expect("write FV schema");
    }
    assert_eq!(
        fs::read_to_string(path).unwrap_or_default(),
        generated,
        "FV schema is stale: run UPDATE_SCHEMA=1 cargo test fv::tests::schema_file_is_up_to_date"
    );
}

#[test]
fn extracts_groups_at_head_and_marks_only_the_changed_action_stale() {
    let (repo, base, head) = fixture("fv-stale");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let first = extract(&git, &rules, &base, &head, None, true).expect("extract");
    let map: FvMap = read_json(&first).expect("map");
    assert_eq!(
        map.groups[0].files,
        [
            "src/job.ts",
            "src/schema.ts",
            "src/worker.ts",
            "src/writer.ts"
        ]
    );
    assert_eq!(
        map.groups[0].modules,
        ["SettleOnce", "CutoffSweep", "RmwProgress"]
    );
    assert!(map.groups[1].modules.is_empty());
    assert_eq!(map.groups[2].modules, ["LockTimeout"]);

    let job = git.show(&head, "src/job.ts").expect("job");
    repo.write("src/job.ts", &job.replace("times: 1", "times: 2"));
    let next = repo.commit("change a cited line");
    let new = extract(&git, &rules, &base, &next, Some(&head), false).expect("update");
    let map: FvMap = read_json(&new).expect("map");
    let stale: Vec<_> = map
        .actions
        .iter()
        .filter(|a| a.stale)
        .map(|a| (a.module.as_str(), a.name.as_str()))
        .collect();
    assert_eq!(stale, [("CutoffSweep", "Retry")]);
    let scan = scan_map(&git, &rules, &map).expect("scan source");
    let errors = validate(
        &git,
        new.parent().expect("map directory"),
        &catalogue(),
        &scan,
        &map,
    )
    .expect("validation");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("CutoffSweep.Retry has stale citations"));
}

#[test]
fn locks_and_status_conditions_stay_in_their_own_statements() {
    let repo = TempRepo::new("fv-patterns");
    let base = repo.commit("base");
    repo.write(
        "queries.ts",
        r#"export function work() {
  db.select().from(unrelated)
  db.select().for('no key update')
  db.update(unrelated).set({ progress: 1 })
  db.update(charges).set({ status: 'settled' })
  db.update(others).set({ something: 1 }).where(eq(others.status, 'pending'))
  add(1)
  // withTxLockTimeout() or Effect.retry() are only mentioned in a comment.
  const nested = contained(() => 1)
  db.update(late).set({ progress: 1 }); db.select().from(late).for('no key update')
}
"#,
    );
    let head = repo.commit("queries");
    let git = Git::new(repo.path());
    let scan = detect::scan(&git, &Rules::load(None).expect("rules"), &base, &head).expect("scan");
    let hits = &scan.facts.detections;
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!(hits[0].pattern, "row-lock");
    assert_eq!(hits[0].cite.line, 3);
    assert_eq!(hits[0].table, None);
    assert_eq!(hits[1].pattern, "row-lock");
    assert_eq!(hits[1].table.as_deref(), Some("late"));
}

#[test]
fn keeps_model_edits_and_binds_overrides_to_generated_configs() {
    let (repo, base, head) = fixture("fv-overrides");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let path = extract(&git, &rules, &base, &head, None, false).expect("extract");
    let root = path.parent().expect("map directory");
    let mut map: FvMap = read_json(&path).expect("map");
    let cite = map
        .actions
        .iter()
        .find(|a| a.module == "SettleOnce" && a.name == "Read")
        .expect("read action")
        .cites[0]
        .clone();
    let mut adjustment = Override {
        value: Scalar::Bool(false),
        reason: "The trace models the read without the lock.".to_owned(),
        cite,
    };
    let idx = map
        .constants
        .iter()
        .position(|c| c.module == "SettleOnce" && c.name == "RowLock")
        .expect("row lock");
    map.constants[idx].adjustment = Some(adjustment.clone());
    write_json(&path, &map).expect("save override");

    let scan = scan_map(&git, &rules, &map).expect("scan");
    let catalogue = catalogue();
    let problems = || validate(&git, root, &catalogue, &scan, &map).expect("validate");
    assert_eq!(
        problems(),
        ["g1/SettleOnce.cfg differs from the catalogue; run fv extract to regenerate"]
    );
    let bytes = fs::read(&path).expect("map bytes");
    extract(&git, &rules, &base, &head, None, false).expect("regenerate");
    assert_eq!(fs::read(&path).expect("kept map"), bytes);
    assert!(problems().is_empty());
    assert!(
        fs::read_to_string(root.join("g1/SettleOnce.cfg"))
            .expect("main cfg")
            .contains("RowLock = FALSE")
    );

    adjustment.reason.clear();
    adjustment.cite.line = usize::MAX;
    map.constants[idx].adjustment = Some(adjustment);
    let errors = validate(&git, root, &catalogue, &scan, &map).expect("validate");
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("override needs a reason")));
    assert!(errors.iter().any(|e| e.contains("does not exist at head")));
}

#[test]
fn end_to_end_is_deterministic_and_renders_without_a_change_map() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-e2e");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let draft = || extract(&git, &rules, &base, &head, None, true).expect("extract");
    let path = draft();
    let root = path.parent().expect("map directory");
    let map: FvMap = read_json(&path).expect("map");
    let results_file = root.join("results.json");
    let check = || {
        assert!(run(&git, &rules, Command::Validate { map: path.clone() }).expect("validate"));
        assert!(run(&git, &rules, Command::Check { map: path.clone() }).expect("check"));
    };
    let contents = || {
        let mut files: Vec<_> = generated(&catalogue(), &map)
            .expect("generated")
            .into_keys()
            .collect();
        files.extend(["facts.json".to_owned(), "fv-map.json".to_owned()]);
        files
            .into_iter()
            .map(|f| fs::read(root.join(f)).expect("output bytes"))
            .collect::<Vec<_>>()
    };
    let deterministic_results = || {
        fs::read_to_string(&results_file)
            .expect("results")
            .lines()
            .filter(|l| !l.trim_start().starts_with("\"seconds\":"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    check();
    let files = contents();
    let normalized = deterministic_results();
    let cached = fs::read(&results_file).expect("results bytes");
    check();
    assert_eq!(fs::read(&results_file).expect("cached bytes"), cached);
    fs::remove_file(&results_file).expect("force an independent checker run");
    assert_eq!(draft(), path);
    check();
    assert_eq!(contents(), files);
    assert_eq!(deterministic_results(), normalized);

    let (_, verdicts) = results::Results::load(&git, root, &map).expect("current results");
    assert_eq!(verdicts["g1/SettleOnce.cfg"].exit, 0);
    assert_eq!(verdicts["g1/RmwProgress.cfg"].exit, 0);
    assert_eq!(verdicts["g1/SettleOnce.no-lock-no-recheck.cfg"].exit, 12);
    assert_eq!(verdicts["g1/CutoffSweep.cfg"].exit, 12);
    assert_eq!(
        verdicts["g1/CutoffSweep.cfg"].output.name.as_deref(),
        Some("SweepCoversCutoff")
    );
    assert_eq!(
        verdicts["g1/CutoffSweep.cfg"]
            .output
            .trace
            .as_ref()
            .expect("trace")[0]
            .action,
        None
    );

    let render = |fresh| {
        run(
            &git,
            &rules,
            Command::Render {
                map: path.clone(),
                fresh,
            },
        )
    };
    assert!(render(false).expect("render"));
    let report = root.join("report.md");
    let md = fs::read_to_string(&report).expect("report");
    assert!(md.contains("| SweepCoversCutoff | CutoffSweep | g1 | violation | low |"));
    assert!(md.contains("| BalanceMatchesSettled | SettleOnce | g1 | pass | critical |"));
    assert!(md.contains("Group g2 skipped"));
    assert!(md.contains("trace story 1"));
    assert!(md.contains("assumption 1"));
    assert!(render(false).is_err(), "do not overwrite prose");
    assert!(render(true).expect("explicit regeneration"));
    assert!(!git.map_path(&head).expect("change map path").exists());
    let filled = md
        .lines()
        .map(|l| {
            if l.contains("<!-- fill:") {
                "   Reviewed against the cited code."
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&report, filled).expect("fill report slots");
    let html = crate::page::run(&git, &report, None, false, &[]).expect("render standalone HTML");
    assert!(
        fs::read_to_string(html)
            .expect("HTML")
            .contains(&format!("{head}:src/worker.ts"))
    );
}

#[test]
fn checks_added_promises_and_reports_checker_errors() {
    if !checker_present() {
        return;
    }
    let repo = TempRepo::new("fv-added");
    let base = repo.commit("base");
    repo.write("work.ts", "export const work = () => 1\n");
    let head = repo.commit("work");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let path = extract(&git, &rules, &base, &head, None, false).expect("extract");
    let root = path.parent().expect("map directory");
    let group = root.join("g1");
    fs::create_dir(&group).expect("create group");
    let mut map: FvMap = read_json(&path).expect("map");
    map.promises.push(Promise {
        name: "Holds".to_owned(),
        module: "AddedWork".to_owned(),
        group: "g1".to_owned(),
        severity: Severity::Low,
        source: Source::Added,
    });
    write_json(&path, &map).expect("save added promise");
    fs::write(
        group.join("AddedWork.tla"),
        r#"---- MODULE AddedWork ----
VARIABLE x
Init == x = 0
Next == FALSE /\ UNCHANGED x
Holds == x = 0
====
"#,
    )
    .expect("added spec");
    let write_config = |deadlock| {
        fs::write(
            group.join("AddedWork.cfg"),
            format!("INIT Init\nNEXT Next\nINVARIANT Holds\nCHECK_DEADLOCK {deadlock}\n"),
        )
        .expect("write config");
    };
    let check = || run(&git, &rules, Command::Check { map: path.clone() }).expect("check");
    write_config("FALSE");
    assert!(check());
    write_config("TRUE");
    assert!(!check());
    let (_, results) = results::Results::load(&git, root, &map).expect("load results");
    assert_eq!(results["g1/AddedWork.cfg"].exit, 11);
    assert!(
        run(
            &git,
            &rules,
            Command::Render {
                map: path.clone(),
                fresh: false
            }
        )
        .expect("render")
    );
    let md = fs::read_to_string(root.join("report.md")).expect("read report");
    assert!(md.contains("## Added promises"));
    assert!(md.contains("| Holds | AddedWork | g1 | model error | low |"));
    assert!(md.contains("0 violations, 1 model errors"));
    assert!(!md.contains("## Counterexamples"));
}

fn module_configs(name: &str, negative_control: bool) {
    if !checker_present() {
        return;
    }
    let catalogue = catalogue();
    let module = catalogue.module(name).expect("module");
    let repo = TempRepo::new(name);
    repo.write(&format!("{name}.tla"), module.tla().expect("TLA"));
    let mut constants: BTreeMap<_, _> = module
        .constants
        .iter()
        .map(|(key, rule)| {
            let value = match rule {
                ConstantRule::Bound(n) => Scalar::Number(*n),
                ConstantRule::Pattern(_) => Scalar::Bool(true),
            };
            (key.as_str(), value)
        })
        .collect();

    let run = |c: &Config, constants: &BTreeMap<&str, Scalar>, exit, expected: Option<&str>| {
        repo.write(&c.file, &module.cfg(c, constants));
        let verdict = results::evaluate(repo.path(), c).expect("run everystate");
        println!(
            "{name} {}: exit {}, {:?} distinct, {:?} generated, {:.3} s",
            c.file,
            verdict.exit,
            verdict.output.distinct,
            verdict.output.generated,
            verdict.seconds
        );
        assert_eq!(verdict.exit, exit, "{verdict:?}");
        assert_eq!(verdict.output.name.as_deref(), expected);
        assert!(verdict.output.distinct.expect("states") < 1_000_000);
    };
    for c in module.configs("g1") {
        let expected = c
            .breaks
            .as_deref()
            .or(negative_control.then_some("SweepCoversCutoff"));
        run(
            &c,
            &constants,
            c.expect.unwrap_or(if negative_control { 12 } else { 0 }),
            expected,
        );
    }
    if negative_control {
        constants.insert("CreatedAtIsTxStart", Scalar::Bool(false));
        let c = Config {
            file: format!("{name}.commit-time.cfg"),
            ..module.configs("g1").remove(0)
        };
        run(&c, &constants, 0, None);
    }
}

#[test]
fn settle_once_mutation() {
    module_configs("SettleOnce", false);
}
#[test]
fn cutoff_sweep_and_commit_time_control() {
    module_configs("CutoffSweep", true);
}
#[test]
fn rmw_progress_mutation() {
    module_configs("RmwProgress", false);
}
#[test]
fn savepoint_ledger_mutation() {
    module_configs("SavepointLedger", false);
}
#[test]
fn lock_timeout_mutation() {
    module_configs("LockTimeout", false);
}
