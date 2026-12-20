//! The step protocol every context's model client speaks (docs/design, choice 1): a Messages
//! request to the model the configuration names for the step, offering one tool and forcing it;
//! the answer is that tool's input.

use serde_json::{Value, json};

use crate::gateway::{JobLimits, ModelAnswer, ModelError, ModelRequest, Step, tool_input};
use crate::project::{JobId, ProjectRef};
use crate::rules::domain::parameters::{LimitParameters, ModelChoice};

/// The tool a step's answer comes through.
pub fn tool(step: Step) -> String {
    format!("plumb_{}", step.as_str())
}

pub fn limits(parameters: &LimitParameters) -> JobLimits {
    JobLimits {
        max_tokens: parameters.max_tokens,
        max_steps: parameters.max_steps,
        max_wall_seconds: parameters.max_wall_seconds,
        max_usd: parameters.max_usd,
        retry_attempts: parameters.retry_attempts,
    }
}

/// How much a step may answer. A proposal lists every candidate of a change; one cut off at the
/// limit is an unreadable answer, not a short one.
fn output_limit(step: Step) -> u32 {
    match step {
        Step::Propose => 8192,
        _ => 4096,
    }
}

/// One step's request, ready for the model port.
pub struct StepCall<'a> {
    pub job: &'a JobId,
    pub project: &'a ProjectRef,
    pub step: Step,
    pub choice: Option<&'a ModelChoice>,
    pub limits: JobLimits,
    pub replay: bool,
    pub system: String,
    pub user: String,
    pub schema: Value,
}

impl StepCall<'_> {
    pub fn request(&self) -> ModelRequest {
        let model = self.choice.map(|c| c.model.clone());
        let body = json!({
            "model": model.clone().unwrap_or_default(),
            "max_tokens": output_limit(self.step),
            "system": self.system,
            "messages": [{"role": "user", "content": self.user}],
            "tools": [{"name": tool(self.step), "description": "Report the answer of this step.", "input_schema": self.schema}],
            "tool_choice": {"type": "tool", "name": tool(self.step)},
        });
        ModelRequest {
            job: Some(self.job.clone()),
            project: self.project.clone(),
            step: Some(self.step),
            provider: self.choice.map(|c| c.provider.clone()),
            model,
            profile: self.choice.map(|c| c.profile.clone()),
            limits: Some(self.limits.clone()),
            replay: Some(self.replay),
            body,
        }
    }
}

/// What a verifier may say about a candidate.
pub const VERDICTS: [&str; 3] = ["confirmed", "refuted", "uncertain"];
/// What a reply to a finding may mean (LEARN-REPLIES).
pub const REPLY_CLASSES: [&str; 6] = [
    "agreed",
    "falsePositive",
    "minor",
    "convention",
    "later",
    "question",
];
/// What the critic may say about a rule candidate.
pub const CRITIC_VERDICTS: [&str; 2] = ["accept", "reject"];

/// The step's answer: the input of the forced tool, in the shape the step asked for. Anything
/// else is an error of its own, so no caller takes it for an answer that found nothing.
pub fn answer(answer: &ModelAnswer, step: Step) -> Result<Value, ModelError> {
    let unreadable = |cause: String| ModelError::Unreadable {
        step: step.as_str(),
        cause,
    };
    let input = tool_input(&answer.body, &tool(step)).map_err(|e| unreadable(e.into()))?;
    check(step, input).map_err(unreadable)?;
    Ok(input.clone())
}

fn check(step: Step, input: &Value) -> Result<(), String> {
    let one_of = |field: &str, values: &[&str]| match input[field].as_str() {
        Some(value) if values.contains(&value) => Ok(()),
        _ => Err(format!("its {field} is none of {}", values.join(", "))),
    };
    let list = |field: &str, texts: &[&str]| {
        let items = input[field]
            .as_array()
            .ok_or_else(|| format!("it has no list of {field}"))?;
        if items
            .iter()
            .all(|item| texts.iter().all(|text| item[*text].is_string()))
        {
            Ok(())
        } else {
            Err(format!("one of its {field} lacks {}", texts.join(", ")))
        }
    };
    match step {
        Step::Triage if !input["extended"].is_boolean() => {
            Err("it does not say whether the review is extended".into())
        }
        Step::Context => {
            list("expectations", &["statement", "quote", "source"])?;
            for (field, texts) in [
                ("missing", ["source", "reference"]),
                ("instructions", ["source", "excerpt"]),
            ] {
                if !input[field].is_null() {
                    list(field, &texts)?;
                }
            }
            Ok(())
        }
        // Each candidate is read by itself, so one unreadable candidate does not cost the rest.
        Step::Propose => list("candidates", &[]),
        Step::Verify => one_of("verdict", &VERDICTS),
        Step::Classify => one_of("class", &REPLY_CLASSES),
        Step::Critic => one_of("verdict", &CRITIC_VERDICTS),
        Step::Triage | Step::Embed => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(step: Step, body: Value) -> Result<Value, String> {
        answer(
            &ModelAnswer {
                body,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
            },
            step,
        )
        .map_err(|e| {
            assert_eq!(e.code(), "answer_unreadable");
            e.to_string()
        })
    }

    fn tool_use(step: Step, input: Value) -> Value {
        json!({"content": [{"type": "tool_use", "name": tool(step), "input": input}], "stop_reason": "tool_use"})
    }

    #[test]
    fn only_a_whole_tool_answer_is_an_answer() {
        let whole = tool_use(Step::Propose, json!({"candidates": []}));
        assert_eq!(
            read(Step::Propose, whole.clone()),
            Ok(json!({"candidates": []}))
        );
        let mut cut = whole.clone();
        cut["stop_reason"] = json!("max_tokens");
        let mut refused = whole.clone();
        refused["stop_reason"] = json!("refusal");
        for (body, why) in [
            (cut, "cut off"),
            (refused, "refused"),
            (
                json!({"content": [{"type": "text", "text": "No defects."}], "stop_reason": "end_turn"}),
                "tool",
            ),
            (json!(""), "Messages"),
            (tool_use(Step::Verify, json!({"candidates": []})), "tool"),
            (tool_use(Step::Propose, json!("[]")), "tool"),
        ] {
            let error = read(Step::Propose, body).expect_err(why);
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn every_step_refuses_an_empty_answer_and_one_of_another_shape() {
        for (step, wrong, right) in [
            (
                Step::Triage,
                json!({"extended": "yes"}),
                json!({"extended": true}),
            ),
            (
                Step::Context,
                json!({"expectations": [{"quote": "q"}]}),
                json!({"expectations": [{"statement": "s", "quote": "q", "source": "t"}]}),
            ),
            (
                Step::Propose,
                json!({"candidates": "none"}),
                json!({"candidates": [{}]}),
            ),
            (
                Step::Verify,
                json!({"verdict": "yes"}),
                json!({"verdict": "refuted"}),
            ),
            (
                Step::Classify,
                json!({"class": "wrong"}),
                json!({"class": "later"}),
            ),
            (
                Step::Critic,
                json!({"verdict": "ok"}),
                json!({"verdict": "accept"}),
            ),
        ] {
            for input in [json!({}), wrong] {
                assert!(read(step, tool_use(step, input)).is_err(), "{step:?}");
            }
            assert!(read(step, tool_use(step, right)).is_ok(), "{step:?}");
        }
    }
}
