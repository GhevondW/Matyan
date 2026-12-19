---
id: T-0066
title: Human-only transitions and status rules
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The optional rule "only a human may set these statuses" (brief section 4, format.md section 9) and the handling of unknown statuses, enforced by clients when they write.

## Acceptance criteria
- [x] `rules.rs`: an agent can't set a status listed in `human_only` (`E_HUMAN_ONLY`, with the hint of `docs/spec/mcp.md`); a human can. Unknown statuses are handled as mcp.md and `docs/spec/cli.md` say (`E_UNKNOWN_STATUS`). The same rules apply to view edits (the `view_rejected` notice).
- [x] Only a human may set the well-known config keys of format.md section 9 (`E_HUMAN_ONLY` for agents), as cli.md says.
- [x] Tests: `crates/matyan-engine/tests/rules.rs` and `crates/matyan-mcp/tests/human_only.rs`: an agent refused and a human allowed, through both interfaces and through a view edit; a rule changed by another replica's `config` change applies after refresh.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-f. **Owns:** `crates/matyan-engine/tests/rules.rs`, `crates/matyan-mcp/tests/human_only.rs`; edits `crates/matyan-engine/src/rules.rs`.
The fold never enforces these rules (section 9), so a replica that ignores them still converges.

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
