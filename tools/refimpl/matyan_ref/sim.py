"""A tiny simulator of replicas, used to build fold vectors from real
histories, so that every `seen` vector is consistent with what the writer
actually held.

Each replica has its own clock (global time plus a skew), holds a set of
changes, and writes under the rules of format.md sections 5 and 6:
  hlc  = generate(greatest HLC held, own clock)
  seen = for other replicas, the greatest HLC held of each (`full`), or only
         the replicas that have a held change touching a ticket this change
         touches (`minimal`, the section 6 rule), or minimal plus some extras.
Sync steps exchange whole sets, like git merges whole histories.
"""

from . import canonical
from .change import build_change
from .fold import fold
from .hlc import format_hlc, format_wall

BASE_MS = 1797724800000   # 2026-12-20T00:00:00.000Z


# ------------------------------------------------------------ op helpers

def create(t, **extra):
    return dict(extra, t="create", ticket=t)


def set_(t, field, value, **extra):
    return dict(extra, t="set", ticket=t, field=field, value=value)


def add(t, field, value):
    return {"t": "add", "ticket": t, "field": field, "value": value}


def remove(t, field, value):
    return {"t": "remove", "ticket": t, "field": field, "value": value}


def desc(t, base, text):
    return {"t": "desc", "ticket": t, "base": base, "text": text}


def note(t, kind, body):
    return {"t": "note", "ticket": t, "kind": kind, "body": body}


def claim(t, lease_s, takeover=None):
    op = {"t": "claim", "ticket": t, "lease_s": lease_s}
    if takeover is not None:
        op["takeover"] = takeover
    return op


def release(t, force=None):
    op = {"t": "release", "ticket": t}
    if force is not None:
        op["force"] = force
    return op


def resolve(t, conflict, choice, pick=None):
    op = {"t": "resolve", "ticket": t, "conflict": conflict, "choice": choice}
    if pick is not None:
        op["pick"] = pick
    return op


def ask(question, options=None, ticket=None):
    op = {"t": "ask", "question": question}
    if options is not None:
        op["options"] = options
    if ticket is not None:
        op["ticket"] = ticket
    return op


def answer(ask_op_id, text):
    return {"t": "answer", "ask": ask_op_id, "text": text}


def config(key, value):
    return {"t": "config", "key": key, "value": value}


def agent(machine, name, session=None, model=None):
    a = {"kind": "agent", "machine": machine, "name": name}
    if session is not None:
        a["session"] = session
    if model is not None:
        a["model"] = model
    return a


def human(machine, name):
    return {"kind": "human", "machine": machine, "name": name}


def describe_op(op):
    t = op["t"]
    tk = op.get("ticket", "")
    if t == "set" or t in ("add", "remove"):
        return "%s %s %s=%s" % (t, tk, op["field"], canonical.dumps(op["value"]))
    if t == "desc":
        return "desc %s base=%s text=%s" % (tk, (op["base"] or "null")[:8],
                                            canonical.dumps(op["text"]))
    if t == "note":
        return "note %s %s" % (tk, op["kind"])
    if t == "claim":
        return "claim %s lease_s=%d%s" % (tk, op["lease_s"], " takeover" if op.get("takeover") else "")
    if t == "release":
        return "release %s%s" % (tk, " force" if op.get("force") else "")
    if t == "resolve":
        return "resolve %s %s %s" % (tk, op["conflict"], op["choice"])
    if t == "ask":
        return "ask %s" % canonical.dumps(op["question"])
    if t == "answer":
        return "answer %s" % op["ask"][:8]
    if t == "config":
        return "config %s=%s" % (op["key"], canonical.dumps(op["value"]))
    return "%s %s" % (t, tk)


# ------------------------------------------------------------- simulator

class Sim:
    def __init__(self, start_ms=BASE_MS):
        self.now = start_ms
        self.start = start_ms
        self.replicas = {}
        self.written = []         # every change, in write order
        self.story = []

    def replica(self, rid, skew_ms=0, seen="full"):
        r = Replica(self, rid, skew_ms, seen)
        self.replicas[rid] = r
        return r

    def tick(self, ms=1000):
        self.now += ms

    def at(self, offset_ms):
        """Set global time to start + offset."""
        assert self.start + offset_ms >= self.now, "time only moves forward"
        self.now = self.start + offset_ms

    def sync(self, *replicas):
        """Every listed replica ends up with the union of their sets."""
        union = {}
        for r in replicas:
            union.update(r.held)
        for r in replicas:
            r.held = dict(union)
        self.story.append("%s sync %s" % (self._t(), " <-> ".join(r.id for r in replicas)))

    def pull(self, dst, src):
        """dst gets everything src holds (one-way, like a fetch + merge)."""
        dst.held.update(src.held)
        self.story.append("%s %s pulls from %s" % (self._t(), dst.id, src.id))

    def say(self, text):
        self.story.append("%s %s" % (self._t(), text))

    def _t(self):
        return "[%s]" % format_wall(self.now)

    def vector(self, name, description, replica=None):
        """A fold vector: the changes (in write order) and their story. With
        `replica`, only the changes that replica holds."""
        held = None if replica is None else replica.held
        changes = [c for c in self.written if held is None or c.id in held]
        return {"name": name, "description": description, "story": list(self.story),
                "changes": [{"path": c.path, "id": c.id, "change": c.obj} for c in changes]}


class Replica:
    def __init__(self, sim, rid, skew_ms, seen_mode):
        self.sim = sim
        self.id = rid
        self.skew = skew_ms
        self.seen_mode = seen_mode
        self.held = {}            # change ID -> Change

    def clock(self):
        return self.sim.now + self.skew

    def last(self):
        return max((c.hlc for c in self.held.values()), default=None)

    def seen_for(self, ops, mode=None, extra=()):
        """Section 6. Values are always the greatest HLC held per replica."""
        mode = mode or self.seen_mode
        greatest = {}
        for c in self.held.values():
            if c.replica != self.id and (c.replica not in greatest or c.hlc > greatest[c.replica]):
                greatest[c.replica] = c.hlc
        if mode == "full":
            keep = set(greatest)
        else:
            tickets = {op["ticket"] for op in ops if op["t"] not in ("ask", "answer", "config")}
            keep = {c.replica for c in self.held.values()
                    if c.replica != self.id and any(o.ticket in tickets for o in c.ops)}
            keep |= set(extra) & set(greatest)
        return {r: format_hlc(greatest[r]) for r in sorted(keep)}

    def write(self, actor, ops, extra_keys=None, seen_mode=None, seen_extra=()):
        from .hlc import generate
        h = generate(self.last(), self.clock())
        obj = {"v": 1, "hlc": format_hlc(h), "replica": self.id, "actor": actor,
               "seen": self.seen_for(ops, seen_mode, seen_extra), "ops": ops}
        if extra_keys:
            obj.update(extra_keys)
        c = build_change(obj)
        c.held_at_write = set(self.held)   # ground truth, for the randomized check
        c.seen_mode = (seen_mode or self.seen_mode) + ("+extra" if seen_extra else "")
        self.held[c.id] = c
        self.sim.written.append(c)
        self.sim.story.append("%s %s writes %s as %s (hlc %s): %s" % (
            self.sim._t(), self.id, c.id[:8], c.actor_id, obj["hlc"],
            "; ".join(describe_op(op) for op in ops)))
        return c

    # Local reads, as a client would do them before writing.
    def state(self):
        return fold(list(self.held.values()))

    def ticket(self, t):
        return self.state().tickets.get(t)

    def desc_head(self, t):
        st = self.ticket(t)
        if st is None or st.head is None:
            return None, ""
        return st.head.change.id, st.text

    def conflicts(self, t, kind=None):
        st = self.ticket(t)
        return [] if st is None else [cf for cf in st.conflicts if kind in (None, cf.kind)]
