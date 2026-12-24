//! ```` ```explorer ```` blocks, the walk: the path the code takes through the flow diagram above the
//! block, one for each combination of the options the reader can pick.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use crate::limits::{self, over, wordy};
use crate::page::FlowSide;
use crate::validate::is_numbered;

/// Keeps the coverage check and the page small; it does not steer how a path is modelled.
const MAX_COMBINATIONS: usize = 1000;
/// Combinations listed per kind of coverage error; the rest are counted.
const SHOWN_COMBINATIONS: usize = 5;
/// The input that picks the Before or After diagram of a PR overview.
const SIDE: &str = "side";
const SIDE_OPTIONS: [&str; 2] = ["after", "before"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Explorer {
    #[serde(default)]
    inputs: Vec<Input>,
    paths: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    #[serde(default)]
    label: Option<String>,
    options: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    #[serde(default)]
    when: BTreeMap<String, String>,
    #[serde(default)]
    outcome: Option<String>,
    #[serde(default)]
    unreachable: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(rename = "box")]
    key: String,
    text: String,
    at: String,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    stop: bool,
}

/// Problems in the explorer block that starts at `line`, checked against `flows`, the flow blocks
/// above it in page order. `nodes` holds the map's node ids when there is a map. `cite(side, span)`
/// checks a step's `path:line` at the commit of that side and returns its problem.
pub fn check(
    text: &str,
    line: usize,
    flows: &[(FlowSide, Value)],
    nodes: Option<&HashSet<String>>,
    cite: &mut dyn FnMut(FlowSide, &str) -> Option<String>,
) -> Vec<String> {
    let mut errs = Vec::new();
    let mut err = |msg: String| errs.push(format!("explorer block at line {line}: {msg}"));
    let explorer: Explorer = match serde_json::from_str(text) {
        Ok(explorer) => explorer,
        Err(e) => {
            err(format!("not valid JSON ({e})"));
            return errs;
        }
    };
    check_inputs(&explorer.inputs, &mut err);
    let count = explorer
        .inputs
        .iter()
        .try_fold(1usize, |n, i| n.checked_mul(i.options.len()))
        .filter(|&n| n <= MAX_COMBINATIONS);
    if count.is_none() {
        err(format!(
            "more than {MAX_COMBINATIONS} combinations of options"
        ));
        return errs;
    }
    let inputs: BTreeMap<&str, &Input> = explorer
        .inputs
        .iter()
        .map(|i| (i.name.as_str(), i))
        .collect();
    let sided = inputs.contains_key(SIDE);
    // Node ids in prose become chips on the page, so each must be in the map.
    let unknown_ids = |text: &str| -> Vec<String> {
        nodes.map_or_else(Vec::new, |nodes| {
            text.split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| is_numbered(w, "N") && !nodes.contains(*w))
                .map(str::to_owned)
                .collect()
        })
    };
    for (i, case) in explorer.paths.iter().enumerate() {
        let at = format!("path {}", i + 1);
        for (name, option) in &case.when {
            match inputs.get(name.as_str()) {
                None => err(format!("{at}: no input {name:?}")),
                Some(input) if !input.options.contains_key(option) => {
                    err(format!("{at}: input {name:?} has no option {option:?}"));
                }
                Some(_) => {}
            }
        }
        match (&case.unreachable, case.steps.is_empty()) {
            (Some(_), false) => err(format!("{at}: give \"steps\" or \"unreachable\", not both")),
            (None, true) => err(format!("{at}: needs \"steps\" or \"unreachable\"")),
            _ => {}
        }
        for (field, value) in [
            ("outcome", &case.outcome),
            ("unreachable", &case.unreachable),
        ] {
            if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                err(format!("{at}: \"{field}\" is empty"));
            }
            let value = value.as_deref().unwrap_or_default();
            if let Some(problem) = wordy(&format!("\"{field}\""), value, limits::STEP_WORDS) {
                err(format!("{at}: {problem}"));
            }
            for id in unknown_ids(value) {
                err(format!("{at}: {id} is not a node in the map"));
            }
        }
        if sided && !case.steps.is_empty() && !case.when.contains_key(SIDE) {
            err(format!(
                "{at}: name \"side\" in \"when\": its steps are drawn on one diagram"
            ));
        }
        if let Some(problem) = over(&at, case.steps.len(), limits::STEPS, "steps") {
            err(problem);
        }
        for (j, step) in case.steps.iter().enumerate() {
            let at = format!("{at}, step {}", j + 1);
            if let Some(problem) = wordy(&at, &step.text, limits::STEP_WORDS) {
                err(problem);
            }
            if step.text.trim().is_empty() {
                err(format!("{at}: \"text\" is empty"));
            }
            for id in step.n.iter().cloned().chain(unknown_ids(&step.text)) {
                if nodes.is_some_and(|nodes| !nodes.contains(&id)) {
                    err(format!("{at}: {id} is not a node in the map"));
                }
            }
            if step.stop && j + 1 != case.steps.len() {
                err(format!("{at}: only the last step can stop"));
            }
        }
    }

    let target = |side: Option<&str>| -> Option<(FlowSide, &Value)> {
        let want = side.map(|s| {
            if s == "before" {
                FlowSide::Before
            } else {
                FlowSide::After
            }
        });
        flows
            .iter()
            .rev()
            .find(|(s, _)| want.is_none_or(|w| *s == w))
            .map(|(s, spec)| (*s, spec))
    };
    // Each path is checked once per diagram it is drawn on.
    let mut drawn: Vec<(usize, FlowSide, &Value)> = Vec::new();
    let (mut gaps, mut overlaps) = (Vec::new(), Vec::new());
    for combo in combinations(&explorer.inputs) {
        let matching: Vec<usize> = explorer
            .paths
            .iter()
            .enumerate()
            .filter(|(_, case)| {
                case.when
                    .iter()
                    .all(|(name, option)| combo.get(name.as_str()) == Some(&option.as_str()))
            })
            .map(|(i, _)| i)
            .collect();
        let shown = if combo.is_empty() {
            "the walk".to_owned()
        } else {
            combo
                .iter()
                .map(|(name, option)| format!("{name}={option}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match matching[..] {
            [] => gaps.push(format!("no path for {shown}")),
            [_] => {}
            _ => {
                let list: Vec<String> = matching.iter().map(|i| (i + 1).to_string()).collect();
                overlaps.push(format!("paths {} all match {shown}", list.join(", ")));
            }
        }
        // An unreachable combination is drawn on no diagram.
        if matching.iter().all(|&i| explorer.paths[i].steps.is_empty()) {
            continue;
        }
        let side = sided.then(|| combo[SIDE]);
        let Some((s, spec)) = target(side) else {
            err(format!(
                "no {}flow block above it for {shown}",
                side.map_or(String::new(), |s| format!("{s} "))
            ));
            continue;
        };
        for i in matching {
            if !drawn.iter().any(|&(d, ds, _)| d == i && ds == s) {
                drawn.push((i, s, spec));
            }
        }
    }
    for problems in [gaps, overlaps] {
        let more = problems.len().saturating_sub(SHOWN_COMBINATIONS);
        problems
            .into_iter()
            .take(SHOWN_COMBINATIONS)
            .for_each(&mut err);
        if more > 0 {
            err(format!("… and {more} more like it"));
        }
    }
    drawn.sort_by_key(|&(i, _, _)| i);
    for (i, side, spec) in drawn {
        for (j, step) in explorer.paths[i].steps.iter().enumerate() {
            let at = format!("path {}, step {}", i + 1, j + 1);
            if spec["nodes"].get(&step.key).is_none() {
                let which = match side {
                    FlowSide::Before => "Before ",
                    FlowSide::After => "After ",
                    FlowSide::Neither => "",
                };
                err(format!(
                    "{at}: box {:?} is not in the {which}flow block",
                    step.key
                ));
            }
            if let Some(problem) = cite(side, &step.at) {
                err(format!("{at}: {problem}"));
            }
        }
    }
    errs
}

fn check_inputs(inputs: &[Input], err: &mut impl FnMut(String)) {
    let mut names = HashSet::new();
    for input in inputs {
        let at = format!("input {:?}", input.name);
        if !names.insert(input.name.as_str()) {
            err(format!("{at} is given twice"));
        }
        if input.options.is_empty() {
            err(format!("{at}: needs an option"));
        }
        // The page lists number-like keys first, whatever order the block gives.
        for key in input.options.keys() {
            if !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()) {
                err(format!("{at}: option key {key:?} is a number: use a word"));
            }
        }
        let labels = input.label.iter().chain(input.options.values());
        if labels.into_iter().any(|l| l.trim().is_empty()) {
            err(format!("{at}: a label is empty"));
        }
        if input.name == SIDE && !input.options.keys().eq(SIDE_OPTIONS) {
            err(format!(
                "{at}: its options must be \"before\" and \"after\""
            ));
        }
    }
}

/// Every choice of one option per input.
fn combinations(inputs: &[Input]) -> Vec<BTreeMap<&str, &str>> {
    let mut combos = vec![BTreeMap::new()];
    for input in inputs {
        combos = combos
            .iter()
            .flat_map(|combo| {
                input.options.keys().map(|option| {
                    let mut next = combo.clone();
                    next.insert(input.name.as_str(), option.as_str());
                    next
                })
            })
            .collect();
    }
    combos
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::{Value, json};

    use super::check;
    use crate::page::FlowSide;

    fn flow(keys: &[&str]) -> Value {
        let nodes: serde_json::Map<String, Value> = keys
            .iter()
            .map(|k| ((*k).to_owned(), json!({ "label": k })))
            .collect();
        json!({ "nodes": nodes })
    }

    fn errors(explorer: &Value, flows: &[(FlowSide, Value)]) -> Vec<String> {
        let nodes: HashSet<String> = ["N1".to_owned()].into();
        let mut cite = |side: FlowSide, span: &str| {
            let at = match side {
                FlowSide::Before => "base",
                FlowSide::After => "head",
                FlowSide::Neither => "sha",
            };
            (span == "bad.rs:1").then(|| format!("`{span}`: no such file at {at}"))
        };
        check(&explorer.to_string(), 7, flows, Some(&nodes), &mut cite)
            .into_iter()
            .map(|e| {
                e.trim_start_matches("explorer block at line 7: ")
                    .to_owned()
            })
            .collect()
    }

    fn step(key: &str, at: &str) -> Value {
        json!({ "box": key, "text": "does it", "at": at })
    }

    #[test]
    fn a_path_per_combination_is_checked_against_its_side() {
        let flows = [
            (FlowSide::Before, flow(&["a"])),
            (FlowSide::After, flow(&["a", "b"])),
        ];
        let explorer = json!({
            "inputs": [
                { "name": "side", "options": { "before": "Before", "after": "After" } },
                { "name": "account", "label": "Account", "options": { "sso": "SSO", "pw": "Password" } }
            ],
            "paths": [
                { "when": { "side": "before", "account": "sso" }, "unreachable": "Section hidden" },
                { "when": { "side": "before", "account": "pw" }, "steps": [step("a", "a.rs:1")] },
                { "when": { "side": "after" }, "outcome": "Token issued",
                  "steps": [step("a", "a.rs:1"), { "box": "b", "text": "issues", "at": "a.rs:2", "n": "N1", "stop": true }] }
            ]
        });
        assert_eq!(errors(&explorer, &flows), Vec::<String>::new());
    }

    #[test]
    fn a_walk_needs_no_input_but_exactly_one_path() {
        let flows = [(FlowSide::Neither, flow(&["a"]))];
        let walk = json!({ "paths": [{ "steps": [step("a", "a.rs:1")] }] });
        assert_eq!(errors(&walk, &flows), Vec::<String>::new());
        assert_eq!(
            errors(&json!({ "paths": [] }), &flows),
            ["no path for the walk"]
        );
    }

    #[test]
    fn a_walk_keeps_to_few_short_steps() {
        let words = |n: usize| vec!["word"; n].join(" ");
        let path = |steps: usize, text: usize| {
            let step = json!({ "box": "a", "text": words(text), "at": "a.rs:1" });
            json!({ "paths": [{ "outcome": words(text), "steps": vec![step; steps] }] })
        };
        let flows = [(FlowSide::Neither, flow(&["a"]))];
        assert_eq!(errors(&path(7, 15), &flows), Vec::<String>::new());
        assert_eq!(
            errors(&path(8, 15), &flows),
            ["path 1 has 8 steps, the limit is 7"]
        );
        assert_eq!(
            errors(&path(1, 16), &flows),
            [
                "path 1: \"outcome\" has 16 words, the limit is 15",
                "path 1, step 1 has 16 words, the limit is 15",
            ]
        );
    }

    #[test]
    fn many_inputs_and_options_are_allowed() {
        let six = json!({ "a": "A", "b": "B", "c": "C", "d": "D", "e": "E", "f": "F" });
        let three = json!({ "a": "A", "b": "B", "c": "C" });
        let inputs: Vec<Value> = (1..=5)
            .map(|i| json!({ "name": format!("x{i}"), "options": if i == 1 { &six } else { &three } }))
            .collect();
        let explorer = json!({ "inputs": inputs, "paths": [{ "steps": [step("a", "a.rs:1")] }] });
        assert_eq!(
            errors(&explorer, &[(FlowSide::Neither, flow(&["a"]))]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn explorer_problems() {
        let flows = [
            (FlowSide::Before, flow(&["a"])),
            (FlowSide::After, flow(&["a"])),
        ];
        let explorer = json!({
            "inputs": [
                { "name": "side", "options": { "before": "Before", "after": "After" } },
                { "name": "tfa", "options": { "none": "None", "totp": "TOTP", "key": "Key" } }
            ],
            "paths": [
                { "when": { "side": "before" }, "steps": [step("b", "a.rs:1")] },
                { "when": { "side": "after", "tfa": "none" },
                  "steps": [{ "box": "a", "text": "x", "at": "bad.rs:1", "n": "N9", "stop": true }, step("a", "a.rs:2")] },
                { "when": { "side": "after", "tfa": "none" }, "unreachable": "Off" },
                { "when": { "tfa": "sms" }, "unreachable": "" },
                { "when": { "side": "after", "tfa": "totp" } }
            ]
        });
        assert_eq!(
            errors(&explorer, &flows),
            [
                "path 2, step 1: N9 is not a node in the map",
                "path 2, step 1: only the last step can stop",
                "path 4: input \"tfa\" has no option \"sms\"",
                "path 4: \"unreachable\" is empty",
                "path 5: needs \"steps\" or \"unreachable\"",
                "no path for side=after, tfa=key",
                "paths 2, 3 all match side=after, tfa=none",
                "path 1, step 1: box \"b\" is not in the Before flow block",
                "path 2, step 1: `bad.rs:1`: no such file at head",
            ]
        );
    }

    #[test]
    fn an_unreachable_side_needs_no_diagram() {
        let explorer = json!({
            "inputs": [{ "name": "side", "options": { "before": "Before", "after": "After" } }],
            "paths": [
                { "when": { "side": "before" }, "unreachable": "The flow is new" },
                { "when": { "side": "after" }, "steps": [step("a", "a.rs:1")] }
            ]
        });
        assert_eq!(
            errors(&explorer, &[(FlowSide::After, flow(&["a"]))]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn rules_that_keep_the_page_right() {
        let explorer = json!({
            "inputs": [
                { "name": "side", "options": { "before": "Before", "after": "After" } },
                { "name": "code", "options": { "200": "OK", "500": "Error" } }
            ],
            "paths": [
                { "outcome": "Fixed by N8", "steps": [{ "box": "a", "text": "N7 runs", "at": "a.rs:1" }] }
            ]
        });
        let flows = [
            (FlowSide::Before, flow(&["a"])),
            (FlowSide::After, flow(&["a"])),
        ];
        assert_eq!(
            errors(&explorer, &flows),
            [
                "input \"code\": option key \"200\" is a number: use a word",
                "input \"code\": option key \"500\" is a number: use a word",
                "path 1: N8 is not a node in the map",
                "path 1: name \"side\" in \"when\": its steps are drawn on one diagram",
                "path 1, step 1: N7 is not a node in the map",
            ]
        );
    }

    #[test]
    fn coverage_errors_are_capped_and_combinations_bounded() {
        let ten: serde_json::Map<String, Value> =
            (0..10).map(|i| (format!("o{i}"), json!("O"))).collect();
        let explorer = json!({
            "inputs": [
                { "name": "x", "options": ten },
                { "name": "y", "options": { "a": "A", "b": "B" } }
            ],
            "paths": [{ "when": { "y": "a" }, "steps": [step("a", "a.rs:1")] }]
        });
        let errs = errors(&explorer, &[(FlowSide::Neither, flow(&["a"]))]);
        assert_eq!(errs.len(), 6, "{errs:?}");
        assert_eq!(errs[5], "… and 5 more like it");
        let big = json!({
            "inputs": [{ "name": "x", "options": ten }, { "name": "y", "options": ten }, { "name": "z", "options": ten }, { "name": "w", "options": { "a": "A", "b": "B" } }],
            "paths": []
        });
        assert_eq!(
            errors(&big, &[]),
            ["more than 1000 combinations of options"]
        );
        let no_flow = json!({ "inputs": [{ "name": "x", "options": { "a": "A" } }], "paths": [{ "steps": [step("a", "a.rs:1")] }] });
        assert_eq!(errors(&no_flow, &[]), ["no flow block above it for x=a"]);
    }

    #[test]
    fn the_flow_must_be_above_and_side_options_fixed() {
        let explorer = json!({
            "inputs": [{ "name": "side", "options": { "before": "Before", "now": "Now" } }],
            "paths": [{ "when": { "side": "now" }, "steps": [step("a", "a.rs:1")] }, { "when": { "side": "before" }, "unreachable": "Gone" }]
        });
        assert_eq!(
            errors(&explorer, &[(FlowSide::Before, flow(&["a"]))]),
            [
                "input \"side\": its options must be \"before\" and \"after\"",
                "no now flow block above it for side=now",
            ]
        );
        assert_eq!(
            errors(&json!({ "inputs": [], "paths": [], "extra": 1 }), &[]),
            [
                "not valid JSON (unknown field `extra`, expected `inputs` or `paths` at line 1 column 8)"
            ]
        );
    }
}
