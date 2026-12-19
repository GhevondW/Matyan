"""Random multi-replica histories for the convergence check of `verify`.

Each history has 2-4 replicas with skewed clocks, a few actors each, a small
pool of tickets (so concurrent edits, ID collisions and conflicts are
common), random ops chosen from each replica's local state, and random syncs.
`seen` is written in full, minimal (section 6) or minimal-plus-extras form,
chosen per change.
"""

from matyan_ref.sim import (BASE_MS, Sim, add, agent, answer, ask, claim, config,
                            create, desc, human, note, release, remove, resolve, set_)

REPLICAS = ["alpha", "bravo", "charlie", "delta"]
STATUSES = ["todo", "in_progress", "blocked", "review", "done", "cancelled", "qa"]
TITLES = ["Fold engine", "Fold engine v2", "Index", "Sync", "Views"]
LABELS = ["core", "m1", "bug", "ux"]
LINES = ["alpha\n", "bravo\n", "charlie\n", "delta\n", "echo\n", "fox\n", "golf\n"]


def tickets_of(change):
    return {op.ticket for op in change.ops if op.ticket is not None}


def random_text_edit(rng, text):
    lines = text.splitlines(True)
    for _ in range(rng.randint(1, 3)):
        r = rng.random()
        pos = rng.randint(0, len(lines))
        if r < 0.45 or not lines:
            lines.insert(pos, rng.choice(LINES))
        elif r < 0.75:
            del lines[min(pos, len(lines) - 1)]
        else:
            lines[min(pos, len(lines) - 1)] = rng.choice(LINES)
    out = "".join(lines)
    if out and rng.random() < 0.1:
        out = out.rstrip("\n")            # sometimes no final newline
    return out


def _set_value(rng, field):
    if field == "status":
        return rng.choice(STATUSES)
    if field == "title":
        return rng.choice(TITLES)
    if field == "priority":
        return rng.randint(0, 4)
    if field == "assignee":
        return rng.choice([None, "laptop/claude-code#s1", "desktop/sam"])
    if field == "type":
        return rng.choice(["task", "bug"])
    if field == "deleted":
        return rng.random() < 0.6
    return rng.choice([None, 1, {"points": 2}, [1, 2]])      # an extra field


def _element(rng, field, tickets):
    if field == "labels":
        return rng.choice(LABELS)
    if field == "deps":
        return rng.choice(tickets)
    if field == "links":
        return "related:" + rng.choice(tickets)
    return rng.choice(["", "ui", "core"])                   # an extra set field


def random_ops(rng, replica, tickets, home):
    """`home` maps each ticket to the replica that normally creates it; other
    replicas create it only rarely (an ID collision) and otherwise may write
    ops on it before they have seen its create."""
    state = replica.state()
    ops, created, described = [], set(), set()
    for _ in range(rng.randint(1, 4)):
        t = rng.choice(tickets)
        st = state.tickets.get(t)
        r = rng.random()
        unknown = st is None or not st.exists
        mine = home[t] == replica.id
        if t not in created and ((unknown and (mine or r < 0.05)) or r < 0.02):
            ops.append(create(t))
            created.add(t)
        elif r < 0.30:
            field = rng.choice(["status", "title", "priority", "assignee", "type", "deleted", "estimate"])
            ops.append(set_(t, field, _set_value(rng, field)))
        elif r < 0.45:
            field = rng.choice(["labels", "deps", "links", "components"])
            ops.append((add if rng.random() < 0.6 else remove)(t, field, _element(rng, field, tickets)))
        elif r < 0.60 and t not in described:
            described.add(t)
            base, text = (None, "") if st is None or st.head is None else (st.head.change.id, st.text)
            if st is not None and st._desc_ops and rng.random() < 0.2:
                old = rng.choice(st._desc_ops)                 # a stale view or agent
                base, text = old.change.id, old.data["text"]
            ops.append(desc(t, base, random_text_edit(rng, text)))
        elif r < 0.68:
            ops.append(note(t, rng.choice(["comment", "handoff", "worklog", "x_kind"]),
                            "n%d" % rng.randint(0, 99)))
        elif r < 0.78:
            ops.append(claim(t, rng.choice([60, 120, 600]), takeover=rng.choice([None, True, False])))
        elif r < 0.84:
            ops.append(release(t, force=rng.choice([None, True])))
        elif r < 0.90 and st is not None and st.conflicts:
            cf = rng.choice(st.conflicts)
            pick = rng.choice([None, rng.choice(cf.candidates).id])
            ops.append(resolve(t, cf.id, rng.choice(["keep", "ours", "theirs", "edit", "dismiss"]), pick))
        elif r < 0.94:
            ops.append(ask("q%d?" % rng.randint(0, 9), ticket=rng.choice([None, t])))
        elif r < 0.97 and state.project.asks:
            ops.append(answer(rng.choice(sorted(state.project.asks)), "a%d" % rng.randint(0, 9)))
        else:
            key = rng.choice(["lease_s", "context", "x.y"])
            val = {"lease_s": [None, 600, 900], "context": [None, "Be brief.\n"],
                   "x.y": [None, 1, {"z": [True]}]}[key]
            ops.append(config(key, rng.choice(val)))
    return ops


def random_history(rng, n):
    sim = Sim(start_ms=BASE_MS + rng.randrange(0, 10 ** 9))
    nrep = rng.randint(2, 4)
    reps = [sim.replica(REPLICAS[i], skew_ms=rng.choice([0, 0, -300000, -2000, 1500, 400000]),
                        seen=rng.choice(["full", "minimal"])) for i in range(nrep)]
    machines = ["laptop", "desktop", "ci", "vm"]
    actors = {r.id: [agent(machines[i], "claude-code", "s%d" % k) for k in range(rng.randint(1, 3))]
              + [human(machines[i], "sam")] for i, r in enumerate(reps)}
    tickets = ["mt-%04d" % i for i in range(1, rng.randint(2, 5) + 1)]
    home = {t: rng.choice(reps).id for t in tickets}
    for _ in range(rng.randint(8, 40)):
        sim.tick(rng.choice([0, 1, 10, 500, 1000, 30000, 61000, 700000]))
        if rng.random() < 0.25:
            if rng.random() < 0.5:
                sim.sync(*rng.sample(reps, rng.randint(2, nrep)))
            else:
                a, b = rng.sample(reps, 2)
                sim.pull(a, b)
            continue
        r = rng.choice(reps)
        mode = rng.choice([None, None, "full", "minimal"])
        extra = tuple(rng.sample([x.id for x in reps], rng.randint(0, nrep))) if rng.random() < 0.2 else ()
        actor = rng.choice(actors[r.id])
        if rng.random() < 0.1:
            actor = dict(actor, via="view")
        r.write(actor, random_ops(rng, r, tickets, home), seen_mode=mode, seen_extra=extra)
    return sim
