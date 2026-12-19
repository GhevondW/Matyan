"""The fold (format.md section 8).

fold(changes) -> State. The result depends only on the set of changes: the
fold sorts them by the total order of section 6 and applies ops in that
order. Tickets are independent (section 8): `fold_ticket` sees only the ops
that name one ticket, and `fold_project` only project ops, which is what lets
an index refold one ticket at a time (see index.py).

Readings that differ from, or go beyond, the text of format.md are marked
"READING" and listed in the implementer's report.
"""

import hashlib
from collections import defaultdict

from . import canonical
from .causality import concurrent, observed, saw, sort_ops
from .merge3 import merge3


# -------------------------------------------------------------- conflicts

def conflict_id(kind, ticket, field, candidate_op_ids):
    """Section 8.7: `cf-` + first 12 hex of SHA-256 over the canonical JSON
    of [kind, ticket, field-or-null, [candidate op IDs]]."""
    data = canonical.dumpb([kind, ticket, field, list(candidate_op_ids)])
    return "cf-" + hashlib.sha256(data).hexdigest()[:12]


class Conflict:
    def __init__(self, kind, ticket, candidates, result, field=None):
        self.kind = kind
        self.ticket = ticket
        self.field = field
        self.candidates = candidates      # list of Op, in the order of 8.7
        self.result = result              # the Op the fold kept
        self.resolved_by = None           # an Op, or None
        self.id = conflict_id(kind, ticket, field, [c.id for c in candidates])


# ----------------------------------------------------------------- state

class TicketState:
    def __init__(self, ticket):
        self.id = ticket
        self.ops = []                 # every op naming this ticket, in total order
        self.created = None           # 8.1: the first create op in total order
        self.fields = {}              # 8.2: field -> winning set op
        self.sets = {}                # 8.3: field -> sorted list of elements
        self.notes = []               # 8.4: dicts, in total order
        self.text = ""                # 8.5
        self.head = None              # 8.5: the desc op that produced the head
        self.holder = None            # 8.6: dict or None
        self.lost = []                # 8.6: [{"op": Op, "actor": str}]
        self.conflicts = []           # 8.7
        self.updated = None           # 8.9: HLC of the last change touching it
        # 8.5 bookkeeping
        self._desc_ops = []           # desc ops in total order
        self._desc_by_change = {}     # change ID -> desc op on this ticket
        self._versions = {}           # change ID -> version text (memo)

    @property
    def exists(self):
        return self.created is not None


class ProjectState:
    def __init__(self):
        self.config = {}              # 8.8: key -> winning config op
        self.asks = {}                # 8.8: ask op ID -> ask op
        self.answers = {}             # 8.8: ask op ID -> last answer op


class State:
    def __init__(self, tickets, project):
        self.tickets = tickets        # ticket ID -> TicketState (incl. never created)
        self.project = project


# ------------------------------------------------------------------ fold

def fold(changes):
    """Section 8: the state of a set of valid changes."""
    by_ticket = defaultdict(list)
    project_ops = []
    seen_ids = set()
    for c in changes:
        if c.id in seen_ids:          # a set: duplicates count once
            continue
        seen_ids.add(c.id)
        for op in c.ops:
            if op.ticket is not None:
                by_ticket[op.ticket].append(op)
            else:
                project_ops.append(op)
    tickets = {t: fold_ticket(t, ops) for t, ops in by_ticket.items()}
    return State(tickets, fold_project(project_ops))


def fold_ticket(ticket, ops):
    st = TicketState(ticket)
    st.ops = sort_ops(ops)
    st._desc_ops = [op for op in st.ops if op.t == "desc"]
    st._desc_by_change = {op.change.id: op for op in st._desc_ops}
    for op in st.ops:
        APPLY[op.t](st, op)
    finish_sets(st)
    find_delete_conflicts(st)
    find_create_conflict(st)
    resolve_conflicts(st)
    st.updated = st.ops[-1].change.hlc if st.ops else None
    return st


# --------------------------------------------------- 8.1 existence

def apply_create(st, op):
    if st.created is None:
        st.created = op


# ------------------------------------------- 8.2 last writer wins (set)

def apply_set(st, y):
    field = y.data["field"]
    x = st.fields.get(field)
    if (x is not None
            and x.change.id != y.change.id
            and canonical.dumps(x.data["value"]) != canonical.dumps(y.data["value"])
            and concurrent(x.change, y.change)):
        st.conflicts.append(Conflict("field", st.id, [x, y], y, field))
    st.fields[field] = y


# ------------------------------------------------ 8.3 add-wins sets

def apply_nothing(st, op):
    pass  # add/remove are order-independent: see finish_sets; resolve: see resolve_conflicts


def finish_sets(st):
    """e is in (ticket, field) if some add x of e is observed by no remove of e."""
    adds, removes = defaultdict(list), defaultdict(list)
    for op in st.ops:
        if op.t == "add":
            adds[(op.data["field"], op.data["value"])].append(op)
        elif op.t == "remove":
            removes[(op.data["field"], op.data["value"])].append(op)
    members = defaultdict(list)
    for (field, e), xs in adds.items():
        rs = removes.get((field, e), [])
        if any(not any(observed(r, x) for r in rs) for x in xs):
            members[field].append(e)
    # Elements sorted by UTF-8 bytes (== code point order).
    st.sets = {f: sorted(es, key=lambda s: s.encode("utf-8")) for f, es in members.items()}


# ---------------------------------------------------------- 8.4 notes

def apply_note(st, op):
    st.notes.append({"id": op.id, "hlc": op.change.hlc, "actor": op.actor_id,
                     "kind": op.data["kind"], "body": op.data["body"]})


# ---------------------------------------------------- 8.5 description

def version_text(st, change_id):
    """READING (replaces 8.5's `versions[D] = result`): the version text of a
    change B is the description text of the fold of B together with every
    change B saw. It depends only on B and its causal past, so it is the same
    on every replica, and it is exactly the text B's writer had right after
    writing B. Only desc ops on this ticket matter, so this is a fold over
    the desc ops that B saw, plus B."""
    if change_id in st._versions:
        return st._versions[change_id]
    b = st._desc_by_change[change_id]
    text = ""
    for d in st._desc_ops:            # total order
        if d is b or saw(b.change, d.change):
            text, _ = merge3(base_text(st, d), text, d.data["text"])
        if d is b:
            break                     # everything b saw sorts before b
    st._versions[change_id] = text
    return text


def base_text(st, d):
    """versions[base] if d's change saw the base change and that change has a
    desc op on this ticket; otherwise "" (null or unknown base)."""
    b = d.data["base"]
    if b is None:
        return ""
    bop = st._desc_by_change.get(b)
    if bop is None or not saw(d.change, bop.change):
        return ""
    return version_text(st, b)


def apply_desc(st, d):
    """READING: always merge3(base_text, ours=text, theirs=d.text). When the
    text equals base_text this is exactly the fast-forward of 8.5 step 1; when
    it does not, a fast-forward would silently drop merged-in edits."""
    ours = st.text
    result, overlap = merge3(base_text(st, d), ours, d.data["text"])
    if overlap:
        head = st.head
        assert head is not None, "an overlap needs a previous description"
        st.conflicts.append(Conflict("desc", st.id, [head, d], d))
        st.notes.append({"id": "rev:" + d.change.id, "hlc": d.change.hlc,
                         "actor": head.actor_id, "kind": "revision", "body": ours})
    st.head = d
    st.text = result


# --------------------------------------------------------- 8.6 claims

def _become_holder(st, op):
    """Step 1 (READING: `op` and `last_change` are set too)."""
    st.holder = {"actor": op.actor_id, "op": op, "since": op.change.hlc,
                 "last_change": op.change,
                 "expires_ms": op.change.hlc.wall + 1000 * op.data["lease_s"]}


def apply_claim(st, op):
    c, x, h = op.change, op.actor_id, st.holder
    if h is None:                                             # 1
        _become_holder(st, op)
    elif h["actor"] == x:                                     # 2: renewal
        h["expires_ms"] = c.hlc.wall + 1000 * op.data["lease_s"]
        h["last_change"] = c
    elif c.hlc.wall >= h["expires_ms"]:                       # 3: expired
        _become_holder(st, op)
    elif op.data.get("takeover", False) and saw(c, h["last_change"]):   # 4
        _become_holder(st, op)
    else:                                                     # 5: loses
        st.lost.append({"op": op, "actor": x})
        if not saw(c, h["last_change"]):
            st.conflicts.append(Conflict("claim", st.id, [h["op"], op], h["op"]))


def apply_release(st, op):
    h = st.holder
    if h is None:                                             # 1
        return
    if h["actor"] == op.actor_id:                             # 2
        st.holder = None
    elif op.data.get("force", False) and saw(op.change, h["last_change"]):  # 3
        st.holder = None
    # 4: otherwise ignored


APPLY = {
    "create": apply_create, "set": apply_set, "add": apply_nothing,
    "remove": apply_nothing, "desc": apply_desc, "note": apply_note,
    "claim": apply_claim, "release": apply_release, "resolve": apply_nothing,
}


# ------------------------------------- 8.7 delete and create conflicts

def is_set_deleted(op):
    return op.t == "set" and op.data["field"] == "deleted"


def find_delete_conflicts(st):
    """For every `set deleted = true` op d: every other change with an op on
    the ticket (not counting `set deleted` ops) that is concurrent with d's
    change, listed once by its first such op. Candidates are d and those
    ops, all in total order; the result is d."""
    for d in st.ops:
        if not (is_set_deleted(d) and d.data["value"] is True):
            continue
        first = {}
        for op in st.ops:
            if op.change.id == d.change.id or is_set_deleted(op):
                continue
            first.setdefault(op.change.id, op)
        others = [op for op in first.values() if concurrent(op.change, d.change)]
        if others:
            st.conflicts.append(Conflict("delete", st.id, sort_ops([d] + others), d))


def find_create_conflict(st):
    """Two creates in concurrent changes: one conflict whose candidates are
    all creates of the ticket. READING: its result is the first create."""
    creates = [op for op in st.ops if op.t == "create"]
    for i, a in enumerate(creates):
        if any(concurrent(a.change, b.change) for b in creates[i + 1:]):
            st.conflicts.append(Conflict("create", st.id, creates, creates[0]))
            return


# ------------------------------------------------------- 8.7 resolution

def _implicitly_resolves(cf, op):
    if cf.kind == "field":
        return op.t == "set" and op.data["field"] == cf.field
    if cf.kind == "desc":
        return op.t == "desc"
    if cf.kind == "delete":
        return is_set_deleted(op)
    if cf.kind == "claim":
        return op.actor_id == cf.candidates[-1].actor_id   # the losing actor
    return False                                           # create: never


def resolve_conflicts(st):
    """Explicit: the first `resolve` op naming the ID (READING: on the same
    ticket, since tickets are independent). Otherwise implicit: the first op
    of the right kind whose change saw every candidate's change. A resolve
    naming a cycle conflict has no effect (8.7): cycles are not fold
    conflicts, so no fold conflict has that ID."""
    unique = {}
    for cf in st.conflicts:
        unique.setdefault(cf.id, cf)
    st.conflicts = list(unique.values())
    for cf in st.conflicts:
        for op in st.ops:
            if op.t == "resolve" and op.data["conflict"] == cf.id:
                cf.resolved_by = op
                break
        if cf.resolved_by is not None:
            continue
        cand_changes = [c.change for c in cf.candidates]
        for op in st.ops:
            if _implicitly_resolves(cf, op) and all(saw(op.change, cc) for cc in cand_changes):
                cf.resolved_by = op
                break


# ---------------------------------------------------- 8.8 project state

def fold_project(ops):
    ps = ProjectState()
    for op in sort_ops(ops):
        if op.t == "config":
            ps.config[op.data["key"]] = op            # last writer wins
        elif op.t == "ask":
            ps.asks[op.id] = op
        elif op.t == "answer":
            ps.answers[op.data["ask"]] = op           # the last answer wins
    # READING: an answer counts only if its `ask` names an ask op in the set.
    ps.answers = {a: op for a, op in ps.answers.items() if a in ps.asks}
    return ps
