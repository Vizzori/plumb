//! The Review engine's model client: its only way to a model, through Model access's port. It
//! keeps the job's spend for the result's `cost`.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::gateway::{ModelError, ModelPort, Step};
use crate::project::{JobId, ProjectRef};
use crate::rules::domain::parameters::Parameters;
use crate::shared::step_call::{self, StepCall};

#[derive(Default)]
struct Usage {
    tokens: u64,
    usd: f64,
    steps: u32,
}

pub struct ModelClient {
    port: Arc<dyn ModelPort>,
    project: ProjectRef,
    job: JobId,
    parameters: Parameters,
    replay: bool,
    usage: Mutex<Usage>,
    started: Instant,
}

impl ModelClient {
    pub fn new(
        port: Arc<dyn ModelPort>,
        project: ProjectRef,
        parameters: Parameters,
        replay: bool,
    ) -> Self {
        Self {
            port,
            project,
            job: JobId(format!("job-{}", uuid::Uuid::new_v4().simple())),
            parameters,
            replay,
            usage: Mutex::new(Usage::default()),
            started: Instant::now(),
        }
    }

    /// Ask the step's model; the answer is the forced tool's input.
    pub async fn ask(
        &self,
        step: Step,
        system: &str,
        user: &str,
        schema: Value,
    ) -> Result<Value, ModelError> {
        let call = StepCall {
            job: &self.job,
            project: &self.project,
            step,
            choice: self.parameters.model(step.as_str()),
            limits: step_call::limits(&self.parameters.limits),
            replay: self.replay,
            system: system.to_string(),
            user: user.to_string(),
            schema,
        };
        let answer = self.port.send(call.request()).await?;
        {
            let mut usage = self.usage.lock().expect("usage");
            usage.tokens += answer.input_tokens + answer.output_tokens;
            usage.usd += answer.cost_usd;
            usage.steps += 1;
        }
        Ok(step_call::answer(&answer, step))
    }

    /// The contract's `Cost`. A replay leaves out the wall time, so the same inputs give the
    /// same result.
    pub fn cost(&self) -> Value {
        let usage = self.usage.lock().expect("usage");
        let mut cost = json!({"tokens": usage.tokens, "usd": (usage.usd * 1e6).round() / 1e6, "steps": usage.steps});
        if !self.replay {
            cost["wallSeconds"] =
                json!((self.started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0);
        }
        cost
    }
}
