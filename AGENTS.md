# Working in the plumb repository

plumb is an advisory pull request reviewer. Its requirements and architecture live in the product
family's docs repository, [Vizzori/docs](https://github.com/Vizzori/docs), the blueprint of the
whole family, and are governed by loam. This repository keeps no copy: `loam.json` points
`docsDir` at `.loam-docs`, a gitignored checkout that `scripts/docs-checkout.sh` makes at the
pinned docs commit. That checkout's `AGENTS.md` is the protocol for the docs and wins wherever
this file is silent. This file holds only the rules for every task; details live in skills and
agents.

## Workflow

- **Check out the docs first:** `scripts/docs-checkout.sh`. Never edit `.loam-docs/`: a
  requirement changes only through a loam feature in Vizzori/docs.
- **Resume with `loam status --json`.** Its ordered `next[]` is the work queue.
- **Requirements change only through a feature** (`/loam-feature`) in Vizzori/docs, never by
  editing living documents by hand, and never from this repository. FEAT-1 introduces the `plumb` service; until it archives, its
  `specs/plumb/` files are the service's documents.
- **Design before code.** Form the testable design skeleton (`testable-design-skeleton`, or the
  `service-designer` agent) before implementing non-trivial logic.
- **Build with `/loam-implement FEAT-1 plumb`**, one task at a time, and record evidence with
  `/loam-verify FEAT-1`. Archive only after the code is merged.
- **Never run `loam vouch`.** Vouching is a person's act.
- **Open questions are the owner's.** FEAT-1's intent.md lists them with the default that gets
  built if nobody answers; do not answer them on the owner's behalf.
- **Code is Rust** (family decision 0020), one Cargo workspace on the toolchain pinned in
  `rust-toolchain.toml`. Integration tests are written first, from loam's generated Gherkin, and
  checked by a person before the implementation; see `tests/README.md`.
- **Background is in [`research/`](research/)**: why each requirement exists, with sources.

## Architecture guardrails

plumb is one daemon made of bounded contexts: Intake, Archive, Review engine, Rule registry,
Outcomes, Tuning and Model access (`architecture-boundaries` has the rules and the check).

- A context owns its store; only its own repository touches it. There is no shared database.
- A context is entered only through its port and left only through its own client for each
  dependency. Context dependencies point one way; a new cycle is a question for the user.
- Models are reached only through Model access, whose sluice client is plumb's only way out and
  leads only to sluice's trusted edge. Every model request names its step, provider, model and
  connection profile. plumb holds no model provider key; the edge's client certificate stays in
  the sluice client and never appears in logs, errors or results.
- Intake parses, validates, records and dispatches; it holds no store and no business rule.
- Domain code is free of transport and persistence types; identities and domain values are
  typed value objects or tiny types. No generic `*Service`, `*Manager`, `*Util` or `*Helper`.
- Every C4 element and relationship has a concrete description (`documentation-writing`).

Before any architecture change is accepted, run:

```bash
python3 .claude/skills/architecture-boundaries/scripts/check-boundaries.py   # LikeC4 on PATH or LIKEC4_BIN
loam validate --feature FEAT-1
```

## Skills and agents

| Need | Use |
|---|---|
| Change the C4 model, add a context, a store or a dependency | skill `architecture-boundaries` |
| Design a change before code | skill `testable-design-skeleton`, agent `service-designer` |
| Write or edit loam documents | skill `documentation-writing` |
| Make an implicit safety rule explicit and testable | agent `invariant-architect` |
| Independent check of the design before it is accepted | agent `architecture-validator` (read-only) |
| Anything in the loam lifecycle | the `/loam-*` commands and skills |

Every `loam` command assumes the binary is on `PATH`; where the repository installs it as a
devDependency, run `npx loam …` instead.
