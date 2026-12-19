"""Query vectors (docs/spec/testvectors/query/): next, inbox and cycles,
evaluated on folded state with an explicit now_ms."""

from matyan_ref.fold import fold
from matyan_ref.query import cycle_id, cycles, inbox, next_ready
from matyan_ref.sim import (BASE_MS, Sim, add, answer, ask, claim, config, create,
                            resolve, set_)

from .common import A1, B1, HA, changes_of

A1_ID = "laptop/claude-code#s1"
B1_ID = "desktop/claude-code#s7"


def t(n):
    return "mt-%04d" % n


def run_queries(vector, queries):
    state = fold(changes_of(vector))
    out = []
    for q in queries:
        q = dict(q)
        if q["q"] == "next":
            q["expect"] = next_ready(state, q["now_ms"], q["actor"])
        elif q["q"] == "inbox":
            q["expect"] = inbox(state, q["now_ms"])
        elif q["q"] == "cycles":
            q["expect"] = cycles(state)
        out.append(q)
    vector["queries"] = out
    return vector


def next_order_and_deps():
    s = Sim()
    a = s.replica("alpha")
    ops = []
    for n, prio in ((1, 2), (2, 0), (3, None), (4, 4), (5, 0)):
        ops += [create(t(n)), set_(t(n), "title", "Ticket %d" % n), set_(t(n), "status", "todo")]
        if prio is not None:
            ops.append(set_(t(n), "priority", prio))
    a.write(A1, ops)                                   # one change: created order = array order
    s.tick()
    a.write(A1, [create(t(6)), set_(t(6), "title", "Later P0"), set_(t(6), "priority", 0)])  # no status
    s.tick()
    a.write(A1, [create(t(7)), set_(t(7), "status", "in_progress"),
                 create(t(8)), set_(t(8), "status", "review"),
                 create(t(9)), set_(t(9), "status", "done"),
                 create(t(10)), set_(t(10), "deleted", True),
                 create(t(11)), set_(t(11), "status", "todo"), set_(t(11), "deleted", True)])
    s.tick()
    a.write(A1, [create(t(12)), add(t(12), "deps", t(9)), add(t(12), "deps", t(10)),       # done + deleted
                 create(t(13)), add(t(13), "deps", t(7)),                                 # active dep
                 create(t(14)), add(t(14), "deps", "mt-zzzz"),                            # unknown dep
                 create(t(15)), add(t(15), "deps", t(9)), set_(t(15), "status", "blocked"),
                 create(t(16)), set_(t(16), "status", "cancelled"), add(t(16), "deps", t(9)),
                 create(t(17)), add(t(17), "deps", t(16)),                                # cancelled dep
                 create(t(18)), add(t(18), "deps", t(16)), add(t(18), "deps", t(13))])    # one dep blocks
    now = BASE_MS + 60000
    v = s.vector("next-order-and-deps",
                 "Ready work: category todo (unset status = default_status todo), not "
                 "deleted, every dep an existing ticket that is deleted, done or cancelled "
                 "(an unknown dep blocks). Order: "
                 "priority (unset after 4), then created; tickets created in one change "
                 "keep their array order.")
    return run_queries(v, [{"q": "next", "now_ms": now, "actor": A1_ID}])


def next_claims():
    s = Sim()
    a = s.replica("alpha")
    b = s.replica("bravo")
    a.write(A1, [create(t(1)), create(t(2)), create(t(3)), set_(t(3), "priority", 1)])
    s.sync(a, b)
    s.tick()
    a.write(A1, [claim(t(1), 600)])
    b.write(B1, [claim(t(2), 60)])
    s.sync(a, b)
    claimed_at = s.now
    v = s.vector("next-claims",
                 "A ticket claimed right now by someone else is not ready; the holder still "
                 "sees it; once the lease has expired (now_ms >= expires_ms) everyone sees it.")
    return run_queries(v, [
        {"q": "next", "now_ms": claimed_at + 1000, "actor": A1_ID},
        {"q": "next", "now_ms": claimed_at + 1000, "actor": B1_ID},
        {"q": "next", "now_ms": claimed_at + 1000, "actor": "laptop/sam"},
        {"q": "next", "now_ms": claimed_at + 60000, "actor": "laptop/sam"},
        {"q": "next", "now_ms": claimed_at + 600000, "actor": "laptop/sam"},
    ])


def custom_statuses():
    s = Sim()
    a = s.replica("alpha")
    a.write(HA, [config("statuses", [{"name": "backlog", "category": "todo"},
                                     {"name": "doing", "category": "active"},
                                     {"name": "qa", "category": "review"},
                                     {"name": "shipped", "category": "done"}]),
                 config("default_status", "backlog")])
    s.tick()
    a.write(A1, [create(t(1)),                                         # no status -> backlog
                 create(t(2)), set_(t(2), "status", "made_up"),        # unknown -> todo
                 create(t(3)), set_(t(3), "status", "todo"),           # not in statuses -> todo
                 create(t(4)), set_(t(4), "status", "shipped"),
                 create(t(5)), add(t(5), "deps", t(4)),
                 create(t(6)), set_(t(6), "status", "done"), add(t(6), "deps", t(4)),
                 create(t(7)), add(t(7), "deps", t(6)),                # done is not done here
                 create(t(8)), set_(t(8), "status", "qa"),
                 create(t(9)), set_(t(9), "status", "doing")])
    v = s.vector("custom-statuses",
                 "With custom statuses, categories come from config; an unknown status has "
                 "category todo; a ticket without status has default_status.")
    return run_queries(v, [{"q": "next", "now_ms": BASE_MS + 5000, "actor": A1_ID},
                           {"q": "inbox", "now_ms": BASE_MS + 5000}])


def inbox_contents():
    s = Sim()
    a = s.replica("alpha")
    b = s.replica("bravo")
    a.write(A1, [create(t(n)) for n in range(1, 9)])
    s.sync(a, b)
    s.tick()
    # t1: an unresolved field conflict. t2: a resolved one. t3: a claim conflict.
    # t4: a delete conflict. t5, t6: a dependency cycle. t7: in review. t8: deleted, in review.
    a.write(A1, [set_(t(1), "status", "in_progress"), set_(t(2), "priority", 1),
                 claim(t(3), 600), set_(t(4), "deleted", True),
                 add(t(5), "deps", t(6)), set_(t(7), "status", "review"),
                 set_(t(8), "status", "review"), set_(t(8), "deleted", True)])
    b.write(B1, [set_(t(1), "status", "blocked"), set_(t(2), "priority", 3),
                 claim(t(3), 600), set_(t(4), "title", "Still needed"),
                 add(t(6), "deps", t(5))])
    q1 = a.write(A1, [ask("Ship M1 now?", ["yes", "no"], t(7))])
    q2 = a.write(A1, [ask("Rename the project?")])
    s.sync(a, b)
    s.tick()
    a.write(HA, [set_(t(2), "priority", 2), answer(q2.id + "/0", "no")])
    assert q1
    v = s.vector("inbox",
                 "The inbox: unanswered asks, unresolved conflicts except kind claim "
                 "(cycles included), and tickets in category review that are not deleted.")
    return run_queries(v, [{"q": "inbox", "now_ms": s.now}, {"q": "cycles"}])


def cycle_shapes():
    s = Sim()
    a = s.replica("alpha")
    a.write(A1, [create(t(n)) for n in range(1, 14)] + [
        add(t(1), "deps", t(2)), add(t(2), "deps", t(1)),                        # 2-cycle
        add(t(3), "deps", t(4)), add(t(4), "deps", t(5)), add(t(5), "deps", t(3)),  # 3-cycle
        add(t(6), "deps", t(6)),                                                 # self loop
        add(t(7), "deps", t(1)),                                                 # feeds a cycle
        add(t(8), "deps", t(9)), add(t(9), "deps", t(8)), set_(t(9), "deleted", True),  # broken
        add(t(10), "deps", t(11)), add(t(11), "deps", t(10)),
        add(t(11), "deps", t(12)), add(t(12), "deps", t(11)),                    # one SCC, two cycles
        add(t(13), "deps", "mt-zzzz"),                                           # unknown target
    ])
    s.tick()
    a.write(HA, [resolve(t(1), cycle_id([t(1), t(2)]), "dismiss")])            # no effect (8.7)
    v = s.vector("cycles",
                 "Cycle conflicts: one per strongly connected component of the dependency "
                 "graph of existing, non-deleted tickets with two or more members, or a "
                 "self-dependency. A cycle through a deleted ticket is gone. A resolve op "
                 "naming a cycle conflict has no effect.")
    v = run_queries(v, [{"q": "cycles"}, {"q": "inbox", "now_ms": BASE_MS + 5000}])
    assert cycle_id([t(1), t(2)]) in v["queries"][1]["expect"]["conflicts"]
    return v


def generate():
    out = {}
    for fn in (next_order_and_deps, next_claims, custom_statuses, inbox_contents, cycle_shapes):
        v = fn()
        out["query/%s.json" % v["name"]] = v
    return out
