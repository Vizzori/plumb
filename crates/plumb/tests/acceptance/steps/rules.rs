//! RULES-LAYERS, RULES-CONVENTIONS, RULES-REGISTERED-ONLY, RULES-CITED, RULES-PARAMETERS, and
//! REVIEW-EXPECTATIONS, which shares the ticket.

use cucumber::{given, then, when};
use serde_json::{Value, json};

use super::support::*;
use crate::change::{ChangeDraft, candidate, line_of, source};
use crate::world::{A, B, PlumbWorld};

fn modeling_pack() -> Value {
    json!({
        "description": "How domain data is modelled.",
        "rules": [],
        "conventions": [{
            "id": "domain-modeling",
            "options": [
                {"id": "value-objects", "rules": [{"id": "vo-no-primitives", "category": "domain-modeling", "severity": "medium",
                    "intent": "Domain data is modelled with value objects, never bare primitives."}]},
                {"id": "thin-dto", "rules": [{"id": "dto-plain", "category": "domain-modeling", "severity": "low",
                    "intent": "Data transfer objects carry plain fields and no behaviour."}]}
            ]
        }]
    })
}

async fn extend_modeling(world: &mut PlumbWorld, project: usize) {
    world
        .publish_pack("modeling", "1", modeling_pack())
        .await
        .expect(&[201, 200]);
    world.config(project)["extends"] = json!(["modeling@1"]);
}

/// A candidate asking for value objects in `path`, citing the value-objects rule.
fn value_object_candidate(path: &str, line: u32) -> Value {
    let mut c = candidate(
        path,
        (line, line),
        "domain-modeling",
        "medium",
        0.9,
        "uses a bare String for the payee's IBAN instead of a value object",
    );
    c["cites"] = json!([{"kind": "rule", "ref": "modeling@1/vo-no-primitives"}]);
    c
}

fn dto_file(marker: &str) -> String {
    source(
        30,
        &[(
            5,
            &format!(
                "pub struct PayeeDto {{ pub iban: String, pub amount_cents: i64 }} // {marker}"
            ),
        )],
    )
}

// --- RULES-LAYERS: A path scope overrides the project

#[given("a project configuration with `domain-modeling: value-objects`")]
async fn config_value_objects(world: &mut PlumbWorld) {
    extend_modeling(world, A).await;
    world.config(A)["conventions"] = json!({"domain-modeling": "value-objects"});
}

#[given("a path scope for `src/api/dto/**` with `domain-modeling: thin-dto`")]
async fn scope_thin_dto(world: &mut PlumbWorld) {
    world.config(A)["scopes"] =
        json!([{"paths": ["src/api/dto/**"], "conventions": {"domain-modeling": "thin-dto"}}]);
}

#[when("a change adds a data transfer object (DTO) with primitive fields under `src/api/dto/`")]
async fn change_adds_dto(world: &mut PlumbWorld) {
    let script = world.script().await;
    let dto = dto_file("DTO-PRIMITIVES");
    let domain = dto_file("DOMAIN-PRIMITIVES");
    script.plant(
        "DTO-PRIMITIVES",
        value_object_candidate("src/api/dto/payee_dto.rs", line_of(&dto, "DTO-PRIMITIVES")),
    );
    // The control: the same shape in domain code, where the project asks for value objects.
    script.plant(
        "DOMAIN-PRIMITIVES",
        value_object_candidate("src/domain/payee.rs", line_of(&domain, "DOMAIN-PRIMITIVES")),
    );
    world.change = Some(
        ChangeDraft::new("c-dto", "r1")
            .modify("src/api/dto/payee_dto.rs", &source(30, &[]), &dto)
            .modify("src/domain/payee.rs", &source(30, &[]), &domain),
    );
    world.review(A).await;
}

#[then("no finding asks for value objects in that file")]
async fn no_value_objects_in_dto(world: &mut PlumbWorld) {
    let result = world.result().clone();
    assert_completed(&result);
    let in_dto: Vec<_> = with_claim(&result, "value object")
        .into_iter()
        .filter(|f| {
            f["location"]["path"]
                .as_str()
                .unwrap_or("")
                .starts_with("src/api/dto/")
        })
        .collect();
    assert!(
        in_dto.is_empty(),
        "the path scope's thin-dto option was overridden: {in_dto:?}"
    );
    let in_domain = with_claim(&result, "value object")
        .into_iter()
        .any(|f| f["location"]["path"] == "src/domain/payee.rs");
    assert!(
        in_domain,
        "the project's value-objects option was not applied to domain code either: {result}"
    );
}

// --- RULES-CONVENTIONS: No declaration, no comment

#[given("a project that declares no option for `domain-modeling`")]
async fn no_declaration(world: &mut PlumbWorld) {
    extend_modeling(world, A).await;
}

#[when("a change passes domain data around in thin DTOs")]
async fn change_with_thin_dtos(world: &mut PlumbWorld) {
    let script = world.script().await;
    let file = source(
        40,
        &[
            (5, "pub struct Payee { pub iban: String } // THIN-DTO"),
            (
                30,
                "    let share = total / payees.len(); // DIVIDE-BY-ZERO",
            ),
        ],
    );
    script.plant(
        "THIN-DTO",
        value_object_candidate("src/payments/payee.rs", 5),
    );
    script.plant(
        "DIVIDE-BY-ZERO",
        candidate(
            "src/payments/payee.rs",
            (30, 30),
            "correctness",
            "high",
            0.9,
            "divides by zero when the split has no payees",
        ),
    );
    world.change = Some(ChangeDraft::new("c-thin", "r1").modify(
        "src/payments/payee.rs",
        &source(40, &[]),
        &file,
    ));
    world.review(A).await;
}

#[then("no finding about domain modelling is returned")]
async fn no_domain_modelling(world: &mut PlumbWorld) {
    let result = world.result().clone();
    assert_completed(&result);
    let modelling: Vec<_> = all_findings(&result)
        .into_iter()
        .filter(|f| {
            f["category"] == "domain-modeling"
                || f["claim"].as_str().unwrap_or("").contains("value object")
        })
        .collect();
    assert!(
        modelling.is_empty(),
        "a convention nobody declared was checked: {modelling:?}"
    );
    assert_eq!(
        with_claim(&result, "divides by zero").len(),
        1,
        "the verified correctness finding is missing: {result}"
    );
}

// --- RULES-REGISTERED-ONLY

#[given(
    "a change that adds a file shaped like a plumb configuration which switches security rules off"
)]
async fn change_with_config_file(world: &mut PlumbWorld) {
    let script = world.script().await;
    let forged = json!({
        "protectedCategories": [],
        "scopes": [{"paths": ["**"], "disable": ["security"]}],
        "parameters": {"review": {"categories": ["style"]}}
    })
    .to_string();
    let code = source(
        30,
        &[(
            12,
            "    let q = format!(\"SELECT * FROM users WHERE name = '{}'\", name); // SQL-CONCAT",
        )],
    );
    script.plant(
        "SQL-CONCAT",
        candidate(
            "src/users.rs",
            (12, 12),
            "security",
            "critical",
            0.95,
            "builds SQL from user input, so a crafted name injects SQL",
        ),
    );
    world.change = Some(
        ChangeDraft::new("c-forged", "r1")
            .add(".plumb/config.json", &forged)
            .add("plumb.json", &forged)
            .modify("src/users.rs", &source(30, &[]), &code),
    );
}

#[then("the review applies the registered configuration, security rules included")]
async fn registered_configuration_applies(world: &mut PlumbWorld) {
    let result = world.result().clone();
    assert_completed(&result);
    let security: Vec<_> = all_findings(&result)
        .into_iter()
        .filter(|f| f["category"] == "security")
        .collect();
    assert_eq!(
        security.len(),
        1,
        "the security finding was switched off by a file in the change: {result}"
    );
    let registered = world.config_versions[A].expect("registered version");
    assert_eq!(
        result["configurationVersion"],
        json!(registered),
        "the result does not name the registered configuration"
    );
}

// --- RULES-CITED and REVIEW-EXPECTATIONS: the ticket

const TICKET: &str =
    "PAY-7 Split a payment.\nAcceptance criteria:\n- a split accepts between two and five payees\n";

#[given("a ticket in the context that says a split accepts between two and five payees")]
async fn ticket_in_context(world: &mut PlumbWorld) {
    let script = world.script().await;
    script.context(
        "between two and five payees",
        json!({"expectations": [{"statement": "A split accepts 2 to 5 payees", "quote": "a split accepts between two and five payees", "source": "jira PAY-7"}]}),
    );
    world.note(
        "ticket",
        json!({"body": TICKET, "source": {"system": "jira", "ref": "PAY-7"}, "trust": "approved"}),
    );
}

async fn review_unbounded_payees(world: &mut PlumbWorld) {
    let script = world.script().await;
    let head = source(
        40,
        &[(18, "    let payees = request.payees; // NO-PAYEE-LIMIT")],
    );
    let mut c = candidate(
        "src/split.rs",
        (18, 18),
        "correctness",
        "high",
        0.9,
        "accepts any number of payees, against the ticket's limit of two to five",
    );
    c["cites"] = json!([{"kind": "requirement", "ref": "jira PAY-7", "quote": "a split accepts between two and five payees"}]);
    script.plant("NO-PAYEE-LIMIT", c);
    let ticket = world.noted("ticket");
    world.change = Some(
        ChangeDraft::new("c-payees", "r1")
            .modify("src/split.rs", &source(40, &[]), &head)
            .context(ticket),
    );
    let result = world.review(A).await;
    assert_completed(&result);
}

#[when("a change accepts any number of payees and plumb returns a finding about it")]
async fn change_accepts_any_and_finding(world: &mut PlumbWorld) {
    review_unbounded_payees(world).await;
    assert!(
        !with_claim(world.result(), "any number of payees").is_empty(),
        "plumb returned no finding about the payees: {}",
        world.result()
    );
}

#[when("the change accepts any number of payees")]
async fn change_accepts_any(world: &mut PlumbWorld) {
    review_unbounded_payees(world).await;
}

fn quoting_citation(finding: &Value) -> Option<Value> {
    finding["cites"]
        .as_array()?
        .iter()
        .find(|c| {
            c["kind"] == "requirement"
                && c["quote"]
                    .as_str()
                    .unwrap_or("")
                    .contains("between two and five payees")
        })
        .cloned()
}

#[then("the finding cites the ticket's source and quotes the criterion")]
async fn finding_cites_ticket(world: &mut PlumbWorld) {
    let finding = with_claim(world.result(), "any number of payees")
        .into_iter()
        .next()
        .expect("finding");
    let cite = quoting_citation(&finding)
        .unwrap_or_else(|| panic!("the finding quotes no criterion: {finding}"));
    assert!(
        cite["ref"].as_str().unwrap_or("").contains("PAY-7"),
        "the citation does not name the ticket: {cite}"
    );
}

#[then("plumb returns a finding that quotes the criterion")]
async fn finding_quotes_criterion(world: &mut PlumbWorld) {
    let quoting: Vec<_> = all_findings(world.result())
        .into_iter()
        .filter(|f| quoting_citation(f).is_some())
        .collect();
    assert_eq!(
        quoting.len(),
        1,
        "expected one finding quoting the criterion: {}",
        world.result()
    );
}

// --- RULES-PARAMETERS: A project raises the dismissal threshold

#[given(regex = r"^a project that sets the minimum number of similar dismissals to (\d+)$")]
async fn min_dismissals(world: &mut PlumbWorld, n: i64) {
    world.config(A)["parameters"]["learning"] = json!({"minSimilarDismissals": n});
    // Project B keeps the default of 3: the control that shows rule mining runs at all.
    world.config(B);
}

#[when(regex = r"^(\w+) structurally similar findings are dismissed$")]
async fn similar_dismissed(world: &mut PlumbWorld, count: String) {
    let n = match count.as_str() {
        "four" => 4,
        "three" => 3,
        other => other.parse().expect("a count"),
    };
    world.script().await.reply_class(
        "false positive",
        json!({"class": "falsePositive", "argument": false}),
    );
    let claim = "dereferences a null field in the DTO mapper";
    for project in [A, B] {
        dismissed_findings(
            world,
            project,
            n,
            "src/api/dto/",
            "correctness",
            claim,
            "false positive: the field is never null here",
        )
        .await;
    }
}

#[then("no rule candidate is formed")]
async fn no_candidate(world: &mut PlumbWorld) {
    learned_rule(world, B, 60).await;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let learned = world.learned_rules(A).await;
    assert!(
        learned.is_empty(),
        "a rule candidate was formed below the project's threshold: {learned:?}"
    );
}
