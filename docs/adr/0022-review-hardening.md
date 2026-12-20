---
id: ADR-0022
title: Hardening from the code review (agent trust, unsafe paths, lasting blocks, status names)
status: proposed
date: 2026-12-20
tasks: []
supersedes: []
superseded_by:
---
## Context
The 10-part code review of the implementation (2026-12-20) fixed bugs, and it also made four calls that the specs left open. Each one closes a hole the review found:

1. **Trust.** [ADR-0017](0017-trust.md) holds back the project context until the human trusts the project, because the context can carry instructions to agents. But `matyan trust --yes` worked for any actor, so an agent with a shell could unlock the context itself.
2. **Paths from git trees.** Fetch does not run fsck, so a tree from a remote can hold entries such as `..`, `.git`, `git~1` or `C:`. Joined onto the data dir, an op path with such a segment would write outside it. `git update-index` skips `.git`-like paths without an error, so a union merge would drop an addition that a fast-forward keeps, and replicas would disagree. A manifest `repo:<url>#<path>` with an `ops` segment would make every file of the project an op path, including its `.gitattributes`.
3. **Files changed in place.** When the sync's stat sweep (runtime.md section 10, S2) or P-commit found a committed or pending file whose bytes had changed, only that sync failed. The block lived in memory: the next command's refresh skipped the known name and served the project as if nothing had happened.
4. **Status names in settings.** `config set default_status <name>` accepted a name that is not in `statuses`, and every later `create` failed.

## Options
### 1. Who may grant trust
- **A. Any actor, as before.** Cons: defeats ADR-0017 for every agent that has a shell.
- **B. Only the human.** `matyan trust` by an agent actor (`MATYAN_AGENT` or `CLAUDECODE=1`) fails with `E_HUMAN_ONLY`, `--yes` included. Pros: the decision stays the human's. Cons: like every actor rule in v1, it is a guard against mistakes, not a security boundary (cli.md section 2).

### 2. Unsafe segments in op paths and project directories
- **A. Validate only the project-relative part,** as format.md section 4.3 does. Cons: leaves the traversal and the silent drop above.
- **B. Refuse them.** The gate and P-reconcile refuse an op path with an empty, `.` or `..` segment, a `\`, a drive prefix, a `.git`-like segment (NTFS and HFS+ spellings included), or a project-directory segment that starts with `.`. The union merge checks that it kept every op file of both sides. The manifest refuses a `repo:` path with an `ops` segment, before it clones, and a drive prefix in any `<path>` segment. Pros: no valid data uses such names (writers never create them, and readers and P-commit already skip dot segments). Cons: a remote that holds one is refused as a whole until it is fixed, like any other invalid addition.

### 3. How long a block from a file changed in place lasts
- **A. In memory, for the failing command only.** Cons: the next command serves data it knows is bad.
- **B. Stored in the index (`rejected`).** Every later command and process fails with `E_INVALID_DATA` until `doctor --fix` restores the file. Pros: matches format.md section 10 (fail closed) and the other blocks of runtime.md section 17. Cons: none found; a refresh reads the file again on every call, so a repaired file clears the block by itself.

### 4. Checking status names when they are set
- **A. No check; `doctor` reports.** Cons: one bad `default_status` breaks every `create`.
- **B. Refuse every bad setting, `statuses` included.** Cons: renaming the default status would need both keys in one change, which `config set` can't do.
- **C. Refuse bad `default_status` and `human_only` values (`E_ARG`); write a `statuses` value that drops a name in use, with a warning.** Pros: the default status can be renamed in two steps (first `statuses`, then `default_status`), and `doctor` reports what is left.

## Decision
1B, 2B, 3B and 4C. The specs say so: cli.md sections 6.2 and 6.22, runtime.md sections 9.4, 10, 12, 13 and 17, and format.md sections 2 and 10.

Decided by Claude under the human's fast-track delegation (2026-12-20), after the 10-part code review; implementation done; the human may veto.

## Consequences
- Easier: an agent can't unlock a project's context, a crafted remote can't write outside the data dir or make replicas disagree, a known bad file blocks every command, and a typo in `default_status` is caught when it is set.
- Harder: a human who types `matyan trust` inside an agent's shell (for example after Claude Code's `!` prefix) must use a separate terminal, as for human-only statuses.
- Follow-up: the trust prompt that the CLI shows on the first command (cli.md section 2) does not check the actor yet; an agent actor reaches it only with `--format human` and a terminal on stdin.
- Follow-up: the manifest still accepts a `repo:` path with a segment that starts with `.` (`#.tickets`). P-commit skips such paths and the gate refuses them, so that project could never commit; refuse it when the manifest is read.
