# Matyan TUI

> **Status: accepted (2026-12-20; written in the fast track).** The human's terminal UI, `matyan ui` (D13: ratatui and crossterm). "MUST", "SHOULD" and "MAY" are used as in RFC 2119. The TUI is one more client of the engine: it writes through the same rules as the CLI ([cli.md](cli.md)), on the data model of [format.md](format.md), with the process model of [runtime.md](runtime.md). Conflict resolution follows [mcp.md](mcp.md) section 3.7.

## 1. Principles

- **Human attention is the scarce resource.** The TUI's main job is to show what needs a human decision (asks, conflicts, tickets in review) and to let the human act on it with a few keys.
- **One project per process.** The project is found as in cli.md section 2 (`-C`, `--project`, `MATYAN_MANIFEST`, walk-up); `P` switches to another known project. The actor is the CLI's actor (cli.md section 2): the human, unless the TUI was started from an agent's environment (`MATYAN_AGENT` or `CLAUDECODE=1`), in which case it runs in agent mode and refuses human-only statuses.
- **Every action is one change**, written through the engine with the same checks as the CLI: validity (R2), trust (D17), statuses, cycles. The result is current on this machine at once, and on other machines after their next sync.
- **No network unless the human asks.** Sync is explicit (`s`). The TUI refreshes local data on its own (section 9) but never fetches by itself.
- **It never blocks.** Sync and refresh run in the background; the screen stays usable.
- **Works over SSH** in any terminal of at least 80×24. Narrower terminals show fewer board columns and scroll sideways.
- **Mockups** in this document are ASCII, 77 columns wide, and are snapshots of one project at slightly different moments. The real TUI draws Unicode box lines, uses color, and cuts long text with `…` where the mockups use `~`.

## 2. Layout

Every screen has the same frame:

1. **Title bar** (first line): the project and its prefix, the screen's name, and on the right the inbox counts, `inbox: <n> ask, <n> conflicts, <n> review` (format.md section 8.9).
2. **Body.**
3. **Toast line** (only when there is a message): one line above the status bar, shown for 4 seconds or until the next key.
4. **Status bar** (second-to-last line), section 2.1.
5. **Key hints** (last line): the most useful keys of the current screen. `?` shows them all.

Menus, forms and confirmations open as boxes in the middle of the screen. `Esc` closes them without writing anything.

### 2.1 Status bar

Segments, separated by ` | `, each shown only when it applies, in this order. When they don't fit, `pending`, `ahead/behind`, `last fetch` and `no remote` are left out first; the alarms and the screen's own segment stay.

| Segment | Meaning |
|---|---|
| `pending <n>` | Change files not yet committed (D20). Not shown in `dir:` mode. |
| `ahead <n>, behind <n>` | Commits not pushed and commits not merged, as of the last fetch. `not fetched yet` before the first one. |
| `last fetch <dur> ago` | Time since the last successful fetch by any process on this machine; `never fetched`. |
| `syncing: <step>` | While a sync runs: `commit`, `fetch`, `merge`, `push`, `push (try 2/5)`. |
| `no remote` | Branch or repo mode with no remote configured; `dir: no sync` in dir mode. |
| `UNTRUSTED: read-only` | In red. The project is not trusted; nothing can be written (section 10). |
| `REMOTE INVALID` | In red. The last fetch brought invalid data and nothing was merged (R2, section 8). |
| `clock skew` | In yellow. Some changes are dated more than 10 minutes ahead of this clock (format.md section 5). |
| `agent mode` | The actor is an agent (cli.md section 2); human-only statuses are refused. |
| screen-specific | For example `9 done hidden (.)` on the board, or the active filter. |

An untrusted project, as it looks on the board:

```text
 pending 0 | ahead 0, behind 2 | last fetch 1h05m ago | UNTRUSTED: read-only
```

## 3. Navigation and global keys

| Key | Action |
|---|---|
| `b` | Board. |
| `i` | Inbox. |
| `!` | Conflict review, starting with the first ticket that has unresolved conflicts. |
| `/` | Filter the board, or search (section 4). |
| `s` | Sync (section 8). |
| `r` | Refresh now (local only, no network). |
| `P` | Switch project: a list of the projects known on this machine. |
| `?` | Help: every key of the current screen. |
| `Esc` | Close a box; go back one screen. |
| `q` | Go back one screen; quit from the board. |
| `Ctrl-C` | Quit at once. If choices are staged in the conflict review, ask first. |
| `↑` `↓` `←` `→`, `h` `j` `k` `l` | Move. `g` and `G` go to the first and last item. |
| `PgUp`, `PgDn` | Scroll a page. |
| `Tab`, `Shift-Tab` | Next or previous section of the screen. |
| `Enter` | Open the selected item. |

Lowercase letters act on the selection; uppercase letters are for actions that are bigger or harder to undo (`D` delete, `M` keep all, `R` review or return).

## 4. Board

```text
 matyan (mt)  BOARD                       inbox: 1 ask, 3 conflicts, 2 review
+------------------+------------------+------------------+------------------+
| TODO 3           | ACTIVE 2         | BLOCKED 1        | REVIEW 2         |
+------------------+------------------+------------------+------------------+
|>mt-k3m9x p1 !    | mt-7f3k9 p1 @    | mt-4hx2p p3 ?    | mt-9a1cd p0 @!   |
| Merge3 test vec~ | Fold engine wit~ | Warn on clock s~ | HLC generation~  |
|                  |                  |                  |                  |
| mt-v7c2d p2      | mt-p0qrs p2 @    |                  | mt-2b8xq p1      |
| CLI list and sh~ | View writer      |                  | Index schema an~ |
|                  |                  |                  |                  |
| mt-q8w3e p3 w    |                  |                  |                  |
| Import tasks     |                  |                  |                  |
+------------------+------------------+------------------+------------------+
 mt-k3m9x  Merge3 test vectors from format.md 8.5  (not claimed)
 pending 4 | ahead 1, behind 3 | last fetch 12m ago | 9 done hidden (.)
 Enter open  n new  m move  [ ] status  p prio  s sync  i inbox  ? help
```

- **Columns** are status categories: `TODO`, `ACTIVE`, `BLOCKED`, `REVIEW`. `.` also shows `DONE` and `CANCELLED`; the board scrolls sideways when they don't fit. Deleted tickets are never on the board; the filter `deleted` lists them.
- **Order** in a column: priority, then `created`, as `next` orders ready work (format.md section 8.9).
- **A card** is two lines: the ID, the priority and markers, then the title. Markers: `@` claimed right now, `!` unresolved conflicts, `?` open asks, `w` waiting on dependencies. The line under the board shows the selected ticket's full title and its holder.

| Key | Action |
|---|---|
| `Enter` | Open the ticket (section 5). |
| `n` | New ticket: a form with title (required), type, priority, labels and status; `Ctrl-E` in the form writes the description in the editor (`e` types into the fields); `Enter` creates it. |
| `m` | Move: choose a status from a menu (below). |
| `[`, `]` | Move to the previous or next status in the project's `statuses` order. |
| `p`, then `0`–`4` | Set the priority. |
| `C` | Claim the ticket for yourself, or release your claim. |
| `D` | Delete, after a confirmation. |
| `.` | Show or hide the `DONE` and `CANCELLED` columns. |
| `/` | Filter: words match as in `matyan search`; also `l:<label>`, `t:<type>`, `@me`, `@none`, `@<actor prefix>`, `!` (has conflicts), `?` (has asks), `deleted`. `Esc` clears the filter. |

The move menu lists the statuses in order, with their categories. A `*` marks a human-only status (format.md section 9, `human_only`); in agent mode those lines are greyed out and refused.

```text
+-- Move mt-9a1cd to ---------+
| > todo            todo      |
|   in_progress     active    |
|   blocked         blocked   |
|   review          review    |
|   done *          done      |
|   cancelled       cancelled |
| * only a human may set it   |
+-----------------------------+
```

## 5. Ticket detail

```text
 matyan (mt)  TICKET mt-9a1cd             inbox: 1 ask, 3 conflicts, 2 review
+---------------------------------------------------------------------------+
| HLC generation and clock-skew warning                                     |
| status   review (review)          priority  p0        type  task          |
| held by  laptop/claude-code#k3m9x2tw, lease 29m left                      |
| labels   core, m1                 deps      mt-2b8xq (done)               |
| links    discovered_from:mt-7f3k9                                         |
| updated  2026-12-20 09:41 by laptop/claude-code#k3m9x2tw                  |
| ! 2 conflicts: status, description          R review conflicts            |
+-- Description ------------------------------------------------------------+
| Generate HLCs as in format.md section 5, under the project write lock.    |
| Warn when a change's wall time is more than 10 minutes ahead.             |
| - [ ] generation under the write lock                                     |
| - [ ] skew warning in doctor and status                                   |
+-- Notes (3, newest last) -------------------------------------------------+
| 12-19 23:50  laptop/claude-code#p7d2qa5e  handoff                         |
|   Done: Hlc type, parse and format, ordering tests.                       |
| 12-20 08:47  desk/ghevond  comment                                        |
|   Wait for the index schema first.                                        |
+---------------------------------------------------------------------------+
 pending 0 | ahead 0, behind 0 | last fetch 3m ago
 e desc  t title  m status  p prio  l labels  d deps  c comment  ? more
```

The screen shows the fields, a line for unresolved conflicts, the description, the open asks that name the ticket, and the notes in total order (`revision` notes are folded; `Enter` on one opens it). `Tab` moves between the sections, and `j` and `k` scroll the one in focus.

| Key | Action |
|---|---|
| `e` | Edit the description in the editor. |
| `E` | Edit the whole ticket in the editor, in the view format (format.md section 12), as `matyan update --edit` does. |
| `t` | Edit the title (a one-line prompt, filled in with the current title). |
| `m`, `[`, `]`, `p` | Status and priority, as on the board. |
| `a` | Assignee (empty clears it). |
| `l` | Labels: `+x -y`, or a comma-separated list that replaces them. |
| `d` | Dependencies: `+<id> -<id>`. A dependency that would close a cycle is refused. |
| `L` | Links: `+kind:target -kind:target`. |
| `c` | Comment (a multi-line box; `Ctrl-S` saves; `Ctrl-E` continues in the editor). |
| `C` | Claim or release. A claim held by someone else can be taken over after a confirmation (cli.md section 6.8). |
| `R` | Review this ticket's conflicts (section 6). |
| `D`, `U` | Delete (after a confirmation); restore a deleted ticket. |
| `y` | Copy the ticket ID to the clipboard (OSC 52, so it works over SSH). |

**Editing rules:**

- Prompts and the editor start from the values on screen, and the TUI remembers them. The description's base is the head shown when editing began (format.md section 8.5), so an edit that raced someone else's is merged by the fold, not lost.
- If a field changed while the human was editing it, saving shows both values (`status changed to review by laptop/claude-code#k3m9x2tw while you were editing; write in_progress anyway? y/N`). Saving writes over it, as last-writer-wins does.
- Writing a field that has an unresolved conflict also resolves that conflict, because it is a later informed write (format.md section 8.7). The toast says so: `this also resolved cf-0d4e7a11b9c3`.
- **Human-only transitions.** For a human actor every status is allowed. The status menu still marks the human-only ones, because setting them is the human's job: approving work in review, for example, is `a` in the inbox (section 7).

## 6. Conflict review (requirement R1)

Semantic conflicts are recorded by the fold on every machine alike (format.md section 8.7), and the merged state is already current. The conflict review lets the human look at each one, choose what the ticket should be, and save that choice as the new current state.

### 6.1 Entry points

- The inbox: `Enter` on a conflict.
- A ticket: `R` in the detail screen.
- `!` from anywhere: the first ticket with unresolved conflicts, in inbox order.
- After a sync that found new conflicts: `i` in the sync result box (section 8).
- From the shell: `matyan ui --conflicts`, or `matyan ui --ticket <id>`.

### 6.2 Layout

The review works one ticket at a time; `]` and `[` go to the next and previous ticket with conflicts.

```text
 matyan (mt)  CONFLICTS  mt-9a1cd HLC generation and clock-skew  ticket 1/2
+---------------------------------------------------------------------------+
|   FIELD        OURS (laptop)       THEIRS (desk)       NOW      CHOICE    |
| > status       in_progress         review              theirs   ours      |
|   description  edited 08:50        edited 08:52        merged   -         |
+-- status -----------------------------------------------------------------+
| a  ours    in_progress  laptop/claude-code#k3m9x2tw  12-20 08:50          |
| b  theirs  review       desk/ghevond               12-20 08:52  <- now    |
| now: theirs, the later write. Staged: ours (set status = in_progress).    |
+---------------------------------------------------------------------------+
 2 conflicts on this ticket; 1 choice staged, not saved
 o ours  t theirs  m keep merged  e edit  D delete  u undo  w save  ] next
```

- **The upper pane** lists the ticket's unresolved conflicts, one row each: the field (or `description`, `deleted`, `claim`, `created`, `cycle`), our candidate, their candidate, what the state is **now**, and the **choice** staged for the row (`-` for none). Claim and cycle conflicts are listed too, although the inbox leaves claims out.
- **Ours and theirs.** The left column is the candidate written on this machine (this replica), the right one the candidate from elsewhere, each labelled with the machine. If neither candidate is local, for example when two other machines conflicted, the columns are labelled with both machines' names, and `o` and `t` are replaced by `1` and `2`.
- **The lower pane** shows every candidate of the selected row in full: its label (`a`, `b`, ...), its value, who wrote it and when, and which one stands now. `1`–`9` pick a candidate by position; this is the general form of `o` and `t` (mcp.md section 3.7, `pick`).

### 6.3 Choices

| Key | Choice | What saving writes (mcp.md section 3.7) |
|---|---|---|
| `o` | Take ours | The value of our candidate, and `resolve` with choice `ours`. |
| `t` | Take theirs | The value of their candidate, and `resolve` with `theirs`. |
| `1`–`9` | Take candidate n | As `o` or `t`, for any candidate. |
| `m` | Keep merged | Only `resolve` with `keep`: the state stays as it is now ("set the conflict aside and store things as they are"). |
| `e` | Edit | A new value: a prompt for a field (filled in with the current value), the editor for the description (below). Writes the value and `resolve` with `edit`. |
| `D` | Delete ticket | Deletes the ticket (`set deleted true`) and resolves every conflict on it with `edit`, except claims, which it resolves with `keep`, and cycles, which a `resolve` can't settle (mcp.md section 3.7); for tickets that are no longer needed. |
| `u` | Undo | Clears the row's staged choice. |
| `M` | Keep all | Stages `m` on every row of this ticket. |

A choice that doesn't apply to a row is refused with a message on the toast line (for example `o` on a claim conflict).

**Description conflicts** show the two texts side by side; `v` switches between side by side, the current merged text with the overlapping hunks between markers, and a diff of each side against the common base. Lines marked `!` are in an overlapping hunk.

```text
+-- description: OURS (laptop 08:50) -+-- THEIRS (desk 08:52) --------------+
|   Generate HLCs as in format.md     |   Generate HLCs as in format.md     |
|   section 5, under the write lock.  |   section 5, under the write lock.  |
|   - [ ] generation under the lock   |   - [ ] generation under the lock   |
| ! - [x] skew warning in doctor and  | ! - [ ] skew warning in doctor only |
| !   status                          |                                     |
+-------------------------------------+-------------------------------------+
 ! overlapping hunk; the text now has theirs (the later edit)
 v view: side by side > merged with markers > diff against the base
```

`e` on a description opens the editor on the current text, with each overlapping hunk between `<<<<<<<`, `|||||||`, `=======` and `>>>>>>>` markers, as `matyan resolve --edit` does (cli.md section 6.14). The TUI doesn't accept the text back while markers remain.

**Delete conflicts** (a ticket deleted on one side and edited on the other): the hint bar names the effect of each key instead of "ours" and "theirs".

```text
+-- mt-7f3k9: deleted on one side, edited on the other ---------------------+
| a  theirs  delete  desk/ghevond               12-20 08:30  <- now         |
| b  ours    edit    laptop/claude-code#k3m9x2tw  12-20 08:31  status       |
+---------------------------------------------------------------------------+
 t keep deleted (theirs)  o restore (ours)  e edit  m keep  Esc back
```

**Other kinds:**

- **`created`** (an ID collision: two tickets created with the same ID on two machines): splitting is deferred in v1 (mcp.md section 3.7), so `o`, `t` and numbers are refused with a message. `m` keeps them as one ticket; `e` sets a field (`<name> = <value>`) and resolves with `edit`; to separate the work, create a new ticket and link it `split_from:<id>`.
- **`claim`** (two agents claimed the ticket at once on two machines): the losing agent has already been told. `m` dismisses the conflict (`resolve` with `dismiss`); `f` force-releases the holder's claim (`release` with `force`) and resolves the conflict with `keep`, in the same change.
- **`cycle`** (dependencies that form a loop): the row shows the loop, `mt-a -> mt-b -> mt-a`. `x` opens the list of its dependencies; removing one breaks the loop. That write is a `remove deps`, not a `resolve`; the row disappears once the loop is gone.

### 6.4 Saving

Choices are staged first, so the human can fix every row of a ticket and then save once. `w` opens the confirmation, which lists every op that will be written:

```text
+-- Save the resolution of mt-9a1cd ---------------------------------+
| One change will be written:                                        |
|   set status = "in_progress"                                       |
|   resolve cf-0d4e7a11b9c3 (ours)                                   |
|   resolve cf-81d0c4a9e2b7 (keep)                                   |
| It is current here at once, and on other machines after sync.      |
|                                                                    |
|                   Enter save    Esc back to editing                |
+--------------------------------------------------------------------+
```

- `Enter` writes **one change** with all the ops and `resolve` ops of this ticket. The result is current here at once, and the conflict is resolved on every machine that receives the change. The screen moves to the next ticket with conflicts.
- `Esc` from a ticket with staged choices asks `discard 2 staged choices? y/N`.
- If the ticket changed in a way that touches a staged row before saving (a refresh brought a new conflict, or someone else resolved it), the row is marked `changed`, its choice is cleared, and the human chooses again.
- Resolutions that someone else made first are skipped and reported, never undone.

### 6.5 Many conflicts at once

From the inbox (section 7), after a sync that brought in many changes:

- `M` keeps every listed conflict as it is now.
- `O` takes ours, `T` takes theirs, for every listed conflict where that choice applies.

Each opens a confirmation with the number of conflicts and tickets, and the list of those that will be skipped (for example `O` on a conflict between two other machines). Saving writes one change per ticket, as `matyan resolve --all` does (cli.md section 6.14). This is the "ours against the remote's" review of R1: one key for the whole set, with a per-ticket review for the cases that need a closer look.

## 7. Inbox

```text
 matyan (mt)  INBOX                       inbox: 1 ask, 3 conflicts, 2 review
+---------------------------------------------------------------------------+
| ASKS 1                                                                    |
|>q-3f9a0c2e  mt-4hx2p  laptop/claude-code#k3m9x2tw  12-20 09:12            |
|   Should matyan status warn about clock skew, or only matyan doctor?      |
|   1) status and doctor   2) doctor only                                   |
| CONFLICTS 3                                                               |
|  cf-0d4e7a11b9c3  mt-9a1cd  status       in_progress (ours) vs review     |
|                                          (theirs); now review             |
|  cf-81d0c4a9e2b7  mt-9a1cd  description  overlapping edits; now merged    |
|  cf-3a9c1e0b2d4f  mt-k3m9x  priority     3 (ours) vs 1 (theirs); now 1    |
| REVIEW 2                                                                  |
|  mt-9a1cd  p0  HLC generation and clock-skew warning                      |
|  mt-2b8xq  p1  Index schema and merge bookkeeping                         |
+---------------------------------------------------------------------------+
 pending 0 | ahead 0, behind 0 | last fetch 1m ago
 Enter open  a approve  R return  M keep all  O/T ours/theirs all  b board
```

The inbox lists, in three sections: unanswered asks (oldest first), unresolved conflicts except kind `claim` (grouped by ticket, in the order of the review), and tickets in category `review` (by priority). `Tab` moves between the sections.

| Key | Action |
|---|---|
| `Enter` | An ask: the answer box. A conflict: the conflict review on its ticket. A ticket: its detail. |
| `a` | On a ticket in review: approve it, by moving it to the first `done` status. |
| `R` | On a ticket in review: return it. Moves it to `default_status` and asks for a comment that says why; the comment is written in the same change. |
| `M`, `O`, `T` | Keep, take ours, take theirs, for every listed conflict (section 6.5). |
| `o` | Open the ticket that an ask names. |

**Answering an ask.** The box shows the question, who asked, the ticket, and the options numbered from 1. `1`–`9` choose an option, `0` writes a free answer in a multi-line box. `Enter` saves the `answer` op. The agent that asked is told on its next tool call (mcp.md, `answered` notice). An ask that already has an answer can be answered again from the ticket's detail; the TUI warns that the last answer wins.

```text
+-- Answer q-3f9a0c2e ---------------------------------------------+
| Asked by laptop/claude-code#k3m9x2tw on mt-4hx2p, 12-20 09:12    |
| Should matyan status warn about clock skew, or only              |
| matyan doctor?                                                   |
|                                                                  |
|   1) status and doctor                                           |
| > 2) doctor only                                                 |
|   0) write my own answer                                         |
|                                                                  |
| Enter save   1-9 pick   0 own answer   Esc cancel                |
+------------------------------------------------------------------+
```

## 8. Sync

`s` starts a sync (runtime.md, D20) in the background. Only one runs at a time; pressing `s` during a sync shows its step. The screen stays usable, and writes made during a sync are simply pending for the next one.

- The status bar shows the steps (`syncing: fetch`, `syncing: push (try 2/5)`).
- When the sync ends, a box shows what happened. It closes on any key, or by itself after 5 seconds when there is nothing new to review.

```text
+-- Sync ------------------------------------------+
| committed 3 changes; pushed                      |
| received 7 changes on 4 tickets                  |
| 1 new conflict: press i to review it             |
|                               any key to close   |
+--------------------------------------------------+
```

- **Failure** (network, authentication, the push still rejected after the retries): a box with the last lines of git's error output; `s` retries. Local changes stay safe and pending.
- **Remote data invalid** (R2): nothing is merged. A red banner stays under the title bar until a sync succeeds: `The remote has 2 invalid change files; nothing was merged and local data is safe. Run matyan doctor.` The status bar shows `REMOTE INVALID`.
- **New conflicts** are counted in the title bar's inbox counts at once, and the result box offers `i`.

## 9. Refresh

- The TUI refreshes local data every 2 seconds, after each of its own writes, and on `r`. A refresh is the same cheap step every client does before a command (D3): it lists the change files, ingests new ones written by other processes on this machine (agents, the CLI) and ingests hand-edited views. It never fetches.
- Selection and scroll position are kept by ticket ID, not by row. If the selected ticket moved to another column, the cursor stays in its column at the same position, and the toast says where the ticket went and who moved it (`mt-9a1cd moved to REVIEW by laptop/claude-code#k3m9x2tw`).
- What changed is shown in bold for 3 seconds. In the detail screen, fields that someone else changed keep a `*` until the human leaves the screen.
- New asks, new conflicts, and claims taken or lost are announced on the toast line, one at a time; the inbox counts in the title bar always show the current numbers.
- An edit in progress (a prompt, a form, the editor, staged conflict choices) is never changed by a refresh. Section 5 and section 6.4 say what happens when its data changed underneath.
- If the project write lock is busy, a write waits for it, showing `waiting for the write lock` on the toast line, and fails with a box after the timeout (`E_LOCKED`, runtime.md).

## 10. Trust and invalid data

**An untrusted project** (D17) opens on the trust screen. `y` trusts it (as `matyan trust`, cli.md section 6.2) and opens the board. `r` opens it read-only: every write key is refused, and the status bar shows `UNTRUSTED: read-only`. `q` quits.

```text
+-- This project is not trusted on this machine ----------------------------+
| project   matyan (prefix mt)                                              |
| manifest  /Users/me/src/other/.matyan.toml                                |
| data      repo:git@example.org:me/tickets.git#matyan                      |
| remote    git@example.org:me/tickets.git                                  |
| tickets   87                                                              |
| context given to agents (first lines):                                    |
|   Rust 2024, cargo workspace in crates/. Run `cargo test --workspace`     |
|   before every commit. ...                                                |
|                                                                           |
| y trust it    r read-only for now    q quit                               |
+---------------------------------------------------------------------------+
```

**Invalid data** (R2): if any file under `ops/` is invalid or has an unsupported version, the TUI shows only this screen. It doesn't open the project, even read-only. `r` checks again, for example after `matyan doctor --quarantine` in another terminal.

```text
+-- Project data failed validation: not opened -----------------------------+
| 2 files under ops/ are invalid. Matyan doesn't open data that might not   |
| fold the same way on every machine. Nothing was changed.                  |
|                                                                           |
| ops/2026-12/20261220T084102117Z-0-5c0e9d7b31aa4f20b8c6d1e2f3a4b5c6.json   |
|   the name doesn't match the content hash (local only, not committed)     |
| ops/2026-12/20261220T090003001Z-0-a1b2c3d4e5f60718293a4b5c6d7e8f90.json   |
|   v 2 is not supported by this matyan (0.1.0): upgrade matyan             |
|                                                                           |
| Details: matyan doctor. Set aside local-only files: matyan doctor         |
| --quarantine.                                    r re-check   q quit      |
+---------------------------------------------------------------------------+
```

## 11. Key reference

| Screen | Keys |
|---|---|
| Everywhere | `b` board, `i` inbox, `!` conflicts, `/` filter, `s` sync, `r` refresh, `P` project, `?` help, `Esc` back, `q` back or quit, `Ctrl-C` quit |
| Board | `Enter` open, `n` new, `m` move, `[` `]` previous or next status, `p` priority, `C` claim or release, `D` delete, `.` done and cancelled |
| Ticket | `e` description, `E` whole ticket, `t` title, `m` `[` `]` status, `p` priority, `a` assignee, `l` labels, `d` deps, `L` links, `c` comment, `C` claim, `R` review conflicts, `D` delete, `U` restore, `y` copy ID |
| Conflict review | `o` ours, `t` theirs, `1`–`9` candidate, `m` keep merged, `e` edit, `D` delete ticket, `u` undo, `M` keep all, `w` save, `v` view, `f` force-release (claim), `x` remove a dependency (cycle), `]` `[` next or previous ticket |
| Inbox | `Enter` open or answer, `a` approve, `R` return, `M` keep all, `O` ours for all, `T` theirs for all, `o` open the ask's ticket |
| Answer box | `1`–`9` option, `0` own answer, `Enter` save, `Esc` cancel |
