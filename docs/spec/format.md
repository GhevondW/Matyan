# Matyan data format, version 1

> **Status: accepted (2026-12-20; written in the fast track).** This is the contract that every implementation must follow. "MUST", "SHOULD" and "MAY" are used as in RFC 2119. The golden test vectors in `testvectors/` are normative too: where this text and a vector disagree, that is a bug in one of them, to be fixed in both.

## 1. Terms

| Term | Meaning |
|---|---|
| **Project** | One tracker: its tickets, settings and history. Identified by a project ID. |
| **Ticket** | One unit of work, identified by a ticket ID such as `mt-7f3k9`. |
| **Change** | One immutable file in the data directory. It holds 1 to 1000 ops that were written together, atomically. |
| **Op** | One edit inside a change, for example "set the status of `mt-7f3k9` to `done`". |
| **Replica** | One local copy of a project's data, with its own local state directory. Two clones of the same repo are two replicas. |
| **Actor** | Who wrote a change: a human or an agent, with name, model, session and machine. |
| **Fold** | The pure function from a set of valid changes to the project state. |

## 2. Manifest

A repo or directory is connected to Matyan when it has a `.matyan.toml` file. Clients find it by walking up from the current directory, the way git finds `.git`. The environment variable `MATYAN_MANIFEST` (a path to the file) overrides the search.

```toml
matyan = 1                    # manifest format version
project = "matyan"            # project ID
prefix = "mt"                 # ticket ID prefix
data = "branch:matyan-data"   # where the data lives
```

| Key | Type | Rule |
|---|---|---|
| `matyan` | integer | Required. Manifest format version; this spec is `1`. A client MUST refuse a manifest with a higher version. |
| `project` | string | Required. `^[a-z0-9][a-z0-9-]{0,39}$`. |
| `prefix` | string | Required. `^[a-z][a-z0-9]{0,7}$`. |
| `data` | string | Required. One of the forms below. |

Data locations, all using the same project directory format (section 3):

- `branch:<name>`: an orphan branch of the repo that contains the manifest. Its tree root is the project directory. `<name>` is a valid git branch name; the default is `matyan-data`.
- `repo:<git-url>#<path>`: the directory `<path>` inside a separate data repo, which may hold many projects. The URL is everything before the last `#`. `<path>` is relative, uses `/`, and contains no `#`, no `..` segment and no `ops` segment; it may be `.`. With an `ops` segment, every file of the project would be at an op path (section 3), so a client MUST refuse such a `<path>` before it clones the data repo.
- `dir:<path>`: a plain directory, relative to the directory of the manifest. No sync. Meant for tests and purely local use.

A client MUST refuse either `<path>` form if it contains a `\` or a segment that starts with a drive prefix such as `C:` (on Windows, joining such a segment replaces the whole path).

Unknown keys MUST be ignored and kept when a client rewrites the manifest.

## 3. Project directory

```
<project-dir>/
  ops/
    2026-12/
      20261220T000112004Z-0-5863fa6b85651ef0daf64a4be6c1df6e.json   (the example change of section 4.2)
```

- All changes live under `ops/<YYYY-MM>/`, where the month comes from the change's HLC wall time in UTC.
- A change's file name is `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`: the change's HLC (wall time in UTC, then the counter in decimal) and its change ID (section 4.3). Only the `<id>` part is authoritative. The rest is for humans and for listing order.
- Files under `ops/` are never modified, renamed or deleted. A git merge of two replicas therefore only ever adds files.
- Names under `ops/` that begin with `.` are not changes. Writers use them for temporary files (`.<name>.tmp`); readers and validation ignore them, and they MUST NOT be committed.
- Other names in the project directory are reserved for later versions (for example `snapshots/`). Version 1 writers never create them. Version 1 readers ignore them: they are not op paths, so the validity gate keeps them in merges without reading them (section 10). A later version that gives them meaning raises `v` for any change that depends on them.
- The root of each project directory holds a `.gitattributes` file containing exactly `* -text` and a line feed (for `branch:` data the project directory is the branch root). It stops git from converting line endings, which would break the byte-exact change files.
- An **op path** is a path with a directory segment equal to `ops`. Paths that are not op paths are not part of the format: Matyan never validates, reads or materializes them, and a merge keeps them as they are on the incoming side. A data repo created with a README, for example, works unchanged.

## 4. Change files

### 4.1 Canonical JSON

Every change file holds the **canonical JSON** of one change object, followed by exactly one line feed (`0x0A`). Canonical JSON is the RFC 8785 (JCS) serialization, restricted as follows:

- UTF-8, with no byte-order mark and no insignificant whitespace.
- Object keys are ASCII, unique, and sorted by byte value. Since they are ASCII, this equals RFC 8785's UTF-16 order.
- Numbers are integers in the range ±(2^53 − 1), written in decimal with no leading zeros, no `+`, no fraction and no exponent. `-0` is not allowed. Floats are not allowed anywhere.
- Strings: `"` and `\` are escaped as `\"` and `\\`. Control characters U+0000 to U+001F are written as `\b`, `\t`, `\n`, `\f` or `\r` where those exist, and otherwise as `\u00xx` with lowercase hex. Every other character, including non-ASCII, is written literally.
- Literals: `true`, `false`, `null`.
- Arrays and objects nest at most 64 deep; the top-level value is depth 1.

### 4.2 The change object

```json
{"actor":{"kind":"agent","machine":"laptop","model":"claude-opus-5-5","name":"claude-code","session":"s42"},"hlc":"2026-12-20T00:01:12.004Z/0","ops":[{"t":"set","ticket":"mt-7f3k9","field":"status","value":"in_progress"}],"replica":"k3m9x2q7pa","seen":{"z81rt5c0vb":"2026-12-19T22:10:03.551Z/2"},"v":1}
```

(Keys appear sorted in the file; the op above is shown with its keys unsorted only to make it easier to read.)

| Key | Type | Rule |
|---|---|---|
| `v` | integer | Required. The change format version, `1` here. A reader MUST refuse to open a project that holds a change with a `v` it does not support (fail closed, section 10). |
| `hlc` | string | Required. The change's hybrid logical clock (section 5). |
| `replica` | string | Required. `^[0-9a-z]{4,32}$`. The ID of the replica that wrote the change. |
| `actor` | object | Required. See below. |
| `seen` | object | Required, may be empty. The causal context: maps replica IDs other than `replica` to HLCs, each less than `hlc` (section 6). |
| `ops` | array | Required. 1 to 1000 ops (section 7). |

`actor`:

| Key | Type | Rule |
|---|---|---|
| `kind` | string | Required. `human` or `agent`. |
| `name` | string | Required. 1–64 chars, no `/`, `#` or control characters. An agent's product (`claude-code`) or a human's user name. |
| `machine` | string | Required. 1–64 chars, no `/`, `#` or control characters. |
| `model` | string | Optional. 1–64 chars. |
| `session` | string | Optional. 1–64 chars, no `/`, `#` or control characters. |
| `via` | string | Optional. A name (section 7) saying how the change was made when not by a direct command, for example `view` for a change ingested from a hand-edited view. Informational; the fold ignores it. |

The **actor ID** is the string `<machine>/<name>`, followed by `#<session>` when there is a session. Examples: `laptop/claude-code#s42`, `laptop/ghevond`. Claims compare actor IDs.

Unknown keys, in the change object or inside `actor`, MUST be kept and ignored by the fold. They are part of the canonical bytes, and so of the hash.

### 4.3 Change ID and validity of the file

- The **change ID** is the lowercase hex of the first 16 bytes of SHA-256 over the canonical JSON bytes, without the final line feed: 32 hex characters.
- A change file is **valid** only if all of these hold:
  - its bytes are exactly `canonical(parse(bytes)) + "\n"`;
  - the `<id>` in its name equals the change ID;
  - it is at `ops/<YYYY-MM>/`, and the month, the name's timestamp and the name's counter all match its `hlc`;
  - the change object follows sections 4.2, 6 (the `seen` rules) and 7.

## 5. Hybrid logical clock (HLC)

- An HLC is a pair: `wall` (milliseconds since the Unix epoch, UTC, between 1970-01-01 and 9999-12-31) and `counter` (an integer from 0 to 2^32 − 1).
- Text form: `YYYY-MM-DDTHH:MM:SS.mmmZ/<counter>`, with the counter in decimal and no leading zeros. Example: `2026-12-20T00:01:12.004Z/3`.
- Order: by `wall`, then by `counter`, both numeric. Do not compare the text forms as strings.
- **Generation.** A replica generates HLCs only while it holds the project write lock (see `runtime.md`). Let `last` be the greatest HLC of all changes present in the replica, from any replica, and `now` the system clock in milliseconds. The new HLC is `(now, 0)` if `now > last.wall`, and `(last.wall, last.counter + 1)` otherwise. If `last.counter` is 2^32 − 1, the new HLC is `(last.wall + 1, 0)` instead.
- So every change a replica writes has a greater HLC than every change that replica held when it wrote it.
- **Clock skew.** A change is never rejected because of its time, because validity must not depend on the reader's clock. Otherwise two replicas could disagree on which changes are valid and never converge. A client SHOULD warn when a change's `wall` is more than 10 minutes ahead of its own clock. Generation still uses that time, so that causality holds.

## 6. Order and causality

- **Total order of changes:** by `hlc`, then by `replica` (compared as bytes), then by change ID (compared as bytes).
- Within a change, ops apply in array order. The **op ID** is `<change ID>/<index>`, with the index in decimal starting at 0.
- **The `seen` vector.** `seen[R]` is the greatest HLC among replica R's changes present in the writing replica. The vector MUST contain every other replica R that has, in the writing replica, at least one change with an op on a ticket this change touches. It MAY contain other replicas. The writer's own replica MUST NOT appear in `seen`, and every value MUST be less than the change's own `hlc` (section 5 guarantees this for every writer). The fold only asks whether one change saw another when both touch the same ticket, so this bounded vector is exact for the fold. It also stays small when many short-lived replicas exist (CI runs, containers, fresh clones).
- **Change B saw change A** (A ≠ B) if A and B have the same replica and A's HLC is less than B's, or if `B.seen[A.replica]` exists and A's HLC is less than or equal to it.
- **Op y observed op x** if y's change saw x's change, or if both are in the same change and y comes later in the array.
- **A and B are concurrent** if neither saw the other.
- *Why this is exact:* a replica writes its changes one at a time, in HLC order, and sync moves whole git histories. So every replica holds a prefix, in HLC order, of every other replica's changes, and one HLC per replica captures exactly what a writer had seen.

## 7. Ops

Every op is an object with a type `t`. Ticket ops also have `ticket`. Project ops have no `ticket`, except `ask`, which may name a ticket only as a reference.

| `t` | Keys | Scope | Effect |
|---|---|---|---|
| `create` | `ticket` | ticket | The ticket exists. |
| `set` | `ticket`, `field`, `value` | ticket | Last-writer-wins field. |
| `add` | `ticket`, `field`, `value` | ticket | Add an element to a set field. |
| `remove` | `ticket`, `field`, `value` | ticket | Remove an element from a set field. |
| `desc` | `ticket`, `base`, `text` | ticket | New description text. |
| `note` | `ticket`, `kind`, `body` | ticket | Append a comment, a handoff note or a work-log entry. |
| `claim` | `ticket`, `lease_s`, optional `takeover` | ticket | Claim or renew a ticket. |
| `release` | `ticket`, optional `force` | ticket | Release a claim. |
| `resolve` | `ticket`, `conflict`, `choice`, optional `pick` | ticket | Mark a conflict resolved. |
| `ask` | `question`, optional `options`, optional `ticket` | project | A question for the human (the inbox). |
| `answer` | `ask`, `text` | project | The human's answer to an `ask`. |
| `config` | `key`, `value` | project | A project setting, last writer wins. |

Value rules:

- **Characters.** A length in characters counts Unicode scalar values; a length in bytes counts UTF-8 bytes. Whitespace is the Unicode `White_Space` property. Control characters are general category Cc (U+0000–U+001F, U+007F–U+009F). A line break is U+000A or U+000D.
- **Ticket ID:** `^[a-z][a-z0-9]{0,7}-[0-9a-hjkmnp-tv-z]{4,12}$`, for example `mt-7f3k9`.
- **Names** (`field`, a note's `kind`, a link's kind, a config key's segments): `^[a-z][a-z0-9_]{0,31}$`. Config keys may join segments with `.`.
- **`set` fields:**
  - `title`: a string of 1–200 characters with no line breaks.
  - `status`: a name.
  - `priority`: an integer from 0 (most urgent) to 4.
  - `assignee`: a string of 1–64 characters, or `null`.
  - `type`: a name.
  - `deleted`: a boolean; `true` is the tombstone.
  - Any other name: any JSON value, folded the same way and kept as an extra field.
  - `set` MUST NOT name `labels`, `deps` or `links`.
- **`add`/`remove` fields:**
  - `labels`: a string of 1–64 characters with no whitespace and no `,`.
  - `deps`: a ticket ID, meaning this ticket is blocked until that one is done.
  - `links`: `<kind>:<target>`, where kind is a name and target is 1–200 characters with no whitespace. Examples: `discovered_from:mt-7f3k9`, `related:mt-2b8xq`, `commit:9fceb02`.
  - Any other name: any string, folded the same way and kept as an extra set.
  - `add` and `remove` MUST NOT name `title`, `status`, `priority`, `assignee`, `type` or `deleted`.
- **`desc`:**
  - `text`: a string of at most 65,536 bytes.
  - `base`: the change ID of the description version the writer started from, or `null` if it saw no description.
- **`note`:** `kind` is `comment`, `handoff`, `worklog` or any other name except `revision`, which is reserved for the synthetic notes of section 8.5; `body` is a string of 1 to 65,536 bytes.
- **`claim`:** `lease_s` is an integer from 60 to 86,400; `takeover` is a boolean, default `false`.
- **`release`:** `force` is a boolean, default `false`.
- **`resolve`:**
  - `conflict`: a conflict ID (section 8.7).
  - `choice`: one of `keep`, `ours`, `theirs`, `edit`, `dismiss`. It is informational; the actual state comes from the other ops in the same change.
  - `pick`: optional, the op ID of the chosen candidate. Writers include it when `choice` is `ours` or `theirs`, because those words are relative to the writer's replica. Informational.
- **`ask`:**
  - `question`: 1 to 4,096 bytes.
  - `options`: 0 to 10 strings of 1–200 characters.
  - `ticket`: optional, a reference only.
- **`answer`:** `ask` is an op ID (`<32 hex>/<n>`); `text` is 1 to 4,096 bytes.
- **`config`:** `key` is a config key; `value` is any JSON. For the keys of section 9, `value` MUST have the shape given there or be `null`, which means the default; the names in `statuses` are unique.
- **Project ops:** `answer` and `config` MUST NOT have a `ticket` key.
- **Within one change:** at most one `create` and one `desc` per ticket.
- **Unknown keys inside an op:** kept and ignored.
- **Unknown op types:** invalid in version 1. New op types require a new `v`.

## 8. The fold

The state is `fold(S)`, where S is the set of valid changes. Implementations MUST give the same state for the same set, whatever order the files arrived in or were read in. The fold processes changes in total order (section 6) and, inside each change, ops in array order.

Tickets are independent: a ticket's state depends only on the ops that name it. The project state depends only on project ops. That lets an index refold one ticket at a time.

### 8.1 Existence

A ticket exists if at least one `create` op names it. Its `created` is the HLC and actor ID of the first `create` in total order. Ops on a ticket are applied whether they sort before or after its `create`. Queries and views show only tickets that exist.

### 8.2 Last-writer-wins fields (`set`)

- The value of `(ticket, field)` is the `value` of the last `set` op for it in total order. If no op ever set the field, its value is absent (`null` in outputs).
- The fold keeps the op ID of the winning op.
- **Conflict `field`:** while applying `set` op y over the current winner x, the fold records a conflict when all of these hold:
  - y and x are in different changes;
  - their values differ (compared as canonical JSON);
  - their changes are concurrent.
- The conflict's candidates are x and y. The state keeps y, the later one.

### 8.3 Set fields (`add` / `remove`): add wins

- An element e is in `(ticket, field)` if there is an `add` op x for e such that no `remove` op for e observed x (section 6).
- So a remove only removes the adds its writer had seen. A concurrent add survives.
- This rule doesn't depend on order.

### 8.4 Notes (`note`)

Notes are appended in total order. Each keeps its op ID, HLC, actor ID, kind and body.

### 8.5 Description (`desc`)

The fold keeps, per ticket, the current text `text` and the `head` (the change ID of the last `desc` applied, or `null`).

The **version text** of a change B that has a `desc` op for the ticket, `versions[B]`, is the description text of the fold of B together with every change B saw (section 6). It depends only on B and its causal past, so every replica computes the same text, and it is the text B's writer had right after writing B. (Storing instead the text B produced in this fold would lose edits: that text can include concurrent edits B's writer never saw, and a later edit based on B would then fast-forward over them.)

The fold applies each `desc` op d, in change D with base `b`, in total order:

1. `base_text` is `versions[b]` if `b` names a change with a `desc` op for this ticket and D saw that change; otherwise (`b` is `null`, unknown, or not seen by D) it is `""`.
2. `(result, overlap) = merge3(base_text, ours = text, theirs = d.text)`. When `text` equals `base_text` this is a fast-forward: `result` is `d.text`.
3. If merge3 reports an overlap:
   - The fold records a conflict `desc` whose candidates are the op that produced `head` and d.
   - It appends a synthetic note: kind `revision`, ID `rev:<D's change ID>`, the HLC of D, the actor ID of the change that produced `head`, and as body the full text `ours` that lost.
4. `head = D`, `text = result`.

`versions[B]` never changes once B and everything it saw are present, so an index may cache it. Computing it is a fold over the `desc` ops B saw: at most O(k²) merges for a ticket with k `desc` ops.

**`merge3(base, ours, theirs)`** works on lines. A line is a maximal substring ending in `\n` (the `\n` included), or the trailing text after the last `\n` if that is not empty. Lines are equal only if they are exactly the same strings.

```
matches(a, b):          # one fixed longest common subsequence of two line lists
  L[i][j] = 0 if i == len(a) or j == len(b)
          = L[i+1][j+1] + 1                   if a[i] == b[j]
          = max(L[i+1][j], L[i][j+1])         otherwise
  i, j, M = 0, 0, {}
  while i < len(a) and j < len(b):
    if a[i] == b[j]:              M[i] = j; i += 1; j += 1
    elif L[i+1][j] >= L[i][j+1]:  i += 1
    else:                         j += 1
  return M                        # map: index in a -> index in b

merge3(base, ours, theirs):
  O, A, B = lines(base), lines(ours), lines(theirs)
  MA, MB = matches(O, A), matches(O, B)
  out, overlap = [], false
  o = a = b = 0
  loop:
    while o < len(O) and MA.get(o) == a and MB.get(o) == b:      # stable lines
      out.append(O[o]); o += 1; a += 1; b += 1
    if o == len(O) and a == len(A) and b == len(B): break
    k = smallest index >= o that is a key of both MA and MB, if any
    (o2, a2, b2) = (k, MA[k], MB[k]) if k exists else (len(O), len(A), len(B))
    chunkO, chunkA, chunkB = O[o:o2], A[a:a2], B[b:b2]
    if   chunkA == chunkO: out += chunkB          # only theirs changed
    elif chunkB == chunkO: out += chunkA          # only ours changed
    elif chunkA == chunkB: out += chunkA          # both made the same change
    else:                  out += chunkB; overlap = true   # overlap: later wins
    (o, a, b) = (o2, a2, b2)
  return (concat(out), overlap)
```

**Cost bound.** If `len(O) × max(len(A), len(B))` exceeds 16,777,216, merge3 doesn't match lines. It returns `(ours, false)` if `ours = theirs` or `theirs = base`, `(theirs, false)` if `ours = base`, and `(theirs, true)` otherwise. The first three cases are what the full algorithm returns anyway. This keeps a single change from exhausting the memory of every replica.

### 8.6 Claims (`claim` / `release`)

The fold keeps, per ticket, `holder`: either nothing, or the holder's actor ID, the op ID of its claim, the HLC `since`, the change that last claimed or renewed (`last_change`), and `expires_ms`. It also keeps a list `lost` of `{op, actor}`. It applies these ops in total order, with C being the op's change and X its actor ID.

**`claim`** with lease `L`:

1. No holder: X becomes the holder, with this op as its claim op, `since = C.hlc`, `last_change = C` and `expires_ms = C.hlc.wall + 1000·L`.
2. The holder is X: this is a renewal. `expires_ms = C.hlc.wall + 1000·L` and `last_change = C`; `since` is unchanged.
3. `C.hlc.wall >= expires_ms`: the lease had expired at C's time, so X becomes the holder, as in step 1.
4. `takeover` is true and C saw `last_change`: X takes over, as in step 1.
5. Otherwise the claim loses and `{op, X}` is added to `lost`. If C did not see `last_change`, the fold records a conflict `claim` whose candidates are the holder's claim op and this op. A claim that saw the holder and still lost is a client error, not a conflict.

**`release`:**

1. No holder: ignored.
2. The holder is X: the ticket has no holder.
3. `force` is true and C saw `last_change`: the ticket has no holder.
4. Otherwise: ignored.

Whether a ticket is claimed *right now* is decided at query time, not by the fold: there is a holder and `now_ms` is before the lease's end. The lease ends at the earlier of `expires_ms` and the local time this replica first stored the holder's `last_change` plus `1000·L`. The local bound keeps a clock that runs far ahead from making a lease last too long. It is a local judgement, so replicas may disagree for as long as a sync takes; who holds the claim is still decided by the fold alone.

### 8.7 Conflicts

Each conflict has:

- `id`
- `kind`: `field`, `desc`, `claim`, `delete` or `create`
- `ticket`
- `field`: only for kind `field`
- `candidates`: op IDs, in total order. For kind `field` each carries its value, and every candidate carries its HLC and actor ID.
- `result`: the op the fold kept: for `field` the later `set`; for `desc` the later `desc`; for `claim` the holder's claim op; for `delete` the delete op d; for `create` the first `create` in total order
- `resolved_by`: an op ID, or `null`

The **conflict ID** is `cf-` followed by the first 12 hex characters of SHA-256 over the canonical JSON of `[kind, ticket, field-or-null, [candidate op IDs in total order]]`.

The other kinds, besides `field`, `desc` and `claim` above:

- **`delete`:** for every `set deleted = true` op d, every other change with an op on the same ticket that is concurrent with d's change is a candidate. Ops that set `deleted` themselves don't count. There is one conflict per such d that has at least one concurrent change. Its candidates are d and each concurrent change, listed once by its first op on the ticket, all in total order. Its `result` is d.
- **`create`:** two `create` ops for one ticket in concurrent changes: an ID collision. Candidates: all `create` ops for that ticket.

A conflict is **resolved** in either of two ways:

- **Explicitly:** a `resolve` op on the same ticket names its ID. `resolved_by` is the first such op in total order. A `resolve` op resolves only conflicts of the ticket it names.
- **Implicitly**, by a later informed write: an op whose change saw every candidate's change, of this kind:
  - for `field`, a `set` of the same field;
  - for `desc`, a `desc`;
  - for `delete`, a `set deleted`;
  - for `claim`, any op on the ticket by the losing actor;
  - `create` has no implicit resolution.
  
  `resolved_by` is the first such op in total order, if there was no explicit resolve. Explicit resolution wins over implicit resolution, whichever comes first.

A `resolve` op that names a `cycle` conflict (section 8.9) has no effect; a cycle is resolved only when a dependency is removed.

These rules depend only on the set of changes, so every replica finds the same conflicts and the same resolutions.

### 8.8 Project state

- **`config`:** last writer wins per `key`.
- **Asks:** one per `ask` op, by op ID, with its question, options (`[]` when absent), ticket reference, actor and HLC.
- **Answers:** the last `answer` op for an ask in total order is its answer, with text, actor and HLC. An `answer` whose `ask` is not the op ID of an `ask` op in the set is ignored.

### 8.9 Derived at query time (not part of the fold)

- **`updated`:** the HLC of the last change that touched the ticket.
- **Conflict `cycle`:** one per strongly connected component of the `deps` graph of existing, non-deleted tickets that has two or more members, or one ticket that depends on itself; edges to deleted or unknown tickets are ignored. Its ID is `cf-` followed by the first 12 hex characters of SHA-256 over the canonical JSON of `["cycle", [member ticket IDs, sorted by byte value]]`. It is never stored; it is resolved once the cycle is gone.
- **Ready work (`next`):** tickets that meet all of these:
  - not deleted;
  - status category `todo`;
  - every dependency names an existing ticket that is deleted or in category `done` or `cancelled` (a dependency on a ticket that doesn't exist blocks);
  - not claimed right now by someone else.

  They are ordered by priority (a ticket with no priority sorts after 4), then by the total order of the first `create` op, so tickets created in one change keep their array order.
- **The inbox:** unanswered asks; unresolved conflicts except kind `claim`, of tickets that exist (deleted or not); and tickets in status category `review` that are not deleted.

## 9. Project settings (well-known `config` keys)

| Key | Value | Default |
|---|---|---|
| `statuses` | array of `{"name": <name>, "category": "todo"\|"active"\|"blocked"\|"review"\|"done"\|"cancelled"}` | `todo`/todo, `in_progress`/active, `blocked`/blocked, `review`/review, `done`/done, `cancelled`/cancelled |
| `default_status` | a status name | `todo` |
| `human_only` | array of status names that only a human may set | `[]` |
| `lease_s` | default claim lease, in seconds | `1800` |
| `sync_before_claim` | boolean | `false` |
| `context` | Markdown string: conventions and context for agents | absent |

The fold does not enforce `human_only` or unknown statuses. Clients enforce them when they write. A status that isn't in `statuses` has category `todo`. A ticket whose `status` was never set has `default_status`. A config value of `null` means the default.

## 10. Validation and the validity gate

Validation is deterministic and doesn't depend on the clock. It looks only at the bytes of each change file and its path.

- A client MUST validate every change before it writes it, before it commits or pushes it, and before it merges incoming changes. Incoming data is checked before the merge, so a bad remote never touches local data.
- A client MUST NOT open a project, for reading or writing, while any file under `ops/` is invalid or has a `v` it does not support. It reports every bad file and why (fail closed). `matyan doctor` shows the details.
- An incoming merge is valid only if every change to an op path (section 3) is the addition of a valid change file at `<project-dir>/ops/<YYYY-MM>/<name>.json`, for any project directory in the data repo. A modification, rename or deletion of an op path, or the addition of any other file under an `ops` directory, makes the merge invalid as a whole. Changes to other paths are not validated; they are kept in the merge and never read. Unrelated histories (two replicas that both started the project before their first sync) are allowed under the same rule; a path present on both sides is identical, because change files are content-addressed.
- An op path that could name a file outside the data directory, or that git would not put in an index, makes the merge invalid too: a path with an empty, `.` or `..` segment, a `\`, a segment that starts with a drive prefix (`C:`), a segment that names `.git` (in any case, or in a spelling that NTFS or HFS+ reads as `.git`, such as `.git.` or `git~1`), or a project directory with a segment that starts with `.`. The merge result MUST hold every op file of both sides, unchanged.

## 11. Versioning and evolution

- The change format version `v` goes up only when fold semantics change, including new op types. Version 1 readers refuse `v > 1`, so different versions never silently fold the same data differently.
- Writers stamp each change with the lowest `v` that can express it.
- A change with an unsupported `v` that arrives by sync fails the validity gate, so it is never merged. The sync stops and asks the user to upgrade Matyan, and the local project stays open. Only a project whose local files already hold an unsupported `v` is not opened.
- Additive information that doesn't change the fold keeps `v`: unknown keys, extra `set` and `add` fields, unknown note kinds, unknown config keys. Readers MUST keep such data and fold extra fields by the generic rules.
- Migrations never rewrite files. A reader that supports `v = 2` folds each change by the rules of that change's own version.

## 12. Generated views

Views are local, never committed, and regenerated after every write. They live in `<manifest dir>/.matyan/views/`. The `.matyan/` directory holds a `.gitignore` containing `*`, so it hides itself from git without touching the user's own ignore files.

- `<ticket-id>.md`, one per ticket that is not deleted:

  ```markdown
  ---
  id: mt-7f3k9
  title: Fold engine with per-field merge rules
  status: in_progress
  priority: 2
  assignee: null
  type: task
  labels: [core, m1]
  deps: [mt-2b8xq]
  links: [discovered_from:mt-9a1cd]
  claim: laptop/claude-code#s42 until 2026-12-20T01:31:12Z
  updated: 2026-12-20T00:01:12.004Z/0
  ---
  ## Description
  ...text...

  ## Notes
  ### 2026-12-20T00:01:12.004Z laptop/claude-code#s42 handoff
      ...body, every line indented by four spaces...
  ```

- `INDEX.md`: a table of every ticket: ID, title, status, priority and claim.
- **Note bodies** are indented by four spaces, so no line of a note can be read as a `## ` heading, and the Description section's end (below) is unambiguous by construction.
- **Editable by hand:** `title`, `status`, `priority`, `assignee`, `type`, `labels`, `deps`, `links` and the Description section, which ends at the last `## Notes` line. Everything else is read-only; edits there are ignored with a warning.
- **Detecting hand edits:**
  - `.matyan/views/.generated.json` maps each ticket to the SHA-256 of the file as generated, the description `head` at that time, and the generated value of every editable field.
  - Before each command, a client compares every view with its recorded hash.
  - For each view that changed, it compares the file with the recorded values and writes one change. It writes `set` for changed scalars, `add`/`remove` for set differences, and `desc` with `base` = the recorded head, so a description edit merges like any other concurrent edit.
  - If a scalar field the human changed has also changed in the state since the view was generated, the client MUST NOT write that field. It reports the field and regenerates the view.
  - A deleted view is regenerated; deleting a view never deletes a ticket. A view that cannot be parsed is reported on every command and is not overwritten until it parses again.

## 13. Size, compaction and snapshots

Version 1 has no compaction. A typical change is about 350 bytes. Five busy agents writing 50 changes a day each make about 90,000 changes a year: about 32 MB of raw JSON, which git compresses several times over. A later version may add add-only snapshot files under `snapshots/`, each stating exactly which change IDs it summarizes, without ever deleting op files.
