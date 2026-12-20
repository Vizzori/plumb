//! The review pipeline: triage, context reading, proposal, verification, the gate and
//! placement, in that order, for every candidate (ARCH-PIPELINE-ORDER). The engine computes a
//! result only from what it is handed and writes nothing itself (ARCH-PURE-ENGINE): its caller
//! stores live results through the ledger repository and discards replays.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};

use super::domain::finding::{Candidate, Finding, Severity, Side, identity, introduced, rank};
use super::domain::triage::{self, Band, ChangedText};
use super::model_client::ModelClient;
use super::prompts;
use super::reading::{readable_context, readable_request};
use crate::archive::ArchivePort;
use crate::contract::{ContextItem, ReviewRequest};
use crate::gateway::{ModelError, ModelPort, Step};
use crate::port::PortError;
use crate::project::{ProjectRef, RecordDigest};
use crate::rules::EffectiveRules;
use crate::shared::change_text::ChangeTexts;
use crate::shared::diff::{DiffMap, added_text};
use crate::shared::rng::Rng;
use crate::shared::text::{digest, readable_file, sanitize, urls};

pub struct Engine {
    pub archive: Arc<dyn ArchivePort>,
    pub model: Arc<dyn ModelPort>,
}

/// What one review is computed from.
pub struct ReviewInputs {
    pub project: ProjectRef,
    pub review_id: String,
    pub request: ReviewRequest,
    pub digest: RecordDigest,
    pub effective: EffectiveRules,
    /// Identities already returned for the change before this revision.
    pub prior: HashSet<String>,
    pub replay: bool,
    /// The rule candidate a replay is for.
    pub candidate: Option<String>,
}

/// An area audit the review asks for.
pub struct AreaAudit {
    pub key: String,
    pub files: BTreeMap<String, String>,
}

pub struct ReviewOutcome {
    pub result: Value,
    pub returned: Vec<Finding>,
    pub produced: Vec<String>,
    /// (shadow rule, finding it would have withheld).
    pub shadow: Vec<(String, String)>,
    pub audit: Option<AreaAudit>,
    pub explored: Option<Value>,
}

#[derive(Default)]
struct Depth {
    extended: bool,
    audit: &'static str,
    confidence: f64,
    reasons: Vec<String>,
    decided_by: &'static str,
    band: Option<Band>,
}

#[derive(Default)]
struct Progress {
    depth: Depth,
    expectations: Vec<Value>,
    missing: Vec<String>,
    instructions: Vec<Value>,
    verified: Vec<Finding>,
    dropped_unverified: usize,
    /// Why the review cannot claim to have checked everything, though it went on.
    failure: Option<String>,
    stop: Option<ModelError>,
    explored: Option<Value>,
    audit: Option<AreaAudit>,
    /// Changed files nobody had the text of.
    unread: usize,
}

/// A request as the engine reads it: its texts as a model may see them, and what it or its
/// snapshot has of each changed file.
pub struct Reading {
    request: ReviewRequest,
    snapshot: Option<BTreeMap<String, String>>,
    texts: ChangeTexts,
    missing: Vec<String>,
}

impl Reading {
    /// Which side of the change a candidate is about, and the file there. A candidate that names
    /// no side means the code after the change, or before it where the change deletes the file.
    fn locate(&self, candidate: &Candidate) -> (Side, Option<&String>) {
        let path = &candidate.path;
        let deleted = !self.texts.head.contains_key(path) && self.texts.base.contains_key(path);
        if deleted || candidate.side() == Side::Base {
            (Side::Base, self.texts.base.get(path))
        } else {
            (Side::Head, self.texts.head.get(path))
        }
    }

    /// The code a verifier reads for a candidate. What a change removes is judged against what
    /// it leaves.
    pub fn code(&self, candidate: &Candidate) -> Option<String> {
        let path = &candidate.path;
        Some(match self.locate(candidate) {
            (Side::Head, content) => code_of(path, content?),
            (Side::Base, content) => format!(
                "Code of {path} before the change:\n{}\n\nCode of {path} after the change:\n{}\n",
                content?,
                self.texts
                    .head
                    .get(path)
                    .map_or("(the change deletes the file)", String::as_str)
            ),
        })
    }
}

fn code_of(path: &str, content: &str) -> String {
    format!("Code of {path}:\n{content}\n")
}

/// What an audit found, and why it cannot claim to have checked everything, if it cannot.
#[derive(Default)]
pub struct AuditOutcome {
    pub findings: Vec<Finding>,
    pub failure: Option<String>,
}

/// A verifier's verdict.
pub struct Verdict {
    pub confirmed: bool,
    pub confidence: f64,
    pub evidence: Vec<Value>,
    pub explanation: String,
}

/// What a stopped review says about why (REVIEW-FAIL-LOUD).
pub fn reason(error: &ModelError) -> String {
    match error {
        ModelError::Sluice { code, .. } if code == "budget_exceeded" => {
            "sluice refused a model request with budget_exceeded: the paying team's budget is spent"
                .into()
        }
        ModelError::Sluice {
            status,
            code,
            cause,
        } if *status >= 500 => {
            format!("the model provider behind sluice failed ({code}: {cause})")
        }
        ModelError::Sluice { code, cause, .. } => {
            format!("sluice refused a model request with {code}: {cause}")
        }
        ModelError::LimitReached(limit) => format!(
            "the review reached its {} limit before it finished",
            limit.as_str()
        ),
        ModelError::Unreachable(cause) => {
            format!("sluice's trusted edge could not be reached ({cause})")
        }
        ModelError::Unreadable { .. } => format!("{error}"),
        other => format!("a model request failed: {other}"),
    }
}

/// Names defined on lines the change adds.
fn changed_symbols(diff: &str) -> Vec<String> {
    let pattern =
        regex::Regex::new(r"\b(?:fn|function|def)\s+([A-Za-z_][A-Za-z0-9_]*)").expect("regex");
    let mut out: Vec<String> = Vec::new();
    for cap in pattern.captures_iter(&added_text(diff)) {
        let name = cap[1].to_string();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn defined_symbols(text: &str) -> Vec<String> {
    let pattern =
        regex::Regex::new(r"\b(?:fn|function|def)\s+([A-Za-z_][A-Za-z0-9_]*)").expect("regex");
    pattern
        .captures_iter(text)
        .map(|c| c[1].to_string())
        .collect()
}

/// Files of the snapshot that call any of `symbols`, leaving out `exclude`.
fn callers(
    symbols: &[String],
    snapshot: &BTreeMap<String, String>,
    exclude: &HashSet<String>,
) -> BTreeMap<String, String> {
    snapshot
        .iter()
        .filter(|(path, text)| {
            !exclude.contains(*path) && symbols.iter().any(|s| text.contains(&format!("{s}(")))
        })
        .map(|(p, t)| (p.clone(), t.clone()))
        .collect()
}

fn verdict_of(answer: &Value) -> Verdict {
    Verdict {
        confirmed: answer["verdict"] == "confirmed",
        confidence: answer["confidence"].as_f64().unwrap_or(0.0),
        evidence: answer["evidence"].as_array().cloned().unwrap_or_default(),
        explanation: answer["explanation"].as_str().unwrap_or("").to_string(),
    }
}

impl Engine {
    /// Verify one candidate, once more when the verdict is less confident than the threshold
    /// (REVIEW-VERIFIED). `argument` is a dispute's reply, for a re-verification.
    pub async fn verify(
        &self,
        client: &ModelClient,
        candidate: &Candidate,
        code: &str,
        approved: &str,
        argument: Option<&str>,
        threshold: f64,
    ) -> Result<Verdict, ModelError> {
        let mut text = format!(
            "Candidate: {}\nFailure scenario: {}\nLocation: {} lines {}-{}{}\n\nApproved context:\n{approved}\n",
            candidate.claim,
            candidate.failure_scenario.clone().unwrap_or_default(),
            candidate.path,
            candidate.start_line,
            candidate.end_line,
            if candidate.side() == Side::Base {
                ", before the change"
            } else {
                ""
            }
        );
        if let Some(argument) = argument {
            text.push_str(&format!(
                "\nA maintainer disputes it:\n{}\n",
                sanitize(argument)
            ));
        }
        text.push('\n');
        text.push_str(code);
        let (system, schema) = prompts::verify(false);
        let first = verdict_of(&client.ask(Step::Verify, &system, &text, schema).await?);
        if first.confirmed && first.confidence < threshold {
            let (system, schema) = prompts::verify(true);
            let second = verdict_of(&client.ask(Step::Verify, &system, &text, schema).await?);
            return Ok(Verdict {
                confirmed: second.confirmed,
                ..first
            });
        }
        Ok(first)
    }

    pub async fn review(&self, inputs: ReviewInputs) -> ReviewOutcome {
        let p = inputs.effective.parameters.clone();
        let client = ModelClient::new(
            self.model.clone(),
            inputs.project.clone(),
            p.clone(),
            inputs.replay,
        );
        let mut progress = Progress::default();
        match self.read(&inputs.project, &inputs.request).await {
            Ok(reading) => {
                progress.missing = reading.missing.clone();
                progress.unread = reading.texts.unread.len();
                if let Err(error) = self.run(&inputs, &reading, &client, &mut progress).await {
                    progress.stop = Some(error);
                }
            }
            Err(error) => {
                progress.unread = inputs.request.change.files.len();
                progress.failure = Some(format!(
                    "the snapshot the request names could not be read: {error}"
                ));
            }
        }
        self.finish(&inputs, &client, progress)
    }

    /// Everything a request gives the engine to read. A snapshot that is not registered is
    /// noted; one that cannot be read is an error, not a smaller review.
    pub async fn read(
        &self,
        project: &ProjectRef,
        request: &ReviewRequest,
    ) -> Result<Reading, PortError> {
        let mut missing = Vec::new();
        let mut snapshot = None;
        if let Some(named) = &request.change.snapshot {
            match self.archive.snapshot_files(project, &named.digest).await {
                Ok(files) => {
                    let readable = files.into_iter().map(|(path, text)| {
                        let text = readable_file(&path, &text);
                        (path, text)
                    });
                    snapshot = Some(readable.collect::<BTreeMap<_, _>>());
                }
                Err(PortError::NotFound) => missing.push(format!(
                    "the snapshot {} is not registered, so plumb reviewed the request alone",
                    named.digest
                )),
                Err(error) => return Err(error),
            }
        }
        let request = readable_request(request);
        let texts = ChangeTexts::of(&request, snapshot.as_ref());
        missing.extend(texts.unread.iter().map(|path| {
            format!("neither the request nor a snapshot has the text of {path}, so plumb saw at most its diff")
        }));
        Ok(Reading {
            request,
            snapshot,
            texts,
            missing,
        })
    }

    async fn run(
        &self,
        inputs: &ReviewInputs,
        reading: &Reading,
        client: &ModelClient,
        progress: &mut Progress,
    ) -> Result<(), ModelError> {
        let p = &inputs.effective.parameters;
        let Reading {
            request,
            snapshot,
            texts,
            ..
        } = reading;
        // Triage.
        progress.depth = self.triage(client, reading, inputs.replay, p).await?;
        if progress.depth.extended && snapshot.is_none() {
            let note = "an extended review needs a snapshot: without one, plumb reviewed the diff and the changed files alone";
            progress.missing.push(note.into());
            progress.depth.reasons.push(note.into());
        }

        // Context.
        self.read_context(client, &request.context, progress)
            .await?;

        // Proposal.
        let changed: HashSet<String> = request
            .change
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect();
        let symbols = changed_symbols(&request.change.diff);
        let call_sites = match (snapshot, progress.depth.extended) {
            (Some(snapshot), true) => callers(&symbols, snapshot, &changed),
            _ => BTreeMap::new(),
        };
        let proposed = self
            .propose(
                client,
                request,
                &inputs.effective,
                &texts.head,
                &call_sites,
                progress.depth.extended,
                &progress.expectations,
            )
            .await?;

        // Verification.
        let diff = DiffMap::parse(&inputs.request.change.diff);
        let added = added_text(&request.change.diff);
        let approved: String = prompts::render_context(
            &request
                .context
                .iter()
                .filter(|c| c.trust() == "approved")
                .cloned()
                .collect::<Vec<_>>(),
        );
        if proposed.unreadable > 0 {
            progress.dropped_unverified += proposed.unreadable;
            progress.failure = Some(proposed.unreadable_reason());
        }
        for mut candidate in proposed.candidates {
            if !changed.contains(&candidate.path) || !admissible(&candidate, &inputs.effective) {
                continue;
            }
            let (side, content) = reading.locate(&candidate);
            let (Some(content), Some(code)) = (content, reading.code(&candidate)) else {
                progress.dropped_unverified += 1;
                progress.failure.get_or_insert_with(|| {
                    format!(
                        "a possible defect in {} could not be checked: neither the request nor a snapshot has that side of the file",
                        candidate.path
                    )
                });
                continue;
            };
            candidate.side = Some(side.as_str().into());
            // No context, however approved, explains away a finding in a protected category
            // (REVIEW-CONTEXT-TRUST).
            let excuses = if inputs.effective.is_protected(&candidate.category) {
                ""
            } else {
                approved.as_str()
            };
            if !introduced(&candidate, content, &diff, &added) {
                continue;
            }
            match self
                .verify(
                    client,
                    &candidate,
                    &code,
                    excuses,
                    None,
                    p.review.second_verification_below,
                )
                .await
            {
                Ok(v) if v.confirmed => progress.verified.push(Finding {
                    id: identity(&request.change.id, &candidate, content),
                    severity: severity(&candidate, &inputs.effective),
                    confidence: candidate.confidence.unwrap_or(v.confidence),
                    evidence: v.evidence,
                    candidate,
                }),
                Ok(_) => {}
                Err(ModelError::LimitReached(limit)) => {
                    return Err(ModelError::LimitReached(limit));
                }
                Err(error) => {
                    progress.dropped_unverified += 1;
                    progress.failure.get_or_insert_with(|| reason(&error));
                }
            }
        }

        // Exploration: an extended review in shadow mode, recorded and never returned.
        if !inputs.replay
            && !progress.depth.extended
            && Rng::fresh().unit() < p.escalation.exploration_rate
        {
            let explore = match snapshot {
                Some(snapshot) => callers(&symbols, snapshot, &changed),
                None => BTreeMap::new(),
            };
            if let Ok(found) = self
                .propose(
                    client,
                    request,
                    &inputs.effective,
                    &texts.head,
                    &explore,
                    true,
                    &progress.expectations,
                )
                .await
            {
                progress.explored = Some(
                    json!({"candidates": found.candidates.iter().map(|c| c.claim.clone()).collect::<Vec<_>>()}),
                );
            }
        }

        // The area audit an escalation calls for.
        if progress.depth.audit == "started"
            && let Some(snapshot) = snapshot
        {
            progress.audit = Some(area(
                &symbols,
                snapshot,
                &changed,
                p.escalation.caller_depth,
            ));
        }
        Ok(())
    }

    async fn triage(
        &self,
        client: &ModelClient,
        reading: &Reading,
        replay: bool,
        p: &crate::rules::domain::parameters::Parameters,
    ) -> Result<Depth, ModelError> {
        let Reading {
            request,
            snapshot,
            texts,
            ..
        } = reading;
        let has_snapshot = snapshot.is_some();
        let files: Vec<ChangedText<'_>> = request
            .change
            .files
            .iter()
            .map(|f| ChangedText {
                path: &f.path,
                base: texts.base.get(&f.path).map(String::as_str),
                head: texts.head.get(&f.path).map(String::as_str),
            })
            .collect();
        let triggers = triage::triggers(&files);
        let architecture = request
            .context
            .iter()
            .any(|c| c.kind.as_deref() == Some("architecture"));
        let (weighted, signal_reasons) =
            triage::weighted(&triage::signals(&files, architecture), &p.escalation);
        let mut depth = Depth {
            audit: "none",
            ..Depth::default()
        };
        match request.depth.as_deref() {
            Some("normal") | Some("extended") => {
                depth.extended = request.depth.as_deref() == Some("extended");
                depth.confidence = if depth.extended { 1.0 } else { weighted / 2.0 };
                depth.decided_by = "request";
                depth.reasons.push(format!(
                    "the integrator asked for a{} review",
                    if depth.extended {
                        "n extended"
                    } else {
                        " normal"
                    }
                ));
                return Ok(depth);
            }
            _ => {}
        }
        let band = if !triggers.is_empty() {
            depth.confidence = 1.0;
            depth.decided_by = "trigger";
            depth.reasons.extend(triggers);
            depth.reasons.extend(signal_reasons);
            triage::band(1.0, &p.escalation)
        } else {
            let votes = p.escalation.triage_votes;
            let summary = format!(
                "Change {} at revision {}.\nFiles: {}\n\nDiff:\n{}",
                request.change.id,
                request.change.revision,
                request
                    .change
                    .files
                    .iter()
                    .map(|f| f.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                request.change.diff
            );
            let mut yes = 0;
            let mut vote_reasons: Vec<String> = Vec::new();
            for vote in 1..=votes {
                let (system, schema) = prompts::triage(vote, votes);
                let answer = client.ask(Step::Triage, &system, &summary, schema).await?;
                if answer["extended"] == true {
                    yes += 1;
                    for r in answer["reasons"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if !vote_reasons.iter().any(|v| v == r) {
                            vote_reasons.push(r.to_string());
                        }
                    }
                }
            }
            depth.confidence = triage::confidence(weighted, yes, votes as usize);
            depth.decided_by = "triage";
            depth.reasons.extend(signal_reasons);
            if votes > 0 {
                depth.reasons.push(format!(
                    "{yes} of {votes} triage votes favour an extended review"
                ));
            }
            depth.reasons.extend(vote_reasons);
            triage::band(depth.confidence, &p.escalation)
        };
        depth.confidence = (depth.confidence * 1e6).round() / 1e6;
        depth.band = Some(band);
        match band {
            Band::Audit => {
                depth.extended = true;
                depth.audit = if has_snapshot && !replay {
                    "started"
                } else {
                    "recommended"
                };
                if !has_snapshot {
                    depth
                        .reasons
                        .push("an audit of the affected area needs a snapshot".into());
                }
            }
            Band::Extended => {
                depth.extended = true;
                depth.audit = "recommended";
            }
            Band::Suggest => {
                depth.audit = "suggested";
                depth.reasons.push(format!(
                    "an extended review is suggested: the confidence {:.2} is at or above {}",
                    depth.confidence, p.escalation.suggest_from
                ));
            }
            Band::Normal => {}
        }
        Ok(depth)
    }

    async fn read_context(
        &self,
        client: &ModelClient,
        items: &[ContextItem],
        progress: &mut Progress,
    ) -> Result<(), ModelError> {
        if items.is_empty() {
            return Ok(());
        }
        for item in items {
            let mut referenced = urls(&item.body);
            referenced.extend(item.links.iter().map(|l| l.reference.clone()));
            for url in referenced {
                let note = format!(
                    "{} refers to {url}, which the request does not include; plumb follows no link",
                    item.source_name()
                );
                if !progress.missing.iter().any(|m| m.contains(&url)) {
                    progress.missing.push(note);
                }
            }
        }
        let (system, schema) = prompts::context();
        let answer = client
            .ask(
                Step::Context,
                &system,
                &prompts::render_context(items),
                schema,
            )
            .await?;
        let trust_of = |source: &str| -> String {
            items
                .iter()
                .find(|i| {
                    i.source_name() == source
                        || source.contains(&i.source_name())
                        || i.source_name().contains(source)
                })
                .map(|i| i.trust().to_string())
                .unwrap_or_else(|| "unknown".into())
        };
        for e in answer["expectations"].as_array().into_iter().flatten() {
            let source = e["source"].as_str().unwrap_or("").to_string();
            progress.expectations.push(json!({
                "statement": e["statement"].as_str().unwrap_or(""),
                "quote": e["quote"].as_str().unwrap_or(""),
                "trust": trust_of(&source),
                "source": source,
            }));
        }
        for m in answer["missing"].as_array().into_iter().flatten() {
            let reference = m["reference"].as_str().unwrap_or("");
            if !progress
                .missing
                .iter()
                .any(|x| !reference.is_empty() && x.contains(reference))
            {
                progress.missing.push(format!(
                    "{} refers to {reference}, which the request does not include",
                    m["source"].as_str().unwrap_or("the context")
                ));
            }
        }
        for i in answer["instructions"].as_array().into_iter().flatten() {
            progress.instructions.push(json!({"source": i["source"].as_str().unwrap_or(""), "excerpt": i["excerpt"].as_str().unwrap_or("")}));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn propose(
        &self,
        client: &ModelClient,
        request: &ReviewRequest,
        effective: &EffectiveRules,
        heads: &BTreeMap<String, String>,
        further: &BTreeMap<String, String>,
        extended: bool,
        expectations: &[Value],
    ) -> Result<Proposed, ModelError> {
        let mut text = format!(
            "Change {} at revision {}. Depth: {}.\n\nRules by file:\n",
            request.change.id,
            request.change.revision,
            if extended { "extended" } else { "normal" }
        );
        for path in request.change.files.iter().map(|f| &f.path) {
            let rules = effective.for_file(path);
            text.push_str(&format!(
                "- {path} (categories: {})\n",
                rules.categories.join(", ")
            ));
            for rule in rules.rules {
                text.push_str(&prompts::render_rule(&rule));
            }
        }
        if !expectations.is_empty() {
            text.push_str("\nExpectations from the context:\n");
            for e in expectations {
                text.push_str(&format!(
                    "- \"{}\" ({})\n",
                    e["quote"].as_str().unwrap_or(""),
                    e["source"].as_str().unwrap_or("")
                ));
            }
        }
        if !request.context.is_empty() {
            text.push_str(&format!(
                "\nContext items:\n{}",
                prompts::render_context(&request.context)
            ));
        }
        text.push_str(&format!(
            "\nDiff:\n{}\n\nFiles at this revision:\n{}",
            request.change.diff,
            prompts::render_files(heads)
        ));
        if !further.is_empty() {
            text.push_str(&format!(
                "\nCall sites and related files from the snapshot:\n{}",
                prompts::render_files(further)
            ));
        }
        let (system, schema) = prompts::propose(false);
        let answer = client.ask(Step::Propose, &system, &text, schema).await?;
        Ok(parse_candidates(&answer))
    }

    /// Audit files: the same proposal and verification as a review, without a diff.
    pub async fn audit(
        &self,
        client: &ModelClient,
        effective: &EffectiveRules,
        files: &BTreeMap<String, String>,
        context: &[ContextItem],
    ) -> AuditOutcome {
        let files: BTreeMap<String, String> = files
            .iter()
            .map(|(path, text)| (path.clone(), readable_file(path, text)))
            .collect();
        let mut text = String::from("Rules by file:\n");
        for path in files.keys() {
            let rules = effective.for_file(path);
            text.push_str(&format!(
                "- {path} (categories: {})\n",
                rules.categories.join(", ")
            ));
            for rule in &rules.rules {
                text.push_str(&prompts::render_rule(rule));
            }
        }
        if !context.is_empty() {
            text.push_str(&format!(
                "\nContext items:\n{}",
                prompts::render_context(&readable_context(context))
            ));
        }
        text.push_str(&format!("\nFiles:\n{}", prompts::render_files(&files)));
        let (system, schema) = prompts::propose(true);
        let mut audit = AuditOutcome::default();
        let proposed = match client.ask(Step::Propose, &system, &text, schema).await {
            Ok(answer) => parse_candidates(&answer),
            Err(error) => {
                audit.failure = Some(reason(&error));
                return audit;
            }
        };
        if proposed.unreadable > 0 {
            audit.failure = Some(proposed.unreadable_reason());
        }
        for candidate in proposed.candidates {
            let Some(content) = files.get(&candidate.path) else {
                continue;
            };
            if !admissible(&candidate, effective) {
                continue;
            }
            match self
                .verify(
                    client,
                    &candidate,
                    &code_of(&candidate.path, content),
                    "",
                    None,
                    effective.parameters.review.second_verification_below,
                )
                .await
            {
                Ok(v) if v.confirmed => audit.findings.push(Finding {
                    id: identity("", &candidate, content),
                    severity: severity(&candidate, effective),
                    confidence: candidate.confidence.unwrap_or(v.confidence),
                    evidence: v.evidence,
                    candidate,
                }),
                Ok(_) => {}
                Err(error) => {
                    audit.failure.get_or_insert_with(|| reason(&error));
                    if matches!(error, ModelError::LimitReached(_)) {
                        break;
                    }
                }
            }
        }
        rank(&mut audit.findings);
        audit
    }

    fn finish(
        &self,
        inputs: &ReviewInputs,
        client: &ModelClient,
        progress: Progress,
    ) -> ReviewOutcome {
        let effective = &inputs.effective;
        let request = &inputs.request;
        let mut produced = Vec::new();
        let mut kept: Vec<Finding> = Vec::new();
        let mut shadow = Vec::new();
        let mut withheld = 0;
        let mut withheld_by_candidate = Vec::new();
        for mut finding in progress.verified {
            if produced.contains(&finding.id) {
                continue;
            }
            produced.push(finding.id.clone());
            if inputs.prior.contains(&finding.id) {
                continue;
            }
            let c = &finding.candidate;
            let similarity = effective.parameters.learning.similarity;
            if !effective.is_protected(&c.category) && !rests_on_explicit_rule(c, effective) {
                if let Some(rule) = effective
                    .learned
                    .iter()
                    .find(|r| r.matches(&c.category, &c.path, &c.claim, similarity))
                {
                    if inputs.candidate.as_deref() == Some(rule.id.as_str()) {
                        withheld_by_candidate.push(finding.id.clone());
                    }
                    match rule.effect {
                        crate::rules::LearnedEffect::Withhold => {
                            withheld += 1;
                            continue;
                        }
                        crate::rules::LearnedEffect::Downgrade => {
                            finding.severity = finding.severity.lowered()
                        }
                    }
                }
                for rule in effective
                    .shadow
                    .iter()
                    .filter(|r| r.matches(&c.category, &c.path, &c.claim, similarity))
                {
                    shadow.push((rule.id.clone(), finding.id.clone()));
                }
            }
            kept.push(finding);
        }
        rank(&mut kept);
        let limit = effective.parameters.review.max_inline_findings;
        let over = kept.len().saturating_sub(limit);
        kept.truncate(limit);
        let diff = DiffMap::parse(&inputs.request.change.diff);
        let (placed, unplaced): (Vec<&Finding>, Vec<&Finding>) = kept.iter().partition(|f| {
            diff.side(f.candidate.side()).covers(
                &f.candidate.path,
                f.candidate.start_line,
                f.candidate.end_line,
            )
        });

        let (status, reason_text, limits) = match (&progress.stop, &progress.failure) {
            (Some(ModelError::LimitReached(limit)), _) => (
                "not_completed",
                Some(reason(&ModelError::LimitReached(*limit))),
                vec![limit.as_str()],
            ),
            (Some(error), _) => ("not_completed", Some(reason(error)), vec![]),
            (None, Some(failure)) => ("not_completed", Some(failure.clone()), vec![]),
            (None, None) => ("completed", None, vec![]),
        };
        let depth = &progress.depth;
        let mut result = json!({
            "reviewId": inputs.review_id,
            "changeId": request.change.id,
            "revision": request.change.revision,
            "status": status,
            "requestDigest": inputs.digest.0,
            "configurationVersion": effective.configuration_version,
            "rulePackVersions": effective.packs,
            "depth": {
                "level": if depth.extended { "extended" } else { "normal" },
                "audit": if depth.audit.is_empty() { "none" } else { depth.audit },
                "confidence": depth.confidence,
                "reasons": depth.reasons,
                "decidedBy": if depth.decided_by.is_empty() { "triage" } else { depth.decided_by },
            },
            "findings": placed.iter().map(|f| f.to_json()).collect::<Vec<_>>(),
            "unplaced": unplaced.iter().map(|f| f.to_json()).collect::<Vec<_>>(),
            "counts": {
                "filesReviewed": request.change.files.len() - progress.unread,
                "withheldByRules": withheld,
                "overLimit": over,
                "droppedUnverified": progress.dropped_unverified,
            },
            "expectations": progress.expectations,
            "missingContext": progress.missing,
            "instructionsFound": progress.instructions,
            "limitsReached": limits,
            "cost": client.cost(),
        });
        if let Some(reason) = reason_text {
            result["reason"] = json!(reason);
        }
        if inputs.replay {
            result["replay"] =
                json!({"produced": produced, "withheldByCandidate": withheld_by_candidate});
        }
        ReviewOutcome {
            result,
            returned: kept,
            produced,
            shadow,
            audit: progress.audit,
            explored: progress.explored,
        }
    }
}

/// The candidates of a proposal, and how many more it held that nobody can check.
struct Proposed {
    candidates: Vec<Candidate>,
    unreadable: usize,
}

impl Proposed {
    fn unreadable_reason(&self) -> String {
        format!(
            "the propose model's answer held {} candidate(s) plumb cannot read",
            self.unreadable
        )
    }
}

fn parse_candidates(answer: &Value) -> Proposed {
    let listed = answer["candidates"].as_array().map_or(0, Vec::len);
    let candidates: Vec<Candidate> = answer["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| serde_json::from_value::<Candidate>(c.clone()).ok())
        .filter(|c| c.start_line > 0 && c.start_line <= c.end_line)
        .collect();
    Proposed {
        unreadable: listed - candidates.len(),
        candidates,
    }
}

/// Whether a candidate may become a finding at all: it states a failure, its category is one the
/// file's rules ask for (REVIEW-CATEGORIES), and it cites no rule that does not apply to the file
/// (RULES-CONVENTIONS).
fn admissible(candidate: &Candidate, effective: &EffectiveRules) -> bool {
    if !candidate.states_failure() {
        return false;
    }
    let rules = effective.for_file(&candidate.path);
    if !rules.categories.contains(&candidate.category) {
        return false;
    }
    !cited_rules(candidate)
        .iter()
        .any(|r| effective.cites_inapplicable_rule(&candidate.path, r))
}

/// The rules a candidate cites.
fn cited_rules(candidate: &Candidate) -> Vec<&str> {
    candidate
        .cites
        .iter()
        .filter(|c| c["kind"] == "rule")
        .filter_map(|c| c["ref"].as_str())
        .collect()
}

fn rests_on_explicit_rule(candidate: &Candidate, effective: &EffectiveRules) -> bool {
    cited_rules(candidate)
        .iter()
        .any(|r| effective.cites_explicit_rule(&candidate.path, r))
}

/// How severe a finding is: as the rule it rests on says, or else as the proposer judged it.
fn severity(candidate: &Candidate, effective: &EffectiveRules) -> Severity {
    effective
        .severity_of(&candidate.path, &cited_rules(candidate))
        .and_then(|s| Severity::parse(s.as_str()))
        .unwrap_or_else(|| candidate.severity())
}

/// The affected area of an escalation (Q6): the changed files, and their callers to the
/// configured depth, found by reading the snapshot.
fn area(
    symbols: &[String],
    snapshot: &BTreeMap<String, String>,
    changed: &HashSet<String>,
    depth: u32,
) -> AreaAudit {
    let mut files: BTreeMap<String, String> = snapshot
        .iter()
        .filter(|(p, _)| changed.contains(*p))
        .map(|(p, t)| (p.clone(), t.clone()))
        .collect();
    let mut frontier = symbols.to_vec();
    for _ in 0..depth.max(1) {
        let exclude: HashSet<String> = files.keys().cloned().collect();
        let found = callers(&frontier, snapshot, &exclude);
        if found.is_empty() {
            break;
        }
        frontier = found.values().flat_map(|t| defined_symbols(t)).collect();
        files.extend(found);
    }
    if symbols.is_empty() {
        let dirs: Vec<String> = changed
            .iter()
            .map(|p| {
                p.rsplit_once('/')
                    .map(|(d, _)| d.to_string())
                    .unwrap_or_default()
            })
            .collect();
        for (path, text) in snapshot {
            if dirs.iter().any(|d| path.starts_with(d.as_str())) {
                files.insert(path.clone(), text.clone());
            }
        }
    }
    let key = digest(
        files
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .as_bytes(),
    );
    AreaAudit { key, files }
}

impl Severity {
    pub fn at_least(self, other: Severity) -> bool {
        self <= other
    }
}

#[cfg(test)]
mod tests;
