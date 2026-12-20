# FEAT-1 — the testable design skeleton

Status: **reviewed with the tests; the implementation follows it.** This is only as much design as the
tests of FEAT-1 need: the seven contexts with their ports, the seams the tests use, and the level
that runs each scenario. It changes no requirement. The requirements are FEAT-1's documents in
the family docs (`.loam-docs/features/FEAT-1-precise-advisory-pull-request-review/`); where this
file has to choose something they leave open, it says so under **Choices the tests pin**.

## The daemon

One binary, `plumbd`, in the crate `crates/plumb`. It reads its deployment configuration from
the TOML file named by `PLUMB_CONFIG`, binds the address in `server.listen` and prints one line,
`plumb listening on http://<addr>`, once it accepts calls. Every context lives in its own module
of the crate; a context's module has `domain`, `application` and `infrastructure` inside it and
exposes only its port.

| Context | Module | Port (entered only here) | Clients (left only through these) | Store |
|---|---|---|---|---|
| Intake | `intake` | the HTTP contract (`intake::http`) | `intake::dispatcher` → archive, review, outcomes, rules | none |
| Archive | `archive` | `ArchivePort` | — | schema `archive`, S3 bucket for blobs |
| Review engine | `review` | `ReviewPort` | `rulesClient`, `archiveClient`, `modelClient` | schema `review` (finding ledger, results, follow-ups) |
| Rule registry | `rules` | `RulesPort` | — | schema `rules` |
| Outcomes | `outcomes` | `OutcomesPort` | `archiveClient`, `reviewClient`, `rulesClient`, `modelClient` | schema `outcomes` |
| Tuning | `tuning` | none: started only by `tuning::scheduler` | `outcomesClient`, `archiveClient`, `reviewClient`, `rulesClient`, `modelClient` | schema `tuning` |
| Model access | `gateway` | `ModelPort` | `sluiceClient` → sluice's trusted edge, nothing else | schema `gateway` (call log) |

Each schema is reached through its own Postgres role, and only that context's repository holds
the role's connection string (`[stores]` in the deployment configuration). The composition root,
`plumb::daemon::Daemon::assemble`, builds the contexts from the deployment configuration and
hands each one the ports of its dependencies; `Daemon::ports()` exists for contract tests only.

### Ports the tests call (contract level)

These are the methods a contract-level scenario calls; each port has more, for the contexts
that depend on it (see each context's `mod.rs`).

| Port | Method | Behaviour point |
|---|---|---|
| `ArchivePort` | `records(project)` | every record of a project, in order, refusals included (ARCH-IMMUTABLE-RECORDS, ARCH-CONTRACT-BOUNDARY) |
| `ReviewPort` | `replay(job)` | a review of an archived request under a configuration version, returned and never written (ARCH-PURE-ENGINE) |
| `ReviewPort` | `findings_for_change(project, change)` | the ledger's findings for a change, as Outcomes reads them (ARCH-DATA-OWNERSHIP) |
| `ModelPort` | `send(request)` | one model request with job, step, choice, limits and replay flag (ARCH-SINGLE-EGRESS, ARCH-LIMITS-AT-GATEWAY, ARCH-GATEWAY-RETRIES) |
| `ModelPort` | `call_log(job)` | every attempt and refusal recorded for a job |
| `RulesPort` | `register_candidate(candidate)` | a learned rule candidate from Tuning, refused with a code when it breaks LEARN-RULE-EFFECTS |
| `OutcomesPort` | `outcome(project, finding)` | a finding's outcome with its evidence (ARCH-OUTCOMES-FROM-FACTS) |

The replay gate is the one domain policy a scenario calls directly:
`tuning::domain::gate::ReplayGate::decide(parameters, comparison) -> GateDecision` (LEARN-GATE).

## Test seams

All of them are inputs the daemon has in production too; none is a test-only switch.

1. **The HTTP contract** (`openapi.yaml`) — the only way integration tests talk to plumb.
2. **The deployment configuration** — keys (as SHA-256 hashes), the store connection strings,
   the blob store, sluice's edge with its CA, the connection profiles, the paying sluice team
   per project and profile, model prices, and the Tuning scheduler's sweep interval.
3. **A fake of sluice's trusted edge** (`plumb-testkit::sluice`) — an mTLS server that accepts
   only the client certificate the test issued, serves `/v1/messages`, `/v1/responses` and
   `/v1/chat/completions`, refuses without `Sluice-Team` (400 `request_refused`) like sluice,
   records every request with its headers and arrival time, and answers from a script the test
   writes. It never reaches a real provider and no real key exists anywhere in the suite.
4. **A canary HTTP server** — any URL a test puts in a request points at it, so "plumb makes no
   request to that URL" is observed, not assumed.
5. **Postgres 17 and an S3 store** (SeaweedFS) in containers. Each scenario gets a fresh
   database with one role per store and a fresh bucket, and its own daemon process.

## Choices the tests pin

The documents leave these open; the tests need an answer to be written at all. Each is a
proposal for review, not a requirement.

1. **How plumb talks to a model (the step protocol).** Every model request is a Messages-format
   request whose `model` is the one the project's configuration names for the step. It offers one
   tool and forces it (`tool_choice`), and the answer is that tool's `tool_use` input:

   | Step | Tool | Answer |
   |---|---|---|
   | triage | `plumb_triage` | `{"extended": bool, "reasons": [string]}` — one request per vote |
   | context | `plumb_context` | `{"expectations": [{"statement", "quote", "source"}], "missing": [{"source", "reference"}], "instructions": [{"source", "excerpt"}]}` — `instructions` is request text addressed to an automated reviewer (REVIEW-UNTRUSTED) |
   | propose | `plumb_propose` | `{"candidates": [{"path", "side", "startLine", "endLine", "category", "severity", "confidence", "claim", "failureScenario", "consequence", "cites": [{"kind", "ref", "quote"}]}]}` |
   | verify | `plumb_verify` | `{"verdict": "confirmed" \| "refuted" \| "uncertain", "confidence": number, "evidence": [{"path", "startLine", "endLine"}], "explanation": string}` |
   | classify | `plumb_classify` | `{"class": "agreed" \| "falsePositive" \| "minor" \| "convention" \| "later" \| "question", "argument": bool}` |
   | critic | `plumb_critic` | `{"verdict": "accept" \| "reject", "reason": string}` |

   The fake answers by `model` and, where a test needs it, by text the request contains (a
   verify request contains the candidate's claim and the code it reads; a propose request
   contains the diff and the files). The tests give every step its own model name, so the
   fake can tell the steps apart without plumb sending anything sluice would not pass on.
2. **Depth confidence.** `confidence = (min(1, Σ weightᵢ·signalᵢ) + share of triage votes for an
   extended review) / 2`, and 1 when a hard trigger fires. The tests only rely on it to place a
   confidence between two thresholds (DEPTH-BANDS).
3. **Cost.** sluice returns token counts, not prices, so Model access computes cost from a price
   per million input and output tokens per model in its deployment configuration.
4. **The archived request's digest** is `sha256:` of the request body exactly as it arrived.
5. **Secret references.** A connection profile names its client certificate as `file:<path>`
   (a PEM with certificate and key) in the tests; production references a vault or a cloud
   secret manager (Q16) through the same field.
6. **An unknown request format in a profile** does not stop the daemon from starting; the
   profile router refuses each request that names it (`format_unsupported`), as
   ARCH-SINGLE-EGRESS's scenario describes.
7. **Error codes** the scenarios refer to by meaning: `diff_missing`, `finding_unknown`,
   `pack_version_unknown`, `profile_missing`, `format_unsupported`, `protected_category`,
   `limit_reached`, `not_found`, `unauthorized`, `snapshot_incomplete`, `pack_version_conflict`,
   `rule_not_awaiting_decision`. A 400 carries the code of the rule broken (`contract_violation`
   with `details.rule`, unless a more specific code exists).
8. **Tuning's schedule** is `[tuning] sweep_every_seconds` in the deployment configuration;
   the tests set it to 1 second.

## Scenario levels

`tests/levels.toml` assigns every generated scenario to one level, with the reason for each one
that is not integration-level, and pins each scenario's digest so a changed scenario cannot run
against an unreviewed assignment. 57 scenarios are integration-level (74 runs: the refusal outline
has 18 examples), 12 contract-level, 3 unit and 2 model checks.
