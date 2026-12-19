"""Fold vectors (docs/spec/testvectors/fold/). Each scenario is a history
played on the replica simulator; the vector stores the changes and the
expected state dump. Every scenario asserts that it shows what it claims."""

from matyan_ref.sim import (Sim, add, answer, ask, claim, config, create, desc,
                            note, release, remove, resolve, set_)

from .common import (A1, A2, B1, C1, HA, HB, T1, T2, T3, conflicts, finish,
                     ticket, value)

SCENARIOS = []


def scenario(fn):
    SCENARIOS.append(fn)
    return fn


def two(seen="full", bravo_skew=0):
    s = Sim()
    return s, s.replica("alpha", seen=seen), s.replica("bravo", skew_ms=bravo_skew, seen=seen)


def make_ticket(s, r, actor, t=T1, title="Fold engine"):
    c = r.write(actor, [create(t), set_(t, "title", title), set_(t, "status", "todo")])
    s.tick()
    return c


# ------------------------------------------------------------- 8.2 fields

@scenario
def field_concurrent_conflict():
    s, a, b = two(seen="minimal")
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick()
    a.write(A1, [set_(T1, "status", "in_progress")])
    b.write(B1, [set_(T1, "status", "blocked")])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1, "field")
        assert cf["field"] == "status" and cf["resolved_by"] is None
        assert value(d, T1, "status") == "blocked"     # bravo sorts after alpha
    return finish(s.vector("field-concurrent-conflict",
                           "Two replicas set status concurrently to different values: "
                           "one field conflict; the later in total order (bravo, same HLC, "
                           "replica bytes) is kept. Changes use the minimal seen vector."), check)


@scenario
def field_sequential_no_conflict():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [set_(T1, "status", "in_progress")])
    s.sync(a, b)
    s.tick()
    b.write(B1, [set_(T1, "status", "done")])
    s.sync(a, b)

    def check(d):
        assert conflicts(d, T1) == [] and value(d, T1, "status") == "done"
    return finish(s.vector("field-sequential-no-conflict",
                           "Bravo saw alpha's write before overwriting it: no conflict."), check)


@scenario
def field_concurrent_equal_values():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [set_(T1, "status", "done")])
    b.write(B1, [set_(T1, "status", "done")])
    s.sync(a, b)

    def check(d):
        assert conflicts(d, T1) == []
    return finish(s.vector("field-concurrent-equal-values",
                           "Concurrent writes of the same value (equal canonical JSON): no conflict."),
                  check)


@scenario
def field_implicit_resolution():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [set_(T1, "status", "in_progress")])
    b.write(B1, [set_(T1, "status", "blocked")])
    s.sync(a, b)
    s.tick()
    fix = a.write(HA, [set_(T1, "status", "review")])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1)
        assert cf["resolved_by"] == fix.id + "/0"
    return finish(s.vector("field-implicit-resolution",
                           "A later set of the same field whose change saw both candidates "
                           "resolves the conflict implicitly."), check)


@scenario
def field_explicit_resolve():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [set_(T1, "status", "in_progress")])
    b.write(B1, [set_(T1, "status", "blocked")])
    s.sync(a, b)
    s.tick()
    [cf] = a.conflicts(T1)
    ours = [c for c in cf.candidates if c.change.replica == "alpha"][0]
    fix = a.write(HA, [set_(T1, "status", "in_progress"), resolve(T1, cf.id, "ours", pick=ours.id)])
    s.sync(a, b)

    def check(d):
        [c] = conflicts(d, T1)
        assert c["resolved_by"] == fix.id + "/1"     # the explicit resolve wins over the set
        assert value(d, T1, "status") == "in_progress"
    return finish(s.vector("field-explicit-resolve",
                           "The human takes 'ours' (pick names alpha's candidate): one change "
                           "with the set and a resolve op. "
                           "resolved_by is the resolve op (explicit beats implicit, even though "
                           "the set comes first in the array)."), check)


@scenario
def field_resolve_keep_without_edit():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [set_(T1, "title", "Fold engine v2")])
    b.write(B1, [set_(T1, "title", "Fold engine, take two")])
    s.sync(a, b)
    s.tick()
    [cf] = b.conflicts(T1)
    fix = b.write(HB, [resolve(T1, cf.id, "keep")])
    s.sync(a, b)

    def check(d):
        [c] = conflicts(d, T1)
        assert c["resolved_by"] == fix.id + "/0" and value(d, T1, "title") == "Fold engine, take two"
    return finish(s.vector("field-resolve-keep",
                           "'keep' the merged result: a change with only a resolve op."), check)


@scenario
def field_three_way_concurrent():
    s = Sim()
    a, b, c = s.replica("alpha"), s.replica("bravo"), s.replica("charlie")
    make_ticket(s, a, A1)
    s.sync(a, b, c)
    a.write(A1, [set_(T1, "priority", 1)])
    b.write(B1, [set_(T1, "priority", 2)])
    c.write(C1, [set_(T1, "priority", 3)])
    s.sync(a, b, c)
    s.tick()
    fix = c.write(C1, [set_(T1, "priority", 0)])
    s.sync(a, b, c)

    def check(d):
        cfs = conflicts(d, T1)
        assert len(cfs) == 2 and all(x["resolved_by"] == fix.id + "/0" for x in cfs)
    return finish(s.vector("field-three-way-concurrent",
                           "Three concurrent writes give two pairwise conflicts (each new write "
                           "against the current winner). One informed write resolves both."), check)


@scenario
def field_late_concurrent_write():
    s = Sim()
    a = s.replica("alpha")
    b = s.replica("bravo")
    c = s.replica("charlie", skew_ms=-400)     # a slow clock
    make_ticket(s, a, A1)
    s.sync(a, b, c)
    s.tick(1000)
    a.write(A1, [set_(T1, "type", "bug")])
    s.tick(500)
    b.write(B1, [set_(T1, "type", "task")])
    c.write(C1, [set_(T1, "type", "chore")])  # sorts between alpha's and bravo's writes
    s.sync(a, b)
    s.say("alpha and bravo now see one conflict, between bug and task")
    s.tick()
    s.sync(a, b, c)

    def check(d):
        cfs = conflicts(d, T1)
        assert len(cfs) == 2
        vals = sorted(sorted(x["value"] for x in cf["candidates"]) for cf in cfs)
        assert vals == [["bug", "chore"], ["chore", "task"]], vals
    return finish(s.vector("field-late-concurrent-write",
                           "Charlie's concurrent write arrives late and sorts between the two "
                           "earlier ones. The fold, over the whole set, records the conflicts "
                           "bug/chore and chore/task; the conflict bug/task that alpha and bravo "
                           "saw before the last sync no longer exists."), check)


@scenario
def same_replica_agents_no_conflict():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [set_(T1, "assignee", "laptop/claude-code#s1")])
    a.write(A2, [set_(T1, "assignee", "laptop/claude-code#s2")])
    a.write(A1, [set_(T1, "assignee", None)])

    def check(d):
        assert conflicts(d, T1) == [] and value(d, T1, "assignee") is None
    return finish(s.vector("same-replica-agents-no-conflict",
                           "Two agents on one replica write the same field: changes of one "
                           "replica are never concurrent, so last writer wins without a "
                           "conflict. assignee may be set back to null."), check)


# ------------------------------------------------------------ 8.3 sets

@scenario
def set_concurrent_add_remove():
    s, a, b = two(seen="minimal")
    a.write(A1, [create(T1), add(T1, "labels", "core"), add(T1, "labels", "m1")])
    s.sync(a, b)
    s.tick()
    b.write(B1, [remove(T1, "labels", "core"), remove(T1, "labels", "m1")])
    a.write(A1, [add(T1, "labels", "core")])
    s.sync(a, b)

    def check(d):
        assert ticket(d, T1)["sets"] == {"labels": ["core"]}
    return finish(s.vector("set-concurrent-add-remove",
                           "Add wins: bravo removes core and m1; alpha concurrently re-adds "
                           "core. Bravo's remove didn't observe alpha's new add, so core "
                           "stays; m1 is gone."), check)


@scenario
def set_remove_after_observed_add():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [create(T2), add(T2, "deps", T1), add(T2, "links", "discovered_from:" + T1)])
    s.sync(a, b)
    s.tick()
    b.write(B1, [remove(T2, "deps", T1)])
    s.sync(a, b)

    def check(d):
        assert ticket(d, T2)["sets"] == {"links": ["discovered_from:" + T1]}
    return finish(s.vector("set-remove-after-observed-add",
                           "A remove that observed the add removes the element."), check)


@scenario
def set_add_remove_same_change():
    s, a, b = two()
    a.write(A1, [create(T1),
                 add(T1, "labels", "x"), remove(T1, "labels", "x"),
                 remove(T1, "labels", "y"), add(T1, "labels", "y")])

    def check(d):
        assert ticket(d, T1)["sets"] == {"labels": ["y"]}
    return finish(s.vector("set-add-remove-same-change",
                           "Within one change, later ops observe earlier ones: add x then "
                           "remove x leaves no x; remove y then add y leaves y."), check)


# ------------------------------------------------------- 8.5 description

TEXT = "Goal: fold changes.\nSteps:\n- sort\n- apply\nDone when tests pass.\n"


@scenario
def desc_fast_forward():
    s, a, b = two()
    c1 = a.write(A1, [create(T1), desc(T1, None, TEXT)])
    s.sync(a, b)
    s.tick()
    head, text = b.desc_head(T1)
    c2 = b.write(dict(HB, via="view"), [desc(T1, head, text.replace("- apply\n", "- apply in order\n"))])
    s.sync(a, b)

    def check(d):
        t = ticket(d, T1)
        assert t["desc"]["head"] == c2.id and "apply in order" in t["desc"]["text"]
        assert conflicts(d, T1) == [] and head == c1.id
    return finish(s.vector("desc-fast-forward",
                           "A desc whose base is the head: the new text replaces the old. The "
                           "edit came from a hand-edited view (actor via = view, ignored by the "
                           "fold)."), check)


@scenario
def desc_clean_merge():
    s, a, b = two()
    a.write(A1, [create(T1), desc(T1, None, TEXT)])
    s.sync(a, b)
    s.tick()
    head, text = a.desc_head(T1)
    a.write(A1, [desc(T1, head, text.replace("Goal: fold changes.", "Goal: fold all changes."))])
    b.write(B1, [desc(T1, head, text + "Owner: core team.\n")])
    s.sync(a, b)

    def check(d):
        t = ticket(d, T1)["desc"]["text"]
        assert t == TEXT.replace("Goal: fold changes.", "Goal: fold all changes.") + "Owner: core team.\n"
        assert conflicts(d, T1) == [] and ticket(d, T1)["notes"] == []
    return finish(s.vector("desc-clean-merge",
                           "Concurrent edits of different lines merge cleanly (3-way merge "
                           "against the common base)."), check)


@scenario
def desc_overlap_revision_note():
    s, a, b = two()
    a.write(A1, [create(T1), desc(T1, None, TEXT)])
    s.sync(a, b)
    s.tick()
    head, text = a.desc_head(T1)
    a.write(A1, [desc(T1, head, text.replace("- sort\n", "- sort by HLC\n") + "Notes: none.\n")])
    s.tick(10)
    loser_text = a.desc_head(T1)[1]
    b.write(B1, [desc(T1, head, text.replace("- sort\n", "- sort in total order\n"))])
    s.sync(a, b)

    def check(d):
        t = ticket(d, T1)
        [cf] = conflicts(d, T1, "desc")
        assert "sort in total order" in t["desc"]["text"] and "Notes: none." in t["desc"]["text"]
        [n] = t["notes"]
        assert n["kind"] == "revision" and n["body"] == loser_text and n["actor"] == A1_ID
    return finish(s.vector("desc-overlap-revision-note",
                           "Both edit the same line: overlap. The later edit (bravo) wins that "
                           "hunk, alpha's non-overlapping addition is kept, a desc conflict is "
                           "recorded and alpha's full text is kept as a revision note "
                           "(id rev:<bravo's change ID>, actor of the change that produced the "
                           "head, HLC of bravo's change)."), check)


A1_ID = "laptop/claude-code#s1"


@scenario
def desc_merged_head_then_edit():
    s, a, b = two(seen="minimal")
    a.write(A1, [create(T1), desc(T1, None, TEXT)])
    s.sync(a, b)
    s.tick()
    base, text = b.desc_head(T1)
    b.write(B1, [desc(T1, base, "Context: see ADR 0007.\n" + text)])         # B
    s.tick()
    d = a.write(A1, [desc(T1, base, text.replace("- apply\n", "- apply ops\n"))])   # D
    s.tick()
    head, text2 = a.desc_head(T1)
    assert head == d.id
    a.write(A1, [desc(T1, head, text2 + "Owner: core team.\n")])               # E, before syncing
    s.sync(a, b)

    def check(dmp):
        t = ticket(dmp, T1)["desc"]["text"]
        assert t.startswith("Context: see ADR 0007.\n"), t
        assert "- apply ops\n" in t and t.endswith("Owner: core team.\n")
        assert conflicts(dmp, T1) == []
    return finish(s.vector("desc-merged-head-then-edit",
                           "Alpha edits twice (D, then E based on D) before syncing; bravo's "
                           "concurrent edit B sorts before D. In the full set, D is applied as "
                           "a merge, so the text at head D includes B's line. E's base text is "
                           "the text E's writer had at D (without B), so B's line survives. "
                           "Under a literal reading of 8.5 (fast-forward because base == head, "
                           "versions[D] = merged result) B's line would be silently lost."),
                  check)


@scenario
def desc_same_replica_stale_base():
    s, a, b = two()
    a.write(A1, [create(T1), desc(T1, None, TEXT)])
    s.tick()
    h0, t0 = a.desc_head(T1)
    # Agent 2 and agent 1 both read the description at h0.
    a.write(A2, [desc(T1, h0, "Context: see ADR 0007.\n" + t0)])
    s.tick()
    d1 = a.write(A1, [desc(T1, h0, t0.replace("Done when tests pass.\n", "Done when vectors pass.\n"))])
    s.tick()
    h1, t1 = a.desc_head(T1)
    assert h1 == d1.id and t1.startswith("Context")
    # Agent 2 then edits the line it added, starting from the merged text at d1.
    a.write(A2, [desc(T1, h1, t1.replace("see ADR 0007", "see ADR 0007 and format.md"))])
    s.sync(a, b)

    def check(dmp):
        t = ticket(dmp, T1)["desc"]["text"]
        assert t.startswith("Context: see ADR 0007 and format.md.\n") and "vectors pass" in t
        assert conflicts(dmp, T1) == []
    return finish(s.vector("desc-same-replica-stale-base",
                           "Two agents on one replica edit from the same base (merged cleanly). "
                           "Then one edits the merged text with base = the last head. The "
                           "version text of that head is the merged text its writer had, so "
                           "this is a clean fast-forward, not a spurious overlap."), check)


@scenario
def desc_concurrent_initial():
    s, a, b = two()
    a.write(A1, [create(T1)])
    s.sync(a, b)
    s.tick()
    a.write(A1, [desc(T1, None, "Alpha's description.\n")])
    b.write(B1, [desc(T1, None, "Bravo's description.\n")])
    s.sync(a, b)

    def check(d):
        assert ticket(d, T1)["desc"]["text"] == "Bravo's description.\n"
        assert len(conflicts(d, T1, "desc")) == 1
    return finish(s.vector("desc-concurrent-initial",
                           "Two first descriptions (base null) written concurrently: the base "
                           "text is empty, both inserted different text, so it is an overlap."),
                  check)


@scenario
def desc_unknown_base():
    s, a, b = two()
    c0 = a.write(A1, [create(T1), desc(T1, None, "One.\nTwo.\n")])
    s.tick()
    a.write(A1, [create(T2)])
    s.tick()
    other = a.write(A1, [desc(T2, None, "Other ticket.\n")])
    s.tick()
    # A client bug: the base names a change that has no desc op for T1.
    a.write(A1, [desc(T1, other.id, "One.\nTwo, edited.\n")])

    def check(d):
        assert len(conflicts(d, T1, "desc")) == 1
        assert ticket(d, T1)["desc"]["text"] == "One.\nTwo, edited.\n" and c0
    return finish(s.vector("desc-unknown-base",
                           "A base that names no desc version of this ticket counts as an "
                           "empty base text: whole-text overlap, the later text wins, the "
                           "old text is kept as a revision note."), check)


@scenario
def desc_conflict_implicit_resolution():
    s, a, b = two()
    a.write(A1, [create(T1), desc(T1, None, "Line one.\n")])
    s.sync(a, b)
    s.tick()
    h, _ = a.desc_head(T1)
    a.write(A1, [desc(T1, h, "Line 1.\n")])
    b.write(B1, [desc(T1, h, "First line.\n")])
    s.sync(a, b)
    s.tick()
    h2, t2 = a.desc_head(T1)
    fix = a.write(HA, [desc(T1, h2, "Line one, the first.\n")])

    def check(d):
        [cf] = conflicts(d, T1)
        assert cf["resolved_by"] == fix.id + "/0"
    return finish(s.vector("desc-conflict-implicit-resolution",
                           "An informed desc (its change saw both candidates) resolves a desc "
                           "conflict."), check)


# ------------------------------------------------------------ 8.6 claims

@scenario
def claim_basic_and_release():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [claim(T1, 600)])
    s.sync(a, b)
    s.tick()
    b.write(B1, [release(T1)])                 # not the holder: ignored
    s.sync(a, b)

    def check(d):
        h = ticket(d, T1)["claim"]["holder"]
        assert h["actor"] == A1_ID and h["expires_ms"] == h_wall(h["since"]) + 600000
    v = finish(s.vector("claim-basic",
                        "A claim with no holder makes the actor the holder; a release by "
                        "someone else (without force) is ignored."), check)
    return v


def h_wall(hlc_text):
    from matyan_ref.hlc import parse_hlc
    return parse_hlc(hlc_text).wall


@scenario
def claim_release_by_holder():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [claim(T1, 600)])
    s.tick()
    a.write(A1, [release(T1)])

    def check(d):
        assert ticket(d, T1)["claim"]["holder"] is None
    return finish(s.vector("claim-release-by-holder", "The holder releases its claim."), check)


@scenario
def claim_renewal():
    s, a, b = two()
    make_ticket(s, a, A1)
    first = a.write(A1, [claim(T1, 600)])
    s.tick(300000)
    renew = a.write(A1, [claim(T1, 1800)])

    def check(d):
        h = ticket(d, T1)["claim"]["holder"]
        assert h["op"] == first.id + "/0" and h["last_change"] == renew.id
        assert h["since"] == first.obj["hlc"] and h["expires_ms"] == renew.hlc.wall + 1800000
    return finish(s.vector("claim-renewal",
                           "The holder claims again: a renewal. expires_ms and last_change "
                           "move; since and the claim op stay."), check)


@scenario
def claim_expiry():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [claim(T1, 60)])
    s.tick(61000)
    b.write(B1, [claim(T1, 600)])              # never saw alpha's claim; the lease had expired
    s.sync(a, b)

    def check(d):
        c = ticket(d, T1)["claim"]
        assert c["holder"]["actor"] == "desktop/claude-code#s7" and c["lost"] == []
        assert conflicts(d, T1) == []
    return finish(s.vector("claim-expiry",
                           "A claim at or after the holder's expires_ms (in HLC wall time) "
                           "takes the ticket, even uninformed, with no conflict."), check)


@scenario
def claim_double_conflict():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [claim(T1, 600)])
    b.write(B1, [claim(T1, 600)])
    s.sync(a, b)

    def check(d):
        c = ticket(d, T1)["claim"]
        assert c["holder"]["actor"] == A1_ID and len(c["lost"]) == 1
        [cf] = conflicts(d, T1, "claim")
        assert cf["resolved_by"] is None
    return finish(s.vector("claim-double-conflict",
                           "Two concurrent claims: the first in total order holds; the other "
                           "is lost and, since it didn't see the holder's claim, a claim "
                           "conflict is recorded."), check)


@scenario
def claim_informed_failed():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [claim(T1, 600)])
    s.sync(a, b)
    s.tick()
    b.write(B1, [claim(T1, 600)])
    s.sync(a, b)

    def check(d):
        assert len(ticket(d, T1)["claim"]["lost"]) == 1 and conflicts(d, T1) == []
    return finish(s.vector("claim-informed-failed",
                           "A claim that saw the live holder and still claims (no takeover) "
                           "loses without a conflict: a client error."), check)


@scenario
def claim_takeover():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [claim(T1, 600)])
    s.sync(a, b)
    s.tick()
    b.write(B1, [claim(T1, 600, takeover=True)])
    s.sync(a, b)

    def check(d):
        assert ticket(d, T1)["claim"]["holder"]["actor"] == "desktop/claude-code#s7"
    return finish(s.vector("claim-takeover",
                           "An informed takeover (its change saw the holder's last claim) "
                           "makes the new actor the holder."), check)


@scenario
def claim_takeover_uninformed():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [claim(T1, 600)])
    s.tick(5000)
    a.write(A1, [claim(T1, 600)])              # renewal: last_change moves
    s.sync(a, b)
    s.tick()
    a.write(A1, [claim(T1, 900)])              # another renewal bravo will not see
    b.write(B1, [claim(T1, 600, takeover=True)])
    s.sync(a, b)

    def check(d):
        c = ticket(d, T1)["claim"]
        assert c["holder"]["actor"] == A1_ID and len(c["lost"]) == 1
        assert len(conflicts(d, T1, "claim")) == 1
    return finish(s.vector("claim-takeover-uninformed",
                           "A takeover whose change saw the original claim but not the "
                           "holder's latest renewal (last_change) loses, with a claim "
                           "conflict."), check)


@scenario
def claim_conflict_implicit_resolution():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    a.write(A1, [claim(T1, 600)])
    b.write(B1, [claim(T1, 600)])
    s.sync(a, b)
    s.tick()
    ack = b.write(B1, [note(T1, "worklog", "Lost the claim; moving to another ticket.")])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1)
        assert cf["resolved_by"] == ack.id + "/0"
    return finish(s.vector("claim-conflict-implicit-resolution",
                           "Any op on the ticket by the losing actor whose change saw both "
                           "claims resolves the claim conflict."), check)


@scenario
def release_force():
    s = Sim()
    a, b, c = s.replica("alpha"), s.replica("bravo"), s.replica("charlie")
    make_ticket(s, a, A1)
    s.sync(a, b, c)
    a.write(A1, [claim(T1, 600)])
    s.sync(a, b)
    s.tick()
    c.write(C1, [release(T1, force=True)])     # charlie never saw the claim: ignored
    s.tick()
    b.write(HB, [release(T1, force=True)])     # bravo saw it: the ticket is free
    s.sync(a, b, c)

    def check(d):
        assert ticket(d, T1)["claim"]["holder"] is None
    return finish(s.vector("release-force",
                           "A forced release that saw the holder's last claim frees the "
                           "ticket; an uninformed forced release is ignored."), check)


# ------------------------------------------------------------ 8.7 delete

@scenario
def delete_vs_concurrent_edit():
    s, a, b = two(seen="minimal")
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick()
    dl = a.write(HA, [set_(T1, "deleted", True)])
    ed = b.write(B1, [note(T1, "comment", "Found a bug here."), set_(T1, "title", "Fold engine (bug)")])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1, "delete")
        assert [c["op"] for c in cf["candidates"]] == [dl.id + "/0", ed.id + "/0"]
        assert value(d, T1, "deleted") is True and cf["resolved_by"] is None
    return finish(s.vector("delete-vs-concurrent-edit",
                           "A delete and a concurrent edit: a delete conflict. Candidates: the "
                           "delete and the concurrent change (listed once, by its first op on "
                           "the ticket), in total order. The edit is applied too; the ticket "
                           "stays deleted."),
                  check)


@scenario
def delete_after_concurrent_edit():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick()
    ed = b.write(B1, [add(T1, "labels", "urgent"), note(T1, "comment", "Working on it.")])
    s.tick()
    dl = a.write(HA, [set_(T1, "deleted", True)])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1, "delete")
        assert [c["op"] for c in cf["candidates"]] == [ed.id + "/0", dl.id + "/0"]
        assert cf["result"] == dl.id + "/0"
    return finish(s.vector("delete-after-concurrent-edit",
                           "The concurrent edit sorts before the delete: candidates are in total "
                           "order, so the edit comes first; the result is still the delete."),
                  check)


@scenario
def delete_restore_resolves():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick()
    a.write(HA, [set_(T1, "deleted", True)])
    b.write(B1, [set_(T1, "status", "in_progress")])
    s.sync(a, b)
    s.tick()
    fix = a.write(HA, [set_(T1, "deleted", False)])
    s.sync(a, b)

    def check(d):
        [cf] = conflicts(d, T1)
        assert cf["kind"] == "delete" and cf["resolved_by"] == fix.id + "/0"
        assert value(d, T1, "deleted") is False
    return finish(s.vector("delete-restore-resolves",
                           "Restoring the ticket (set deleted = false, informed) resolves the "
                           "delete conflict implicitly."), check)


@scenario
def delete_explicit_keep():
    s, a, b = two()
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick()
    a.write(HA, [set_(T1, "deleted", True)])
    b.write(B1, [add(T1, "labels", "urgent")])
    s.sync(a, b)
    s.tick()
    [cf] = b.conflicts(T1)
    fix = b.write(HB, [resolve(T1, cf.id, "keep")])
    s.sync(a, b)

    def check(d):
        [c] = conflicts(d, T1)
        assert c["resolved_by"] == fix.id + "/0" and value(d, T1, "deleted") is True
    return finish(s.vector("delete-explicit-keep",
                           "The human keeps the deletion with an explicit resolve."), check)


@scenario
def explicit_resolve_desc_and_claim():
    s, a, b = two()
    a.write(A1, [create(T1), desc(T1, None, "One line.\n"), create(T2)])
    s.sync(a, b)
    s.tick()
    h, _ = a.desc_head(T1)
    a.write(A1, [desc(T1, h, "Alpha's line.\n"), claim(T2, 600)])
    b.write(B1, [desc(T1, h, "Bravo's line.\n"), claim(T2, 600)])
    s.sync(a, b)
    s.tick()
    [dc] = a.conflicts(T1, "desc")
    [cc] = a.conflicts(T2, "claim")
    fix = a.write(HA, [resolve(T1, dc.id, "keep"), resolve(T2, cc.id, "dismiss")])

    def check(d):
        [x] = conflicts(d, T1)
        [y] = conflicts(d, T2)
        assert x["resolved_by"] == fix.id + "/0" and y["resolved_by"] == fix.id + "/1"
    return finish(s.vector("explicit-resolve-desc-and-claim",
                           "Explicit resolution of a desc conflict and of a claim conflict, "
                           "two tickets in one change."), check)


# ------------------------------------------------------------ 8.7 create

@scenario
def create_collision():
    s, a, b = two()
    a.write(A1, [create(T1), set_(T1, "title", "Alpha's ticket")])
    b.write(B1, [create(T1), set_(T1, "title", "Bravo's ticket")])
    s.sync(a, b)
    s.tick()
    fix = a.write(HA, [set_(T1, "title", "Merged ticket")])
    s.sync(a, b)

    def check(d):
        [cr] = conflicts(d, T1, "create")
        [fc] = conflicts(d, T1, "field")
        assert cr["resolved_by"] is None, "create has no implicit resolution"
        assert fc["resolved_by"] == fix.id + "/0"
        assert ticket(d, T1)["created"]["actor"] == A1_ID
    return finish(s.vector("create-collision",
                           "Two replicas create the same ticket ID concurrently: a create "
                           "conflict (never resolved implicitly) and, here, a title field "
                           "conflict that the informed title write resolves."), check)


@scenario
def create_collision_explicit():
    s, a, b = two()
    a.write(A1, [create(T1)])
    b.write(B1, [create(T1)])
    s.sync(a, b)
    s.tick()
    [cf] = a.conflicts(T1, "create")
    fix = a.write(HA, [resolve(T1, cf.id, "dismiss")])

    def check(d):
        [c] = conflicts(d, T1)
        assert c["resolved_by"] == fix.id + "/0"
    return finish(s.vector("create-collision-explicit",
                           "A create conflict is resolved only explicitly."), check)


@scenario
def ops_before_create():
    s = Sim()
    a = s.replica("alpha")
    b = s.replica("bravo", skew_ms=-60000)    # a minute behind
    s.tick(10000)
    b.write(B1, [set_(T2, "status", "blocked"), add(T2, "labels", "early")])
    s.tick(1000)
    a.write(A1, [create(T2), set_(T2, "title", "Created later")])
    s.sync(a, b)

    def check(d):
        t = ticket(d, T2)
        assert value(d, T2, "status") == "blocked" and t["sets"] == {"labels": ["early"]}
        assert t["created"]["actor"] == A1_ID
    return finish(s.vector("ops-before-create",
                           "Ops that sort before the ticket's create still apply (8.1)."), check)


@scenario
def ticket_without_create():
    s, a, b = two()
    make_ticket(s, a, A1)
    a.write(A1, [set_(T3, "title", "Never created"), note(T3, "comment", "Orphan")])

    def check(d):
        assert T3 not in d["tickets"] and T1 in d["tickets"]
    return finish(s.vector("ticket-without-create",
                           "A ticket with ops but no create doesn't exist and isn't in the "
                           "dump."), check)


@scenario
def resolve_other_ticket_ignored():
    s, a, b = two()
    make_ticket(s, a, A1)
    make_ticket(s, a, A1, T2, "Other")
    s.sync(a, b)
    a.write(A1, [set_(T1, "status", "in_progress")])
    b.write(B1, [set_(T1, "status", "blocked")])
    s.sync(a, b)
    s.tick()
    [cf] = a.conflicts(T1)
    a.write(HA, [resolve(T2, cf.id, "keep")])

    def check(d):
        [c] = conflicts(d, T1)
        assert c["resolved_by"] is None
    return finish(s.vector("resolve-other-ticket-ignored",
                           "A resolve op only resolves conflicts of the ticket it names: "
                           "tickets fold independently."), check)


# ---------------------------------------------------------------- notes

@scenario
def notes_in_total_order():
    s, a, b = two(bravo_skew=-2000)
    make_ticket(s, a, A1)
    s.sync(a, b)
    s.tick(5000)
    a.write(A1, [note(T1, "worklog", "Wrote the sorter."), note(T1, "comment", "Second op.")])
    b.write(B1, [note(T1, "handoff", "Stopped at merge3; next: claims.")])
    s.sync(a, b)

    def check(d):
        kinds = [n["kind"] for n in ticket(d, T1)["notes"]]
        assert kinds == ["handoff", "worklog", "comment"], kinds
    return finish(s.vector("notes-in-total-order",
                           "Notes append in total order (bravo's clock is behind, so its note "
                           "sorts first), and in array order within a change."), check)


# ---------------------------------------------------- 8.8 project state

@scenario
def config_lww():
    s, a, b = two()
    a.write(HA, [config("statuses", [{"name": "todo", "category": "todo"},
                                     {"name": "doing", "category": "active"},
                                     {"name": "done", "category": "done"}]),
                 config("lease_s", 900)])
    s.sync(a, b)
    s.tick()
    a.write(HA, [config("context", "Use small commits.\n")])
    b.write(HB, [config("context", "Write tests first.\n"), config("lease_s", None),
                 config("agents.review_style", {"strict": True})])
    s.sync(a, b)

    def check(d):
        cfg = d["config"]
        assert cfg["context"]["value"] == "Write tests first.\n"
        assert cfg["lease_s"]["value"] is None and cfg["agents.review_style"]["value"] == {"strict": True}
    return finish(s.vector("config-lww",
                           "Config keys are last-writer-wins, with no conflict record. null "
                           "means back to the default; unknown keys are kept."), check)


@scenario
def ask_answer():
    s, a, b = two()
    make_ticket(s, a, A1)
    q1 = a.write(A1, [ask("Use SQLite FTS5 for search?", ["yes", "no"], T1)])
    q2 = a.write(A1, [ask("Which license?")])
    s.sync(a, b)
    s.tick()
    b.write(HB, [answer(q1.id + "/0", "yes")])
    s.tick()
    b.write(HB, [answer(q1.id + "/0", "yes, with a tokenizer for code")])
    b.write(HB, [answer(q1.id + "/1", "orphan: that change has no op 1")])
    s.sync(a, b)

    def check(d):
        asks = d["asks"]
        assert asks[q1.id + "/0"]["answer"]["text"] == "yes, with a tokenizer for code"
        assert asks[q2.id + "/0"]["answer"] is None and asks[q2.id + "/0"]["options"] == []
        assert len(asks) == 2
    return finish(s.vector("ask-answer",
                           "Asks are keyed by op ID; the last answer in total order is the "
                           "answer; an answer naming no ask in the set is ignored."), check)


# ------------------------------------------ unknown keys, extra fields

@scenario
def unknown_keys_and_extra_fields():
    s, a, b = two()
    a.write(dict(A1, tz="Europe/Yerevan"), [
        create(T1, origin="import"),
        set_(T1, "estimate", {"points": 3, "unit": "days"}),
        add(T1, "components", "fold"),
        note(T1, "review_summary", "Looks good."),
    ], extra_keys={"client": {"name": "matyan", "version": "0.1.0"}})
    s.sync(a, b)
    s.tick()
    a.write(A1, [set_(T1, "estimate", None)])
    b.write(B1, [set_(T1, "estimate", [1, 2, 3]), add(T1, "components", "")])
    s.sync(a, b)

    def check(d):
        t = ticket(d, T1)
        assert t["sets"] == {"components": ["", "fold"]}
        [cf] = conflicts(d, T1, "field")
        assert cf["field"] == "estimate"
    return finish(s.vector("unknown-keys-and-extra-fields",
                           "Unknown keys in the change, the actor and an op are kept in the "
                           "bytes (and the hash) and ignored by the fold. Extra set fields "
                           "fold as LWW with any JSON value (null included), extra set fields "
                           "as add-wins sets of strings (the empty string too), unknown note "
                           "kinds as notes."), check)


# ------------------------------------------------------- minimal seen

@scenario
def minimal_seen_other_tickets():
    s = Sim()
    a = s.replica("alpha", seen="minimal")
    b = s.replica("bravo", seen="minimal")
    c = s.replica("charlie", seen="minimal")
    make_ticket(s, a, A1)
    c.write(C1, [create(T2), set_(T2, "title", "CI flake")])
    s.sync(a, b, c)
    s.tick()
    b.write(B1, [set_(T1, "status", "in_progress")])
    s.sync(a, b, c)
    s.tick()
    w = a.write(A1, [set_(T1, "status", "review")])      # seen: bravo only, not charlie
    c.write(C1, [note(T1, "comment", "CI is green.")])  # concurrent with w; seen: alpha, bravo
    s.sync(a, b, c)
    s.tick()
    a.write(A1, [config("lease_s", 1200)])              # project op: empty seen
    assert "charlie" not in w.obj["seen"] and "bravo" in w.obj["seen"]

    def check(d):
        assert conflicts(d, T1) == [] and value(d, T1, "status") == "review"
    return finish(s.vector("minimal-seen-other-tickets",
                           "Every change uses the minimal seen vector of section 6: only "
                           "replicas with a held change on a ticket this change touches. "
                           "Charlie only touched another ticket, so alpha's write omits it; "
                           "a change with only project ops has an empty seen. The fold is the "
                           "same as with full vectors."), check)


def generate():
    out = {}
    for fn in SCENARIOS:
        v = fn()
        out["fold/%s.json" % v["name"]] = v
    return out
