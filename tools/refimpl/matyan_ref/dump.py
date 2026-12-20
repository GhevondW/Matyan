"""The canonical state dump (normative: docs/spec/testvectors/README.md).

Every implementation's test harness turns its folded state into this JSON
value; two states are the same when their dumps have the same canonical
JSON. HLCs are written in text form, actors as actor IDs, ops as op IDs.
"""

from . import canonical
from .hlc import format_hlc


def dump_state(state):
    tickets = {}
    for tid, st in state.tickets.items():
        if st.exists:                  # tickets with no create don't exist (8.1)
            tickets[tid] = dump_ticket(st)
    return {"tickets": tickets,
            "config": {k: {"value": op.data["value"], "op": op.id}
                       for k, op in state.project.config.items()},
            "asks": {a: dump_ask(op, state.project.answers.get(a))
                     for a, op in state.project.asks.items()}}


def dump_ticket(st):
    return {
        "created": {"hlc": format_hlc(st.created.change.hlc),
                    "actor": st.created.actor_id, "op": st.created.id},
        "updated": format_hlc(st.updated),
        "fields": {f: {"value": op.data["value"], "op": op.id} for f, op in st.fields.items()},
        "sets": {f: es for f, es in st.sets.items() if es},
        "notes": [dict(n, hlc=format_hlc(n["hlc"])) for n in st.notes],
        "desc": {"text": st.text, "head": None if st.head is None else st.head.change.id},
        "claim": {"holder": dump_holder(st.holder),
                  "lost": [{"op": x["op"].id, "actor": x["actor"]} for x in st.lost]},
        "conflicts": [dump_conflict(cf) for cf in sorted(st.conflicts, key=lambda c: c.id)],
    }


def dump_holder(h):
    if h is None:
        return None
    return {"actor": h["actor"], "op": h["op"].id, "since": format_hlc(h["since"]),
            "last_change": h["last_change"].id, "expires_ms": h["expires_ms"]}


def dump_conflict(cf):
    out = {"id": cf.id, "kind": cf.kind, "candidates": [], "result": cf.result.id,
           "resolved_by": None if cf.resolved_by is None else cf.resolved_by.id}
    if cf.kind == "field":
        out["field"] = cf.field
    for op in cf.candidates:
        c = {"op": op.id, "hlc": format_hlc(op.change.hlc), "actor": op.actor_id}
        if cf.kind == "field":
            c["value"] = op.data["value"]
        out["candidates"].append(c)
    return out


def dump_ask(op, answer):
    return {"question": op.data["question"], "options": op.data.get("options", []),
            "ticket": op.data.get("ticket"), "actor": op.actor_id,
            "hlc": format_hlc(op.change.hlc),
            "answer": None if answer is None else {
                "op": answer.id, "text": answer.data["text"],
                "actor": answer.actor_id, "hlc": format_hlc(answer.change.hlc)}}


def dump_text(state):
    """The dump as canonical JSON text, for byte comparison."""
    return canonical.dumps_unbounded(dump_state(state))
