#!/usr/bin/env python3
"""Generate and verify Matyan's golden test vectors.

  python3 -I tools/refimpl/vectors.py generate   # (re)write docs/spec/testvectors/**
  python3 -I tools/refimpl/vectors.py verify     # check vectors + randomized convergence

`verify` checks, in order:
  1. the vector files on disk are exactly what `generate` would write;
  2. every vector against the reference implementation (each category's
     harness rules are those of docs/spec/testvectors/README.md);
  3. every valid change against docs/spec/schemas (with a small built-in
     JSON Schema validator), and the invalid ones the schemas claim to catch;
  4. a randomized convergence check: random multi-replica histories (fixed
     seed), folded in random orders and partitions, must give one dump; and
     every causality check the fold makes must compare two changes that
     share a ticket and agree with the simulator's ground truth.
Both commands exit 0 on success.
"""

import json
import os
import random
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)      # -I drops the script's directory from sys.path

from matyan_ref import canonical, causality, minischema                     # noqa: E402
from matyan_ref.change import Invalid, classify_path, validate_file           # noqa: E402
from matyan_ref.dump import dump_state, dump_text                             # noqa: E402
from matyan_ref.fold import conflict_id, fold                                 # noqa: E402
from matyan_ref.hlc import HLC, HLCError, format_hlc, generate as hlc_generate, parse_hlc  # noqa: E402
from matyan_ref.index import Index                                            # noqa: E402
from matyan_ref.merge3 import merge3                                          # noqa: E402
from matyan_ref.query import cycle_id, cycles, inbox, next_ready              # noqa: E402
from scenarios import canonical as s_canonical, change_id as s_change_id     # noqa: E402
from scenarios import fold as s_fold, hlc as s_hlc, merge3 as s_merge3         # noqa: E402
from scenarios import query as s_query, validation as s_validation            # noqa: E402
from scenarios import randomized                                              # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
VECTORS = os.path.join(REPO, "docs", "spec", "testvectors")
SCHEMAS = os.path.join(REPO, "docs", "spec", "schemas")
MODULES = (s_canonical, s_hlc, s_change_id, s_validation, s_merge3, s_fold, s_query)

SHUFFLES = 20          # random orders per fold vector (plus given and reverse)
PARTITIONS = 5         # random partitions per fold vector
RANDOM_SEED = 20261220
RANDOM_HISTORIES = 200


# ------------------------------------------------------------- generate

def render(value):
    return json.dumps(value, ensure_ascii=False, indent=1) + "\n"


def generated():
    files = {}
    for m in MODULES:
        for rel, value in m.generate().items():
            assert rel not in files, rel
            files[rel] = render(value)
    return files


def cmd_generate():
    files = generated()
    for rel, text in sorted(files.items()):
        path = os.path.join(VECTORS, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    # Remove stale .json vector files that no scenario produces any more.
    for root, _, names in os.walk(VECTORS):
        for n in names:
            rel = os.path.relpath(os.path.join(root, n), VECTORS).replace(os.sep, "/")
            if n.endswith(".json") and rel not in files:
                os.remove(os.path.join(root, n))
                print("removed stale", rel)
    counts = {}
    for rel in files:
        counts[rel.split("/")[0]] = counts.get(rel.split("/")[0], 0) + 1
    print("wrote %d files: %s" % (len(files), ", ".join("%s %d" % kv for kv in sorted(counts.items()))))
    return 0


# --------------------------------------------------------------- verify

class Report:
    def __init__(self):
        self.counts = {}
        self.failures = []

    def ok(self, category, n=1):
        self.counts[category] = self.counts.get(category, 0) + n

    def fail(self, category, name, detail):
        self.failures.append("%s: %s: %s" % (category, name, detail))


def load(rel):
    with open(os.path.join(VECTORS, rel), encoding="utf-8") as f:
        return json.load(f)


def case_bytes(case, text_key="input", hex_key="input_hex"):
    if text_key in case:
        return case[text_key].encode("utf-8")
    return bytes.fromhex(case[hex_key])


def files_in(category):
    d = os.path.join(VECTORS, category)
    return sorted("%s/%s" % (category, n) for n in os.listdir(d) if n.endswith(".json"))


def verify_current(rep):
    files = generated()
    on_disk = set()
    for root, _, names in os.walk(VECTORS):
        for n in names:
            if n.endswith(".json"):
                on_disk.add(os.path.relpath(os.path.join(root, n), VECTORS).replace(os.sep, "/"))
    for rel, text in files.items():
        path = os.path.join(VECTORS, rel)
        if not os.path.exists(path):
            rep.fail("current", rel, "missing: run generate")
            continue
        with open(path, encoding="utf-8") as f:
            if f.read() != text:
                rep.fail("current", rel, "differs from generate's output: run generate")
                continue
        rep.ok("current")
    for rel in sorted(on_disk - set(files)):
        rep.fail("current", rel, "stale file: no scenario produces it")


def verify_canonical(rep):
    for case in load("canonical/accept.json")["cases"]:
        data = case_bytes(case)
        try:
            out = canonical.dumps(canonical.loads(data))
            assert out == case["canonical"], out
            assert (out.encode() == data) == case["input_is_canonical"]
            rep.ok("canonical")
        except Exception as e:  # noqa: BLE001
            rep.fail("canonical", case["name"], repr(e))
    for case in load("canonical/reject.json")["cases"]:
        try:
            canonical.loads(case_bytes(case))
            rep.fail("canonical", case["name"], "accepted")
        except canonical.CanonicalError as e:
            if e.code == case["error"]:
                rep.ok("canonical")
            else:
                rep.fail("canonical", case["name"], "%s, want %s" % (e.code, case["error"]))


def verify_hlc(rep):
    for c in load("hlc/parse.json")["cases"]:
        h = parse_hlc(c["text"])
        if (h.wall, h.counter) == (c["wall"], c["counter"]) and format_hlc(h) == c["text"]:
            rep.ok("hlc")
        else:
            rep.fail("hlc", c["text"], "parse/format mismatch")
    for c in load("hlc/invalid.json")["cases"]:
        try:
            parse_hlc(c["text"])
            rep.fail("hlc", c["name"], "accepted")
        except HLCError:
            rep.ok("hlc")
    for c in load("hlc/format-invalid.json")["cases"]:
        try:
            format_hlc(HLC(c["wall"], c["counter"]))
            rep.fail("hlc", c["name"], "formatted")
        except HLCError:
            rep.ok("hlc")
    for c in load("hlc/order.json")["cases"]:
        a, b = parse_hlc(c["a"]), parse_hlc(c["b"])
        if ((a > b) - (a < b)) == c["cmp"]:
            rep.ok("hlc")
        else:
            rep.fail("hlc", c["a"] + " vs " + c["b"], "order")
    for c in load("hlc/generate.json")["cases"]:
        last = None if c["last"] is None else parse_hlc(c["last"])
        if format_hlc(hlc_generate(last, c["now_ms"])) == c["hlc"]:
            rep.ok("hlc")
        else:
            rep.fail("hlc", c["name"], "generate")


def verify_change_id(rep, schema):
    for c in load("change-id/change-id.json")["cases"]:
        text = canonical.dumps(c["change"])
        try:
            ch = validate_file(c["path"], text.encode() + b"\n")
            assert text == c["canonical"] and ch.id == c["id"]
            schema_check(schema, c["change"], True)
            rep.ok("change-id")
        except Exception as e:  # noqa: BLE001
            rep.fail("change-id", c["name"], repr(e))
    data = load("change-id/conflict-id.json")
    for c in data["cases"]:
        ok = (canonical.dumps([c["kind"], c["ticket"], c["field"], c["candidates"]]) == c["hashed"]
              and conflict_id(c["kind"], c["ticket"], c["field"], c["candidates"]) == c["id"])
        rep.ok("change-id") if ok else rep.fail("change-id", c["id"], "conflict ID")
    for c in data["cycles"]:
        ok = cycle_id(c["members"]) == c["id"]
        rep.ok("change-id") if ok else rep.fail("change-id", c["id"], "cycle ID")


def schema_check(schema, obj, want_valid):
    errors = schema.validate(obj)
    if want_valid and errors:
        raise AssertionError("schema rejects a valid change: %s" % errors[:3])
    if not want_valid and not errors:
        raise AssertionError("schema accepts it")


def verify_validation(rep, schema):
    for c in load("validation/valid.json")["cases"]:
        data = case_bytes(c, "text", "hex")
        try:
            ch = validate_file(c["path"], data)
            assert ch.id == c["id"]
            schema_check(schema, canonical.loads(data), True)
            rep.ok("validation")
        except Exception as e:  # noqa: BLE001
            rep.fail("validation", c["name"], repr(e))
    for c in load("validation/invalid.json")["cases"]:
        data = case_bytes(c, "text", "hex")
        try:
            validate_file(c["path"], data)
            rep.fail("validation", c["name"], "accepted")
            continue
        except Invalid as e:
            if (e.code != c["reason"] or (c.get("at") is not None and e.at != c["at"])
                    or (c.get("detail") is not None and e.sub != c["detail"])):
                rep.fail("validation", c["name"], "%s/%s at %s, want %s/%s at %s" % (
                    e.code, e.sub, e.at, c["reason"], c.get("detail"), c["at"]))
                continue
        if "json_schema" in c:
            try:
                schema_check(schema, canonical.loads(data), not c["json_schema"])
            except AssertionError as e:
                rep.fail("schemas", c["name"], "json_schema=%s but %s" % (c["json_schema"], e))
                continue
            rep.ok("schemas")
        rep.ok("validation")
    for c in load("validation/ignored.json")["cases"]:
        if classify_path(c["path"]) == "ignored":
            rep.ok("validation")
        else:
            rep.fail("validation", c["name"], "not ignored")


def verify_merge3(rep):
    for c in load("merge3/merge3.json")["cases"]:
        if merge3(c["base"], c["ours"], c["theirs"]) == (c["result"], c["overlap"]):
            rep.ok("merge3")
        else:
            rep.fail("merge3", c["name"], "result differs")
    for c in load("merge3/cost-bound.json")["cases"]:
        base, ours, theirs = (s_merge3.expand(c[k]) for k in ("base", "ours", "theirs"))
        if merge3(base, ours, theirs) == (s_merge3.expand(c["result"]), c["overlap"]):
            rep.ok("merge3")
        else:
            rep.fail("merge3", c["name"], "result differs")


def load_changes(vector):
    out = []
    for item in vector["changes"]:
        ch = validate_file(item["path"], canonical.dumpb(item["change"]) + b"\n")
        assert ch.id == item["id"], item["path"]
        out.append(ch)
    return out


def index_dump(changes, order):
    idx = Index()
    for i in order:
        idx.ingest([changes[i]])
    return dump_text(idx.state())


def check_orders_and_partitions(changes, want, rng, shuffles, partitions):
    """The harness rules of testvectors/README.md for one set of changes."""
    n = len(changes)
    if dump_text(fold(changes)) != want:
        return "batch fold"
    orders = [list(range(n)), list(reversed(range(n)))]
    for _ in range(shuffles):
        o = list(range(n))
        rng.shuffle(o)
        orders.append(o)
    for o in orders:
        if index_dump(changes, o) != want:
            return "incremental fold, order %s" % o
    for _ in range(partitions):
        k = rng.randint(2, 4)
        parts = [[] for _ in range(k)]
        for i in range(n):
            parts[rng.randrange(k)].append(i)
        idxs = []
        for p in parts:
            rng.shuffle(p)
            idx = Index()
            for i in p:
                idx.ingest([changes[i]])
            if dump_text(idx.state()) != dump_text(fold([changes[i] for i in p])):
                return "partition folded alone differs from its batch fold"
            idxs.append(idx)
        union = idxs[0]
        for other in idxs[1:]:
            batch = list(other.changes.values())
            rng.shuffle(batch)
            union.ingest(batch)
        if dump_text(union.state()) != want:
            return "partitions %s unioned" % parts
    return None


def verify_fold(rep, schema, rng):
    for rel in files_in("fold"):
        v = load(rel)
        try:
            changes = load_changes(v)
            for item in v["changes"]:
                schema_check(schema, item["change"], True)
            want = canonical.dumps(v["expect"])
            err = check_orders_and_partitions(changes, want, rng, SHUFFLES, PARTITIONS)
            if err:
                rep.fail("fold", v["name"], err)
            else:
                rep.ok("fold")
        except Exception as e:  # noqa: BLE001
            rep.fail("fold", v["name"], repr(e))


def run_query(state, q):
    if q["q"] == "next":
        return next_ready(state, q["now_ms"], q["actor"])
    if q["q"] == "inbox":
        return inbox(state, q["now_ms"])
    if q["q"] == "cycles":
        return cycles(state)
    raise ValueError(q["q"])


def verify_query(rep, rng):
    for rel in files_in("query"):
        v = load(rel)
        changes = load_changes(v)
        orders = [list(range(len(changes)))]
        for _ in range(5):
            o = list(range(len(changes)))
            rng.shuffle(o)
            orders.append(o)
        bad = None
        for o in orders:
            idx = Index()
            for i in o:
                idx.ingest([changes[i]])
            for q in v["queries"]:
                if run_query(idx.state(), q) != q["expect"]:
                    bad = "%s at now_ms %s" % (q["q"], q.get("now_ms"))
        if bad:
            rep.fail("query", v["name"], bad)
        else:
            rep.ok("query")


def verify_randomized(rep):
    rng = random.Random(RANDOM_SEED)
    stats = {"changes": 0, "ops": 0, "conflicts": {}, "saw_checks": 0, "minimal": 0}
    for n in range(RANDOM_HISTORIES):
        sim = randomized.random_history(random.Random(rng.random()), n)
        changes = list(sim.written)
        stats["changes"] += len(changes)
        stats["ops"] += sum(len(c.ops) for c in changes)
        stats["minimal"] += sum(1 for c in changes if c.seen_mode != "full")
        pairs = []
        causality.SAW_HOOK = lambda b, a: pairs.append((b, a))
        try:
            state = fold(changes)
        except Exception as e:  # noqa: BLE001
            rep.fail("randomized", "history %d" % n, "fold raised %r" % e)
            continue
        finally:
            causality.SAW_HOOK = None
        bad = None
        for b, a in pairs:
            if not (randomized.tickets_of(a) & randomized.tickets_of(b)):
                bad = "saw() compared changes with no ticket in common"
            elif causality.saw(b, a) != (a.id in b.held_at_write):
                bad = "saw(%s, %s) disagrees with the simulator's history" % (b, a)
            if bad:
                break
        stats["saw_checks"] += len(pairs)
        want = dump_text(state)
        try:
            err = bad or check_orders_and_partitions(changes, want, rng, 3, 2)
        except Exception as e:  # noqa: BLE001
            err = "raised %r" % e
        if err is None:
            q = [{"q": "next", "now_ms": sim.now, "actor": "laptop/claude-code#s1"},
                 {"q": "inbox", "now_ms": sim.now}, {"q": "cycles"}]
            idx = Index()
            order = list(range(len(changes)))
            rng.shuffle(order)
            for i in order:
                idx.ingest([changes[i]])
            if [run_query(state, x) for x in q] != [run_query(idx.state(), x) for x in q]:
                err = "queries differ between batch and incremental"
        if err:
            rep.fail("randomized", "history %d" % n, err)
        else:
            rep.ok("randomized")
        for st in state.tickets.values():
            for cf in st.conflicts:
                stats["conflicts"][cf.kind] = stats["conflicts"].get(cf.kind, 0) + 1
    return stats


def cmd_verify():
    t0 = time.time()
    rep = Report()
    schema = minischema.Registry(SCHEMAS)
    rng = random.Random(RANDOM_SEED)
    verify_current(rep)
    verify_canonical(rep)
    verify_hlc(rep)
    verify_change_id(rep, schema.for_file("change.schema.json"))
    verify_validation(rep, schema.for_file("change.schema.json"))
    verify_merge3(rep)
    verify_fold(rep, schema.for_file("change.schema.json"), rng)
    verify_query(rep, rng)
    minischema.self_test(schema, rep)
    stats = verify_randomized(rep)
    for line in rep.failures:
        print("FAIL", line)
    print("vector files current: %d" % rep.counts.get("current", 0))
    for cat in ("canonical", "hlc", "change-id", "validation", "merge3", "fold", "query", "schemas"):
        print("%-11s %4d cases ok" % (cat, rep.counts.get(cat, 0)))
    print("fold vectors: each checked in given, reverse and %d shuffled orders and %d random "
          "partitions" % (SHUFFLES, PARTITIONS))
    print("randomized: %d/%d histories converge (seed %d): %d changes, %d ops, %d with a "
          "non-full seen; %d saw() checks exact; conflicts %s" % (
              rep.counts.get("randomized", 0), RANDOM_HISTORIES, RANDOM_SEED, stats["changes"],
              stats["ops"], stats["minimal"], stats["saw_checks"],
              ", ".join("%s %d" % kv for kv in sorted(stats["conflicts"].items()))))
    print("%s in %.1fs" % ("FAILED (%d)" % len(rep.failures) if rep.failures else "OK",
                           time.time() - t0))
    return 1 if rep.failures else 0


def main(argv):
    if len(argv) != 2 or argv[1] not in ("generate", "verify"):
        print(__doc__)
        return 2
    return cmd_generate() if argv[1] == "generate" else cmd_verify()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
