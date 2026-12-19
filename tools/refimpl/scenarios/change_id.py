"""Change ID and conflict ID vectors (docs/spec/testvectors/change-id/)."""

from matyan_ref import canonical
from matyan_ref.change import encode_change, validate_file
from matyan_ref.fold import conflict_id
from matyan_ref.query import cycle_id

ACTOR = {"kind": "agent", "machine": "laptop", "model": "claude-opus-5-5",
         "name": "claude-code", "session": "s42"}

CHANGES = [
    ("the example of format.md 4.2",
     {"actor": ACTOR, "hlc": "2026-12-20T00:01:12.004Z/0",
      "ops": [{"t": "set", "ticket": "mt-7f3k9", "field": "status", "value": "in_progress"}],
      "replica": "k3m9x2q7pa", "seen": {"z81rt5c0vb": "2026-12-19T22:10:03.551Z/2"}, "v": 1}),
    ("non-ASCII text and escapes",
     {"actor": {"kind": "human", "machine": "laptop", "name": "sam"},
      "hlc": "2026-12-20T00:01:12.004Z/3",
      "ops": [{"t": "create", "ticket": "mt-7f3k9"},
              {"t": "set", "ticket": "mt-7f3k9", "field": "title", "value": "Մատյան \u65e5\u672c \"quoted\""},
              {"t": "desc", "ticket": "mt-7f3k9", "base": None, "text": "Line one\n\tTabbed\u0001\n"}],
      "replica": "k3m9x2q7pa", "seen": {}, "v": 1}),
    ("unknown keys are part of the hash",
     {"actor": dict(ACTOR, tz="Asia/Yerevan"), "client": {"name": "matyan", "version": "0.1.0"},
      "hlc": "2026-12-20T00:01:12.004Z/0",
      "ops": [{"t": "create", "ticket": "mt-7f3k9", "origin": "import"}],
      "replica": "k3m9x2q7pa", "seen": {}, "v": 1}),
    ("last millisecond of a month",
     {"actor": ACTOR, "hlc": "2026-12-31T23:59:59.999Z/12",
      "ops": [{"t": "note", "ticket": "mt-7f3k9", "kind": "comment", "body": "Happy new year"}],
      "replica": "k3m9x2q7pa", "seen": {}, "v": 1}),
    ("first millisecond of a month",
     {"actor": ACTOR, "hlc": "2027-01-01T00:00:00.000Z/0",
      "ops": [{"t": "note", "ticket": "mt-7f3k9", "kind": "comment", "body": "Happy new year"}],
      "replica": "k3m9x2q7pa", "seen": {"z81rt5c0vb": "2026-12-31T23:59:59.999Z/12"}, "v": 1}),
    ("the epoch, a large counter and a project op",
     {"actor": ACTOR, "hlc": "1970-01-01T00:00:00.000Z/4294967295",
      "ops": [{"t": "config", "key": "lease_s", "value": 900}],
      "replica": "k3m9", "seen": {}, "v": 1}),
]

CONFLICTS = [
    ("field", "mt-7f3k9", "status",
     ["0123456789abcdef0123456789abcdef/0", "fedcba9876543210fedcba9876543210/2"]),
    ("desc", "mt-7f3k9", None,
     ["0123456789abcdef0123456789abcdef/1", "fedcba9876543210fedcba9876543210/0"]),
    ("claim", "mt-7f3k9", None,
     ["0123456789abcdef0123456789abcdef/0", "fedcba9876543210fedcba9876543210/0"]),
    ("delete", "mt-7f3k9", None,
     ["fedcba9876543210fedcba9876543210/0", "0123456789abcdef0123456789abcdef/3",
      "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/0"]),
    ("create", "mt-7f3k9", None,
     ["0123456789abcdef0123456789abcdef/0", "fedcba9876543210fedcba9876543210/0"]),
]

CYCLES = [["mt-0001", "mt-0002"], ["mt-0003", "mt-0005", "mt-0004"], ["mt-0006"]]


def generate():
    changes = []
    for name, obj in CHANGES:
        path, data, cid = encode_change(obj)
        validate_file(path, data)
        changes.append({"name": name, "change": obj, "canonical": canonical.dumps(obj),
                        "id": cid, "path": path})
    conflicts = []
    for kind, ticket, field, cands in CONFLICTS:
        conflicts.append({"kind": kind, "ticket": ticket, "field": field, "candidates": cands,
                          "hashed": canonical.dumps([kind, ticket, field, cands]),
                          "id": conflict_id(kind, ticket, field, cands)})
    cycles = []
    for members in CYCLES:
        cycles.append({"members": members,
                       "hashed": canonical.dumps(["cycle", sorted(members)]),
                       "id": cycle_id(members)})
    return {"change-id/change-id.json": {"cases": changes},
            "change-id/conflict-id.json": {"cases": conflicts, "cycles": cycles}}
