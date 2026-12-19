"""Shared actors, ticket IDs and helpers for scenarios."""

from matyan_ref.change import validate_file
from matyan_ref import canonical
from matyan_ref.dump import dump_state
from matyan_ref.fold import fold
from matyan_ref.sim import agent, human

T1, T2, T3, T4, T5, T6 = "mt-0001", "mt-0002", "mt-0003", "mt-0004", "mt-0005", "mt-0006"

# Agents on the laptop (replica alpha), the desktop (bravo) and CI (charlie).
A1 = agent("laptop", "claude-code", "s1", "claude-opus-5-5")
A2 = agent("laptop", "claude-code", "s2", "claude-sonnet-5-5")
B1 = agent("desktop", "claude-code", "s7", "claude-opus-5-5")
C1 = agent("ci", "matyan-bot", "run42")
HA = human("laptop", "sam")
HB = human("desktop", "sam")


def changes_of(vector):
    """Validate and load the changes of a vector (as a harness would)."""
    out = []
    for item in vector["changes"]:
        data = canonical.dumpb(item["change"]) + b"\n"
        c = validate_file(item["path"], data)
        assert c.id == item["id"], item["path"]
        out.append(c)
    return out


def finish(vector, check=None):
    """Fold the vector's changes, store the expected dump, run the check."""
    dump = dump_state(fold(changes_of(vector)))
    if check is not None:
        check(dump)
    vector["expect"] = dump
    return vector


def ticket(dump, t):
    return dump["tickets"][t]


def conflicts(dump, t, kind=None):
    return [c for c in dump["tickets"][t]["conflicts"] if kind in (None, c["kind"])]


def value(dump, t, field):
    f = dump["tickets"][t]["fields"].get(field)
    return None if f is None else f["value"]
