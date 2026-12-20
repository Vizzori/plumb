//! Helpers the step modules share.

use serde_json::{Value, json};

use crate::change::{ChangeDraft, candidate, line_of, source};
use crate::world::{PROJECTS, PlumbWorld};
use plumb_testkit::client::Answer;

/// Every finding of a result: placed and unplaced.
pub fn all_findings(result: &Value) -> Vec<Value> {
    let mut out = result["findings"].as_array().cloned().unwrap_or_default();
    out.extend(result["unplaced"].as_array().cloned().unwrap_or_default());
    out
}

pub fn placed(result: &Value) -> Vec<Value> {
    result["findings"].as_array().cloned().unwrap_or_default()
}

/// The findings whose claim contains `needle`.
pub fn with_claim(result: &Value, needle: &str) -> Vec<Value> {
    all_findings(result)
        .into_iter()
        .filter(|f| f["claim"].as_str().unwrap_or("").contains(needle))
        .collect()
}

pub fn assert_completed(result: &Value) {
    assert_eq!(
        result["status"], "completed",
        "the review did not complete: {}",
        result
    );
}

/// The answer is a refusal with `status`, and its error names `rule` — by a dedicated code in
/// `codes`, or by a contract violation whose message or details name it.
pub fn assert_refusal(answer: &Answer, status: u16, codes: &[&str], rule: &str) {
    answer.expect(&[status]);
    let code = answer.code().unwrap_or("");
    let named = codes.contains(&code)
        || (code == "contract_violation" && answer.body.to_string().contains(rule));
    assert!(
        named,
        "{} refused with {status} but its error does not name {codes:?} or the rule '{rule}': {}",
        answer.operation, answer.body
    );
}

/// A file with one planted defect: `marker` on `line` of a `lines`-line file.
pub fn defect_file(lines: u32, line: u32, marker: &str) -> String {
    source(
        lines,
        &[(
            line,
            &format!("    let risky = input.unwrap(); // {marker}"),
        )],
    )
}

/// A one-file change whose head has `marker` on `line` and whose base lacks it, and the
/// candidate the proposer reports for it, planted.
pub async fn change_with_defect(
    world: &mut PlumbWorld,
    change: &str,
    path: &str,
    marker: &str,
    category: &str,
    severity: &str,
    claim: &str,
) -> (ChangeDraft, Value) {
    let base = source(60, &[]);
    let head = defect_file(60, 40, marker);
    let line = line_of(&head, marker);
    let found = candidate(path, (line, line), category, severity, 0.9, claim);
    world.script().await.plant(marker, found.clone());
    (
        ChangeDraft::new(change, &format!("{change}-r1")).modify(path, &base, &head),
        found,
    )
}

/// Review a one-file change with one planted defect; return the result and the finding.
pub async fn reviewed_finding(
    world: &mut PlumbWorld,
    project: usize,
    change: &str,
    path: &str,
    category: &str,
    claim: &str,
) -> (Value, Value) {
    let marker = format!("DEFECT-{change}");
    let (draft, _) =
        change_with_defect(world, change, path, &marker, category, "medium", claim).await;
    world.change = Some(draft);
    let result = world.review(project).await;
    assert_completed(&result);
    let finding = with_claim(&result, claim)
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            panic!("the review of {change} did not return the planted finding: {result}")
        });
    (result, finding)
}

/// A reply event to a finding.
pub fn reply(finding: &str, text: &str, author: &str, role: &str) -> Value {
    json!({"type": "reply", "findingId": finding, "text": text, "author": {"id": author, "role": role}})
}

/// A closure event.
pub fn closed(change: &str, revision: &str, state: &str) -> Value {
    json!({"type": "change_closed", "changeId": change, "revision": revision, "state": state})
}

/// The status of one finding in a change's state.
pub async fn finding_status(
    world: &mut PlumbWorld,
    project: usize,
    change: &str,
    finding: &str,
) -> Value {
    let state = world.change_state(project, change).await;
    state["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|f| f["finding"]["id"] == finding)
        .unwrap_or_else(|| panic!("the state of {change} does not hold finding {finding}: {state}"))
}

/// Review `n` changes in `project`, each returning one structurally similar finding under
/// `dir`, and have two maintainers reply to them in turn with `text`. Returns the finding ids.
pub async fn dismissed_findings(
    world: &mut PlumbWorld,
    project: usize,
    n: usize,
    dir: &str,
    category: &str,
    claim: &str,
    text: &str,
) -> Vec<String> {
    // Two maintainers take turns, so every pattern has the default minimum of distinct people.
    let people = ["m-1", "m-2"];
    let mut ids = Vec::new();
    for i in 0..n {
        let change = format!(
            "{}-{}{category}-{i}-{}",
            PROJECTS[project],
            dir.replace('/', "-"),
            plumb_testkit::short_id()
        );
        let path = format!("{dir}mapper_{i}.rs");
        let (_, finding) = reviewed_finding(world, project, &change, &path, category, claim).await;
        let id = finding["id"].as_str().expect("finding id").to_string();
        let author = people[i % people.len()];
        world
            .feedback(project, vec![reply(&id, text, author, "maintainer")])
            .await
            .expect(&[202]);
        ids.push(id);
    }
    ids
}

/// Wait until a learned rule exists in `project` and return it.
pub async fn learned_rule(world: &mut PlumbWorld, project: usize, seconds: u64) -> Value {
    world
        .eventually(seconds, "a learned rule candidate was formed", async |w| {
            w.learned_rules(project).await.into_iter().next()
        })
        .await
}

/// Glob match with `*` (within a segment) and `**` (any depth).
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', rest @ ..] => {
                let rest = rest.strip_prefix(b"/").unwrap_or(rest);
                (0..=s.len()).any(|i| go(rest, &s[i..]))
            }
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| go(rest, &s[i..])),
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    let pattern = if pattern.ends_with('/') {
        format!("{pattern}**")
    } else {
        pattern.to_string()
    };
    go(pattern.as_bytes(), path.as_bytes())
}

/// The paths a rule's scope covers.
pub fn scope_paths(rule: &Value) -> Vec<String> {
    rule["scope"]["paths"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect()
}
