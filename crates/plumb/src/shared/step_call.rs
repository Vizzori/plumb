//! The step protocol every context's model client speaks (docs/design, choice 1): a Messages
//! request to the model the configuration names for the step, offering one tool and forcing it;
//! the answer is that tool's input.

use serde_json::{Value, json};

use crate::gateway::{JobLimits, ModelAnswer, ModelRequest, Step};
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
            "max_tokens": 4096,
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

/// The step's answer: the input of the forced tool.
pub fn answer(answer: &ModelAnswer, step: Step) -> Value {
    let name = tool(step);
    answer.body["content"]
        .as_array()
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|b| b["type"] == "tool_use" && b["name"] == name.as_str())
        })
        .map(|b| b["input"].clone())
        .unwrap_or(Value::Null)
}
