use super::*;
use crate::testutil::{TempRepo, check_generated, check_schema};

fn catalogue() -> Catalogue {
    Catalogue::load(&detect::Patterns::load().expect("rules")).expect("catalogue parses")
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
        r#"const app = pgSchema('app')
export const charges = app.table('charges', {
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
    await tx.execute(sql`SET LOCAL lock_timeout = '5s'`)
    const rows = await tx.select()
      .from(charges)
      .where(and(eq(charges.status, 'pending'), lt(charges.createdAt, cutoff)))
      .for("update")
    for (const row of rows) {
      const status = 'settled'
      const changeStatus = () => tx.update(charges)
        .set({ status, updatedAt: new Date() })
        .where(and(eq(charges.id, row.id), eq(charges.status, 'pending')))
      await changeStatus()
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
    check_schema::<FvMap>("schema/fv-map.schema.json");
}

#[test]
fn catalogue_documentation_and_modules_are_up_to_date() {
    let catalogue = catalogue();
    for module in &catalogue.modules {
        assert!(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fv-modules")
                .join(format!("{}.tla", module.name))
                .is_file()
        );
        assert!(
            module
                .tla()
                .expect("embedded module")
                .starts_with(&format!("---- MODULE {} ----", module.name))
        );
    }
    check_generated("references/fv-promises.md", &catalogue.documentation());
}

#[test]
fn catalogue_rejects_unknown_rules_and_mutation_targets() {
    let patterns = detect::Patterns::load().expect("rules");
    let mut catalogue = catalogue();
    let module = &mut catalogue.modules[0];
    module.triggers.push("unknown-rule".to_owned());
    assert!(
        catalogue
            .validate(&patterns)
            .expect_err("unknown rule")
            .to_string()
            .contains("unknown FV rule")
    );
    catalogue.modules[0].triggers.pop();
    let mutation = &mut catalogue.modules[0].mutations[0];
    let target = std::mem::replace(&mut mutation.breaks, "UnknownPromise".to_owned());
    assert!(
        catalogue
            .validate(&patterns)
            .expect_err("unknown promise")
            .to_string()
            .contains("breaks unknown promise")
    );
    let mutation = &mut catalogue.modules[0].mutations[0];
    mutation.breaks = target;
    mutation
        .constants
        .insert("UnknownConstant".to_owned(), Scalar::Bool(false));
    assert!(
        catalogue
            .validate(&patterns)
            .expect_err("unknown constant")
            .to_string()
            .contains("changes unknown constant")
    );
}

fn scan(git: &Git, rules: &Rules, base: &str, head: &str) -> detect::Scan {
    detect::scan(
        git,
        rules,
        base,
        head,
        &detect::Patterns::load().expect("patterns"),
    )
    .expect("scan")
}

fn cite(hit: &str, scan: &detect::Scan) -> Cite {
    scan.evidence
        .iter()
        .find(|h| h.pattern == hit)
        .expect("detection")
        .cite
        .clone()
}

#[test]
fn carries_model_edits_and_only_marks_changed_citations_stale() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-stale");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let first = extract(&git, &rules, &base, &head, None, false).expect("extract");
    let mut map: FvMap = read_json(&first).expect("map");
    let original_scan = scan(&git, &rules, &base, &head);
    let retry = cite("effect-retry", &original_scan);
    let lock = cite("row-lock", &original_scan);
    let assumption = |cite| Assumption {
        text: "The code follows the modeled path.".to_owned(),
        cite,
        stale: false,
    };
    let adjustment = |cite| Override {
        value: true,
        reason: "Reviewed against the code.".to_owned(),
        cite,
        stale: false,
    };
    map.assumptions
        .extend([assumption(retry.clone()), assumption(lock.clone())]);
    map.overrides
        .insert("g1/SettleOnce/RowLock".to_owned(), adjustment(lock.clone()));
    map.overrides.insert(
        "g1/CutoffSweep/CreatedAtIsTxStart".to_owned(),
        adjustment(retry),
    );
    write_json(&first, &map).expect("save edits");

    let job = git.show(&head, "src/job.ts").expect("job");
    repo.write("src/job.ts", &job.replace("times: 1", "times: 2"));
    let worker = git.show(&head, "src/worker.ts").expect("worker");
    repo.write(
        "src/worker.ts",
        &format!("// Shift unchanged citations.\n{worker}"),
    );
    repo.write("first.ts", "export const first = () => 0\n");
    let next = repo.commit("change one cited line and shift another");
    let path = extract(&git, &rules, &base, &next, Some(&head), false).expect("update");
    let updated: FvMap = read_json(&path).expect("map at new head");
    assert_eq!(updated.head, next);
    assert!(updated.overrides["g2/CutoffSweep/CreatedAtIsTxStart"].stale);
    assert!(updated.assumptions[0].stale);
    assert!(!updated.overrides["g2/SettleOnce/RowLock"].stale);
    assert!(!updated.assumptions[1].stale);
    assert_eq!(updated.assumptions[1].cite.line, lock.line + 1);
    assert_eq!(read_json::<FvMap>(&first).expect("old map"), map);
    let catalogue = catalogue();
    let model = draft(&catalogue, &scan(&git, &rules, &base, &next), &updated);
    let errors =
        validate(&git, path.parent().expect("directory"), &model, &updated).expect("validate");
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0]
            .contains("override g2/CutoffSweep/CreatedAtIsTxStart has stale citation src/job.ts:")
    );
    assert!(errors[1].contains("assumption 1 has stale citation src/job.ts:"));
    assert!(!run(&git, &rules, Command::Validate { map: path }).expect("validate command"));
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
export async function split() {
  await postgres.transaction(tx => tx.select().from(splitTable).for('update'))
  await postgres.transaction(tx => tx.update(splitTable).set({ progress: 1 }))
}
"#,
    );
    let head = repo.commit("queries");
    let git = Git::new(repo.path());
    let scan = scan(&git, &Rules::load(None).expect("rules"), &base, &head);
    let locks: Vec<_> = scan
        .facts
        .detections
        .iter()
        .filter(|h| h.pattern == "row-lock")
        .collect();
    assert_eq!(locks.len(), 3, "{locks:?}");
    assert_eq!(locks[0].cite.line, 3);
    assert_eq!(locks[0].table, None);
    assert_eq!(locks[1].table.as_deref(), Some("late"));
    assert_eq!(locks[2].table.as_deref(), Some("splitTable"));
    assert!(scan.facts.detections.iter().all(|h| matches!(
        h.pattern.as_str(),
        "row-lock" | "tx-boundary" | "locking-transaction"
    )));
}

#[test]
fn groups_only_through_locked_or_settled_tables_and_skips_generated_files() {
    let repo = TempRepo::new("fv-groups");
    repo.write(".gitattributes", "generated.ts -diff\n");
    let base = repo.commit("attributes");
    repo.write(
        "one.ts",
        "export const one = () => { db.select().from(readOnly); db.insert(insertOnly); }\n",
    );
    repo.write(
        "two.ts",
        "export const two = () => { db.select().from(readOnly); db.insert(insertOnly); }\n",
    );
    repo.write(
        "locked.ts",
        "export const locked = () => db.select().from(tracked).for('update')\n",
    );
    repo.write(
        "reader.ts",
        "export const reader = () => db.select().from(tracked)\n",
    );
    repo.write(
        "writer.ts",
        "export const writer = () => db.insert(tracked)\n",
    );
    repo.write(
        "generated.ts",
        "export const generated = () => withTxLockTimeout()\n",
    );
    let head = repo.commit("queries");
    let git = Git::new(repo.path());
    let scan = scan(&git, &Rules::load(None).expect("rules"), &base, &head);
    assert_eq!(
        scan.facts.groups,
        [
            vec!["locked.ts", "reader.ts", "writer.ts"],
            vec!["one.ts"],
            vec!["two.ts"]
        ]
    );
}

#[test]
fn recognizes_pg_table_and_distinguishes_separate_transactions_in_one_symbol() {
    let repo = TempRepo::new("fv-separate-tx");
    repo.write("schema.ts", "export const records = pgTable('records', { createdAt: timestamp('created_at').defaultNow() })\n");
    let base = repo.commit("schema");
    repo.write(
        "worker.ts",
        r#"export async function worker(cutoff) {
  await postgres.transaction(tx => tx.update(records)
    .set({ status: 'settled' }).where(eq(records.status, 'pending')))
  await postgres.transaction(tx => tx.update(totals).set({ amount: add(1) }))
  db.select().from(records).where(lt(records.createdAt, cutoff))
}
"#,
    );
    let head = repo.commit("worker");
    let git = Git::new(repo.path());
    let scan = scan(&git, &Rules::load(None).expect("rules"), &base, &head);
    assert_eq!(cite("created-at-now", &scan).path, "schema.ts");
    assert_eq!(cite("status-settle", &scan).symbol, "worker");
    assert_eq!(cite("separate-settle-tx", &scan).symbol, "worker");
    assert!(scan.evidence.iter().all(|h| h.pattern != "same-settle-tx"));
}

#[test]
fn derives_same_tx_from_combinator_scope_and_reports_unknown_scope() {
    let repo = TempRepo::new("fv-tx-scope");
    let base = repo.commit("base");
    repo.write(
        "combinator.ts",
        r#"export const applyChanges = Effect.fnUntraced(
  function* () {
    const mark = () => db.update(items)
      .set({ status: 'settled' }).where(eq(items.status, 'pending'))
    yield* mark()
    yield* db.update(totals).set({ amount: add(1) })
      .pipe(Postgres.withScopedTxLockTimeout({ duration: '1s' }))
  },
  Postgres.withTxLockTimeout({ duration: '1s' }),
)
"#,
    );
    repo.write(
        "pipe.ts",
        r#"export const applyInScope = () => Effect.gen(function* () {
  yield* db.select().from(jobs).where(eq(jobs.status, 'pending'))
  yield* db.update(jobs).set({ status: 'settled' }).where(eq(jobs.status, 'pending'))
  yield* db.update(totals).set({ amount: add(1) })
}).pipe(Postgres.withScopedTxLockTimeout({ duration: '1s' }))
"#,
    );
    repo.write(
        "outside.ts",
        r#"export async function applyInParts() {
  await postgres.transaction(tx =>
    tx.update(tasks).set({ status: 'settled' }).where(eq(tasks.status, 'pending')))
  await db.update(totals).set({ amount: add(1) })
}
"#,
    );
    repo.write(
        "caller.ts",
        r#"export async function applyWithCaller() {
  const query = db.select().from(entries).where(eq(entries.status, 'pending'))
  await query.for('update')
  await db.update(entries).set({ status: 'settled' }).where(eq(entries.status, 'pending'))
  await db.update(totals).set({ amount: add(1) })
}
"#,
    );
    let head = repo.commit("transaction shapes");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let scan = scan(&git, &rules, &base, &head);
    let catalogue = catalogue();
    let map = FvMap {
        base: base.clone(),
        head: head.clone(),
        overrides: BTreeMap::new(),
        assumptions: Vec::new(),
        added: Vec::new(),
    };
    let model = draft(&catalogue, &scan, &map);
    let cases = [
        ("caller.ts", "settle-tx-unknown", true, true),
        ("combinator.ts", "same-settle-tx", true, true),
        ("outside.ts", "separate-settle-tx", false, true),
        ("pipe.ts", "same-settle-tx", true, false),
    ];
    for (file, pattern, same_tx, row_lock) in cases {
        let group = model
            .groups
            .iter()
            .find(|g| g.files == [file])
            .expect("group");
        let tx_hits: Vec<_> = scan
            .evidence
            .iter()
            .filter(|h| {
                h.cite.path == file
                    && matches!(
                        h.pattern.as_str(),
                        "same-settle-tx" | "separate-settle-tx" | "settle-tx-unknown"
                    )
            })
            .map(|h| h.pattern.as_str())
            .collect();
        assert_eq!(tx_hits, [pattern], "{file}");
        let prefix = format!("{}/SettleOnce", group.id);
        assert_eq!(
            model.constants[&format!("{prefix}/SameTx")],
            Scalar::Bool(same_tx),
            "{file}"
        );
        assert_eq!(
            model.constants[&format!("{prefix}/RowLock")],
            Scalar::Bool(row_lock),
            "{file}"
        );
    }

    if !checker_present() {
        return;
    }
    let path = extract(&git, &rules, &base, &head, None, false).expect("extract");
    assert!(run(&git, &rules, Command::Validate { map: path.clone() }).expect("validate"));
    assert!(run(&git, &rules, Command::Check { map: path.clone() }).expect("check"));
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
    let root = path.parent().expect("map directory");
    let (_, verdicts, timings) =
        results::load(&git, root, &catalogue, &model, &map).expect("results");
    let md = fs::read_to_string(root.join("report.md")).expect("report");
    for (file, _, same_tx, _) in cases {
        let group = model
            .groups
            .iter()
            .find(|g| g.files == [file])
            .expect("group");
        let cfg = format!("{}/SettleOnce.BalanceMatchesSettled.cfg", group.id);
        assert!(
            fs::read_to_string(root.join(&cfg))
                .expect("config")
                .contains(&format!("SameTx = {}", Scalar::Bool(same_tx))),
            "{file}"
        );
        let verdict = &verdicts[&cfg];
        println!(
            "{file} {cfg}: exit {}, {:?} distinct, {:?} generated, {:.3} s",
            verdict.exit, verdict.output.distinct, verdict.output.generated, timings[&cfg]
        );
        assert_eq!(verdict.exit, if same_tx { 0 } else { 12 }, "{file}");
    }
    assert!(md.contains("SameTx assumed TRUE: no transaction boundary around `applyWithCaller` in `caller.ts`; the caller's transaction is assumed. Override with a cite if this is wrong."));
    assert_eq!(md.matches("SameTx assumed TRUE").count(), 1);
}

#[test]
fn applies_overrides_at_check_and_rejects_invalid_citations() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-overrides");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let path = extract(&git, &rules, &base, &head, None, false).expect("extract");
    let root = path.parent().expect("map directory");
    let mut map: FvMap = read_json(&path).expect("map");
    let scan = scan(&git, &rules, &base, &head);
    let key = "g1/SettleOnce/SameTx";
    map.overrides.insert(
        key.to_owned(),
        Override {
            value: false,
            reason: "The credit commits separately.".to_owned(),
            cite: cite("status-settle", &scan),
            stale: false,
        },
    );
    write_json(&path, &map).expect("save override");
    let cfg = root.join("g1/SettleOnce.BalanceMatchesSettled.cfg");
    assert!(!cfg.exists(), "extract leaves config generation to check");
    assert!(run(&git, &rules, Command::Validate { map: path.clone() }).expect("validate"));
    assert!(run(&git, &rules, Command::Check { map: path.clone() }).expect("check"));
    assert!(
        fs::read_to_string(&cfg)
            .expect("config")
            .contains("SameTx = FALSE")
    );
    let catalogue = catalogue();
    let model = draft(&catalogue, &scan, &map);
    let (_, verdicts, _) =
        results::load(&git, root, &catalogue, &model, &map).expect("load results");
    assert_eq!(verdicts["g1/SettleOnce.BalanceMatchesSettled.cfg"].exit, 12);
    assert_eq!(verdicts["g1/SettleOnce.SettledOnce.cfg"].exit, 0);

    let adjustment = map.overrides.get_mut(key).expect("override");
    adjustment.value = true;
    assert!(
        results::load(&git, root, &catalogue, &model, &map).is_err(),
        "edited inputs require fresh results"
    );
    let adjustment = map.overrides.get_mut(key).expect("override");
    adjustment.reason.clear();
    adjustment.cite.line = usize::MAX;
    let errors = validate(&git, root, &model, &map).expect("validate");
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
    let extract_fresh = || extract(&git, &rules, &base, &head, None, true).expect("extract");
    let path = extract_fresh();
    let root = path.parent().expect("map directory");
    let map: FvMap = read_json(&path).expect("map");
    let catalogue = catalogue();
    let scan = scan(&git, &rules, &base, &head);
    let model = draft(&catalogue, &scan, &map);
    assert_eq!(
        model.groups[0].files,
        [
            "src/job.ts",
            "src/schema.ts",
            "src/worker.ts",
            "src/writer.ts"
        ]
    );
    assert_eq!(
        model.groups[0].modules,
        [
            "SettleOnce",
            "CutoffSweep",
            "RmwProgress",
            "SavepointLedger",
            "LockTimeout"
        ]
    );
    assert!(model.groups[1].modules.is_empty());
    assert!(model.groups[2].modules.is_empty());
    assert_eq!(model.constants["g1/SettleOnce/SameTx"], Scalar::Bool(true));
    let results_file = root.join("results.json");
    let check = || {
        assert!(run(&git, &rules, Command::Validate { map: path.clone() }).expect("validate"));
        assert!(run(&git, &rules, Command::Check { map: path.clone() }).expect("check"));
    };
    let contents = || {
        let mut files: Vec<_> = generated(&catalogue, &model, &map)
            .expect("generated")
            .into_keys()
            .collect();
        files.extend(["facts.json".to_owned(), "fv-map.json".to_owned()]);
        files
            .into_iter()
            .map(|f| fs::read(root.join(f)).expect("output bytes"))
            .collect::<Vec<_>>()
    };
    check();
    let files = contents();
    let cached = fs::read(&results_file).expect("results bytes");
    let timing_file = root.join("timings.json");
    let mut timings: BTreeMap<String, f64> = read_json(&timing_file).expect("timings");
    assert_eq!(timings.len(), model.configs.len());
    timings.values_mut().for_each(|time| *time = 9.125);
    write_json(&timing_file, &timings).expect("mark cached timings");
    check();
    assert_eq!(fs::read(&results_file).expect("cached bytes"), cached);
    assert_eq!(
        read_json::<BTreeMap<String, f64>>(&timing_file).expect("cached timings"),
        timings
    );
    fs::remove_file(&results_file).expect("force an independent checker run");
    fs::remove_file(&timing_file).expect("discard old timings");
    assert_eq!(extract_fresh(), path);
    check();
    assert_eq!(contents(), files);
    assert_eq!(fs::read(&results_file).expect("cold results bytes"), cached);

    let (_, verdicts, _) =
        results::load(&git, root, &catalogue, &model, &map).expect("current results");
    assert_eq!(verdicts["g1/SettleOnce.SettledOnce.cfg"].exit, 0);
    assert_eq!(verdicts["g1/SettleOnce.BalanceMatchesSettled.cfg"].exit, 0);
    assert_eq!(verdicts["g1/RmwProgress.ProgressMatchesLedger.cfg"].exit, 0);
    assert_eq!(verdicts["g1/SettleOnce.no-lock-no-recheck.cfg"].exit, 12);
    assert_eq!(verdicts["g1/CutoffSweep.SweepCoversCutoff.cfg"].exit, 12);
    assert_eq!(
        verdicts["g1/CutoffSweep.SweepCoversCutoff.cfg"]
            .output
            .name
            .as_deref(),
        Some("SweepCoversCutoff")
    );
    assert_eq!(
        verdicts["g1/CutoffSweep.SweepCoversCutoff.cfg"]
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
    write_json(&timing_file, &timings).expect("set reported timings");
    assert!(render(false).expect("render"));
    let report = root.join("report.md");
    let md = fs::read_to_string(&report).expect("report");
    assert!(md.contains("| SweepCoversCutoff | CutoffSweep | g1 | violation | low |"));
    assert!(md.contains("| BalanceMatchesSettled | SettleOnce | g1 | pass | critical |"));
    assert!(
        md.lines()
            .any(|line| line.starts_with("| `g1/RmwProgress.CapHeld.cfg`")
                && line.ends_with("| 9.125 |"))
    );
    assert!(md.contains("Group g2 skipped"));
    assert!(md.contains("| Step | Action | Code at head | Variables changed |"));
    assert!(md.contains("| 1 | Initial state | — |"));
    assert!(md.lines().any(|l| l.contains("| Begin |")
        && l.contains("src/schema.ts:")
        && l.contains("src/writer.ts:")
        && l.contains("`phase`")));
    assert!(
        md.lines()
            .any(|l| l.contains("| Tick | — | `clock` `0` → `1` |"))
    );
    assert!(md.contains("read this table in one paragraph"));
    assert!(md.contains("A completed sweep can leave an eligible row pending."));
    assert!(md.contains("Postgres resolves lock cycles itself."));
    assert!(md.contains("The credit is computed from the rows the status update changed"));
    assert_eq!(md.matches(crate::render::SLOT).count(), 2);
    assert!(render(false).is_err(), "do not overwrite prose");
    assert!(render(true).expect("explicit regeneration"));
    assert!(!git.map_path(&head).expect("change map path").exists());
    let filled = md
        .lines()
        .map(|l| {
            if l.contains(crate::render::SLOT) {
                "   Reviewed against the cited code."
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&report, filled).expect("fill report slots");
    let html = crate::page::run(&git, &report, None, false, &[]).expect("render standalone HTML");
    let html = fs::read_to_string(html).expect("HTML");
    assert!(html.contains(&format!("{head}:src/worker.ts")));
    assert!(html.contains("\n| Step | Action | Code at head | Variables changed |\n"));
}

#[test]
fn removing_guards_keeps_the_rmw_and_timeout_checks() {
    if !checker_present() {
        return;
    }
    let (repo, base, head) = fixture("fv-remove-guards");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let worker = git.show(&head, "src/worker.ts").expect("worker");
    let catalogue = catalogue();
    for (source, module, constant, config, exit, promise) in [
        (
            worker.replace("      .for(\"update\")\n", ""),
            "RmwProgress",
            "RowLock",
            "RmwProgress.ProgressMatchesLedger.cfg",
            12,
            "ProgressMatchesLedger",
        ),
        (
            worker
                .replace(
                    "    await tx.execute(sql`SET LOCAL lock_timeout = '5s'`)\n",
                    "",
                )
                .replace(
                    "  return postgres.transaction",
                    "  withScopedTxLockTimeout('5s')\n  return postgres.transaction",
                ),
            "LockTimeout",
            "HasTimeout",
            "LockTimeout.Terminates.cfg",
            13,
            "Terminates",
        ),
    ] {
        repo.write("src/worker.ts", &source);
        let next = repo.commit("remove a guard");
        let path = extract(&git, &rules, &base, &next, None, false).expect("extract");
        let model = draft(
            &catalogue,
            &scan(&git, &rules, &base, &next),
            &read_json(&path).expect("map"),
        );
        assert_eq!(
            model.constants[&format!("g1/{module}/{constant}")],
            Scalar::Bool(false)
        );
        assert!(run(&git, &rules, Command::Check { map: path.clone() }).expect("check"));
        let root = path.parent().expect("map directory");
        let (_, verdicts, _) = results::load(
            &git,
            root,
            &catalogue,
            &model,
            &read_json(&path).expect("map"),
        )
        .expect("results");
        let verdict = &verdicts[&format!("g1/{config}")];
        assert_eq!(verdict.exit, exit);
        assert_eq!(verdict.output.name.as_deref(), Some(promise));
    }
}

#[test]
fn savepoint_ledger_reads_transaction_scope_independently_of_fallback() {
    let (repo, base, head) = fixture("fv-ledger-scope");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let catalogue = catalogue();
    let map = FvMap {
        base: base.clone(),
        head: head.clone(),
        overrides: BTreeMap::new(),
        assumptions: Vec::new(),
        added: Vec::new(),
    };
    let inline = draft(&catalogue, &scan(&git, &rules, &base, &head), &map);
    assert_eq!(
        inline.constants["g1/SavepointLedger/WriteInCallerTx"],
        Scalar::Bool(true)
    );
    assert_eq!(
        inline.constants["g1/SavepointLedger/HasFallback"],
        Scalar::Bool(false)
    );
    repo.write(
        "src/writer.ts",
        r#"export function createCharge(requestKey: string) {
  return requireTransaction(tx =>
    contained(() => postgres.transaction(inner =>
      inner.insert(charges).values({ requestKey }))))
}
"#,
    );
    let next = repo.commit("use a separate transaction and fallback");
    let separate = draft(&catalogue, &scan(&git, &rules, &base, &next), &map);
    assert_eq!(
        separate.constants["g1/SavepointLedger/WriteInCallerTx"],
        Scalar::Bool(false)
    );
    assert_eq!(
        separate.constants["g1/SavepointLedger/HasFallback"],
        Scalar::Bool(true)
    );
}

#[test]
fn cutoff_sweep_requires_a_cutoff_on_the_settled_table() {
    let (repo, base, head) = fixture("fv-unrelated-cutoff");
    let git = Git::new(repo.path());
    let rules = Rules::load(None).expect("rules");
    let schema = git.show(&head, "src/schema.ts").expect("schema");
    repo.write(
        "src/schema.ts",
        &format!("{schema}\nexport const events = pgTable('events', {{ createdAt: timestamp('created_at').defaultNow() }})\n"),
    );
    let worker = git.show(&head, "src/worker.ts").expect("worker");
    repo.write(
        "src/worker.ts",
        &worker.replace("lt(charges.createdAt", "lt(events.createdAt"),
    );
    let next = repo.commit("use another table's timestamp");
    let scan = scan(&git, &rules, &base, &next);
    let catalogue = catalogue();
    let map = FvMap {
        base,
        head: next,
        overrides: BTreeMap::new(),
        assumptions: Vec::new(),
        added: Vec::new(),
    };
    let model = draft(&catalogue, &scan, &map);
    assert_eq!(cite("created-at-now", &scan).path, "src/schema.ts");
    assert!(model.groups[0].files.contains(&"src/schema.ts".to_owned()));
    assert!(model.groups[0].modules.contains(&"SettleOnce".to_owned()));
    assert!(!model.groups[0].modules.contains(&"CutoffSweep".to_owned()));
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
    assert!(group.is_dir());
    let mut map: FvMap = read_json(&path).expect("map");
    map.added.push(Promise {
        name: "Holds".to_owned(),
        module: "AddedWork".to_owned(),
        group: "g1".to_owned(),
        severity: Severity::Low,
    });
    write_json(&path, &map).expect("save added promise");
    fs::write(
        group.join("AddedWork.tla"),
        r#"---- MODULE AddedWork ----
EXTENDS Support
VARIABLE x
Init == x = 0
Next == x # Target /\ x' = Target
Holds == x = 0
====
"#,
    )
    .expect("added spec");
    let support = |target| {
        fs::write(
            group.join("Support.tla"),
            format!("---- MODULE Support ----\nTarget == {target}\n====\n"),
        )
        .expect("supporting spec");
    };
    let write_config = |deadlock| {
        fs::write(
            group.join("AddedWork.cfg"),
            format!("INIT Init\nNEXT Next\nINVARIANT Holds\nCHECK_DEADLOCK {deadlock}\n"),
        )
        .expect("write config");
    };
    let check = || run(&git, &rules, Command::Check { map: path.clone() }).expect("check");
    write_config("FALSE");
    support(0);
    assert!(check());
    let catalogue = catalogue();
    let model = draft(&catalogue, &scan(&git, &rules, &base, &head), &map);
    let load_results = || results::load(&git, root, &catalogue, &model, &map);
    support(1);
    assert!(
        load_results().is_err(),
        "supporting spec change invalidates the result"
    );
    assert!(check());
    assert_eq!(
        load_results().expect("rerun results").1["g1/AddedWork.cfg"].exit,
        12
    );
    support(0);
    write_config("TRUE");
    assert!(!check());
    let mut timings = load_results().expect("failed results").2;
    timings.insert("g1/AddedWork.cfg".to_owned(), 9.125);
    write_json(&root.join("timings.json"), &timings).expect("mark failed run");
    assert!(!check());
    let (_, results, timings) = load_results().expect("load results");
    assert_eq!(results["g1/AddedWork.cfg"].exit, 11);
    assert_ne!(
        timings["g1/AddedWork.cfg"], 9.125,
        "a failed run must run again"
    );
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
                ConstantRule::Fixed(value) => *value,
                ConstantRule::Detected { .. } => Scalar::Bool(true),
            };
            (key.as_str(), value)
        })
        .collect();

    let run = |c: &Config, constants: &BTreeMap<&str, Scalar>, exit, expected: Option<&str>| {
        let mut effective = constants.clone();
        if let Some(mutation) = c.mutation {
            effective.extend(mutation.constants.iter().map(|(k, &v)| (k.as_str(), v)));
        }
        repo.write(&c.file, &module.cfg(c, effective));
        let (verdict, seconds) = results::evaluate(repo.path(), c).expect("run everystate");
        println!(
            "{name} {}: exit {}, {:?} distinct, {:?} generated, {:.3} s",
            c.file, verdict.exit, verdict.output.distinct, verdict.output.generated, seconds
        );
        assert_eq!(verdict.exit, exit, "{verdict:?}");
        assert_eq!(verdict.output.name.as_deref(), expected);
        assert!(verdict.output.distinct.expect("states") < 1_000_000);
    };
    for c in module.configs("g1") {
        let expected = c
            .mutation
            .map(|m| m.breaks.as_str())
            .or(negative_control.then_some("SweepCoversCutoff"));
        run(
            &c,
            &constants,
            c.mutation
                .map_or(if negative_control { 12 } else { 0 }, |m| {
                    module.expected_exit(&m.breaks)
                }),
            expected,
        );
    }
    if negative_control {
        constants.insert("CreatedAtIsTxStart", Scalar::Bool(false));
        let c = Config {
            file: format!("{name}.SweepCoversCutoff.cfg"),
            ..module.configs("g1").next().expect("main config")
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
