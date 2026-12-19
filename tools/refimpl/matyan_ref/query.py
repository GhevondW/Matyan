"""Derived at query time, not part of the fold (format.md sections 8.9, 9).

Every function takes an explicit `now_ms` where time matters: validity and
the fold never read a clock; only queries do.
"""

import hashlib

from . import canonical

DEFAULT_STATUSES = [
    {"name": "todo", "category": "todo"},
    {"name": "in_progress", "category": "active"},
    {"name": "blocked", "category": "blocked"},
    {"name": "review", "category": "review"},
    {"name": "done", "category": "done"},
    {"name": "cancelled", "category": "cancelled"},
]
DEFAULTS = {
    "statuses": DEFAULT_STATUSES,
    "default_status": "todo",
    "human_only": [],
    "lease_s": 1800,
    "sync_before_claim": False,
}


# ----------------------------------------------------------- section 9

def setting(state, key):
    """A well-known setting: its folded value, or the default when it was
    never set or was set to null (section 9)."""
    op = state.project.config.get(key)
    if op is None or op.data["value"] is None:
        return DEFAULTS.get(key)
    return op.data["value"]


def category(state, status):
    """A status that isn't in `statuses` has category todo (section 9)."""
    for s in setting(state, "statuses"):
        if s["name"] == status:
            return s["category"]
    return "todo"


def field_value(st, name):
    op = st.fields.get(name)
    return None if op is None else op.data["value"]


def status_of(state, st):
    """A ticket whose status was never set has `default_status` (section 9)."""
    s = field_value(st, "status")
    return setting(state, "default_status") if s is None else s


def is_deleted(st):
    return field_value(st, "deleted") is True


def existing(state):
    return {t: st for t, st in state.tickets.items() if st.exists}


def claimed_now(st, now_ms):
    """Section 8.6: there is a holder and now_ms < expires_ms."""
    return st.holder is not None and now_ms < st.holder["expires_ms"]


# ------------------------------------------------------- ready work

def next_ready(state, now_ms, actor):
    """Section 8.9 `next`: not deleted; status category todo; every dependency
    names an existing ticket that is deleted or in category done or
    cancelled; not claimed right now by someone else.

    Ordered by priority (0 first; no priority sorts after 4), then by the
    total order of the first create op, so tickets created in one change
    keep their array order."""
    tickets = existing(state)
    ready = []
    for tid, st in tickets.items():
        if is_deleted(st) or category(state, status_of(state, st)) != "todo":
            continue
        if not all(_dep_satisfied(state, tickets, d) for d in st.sets.get("deps", [])):
            continue
        if claimed_now(st, now_ms) and st.holder["actor"] != actor:
            continue
        ready.append(st)
    ready.sort(key=lambda st: (_priority_key(st), st.created.sort_key))
    return [st.id for st in ready]


def _dep_satisfied(state, tickets, dep):
    """A dependency on a ticket that doesn't exist blocks."""
    st = tickets.get(dep)
    if st is None:
        return False
    return is_deleted(st) or category(state, status_of(state, st)) in ("done", "cancelled")


def _priority_key(st):
    p = field_value(st, "priority")
    return 5 if p is None else p


# ------------------------------------------------------------- cycles

def cycle_id(members):
    """Section 8.9: `cf-` + first 12 hex of SHA-256 over the canonical JSON
    of ["cycle", [member ticket IDs sorted by byte value]]."""
    data = canonical.dumpb(["cycle", sorted(members, key=lambda m: m.encode())])
    return "cf-" + hashlib.sha256(data).hexdigest()[:12]


def cycles(state):
    """Section 8.9: one `cycle` conflict per strongly connected component of the
    dependency graph of existing, non-deleted tickets that has two or more
    tickets, or one ticket that depends on itself."""
    live = {t: st for t, st in existing(state).items() if not is_deleted(st)}
    graph = {t: sorted(d for d in st.sets.get("deps", []) if d in live)
             for t, st in sorted(live.items())}
    out = []
    for comp in _sccs(graph):
        if len(comp) > 1 or comp[0] in graph[comp[0]]:
            members = sorted(comp)
            out.append({"id": cycle_id(members), "members": members})
    return sorted(out, key=lambda c: c["id"])


def _sccs(graph):
    """Tarjan's algorithm, iterative."""
    index, low, on_stack, stack, comps = {}, {}, set(), [], []
    counter = [0]
    for root in graph:
        if root in index:
            continue
        work = [(root, 0)]
        while work:
            v, i = work.pop()
            if i == 0:
                index[v] = low[v] = counter[0]
                counter[0] += 1
                stack.append(v)
                on_stack.add(v)
            succ = graph[v]
            if i < len(succ):
                work.append((v, i + 1))
                w = succ[i]
                if w not in index:
                    work.append((w, 0))
                elif w in on_stack:
                    low[v] = min(low[v], index[w])
                continue
            if low[v] == index[v]:
                comp = []
                while True:
                    w = stack.pop()
                    on_stack.discard(w)
                    comp.append(w)
                    if w == v:
                        break
                comps.append(comp)
            if work:
                parent = work[-1][0]
                low[parent] = min(low[parent], low[v])
    return comps


# -------------------------------------------------------------- inbox

def inbox(state, now_ms):
    """Section 8.9: unanswered asks, unresolved conflicts except kind claim
    (including cycles), and tickets in status category review.

    Conflicts of tickets that exist (deleted or not); review tickets that
    exist and are not deleted. Lists are sorted: asks by total
    order, conflict IDs and ticket IDs by bytes."""
    del now_ms  # the inbox does not depend on time in version 1
    asks = [op for a, op in state.project.asks.items() if a not in state.project.answers]
    asks.sort(key=lambda op: op.sort_key)
    conflicts = []
    for st in existing(state).values():
        for cf in st.conflicts:
            if cf.kind != "claim" and cf.resolved_by is None:
                conflicts.append(cf.id)
    conflicts += [c["id"] for c in cycles(state)]
    review = [t for t, st in existing(state).items()
              if not is_deleted(st) and category(state, status_of(state, st)) == "review"]
    return {"asks": [op.id for op in asks], "conflicts": sorted(conflicts),
            "review": sorted(review)}
