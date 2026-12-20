# plumb

**Advisory pull request review that stays silent unless it is sure — and gets better from what
reviewers do with its comments.**

plumb is part of the Vizzori family: [loam](https://github.com/Vizzori/loam) is the ground —
architecture and requirements as checked files — and plumb is the plumb line that checks what is
built on it.

> **Status: most of FEAT-1 is built; it is not complete, verified or archived.** The review service
> passes its acceptance suite (91 scenario runs at four levels, see `tests/README.md`) behind the
> quality gate, and the suite does not cover everything the requirements ask for: read
> [Known gaps](#known-gaps) before relying on it. Nothing is recorded in the family docs'
> verification yet.

## What plumb is for

Most AI reviewers post a lot and are acted on rarely: in open-source review bots, code changed after
only 0.9–19.2% of valid AI comments, against 60% of human ones. plumb is built around what the
evidence says works:

- **Few comments, each one verified.** A finding names the changed lines, a concrete failure
  scenario and the evidence an independent verification step checked. No praise, no walkthroughs,
  no style nits unless the team asks for them.
- **No repeats.** A finding already made, resolved or dismissed does not come back on the next push.
- **Advice, not a gate.** plumb never approves, blocks or merges, and a review that did not happen
  is never shown as a clean one.
- **A core with a contract.** plumb runs as a daemon with an API. An integrator — a CI job, a bot,
  a platform app — sends it the code and whatever requirements exist, from a tracker ticket to a
  loam or OpenSpec feature, and shows its results. plumb knows no code host, follows no link and
  publishes nothing; its only way out is sluice, the family's model gateway, and it holds no
  model provider key.
- **Each project's own rules.** Rules come in layers — built-in core, organization packs, project,
  path scopes, learned rules — and a convention such as value objects versus thin DTOs is checked
  only where a project declared it.
- **Self-improving, with proof.** plumb records what happened to every finding, turns repeated,
  similar dismissals into rules that can only quiet it down — after a critic, a replay and shadow
  mode — and reports its addressed rate next to the human baseline. A new way of reviewing is to be
  adopted only after a replay on stored requests shows it is no worse.

This is what plumb is for; the next section says which parts of it are not there yet.

## Known gaps

What FEAT-1 asks for and this code does not do, or not fully:

- **Reviews are not incremental.** Every push is reviewed whole. A finding is recognised by its
  place and its words, so the same claim in other words can be posted again.
- **Nothing decides whether a new way of reviewing is better.** The comparison, the replay set of
  reported misses and the calibration of review depth exist as calculations with tests, and nothing
  runs them. `learning.dismissedWeight`, `learning.missedWeight` and `learning.minImprovement` have
  no effect yet.
- **Similar claims are compared by their words, not their meaning,** until sluice offers embeddings.
  Until then `learning.similarity` is the share of their words that two claims have in common.
- **Instructions hidden in code, comments or a diff are not listed in the result.** Those in context
  items are. What a model quotes, cites or says of its own confidence is not checked against the
  code.
- **Audits trust their scope.** An `areas` audit whose areas are empty or match nothing completes
  with no findings. It also becomes the starting point of the next `changedSinceLastAudit` audit,
  though it read only a part. The area `src/api` also takes in `src/api_v2`.
- **A disputed finding is judged again from its own file only,** and is withdrawn when the verifier
  is uncertain.
- **Nothing limits how many reviews run at once.** A snapshot is held in memory whole, and feedback
  for all projects waits while one dispute is being judged.
- **Functions are found by `fn`, `function` and `def` only.** In other languages review depth
  and the addressed rate rest on changed lines alone.
- **Some settings of the contract are refused,** because plumb would ignore them: a daily budget and
  a replay budget in dollars, parameters for a path scope, and a rule's `pattern` and
  `scope.languages`. A request under a connection profile in a wire format other than Anthropic
  Messages fails.
- **A review that did not complete cannot be repeated for the same revision:** the contract answers
  with the review that exists.
- **A change closed at a revision plumb never saw** is judged by the last one it reviewed.

Before running it for a team:

- Run one daemon per database. Nothing stops a second one, and a daemon that starts ends every
  unfinished job in the database as not completed.
- plumb connects to Postgres without TLS, and the database passwords are part of the connection
  strings in the configuration file.
- Stored code, requests and model answers are never deleted.
- The actions in the quality gate are pinned by tag, not by commit.

## Repository layout

| Path | What it holds |
|---|---|
| `.loam-docs/` (not committed) | The product family's docs repository, [Vizzori/docs](https://github.com/Vizzori/docs), checked out by `scripts/docs-checkout.sh` at a pinned commit. plumb's requirements and architecture live there, in `features/FEAT-1-precise-advisory-pull-request-review/`, governed by loam |
| `crates/` | The Rust workspace: the `plumb` daemon (`plumbd`), one module per bounded context, and the acceptance suite with its test kit |
| `tests/` | How the integration suite is laid out and run |
| `scripts/` | Docs checkout and local test helpers |
| [`research/`](research/) | The November 2026 research on open-source AI code review the requirements rest on: the report (in Russian) and six topic notes |
| `.claude/` | loam's slash commands and Agent Skills, and plumb's own architecture skills, agents and boundary check |
| `loam.json` | Binds this repository to the service id `plumb` and points `docsDir` at `.loam-docs` |

## Working with the requirements

Requires Node.js 22.22.3 or newer and the `loam` CLI on `PATH` (or
`npx -y @ybotok/loam@0.2.0-alpha.22`). Requirements change only through a loam feature in
Vizzori/docs; this repository holds no copy of them.

```bash
scripts/docs-checkout.sh   # the family docs, into .loam-docs
loam status            # what is in flight and what is owed
loam validate --all    # the gate CI runs
loam show FEAT-1       # the feature, joined for review
python3 .claude/skills/architecture-boundaries/scripts/check-boundaries.py   # needs the LikeC4 CLI
```

In Claude Code the lifecycle runs through `/loam-feature`, `/loam-implement FEAT-1 plumb`,
`/loam-check FEAT-1`, `/loam-verify FEAT-1` and `/loam-ship FEAT-1`.

Start a review of FEAT-1 with its intent, `.loam-docs/features/FEAT-1-precise-advisory-pull-request-review/intent.md`:
its decisions table records what was settled and why (the language, Rust, is the family's
decision 0020), and its open questions say what gets built while they stay open.

To look at the architecture, start the LikeC4 preview of the feature's delta (from this repository's
root, with LikeC4 installed):

```bash
npx likec4 start .loam-docs/features/FEAT-1-precise-advisory-pull-request-review
```

## License

[MIT](LICENSE).
