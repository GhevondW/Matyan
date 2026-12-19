---
id: T-0003
title: "Spec: the \"fold\" # rules"
status: in_progress
milestone: M1
depends_on: [T-0001, T-0002, T-0099]
created: 2026-12-20
updated: 2026-12-21
---
## Goal
A title with `: ` and ` #` in it, so it is quoted.

## Acceptance criteria
- [x] The quotes are removed.
- [ ] Escapes are read.

## Notes
T-0099 does not exist: the import warns and skips that dependency.

```
## Not a section (inside a code fence)
```

## Handoff
Done: parser.
Next: escapes.
