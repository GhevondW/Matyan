# Architecture decision records

One file per significant decision: `docs/adr/NNNN-short-title.md`, numbered from `0001` in the order written. Numbers are never reused.

## Status

| Status | Meaning |
|---|---|
| `proposed` | Written, waiting for the human's approval. Every ADR starts here. |
| `accepted` | Approved by the human. Only the human's approval moves an ADR here. |
| `rejected` | Considered and turned down; kept for the record. |
| `superseded` | Replaced by a later ADR, named in `superseded_by`. |

An accepted ADR is not rewritten. To change a decision, write a new ADR that supersedes it.

## Index

| ADR | Title | Status |
|---|---|---|
| (none yet) | | |

## Template

````markdown
---
id: ADR-NNNN
title: Short decision title
status: proposed
date: YYYY-MM-DD
tasks: [T-NNNN]
supersedes: []
superseded_by:
---
## Context
What forces the decision: requirements from the brief, constraints, what we learned.

## Options
### A. Option name
How it works. Pros. Cons.

### B. Option name
How it works. Pros. Cons.

## Decision
The option chosen and the main reasons. While the ADR is proposed, this is the recommendation.

## Consequences
What gets easier, what gets harder, and what follow-up work it creates.
````
