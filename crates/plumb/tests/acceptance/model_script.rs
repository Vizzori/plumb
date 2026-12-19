//! What the fake trusted edge's "models" answer, step by step (docs/design, choice 1).
//!
//! A scenario plants defects (a marker in the code and the candidate the proposer reports when
//! it reads that marker), sets verdicts by the claim a verify request carries, and so on. A step
//! with nothing planted answers as the fake's defaults do: no candidate, no expectation, no
//! escalation, every candidate confirmed.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use plumb_testkit::sluice::{FakeSluice, Recorded, Reply, When};
use serde_json::{Value, json};

#[derive(Default)]
pub struct ModelScript {
    planted: Mutex<Vec<(String, Value)>>,
    verdicts: Mutex<Vec<(String, VecDeque<Value>)>>,
    context: Mutex<Vec<(String, Value)>>,
    votes: Mutex<VecDeque<Value>>,
    replies: Mutex<Vec<(String, Value)>>,
    critic: Mutex<Option<Value>>,
}

impl ModelScript {
    /// When a propose request contains `marker`, the proposer reports `candidate`.
    pub fn plant(&self, marker: &str, candidate: Value) {
        let mut planted = self.planted.lock().expect("script");
        planted.retain(|(m, _)| m != marker);
        planted.push((marker.to_string(), candidate));
    }

    /// Verify requests that contain `key` get these verdicts in turn; the last one repeats.
    pub fn verdicts(&self, key: &str, answers: Vec<Value>) {
        self.verdicts
            .lock()
            .expect("script")
            .push((key.to_string(), answers.into()));
    }

    /// Context requests that contain `trigger` get this answer.
    pub fn context(&self, trigger: &str, answer: Value) {
        self.context
            .lock()
            .expect("script")
            .push((trigger.to_string(), answer));
    }

    /// The next triage requests answer with these votes, in order; then the default.
    pub fn votes(&self, votes: Vec<Value>) {
        self.votes.lock().expect("script").extend(votes);
    }

    /// Classify requests that contain `trigger` get this class.
    pub fn reply_class(&self, trigger: &str, answer: Value) {
        self.replies
            .lock()
            .expect("script")
            .push((trigger.to_string(), answer));
    }

    pub fn critic(&self, answer: Value) {
        *self.critic.lock().expect("script") = Some(answer);
    }

    fn propose(&self, request: &Recorded) -> Value {
        let candidates: Vec<Value> = self
            .planted
            .lock()
            .expect("script")
            .iter()
            .filter(|(marker, _)| reads_code(request, marker))
            .map(|(_, c)| c.clone())
            .collect();
        json!({"candidates": candidates})
    }

    fn verify(&self, request: &Recorded) -> Value {
        let mut verdicts = self.verdicts.lock().expect("script");
        if let Some((_, answers)) = verdicts
            .iter_mut()
            .rev()
            .find(|(key, _)| request.contains(key))
        {
            if answers.len() > 1 {
                return answers.pop_front().expect("answer");
            }
            if let Some(last) = answers.front() {
                return last.clone();
            }
        }
        json!({"verdict": "confirmed", "confidence": 0.95, "evidence": [], "explanation": "confirmed"})
    }

    fn read_context(&self, request: &Recorded) -> Value {
        let (mut expectations, mut missing, mut instructions) = (vec![], vec![], vec![]);
        for (trigger, answer) in self.context.lock().expect("script").iter() {
            if request.contains(trigger) {
                let take = |key: &str| answer[key].as_array().cloned().unwrap_or_default();
                expectations.extend(take("expectations"));
                missing.extend(take("missing"));
                instructions.extend(take("instructions"));
            }
        }
        json!({"expectations": expectations, "missing": missing, "instructions": instructions})
    }

    fn triage(&self) -> Value {
        self.votes
            .lock()
            .expect("script")
            .pop_front()
            .unwrap_or_else(|| json!({"extended": false, "reasons": []}))
    }

    fn classify(&self, request: &Recorded) -> Value {
        self.replies
            .lock()
            .expect("script")
            .iter()
            .rev()
            .find(|(trigger, _)| request.contains(trigger))
            .map(|(_, a)| a.clone())
            .unwrap_or_else(|| json!({"class": "agreed", "argument": false}))
    }

    fn criticise(&self) -> Value {
        self.critic.lock().expect("script").clone().unwrap_or_else(
            || json!({"verdict": "accept", "reason": "narrow and supported by its evidence"}),
        )
    }
}

impl ModelScript {
    /// The answer the script gives any step's request.
    pub fn answer(&self, request: &Recorded) -> Reply {
        Reply::Tool(match request.tool() {
            "plumb_propose" => self.propose(request),
            "plumb_verify" => self.verify(request),
            "plumb_context" => self.read_context(request),
            "plumb_triage" => self.triage(),
            "plumb_classify" => self.classify(request),
            "plumb_critic" => self.criticise(),
            _ => json!({}),
        })
    }
}

/// Whether the request shows `marker` in code that exists at the reviewed revision: a line the
/// diff removes (`-...`) is not code a proposer would report a defect in.
fn reads_code(request: &Recorded, marker: &str) -> bool {
    let text = request
        .body
        .pointer("/messages/0/content")
        .and_then(Value::as_str)
        .unwrap_or(&request.text);
    text.lines()
        .any(|line| line.contains(marker) && !line.starts_with('-'))
}

/// Answer every step of plumb from one script.
pub fn install(sluice: &FakeSluice) -> Arc<ModelScript> {
    let script = Arc::new(ModelScript::default());
    let s = script.clone();
    sluice.on_fn(When::step("plumb_propose"), move |r| {
        Reply::Tool(s.propose(r))
    });
    let s = script.clone();
    sluice.on_fn(When::step("plumb_verify"), move |r| {
        Reply::Tool(s.verify(r))
    });
    let s = script.clone();
    sluice.on_fn(When::step("plumb_context"), move |r| {
        Reply::Tool(s.read_context(r))
    });
    let s = script.clone();
    sluice.on_fn(When::step("plumb_triage"), move |_| Reply::Tool(s.triage()));
    let s = script.clone();
    sluice.on_fn(When::step("plumb_classify"), move |r| {
        Reply::Tool(s.classify(r))
    });
    let s = script.clone();
    sluice.on_fn(When::step("plumb_critic"), move |_| {
        Reply::Tool(s.criticise())
    });
    script
}

pub fn confirmed(confidence: f64) -> Value {
    json!({"verdict": "confirmed", "confidence": confidence, "evidence": [], "explanation": "the failure scenario holds"})
}

pub fn refuted(explanation: &str) -> Value {
    json!({"verdict": "refuted", "confidence": 0.9, "evidence": [], "explanation": explanation})
}
