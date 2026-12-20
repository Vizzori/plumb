//! A setting plumb accepts is one it honours; every other one is refused when it is registered
//! (RULES-PARAMETERS, REVIEW-VERIFIED).

use plumb_testkit::client::{Answer, Body};
use reqwest::Method;
use serde_json::{Value, json};

use crate::harness::{Plumb, config};

async fn publish(plumb: &Plumb, version: &str, pack: Value) -> Answer {
    let path = format!("/v1/packs/house/versions/{version}");
    plumb
        .call(
            Method::PUT,
            &path,
            &plumb.keys.organization_key,
            Body::Json(pack),
        )
        .await
}

fn refused(answer: &Answer, name: &str) {
    assert_eq!(answer.expect(&[400])["code"], "contract_violation");
    let message = answer.expect(&[400])["message"].as_str().expect("message");
    assert!(message.contains(name), "{name}: {message}");
}

#[tokio::test]
async fn a_configuration_plumb_would_not_honour_is_refused() {
    let plumb = Plumb::start().await;
    let model = json!({"provider": "family-a", "model": "m", "profile": "trusted"});
    let rule = |extra: Value| {
        let mut rule = json!({"id": "r", "category": "correctness", "intent": "Check it."});
        rule.as_object_mut()
            .expect("rule")
            .extend(extra.as_object().expect("extra").clone());
        json!({"rules": [rule]})
    };
    for (layer, name) in [
        (
            json!({"parameters": {"escalation": {"dailyBudgetUsd": 5}}}),
            "dailyBudgetUsd",
        ),
        (
            json!({"parameters": {"learning": {"replayMaxUsd": 5}}}),
            "replayMaxUsd",
        ),
        (
            json!({"parameters": {"review": {"maxFindings": 5}}}),
            "maxFindings",
        ),
        (json!({"parameters": {"models": {"embed": model}}}), "embed"),
        (
            json!({"parameters": {"models": {"verify": model}}}),
            "verifierDifferentFamily",
        ),
        (
            json!({"scopes": [{"paths": ["a/**"], "parameters": {"review": {}}}]}),
            "path scope",
        ),
        (
            rule(json!({"scope": {"languages": ["rust"]}})),
            "scope.languages",
        ),
        (rule(json!({"pattern": "$X.unwrap()"})), "pattern"),
        (rule(json!({"severity": "urgent"})), "urgent"),
    ] {
        let mut changed = config();
        merge(&mut changed, &layer);
        refused(&plumb.put_config(changed).await, name);
    }
    plumb.configure(config()).await;
    plumb.finish().await;
}

#[tokio::test]
async fn a_rule_pack_plumb_would_not_honour_is_refused() {
    let plumb = Plumb::start().await;
    let scoped = json!({"id": "r", "category": "correctness", "intent": "Check it.",
                        "scope": {"languages": ["rust"]}});
    let convention = json!({"rules": [], "conventions": [
        {"id": "c", "options": [{"id": "o", "rules": [scoped]}]}]});
    for (pack, name) in [
        (json!({"rules": [scoped]}), "scope.languages"),
        (convention, "scope.languages"),
        (
            json!({"rules": [], "parameters": {"learning": {"replayMaxUsd": 1}}}),
            "replayMaxUsd",
        ),
    ] {
        refused(&publish(&plumb, "1", pack).await, name);
    }
    plumb.finish().await;
}

fn merge(base: &mut Value, layer: &Value) {
    match (base, layer) {
        (Value::Object(base), Value::Object(layer)) => {
            for (key, value) in layer {
                merge(base.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (base, layer) => *base = layer.clone(),
    }
}
