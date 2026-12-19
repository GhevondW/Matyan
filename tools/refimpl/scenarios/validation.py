"""Validation vectors (docs/spec/testvectors/validation/).

Each invalid case has exactly one fault, so the reason code is unique.
`json_schema` says whether docs/spec/schemas/change.schema.json rejects it
(given for `schema`, `unknown_op` and `structure` faults; JSON Schema cannot
express byte lengths, calendar dates, the seen rules or cross-op rules)."""

import copy

from matyan_ref import canonical
from matyan_ref.change import Invalid, change_id, encode_change, validate_file, classify_path

ACTOR = {"kind": "agent", "machine": "laptop", "model": "claude-opus-5-5",
         "name": "claude-code", "session": "s42"}
T = "mt-7f3k9"
BASE = {"v": 1, "hlc": "2026-12-20T00:01:12.004Z/0", "replica": "k3m9x2q7pa", "actor": ACTOR,
        "seen": {"z81rt5c0vb": "2026-12-19T22:10:03.551Z/2"},
        "ops": [{"t": "set", "ticket": T, "field": "status", "value": "in_progress"}]}
CID = "0123456789abcdef0123456789abcdef"


def with_ops(*ops, **top):
    c = copy.deepcopy(BASE)
    c["ops"] = list(ops)
    c.update(top)
    return c


def op(t, **kw):
    d = {"t": t}
    if t in ("create", "set", "add", "remove", "desc", "note", "claim", "release", "resolve"):
        d["ticket"] = T
    d.update(kw)
    return d


VALID = [
    ("the example change", BASE),
    ("create with initial fields", with_ops(
        op("create"), op("set", field="title", value="Fold engine with per-field merge rules"),
        op("set", field="status", value="todo"), op("set", field="priority", value=0),
        op("set", field="type", value="task"), op("set", field="assignee", value=None),
        op("add", field="labels", value="core"), op("add", field="deps", value="mt-2b8xq"),
        op("add", field="links", value="discovered_from:mt-9a1cd"),
        op("desc", base=None, text="Fold all changes.\n"))),
    ("every well-known set field", with_ops(
        op("set", field="priority", value=4), op("set", field="assignee", value="laptop/claude-code#s42"),
        op("set", field="deleted", value=True), op("set", field="deleted", value=False))),
    ("extra set fields take any JSON", with_ops(
        op("set", field="estimate", value={"points": 3, "unit": "days"}),
        op("set", field="flags", value=[1, -2, True, None, "x"]),
        op("set", field="x_y_1", value=None), op("set", field="big", value=9007199254740991))),
    ("extra set-field elements are any string", with_ops(
        op("add", field="components", value="fold engine"), op("remove", field="components", value=""))),
    ("link targets may contain ':'", with_ops(op("add", field="links", value="commit:repo:9fceb02"))),
    ("title of 200 characters, multi-byte", with_ops(op("set", field="title", value="\u0544" * 199 + "\U0001f600"))),
    ("title with a tab", with_ops(op("set", field="title", value="a\tb"))),
    ("label of 64 characters", with_ops(op("add", field="labels", value="l" * 64))),
    ("desc with base and empty text", with_ops(op("desc", base=CID, text=""))),
    ("desc text of exactly 65536 bytes", with_ops(op("desc", base=None, text="\u00e9" * 32768))),
    ("note kinds", with_ops(op("note", kind="comment", body="c"), op("note", kind="handoff", body="h"),
                            op("note", kind="worklog", body="w"), op("note", kind="review_summary", body="r"))),
    ("note body of exactly 65536 bytes", with_ops(op("note", kind="comment", body="x" * 65536))),
    ("claims and releases", with_ops(op("claim", lease_s=60), op("claim", lease_s=86400, takeover=True),
                                     op("claim", lease_s=600, takeover=False),
                                     op("release"), op("release", force=True), op("release", force=False))),
    ("resolve with every choice", with_ops(*[op("resolve", conflict="cf-0123456789ab", choice=c)
                                             for c in ("keep", "ours", "theirs", "edit", "dismiss")])),
    ("resolve with pick", with_ops(op("resolve", conflict="cf-0123456789ab", choice="theirs",
                                      pick=CID + "/2"))),
    ("asks", with_ops(op("ask", question="Which license?"),
                      op("ask", question="FTS5?", options=[], ticket=T),
                      op("ask", question="Pick one", options=["o%d" % i for i in range(10)]))),
    ("answer to op index 999", with_ops(op("answer", ask=CID + "/999", text="yes"))),
    ("config: every well-known key", with_ops(
        op("config", key="statuses", value=[{"name": "todo", "category": "todo"},
                                            {"name": "qa", "category": "review", "color": "blue"}]),
        op("config", key="default_status", value="todo"), op("config", key="human_only", value=["done"]),
        op("config", key="lease_s", value=1800), op("config", key="sync_before_claim", value=True),
        op("config", key="context", value="# Conventions\n"))),
    ("config: null means default", with_ops(op("config", key="statuses", value=None),
                                            op("config", key="lease_s", value=None))),
    ("config: unknown dotted key", with_ops(op("config", key="agents.review.style", value={"strict": True}))),
    ("an actor with via", dict(BASE, actor=dict(ACTOR, via="view"))),
    ("a human actor without session or model",
     dict(BASE, actor={"kind": "human", "machine": "laptop", "name": "sam"})),
    ("actor name of 64 characters, model with '/'",
     dict(BASE, actor=dict(ACTOR, name="n" * 64, model="vendor/model#1"))),
    ("empty seen", dict(BASE, seen={})),
    ("seen value with the same wall and a lower counter",
     dict(BASE, hlc="2026-12-20T00:01:12.004Z/5", seen={"z81rt5c0vb": "2026-12-20T00:01:12.004Z/4"})),
    ("shortest and longest replica IDs",
     dict(BASE, replica="k" * 32, seen={"abcd": "2026-12-19T22:10:03.551Z/2"})),
    ("longest ticket ID", with_ops(op("create", ticket="abcdefgh-0123456789ab"))),
    ("max counter", dict(BASE, hlc="2026-12-20T00:01:12.004Z/4294967295")),
    ("last millisecond of year 9999", dict(BASE, hlc="9999-12-31T23:59:59.999Z/0")),
    ("1000 ops", with_ops(*[op("note", kind="worklog", body=str(i)) for i in range(1000)])),
    ("unknown keys everywhere", dict(with_ops(op("create", origin={"from": "import"})),
                                     actor=dict(ACTOR, tz="Asia/Yerevan"), client="matyan/0.1")),
    ("create and desc for two tickets in one change",
     with_ops(op("create"), op("desc", base=None, text="a"),
              op("create", ticket="mt-2b8xq"), op("desc", ticket="mt-2b8xq", base=None, text="b"))),
    ("a ticket prefix that differs from the manifest's", with_ops(op("create", ticket="zz-0000"))),
]


def raw(obj):
    return canonical.dumpb(obj) + b"\n"


def good_path(obj):
    return encode_change(obj)[0]


def mutate(fn):
    c = copy.deepcopy(BASE)
    fn(c)
    return c


def setop(**kw):
    return with_ops(op("set", **kw))


# (name, change object, reason, at, json_schema rejects?)
SCHEMA_INVALID = [
    ("top level is an array", ["not", "an", "object"], "schema", "", True),
    ("v missing", mutate(lambda c: c.pop("v")), "schema", "/v", True),
    ("v is a string", mutate(lambda c: c.update(v="1")), "schema", "/v", True),
    ("hlc missing", mutate(lambda c: c.pop("hlc")), "schema", "/hlc", True),
    ("hlc not a valid date", mutate(lambda c: c.update(hlc="2026-02-30T00:00:00.000Z/0")), "schema", "/hlc", False),
    ("hlc counter too large", mutate(lambda c: c.update(hlc="2026-12-20T00:01:12.004Z/4294967296")), "schema", "/hlc", False),
    ("hlc malformed", mutate(lambda c: c.update(hlc="2026-12-20T00:01:12Z/0")), "schema", "/hlc", True),
    ("replica too short", mutate(lambda c: c.update(replica="abc")), "schema", "/replica", True),
    ("replica uppercase", mutate(lambda c: c.update(replica="K3M9X2Q7PA")), "schema", "/replica", True),
    ("actor missing", mutate(lambda c: c.pop("actor")), "schema", "/actor", True),
    ("actor kind unknown", mutate(lambda c: c["actor"].update(kind="robot")), "schema", "/actor/kind", True),
    ("actor name missing", mutate(lambda c: c["actor"].pop("name")), "schema", "/actor/name", True),
    ("actor name with '/'", mutate(lambda c: c["actor"].update(name="a/b")), "schema", "/actor/name", True),
    ("actor machine with '#'", mutate(lambda c: c["actor"].update(machine="lap#top")), "schema", "/actor/machine", True),
    ("actor name with a control character", mutate(lambda c: c["actor"].update(name="a\u0085b")), "schema", "/actor/name", True),
    ("actor name of 65 characters", mutate(lambda c: c["actor"].update(name="n" * 65)), "schema", "/actor/name", True),
    ("actor session empty", mutate(lambda c: c["actor"].update(session="")), "schema", "/actor/session", True),
    ("actor model of 65 characters", mutate(lambda c: c["actor"].update(model="m" * 65)), "schema", "/actor/model", True),
    ("actor via not a string", mutate(lambda c: c["actor"].update(via=True)), "schema", "/actor/via", True),
    ("actor via not a name", mutate(lambda c: c["actor"].update(via="hand edit")), "schema", "/actor/via", True),
    ("seen missing", mutate(lambda c: c.pop("seen")), "schema", "/seen", True),
    ("seen is an array", mutate(lambda c: c.update(seen=[])), "schema", "/seen", True),
    ("seen key is not a replica ID", mutate(lambda c: c.update(seen={"Z!": "2026-12-19T22:10:03.551Z/2"})), "schema", "/seen/Z!", True),
    ("seen value is not an HLC", mutate(lambda c: c.update(seen={"z81rt5c0vb": 5})), "schema", "/seen/z81rt5c0vb", True),
    ("seen names the writer's own replica",
     mutate(lambda c: c.update(seen={"k3m9x2q7pa": "2026-12-19T22:10:03.551Z/2"})), "schema", "/seen/k3m9x2q7pa", False),
    ("seen value equal to the change's hlc",
     mutate(lambda c: c.update(seen={"z81rt5c0vb": "2026-12-20T00:01:12.004Z/0"})), "schema", "/seen/z81rt5c0vb", False),
    ("seen value after the change's hlc",
     mutate(lambda c: c.update(seen={"z81rt5c0vb": "2026-12-21T00:00:00.000Z/0"})), "schema", "/seen/z81rt5c0vb", False),
    ("ops missing", mutate(lambda c: c.pop("ops")), "schema", "/ops", True),
    ("ops empty", with_ops(), "structure", "/ops", True),
    ("1001 ops", with_ops(*[op("note", kind="worklog", body="x")] * 1001), "structure", "/ops", True),
    ("op is not an object", with_ops("create"), "schema", "/ops/0", True),
    ("op without t", with_ops({"ticket": T}), "schema", "/ops/0/t", True),
    ("unknown op type", with_ops(op("rename", ticket=T)), "unknown_op", "/ops/0/t", True),
    ("op type not a string", with_ops({"t": 5, "ticket": T}), "schema", "/ops/0/t", True),
    ("ticket op without ticket", with_ops({"t": "create"}), "schema", "/ops/0/ticket", True),
    ("bad ticket ID: excluded letter", with_ops(op("create", ticket="mt-7f3ki")), "schema", "/ops/0/ticket", True),
    ("bad ticket ID: suffix too short", with_ops(op("create", ticket="mt-7f3")), "schema", "/ops/0/ticket", True),
    ("bad ticket ID: prefix too long", with_ops(op("create", ticket="abcdefghi-7f3k")), "schema", "/ops/0/ticket", True),
    ("config with a ticket", with_ops(op("config", key="lease_s", value=900, ticket=T)), "schema", "/ops/0/ticket", True),
    ("answer with a ticket", with_ops(op("answer", ask=CID + "/0", text="y", ticket=T)), "schema", "/ops/0/ticket", True),
    ("set without value", with_ops(op("set", field="status")), "schema", "/ops/0/value", True),
    ("set field not a name", setop(field="Status", value="todo"), "schema", "/ops/0/field", True),
    ("set field name of 33 characters", setop(field="f" * 33, value=1), "schema", "/ops/0/field", True),
    ("set of a set field", setop(field="labels", value=["a"]), "schema", "/ops/0/field", True),
    ("add of a last-writer-wins field", with_ops(op("add", field="status", value="todo")), "schema", "/ops/0/field", True),
    ("title empty", setop(field="title", value=""), "schema", "/ops/0/value", True),
    ("title of 201 characters", setop(field="title", value="t" * 201), "schema", "/ops/0/value", True),
    ("title with a line feed", setop(field="title", value="a\nb"), "schema", "/ops/0/value", True),
    ("title with a carriage return", setop(field="title", value="a\rb"), "schema", "/ops/0/value", True),
    ("title null", setop(field="title", value=None), "schema", "/ops/0/value", True),
    ("status not a name", setop(field="status", value="In Progress"), "schema", "/ops/0/value", True),
    ("priority 5", setop(field="priority", value=5), "schema", "/ops/0/value", True),
    ("priority negative", setop(field="priority", value=-1), "schema", "/ops/0/value", True),
    ("priority as a string", setop(field="priority", value="1"), "schema", "/ops/0/value", True),
    ("priority as a boolean", setop(field="priority", value=True), "schema", "/ops/0/value", True),
    ("assignee empty", setop(field="assignee", value=""), "schema", "/ops/0/value", True),
    ("assignee of 65 characters", setop(field="assignee", value="a" * 65), "schema", "/ops/0/value", True),
    ("type null", setop(field="type", value=None), "schema", "/ops/0/value", True),
    ("deleted as a string", setop(field="deleted", value="true"), "schema", "/ops/0/value", True),
    ("label with a space", with_ops(op("add", field="labels", value="a b")), "schema", "/ops/0/value", True),
    ("label with a no-break space", with_ops(op("add", field="labels", value="a\u00a0b")), "schema", "/ops/0/value", True),
    ("label with a comma", with_ops(op("add", field="labels", value="a,b")), "schema", "/ops/0/value", True),
    ("label of 65 characters", with_ops(op("add", field="labels", value="l" * 65)), "schema", "/ops/0/value", True),
    ("dep not a ticket ID", with_ops(op("add", field="deps", value="T-1")), "schema", "/ops/0/value", True),
    ("link without kind", with_ops(op("add", field="links", value="mt-7f3k9")), "schema", "/ops/0/value", True),
    ("link kind not a name", with_ops(op("add", field="links", value="Related:mt-7f3k9")), "schema", "/ops/0/value", True),
    ("link with empty target", with_ops(op("add", field="links", value="related:")), "schema", "/ops/0/value", True),
    ("link target with whitespace", with_ops(op("add", field="links", value="related:a b")), "schema", "/ops/0/value", True),
    ("link target of 201 characters", with_ops(op("add", field="links", value="related:" + "x" * 201)), "schema", "/ops/0/value", True),
    ("extra set-field element not a string", with_ops(op("add", field="components", value=1)), "schema", "/ops/0/value", True),
    ("desc without base", with_ops(op("desc", text="x")), "schema", "/ops/0/base", True),
    ("desc base not a change ID", with_ops(op("desc", base="0123", text="x")), "schema", "/ops/0/base", True),
    ("desc base uppercase", with_ops(op("desc", base=CID.upper(), text="x")), "schema", "/ops/0/base", True),
    ("desc text of 65537 bytes", with_ops(op("desc", base=None, text="\u00e9" * 32768 + "x")), "schema", "/ops/0/text", False),
    ("desc text not a string", with_ops(op("desc", base=None, text=None)), "schema", "/ops/0/text", True),
    ("note kind not a name", with_ops(op("note", kind="Comment", body="x")), "schema", "/ops/0/kind", True),
    ("note kind revision is reserved", with_ops(op("note", kind="revision", body="x")), "schema", "/ops/0/kind", True),
    ("note body empty", with_ops(op("note", kind="comment", body="")), "schema", "/ops/0/body", True),
    ("note body of 65537 bytes", with_ops(op("note", kind="comment", body="\u00e9" * 32768 + "x")), "schema", "/ops/0/body", False),
    ("claim without lease", with_ops(op("claim")), "schema", "/ops/0/lease_s", True),
    ("claim lease 59", with_ops(op("claim", lease_s=59)), "schema", "/ops/0/lease_s", True),
    ("claim lease 86401", with_ops(op("claim", lease_s=86401)), "schema", "/ops/0/lease_s", True),
    ("claim takeover not a boolean", with_ops(op("claim", lease_s=60, takeover=1)), "schema", "/ops/0/takeover", True),
    ("release force not a boolean", with_ops(op("release", force="yes")), "schema", "/ops/0/force", True),
    ("resolve conflict ID malformed", with_ops(op("resolve", conflict="cf-0123", choice="keep")), "schema", "/ops/0/conflict", True),
    ("resolve choice unknown", with_ops(op("resolve", conflict="cf-0123456789ab", choice="merge")), "schema", "/ops/0/choice", True),
    ("resolve pick not an op ID", with_ops(op("resolve", conflict="cf-0123456789ab", choice="ours", pick="ours")), "schema", "/ops/0/pick", True),
    ("ask question empty", with_ops(op("ask", question="")), "schema", "/ops/0/question", True),
    ("ask question of 4097 bytes", with_ops(op("ask", question="\u00e9" * 2048 + "x")), "schema", "/ops/0/question", False),
    ("ask with 11 options", with_ops(op("ask", question="q", options=["o"] * 11)), "schema", "/ops/0/options", True),
    ("ask option empty", with_ops(op("ask", question="q", options=["a", ""])), "schema", "/ops/0/options/1", True),
    ("ask ticket reference malformed", with_ops(op("ask", question="q", ticket="nope")), "schema", "/ops/0/ticket", True),
    ("answer ask not an op ID", with_ops(op("answer", ask=CID, text="y")), "schema", "/ops/0/ask", True),
    ("answer op index 1000", with_ops(op("answer", ask=CID + "/1000", text="y")), "schema", "/ops/0/ask", True),
    ("answer op index with a leading zero", with_ops(op("answer", ask=CID + "/01", text="y")), "schema", "/ops/0/ask", True),
    ("answer text empty", with_ops(op("answer", ask=CID + "/0", text="")), "schema", "/ops/0/text", True),
    ("config key with an empty segment", with_ops(op("config", key="agents..x", value=1)), "schema", "/ops/0/key", True),
    ("config without value", with_ops(op("config", key="lease_s")), "schema", "/ops/0/value", True),
    ("config statuses not an array", with_ops(op("config", key="statuses", value="todo")), "schema", "/ops/0/value", True),
    ("config statuses with an unknown category",
     with_ops(op("config", key="statuses", value=[{"name": "todo", "category": "later"}])), "schema", "/ops/0/value/0/category", True),
    ("config statuses with a duplicate name",
     with_ops(op("config", key="statuses", value=[{"name": "todo", "category": "todo"},
                                                  {"name": "todo", "category": "done"}])), "schema", "/ops/0/value/1/name", False),
    ("config default_status not a name", with_ops(op("config", key="default_status", value="To Do")), "schema", "/ops/0/value", True),
    ("config human_only not an array", with_ops(op("config", key="human_only", value="done")), "schema", "/ops/0/value", True),
    ("config lease_s out of range", with_ops(op("config", key="lease_s", value=30)), "schema", "/ops/0/value", True),
    ("config sync_before_claim not a boolean", with_ops(op("config", key="sync_before_claim", value=1)), "schema", "/ops/0/value", True),
    ("config context not a string", with_ops(op("config", key="context", value=["x"])), "schema", "/ops/0/value", True),
    ("two creates for one ticket", with_ops(op("create"), op("create")), "structure", "/ops/1", False),
    ("two descs for one ticket", with_ops(op("desc", base=None, text="a"), op("note", kind="comment", body="n"),
                                          op("desc", base=None, text="b")), "structure", "/ops/2", False),
    ("v 2", mutate(lambda c: c.update(v=2)), "unsupported_version", "/v", None),
    ("v 0", mutate(lambda c: c.update(v=0)), "unsupported_version", "/v", None),
]

BASE_BYTES = raw(BASE)
BASE_PATH = good_path(BASE)
BASE_DIR, BASE_NAME = BASE_PATH.rsplit("/", 1)
ID = change_id(BASE)

# (name, path, bytes, reason): faults of the path or of the bytes themselves.
FILE_INVALID = [
    ("not in a month directory", "ops/" + BASE_NAME, BASE_BYTES, "bad_path", "path"),
    ("nested one level deeper", BASE_DIR + "/x/" + BASE_NAME, BASE_BYTES, "bad_path", "path"),
    ("month directory malformed", "ops/2026-1/" + BASE_NAME, BASE_BYTES, "bad_path", "path"),
    ("not .json", BASE_PATH[:-5] + ".txt", BASE_BYTES, "bad_path", "name"),
    ("uppercase hex in the name", BASE_DIR + "/" + BASE_NAME.replace(ID, ID.upper()), BASE_BYTES, "bad_path", "name"),
    ("counter with a leading zero in the name",
     BASE_DIR + "/" + BASE_NAME.replace("Z-0-", "Z-00-"), BASE_BYTES, "bad_path", "name"),
    ("short ID in the name", BASE_DIR + "/" + BASE_NAME.replace(ID, ID[:31]), BASE_BYTES, "bad_path", "name"),
    ("a stray file", "ops/2026-12/README.md", b"# notes\n", "bad_path", "name"),
    ("no final line feed", BASE_PATH, BASE_BYTES[:-1], "not_canonical", "not_canonical"),
    ("two final line feeds", BASE_PATH, BASE_BYTES + b"\n", "not_canonical", "not_canonical"),
    ("CRLF line ending", BASE_PATH, BASE_BYTES[:-1] + b"\r\n", "not_canonical", "not_canonical"),
    ("pretty-printed", BASE_PATH, None, "not_canonical", "not_canonical"),
    ("keys not sorted", BASE_PATH, None, "not_canonical", "not_canonical"),
    ("escaped non-ASCII", BASE_PATH, None, "not_canonical", "not_canonical"),
    ("escaped slash", BASE_PATH, None, "not_canonical", "not_canonical"),
    ("uppercase hex escape", BASE_PATH, None, "not_canonical", "not_canonical"),
    ("byte-order mark", BASE_PATH, b"\xef\xbb\xbf" + BASE_BYTES, "not_canonical", "syntax"),
    ("truncated", BASE_PATH, BASE_BYTES[:40], "not_canonical", "syntax"),
    ("not UTF-8", BASE_PATH, BASE_BYTES.replace(b"laptop", b"lap\xfftop"), "not_canonical", "encoding"),
    ("duplicate key", BASE_PATH, BASE_BYTES.replace(b'{"actor"', b'{"actor":1,"actor"'), "not_canonical", "duplicate_key"),
    ("float", BASE_PATH, None, "not_canonical", "number"),
    ("negative zero", BASE_PATH, None, "not_canonical", "number"),
    ("non-ASCII key", BASE_PATH, None, "not_canonical", "key"),
    ("65 levels of nesting", BASE_PATH, None, "not_canonical", "depth"),
    ("ID does not match the bytes", BASE_DIR + "/" + BASE_NAME.replace(ID, "f" * 32), BASE_BYTES, "id_mismatch", None),
    ("name timestamp differs from hlc", None, None, "name_mismatch", "name_hlc"),
    ("name counter differs from hlc", None, None, "name_mismatch", "name_hlc"),
    ("month directory differs from hlc", None, None, "name_mismatch", "dir_month"),
]

IGNORED = [
    ("temporary file of an atomic write (section 3)", "ops/2026-12/." + BASE_NAME + ".tmp"),
    ("a dot directory under ops", "ops/.cache/" + BASE_NAME),
    ("the data root's .gitattributes", ".gitattributes"),
    ("a reserved name outside ops (an incoming merge adding it is refused, section 10)",
     "snapshots/2026-12/x.json"),
]


def _special_bytes(name):
    """Bytes for FILE_INVALID cases whose bytes are built by hand."""
    text = BASE_BYTES.decode()
    if name == "pretty-printed":
        return text.replace(",", ", ").encode()
    if name == "keys not sorted":
        return text.replace('{"actor":', '{"v":1,"actor":').replace(',"v":1}', "}").encode()
    if name == "escaped non-ASCII":
        b = raw(setop(field="title", value="\u00e9")).decode()
        return b.replace("\u00e9", "\\u00e9").encode()
    if name == "escaped slash":
        b = raw(setop(field="assignee", value="laptop/sam")).decode()
        return b.replace("laptop/sam", "laptop\\/sam").encode()
    if name == "uppercase hex escape":
        b = raw(setop(field="estimate", value="\u001f")).decode()
        return b.replace("\\u001f", "\\u001F").encode()
    if name == "float":
        return raw(setop(field="priority", value=1)).replace(b'"value":1', b'"value":1.0')
    if name == "negative zero":
        return raw(setop(field="estimate", value=0)).replace(b'"value":0', b'"value":-0')
    if name == "non-ASCII key":
        return raw(with_ops(op("create", x_key=1))).replace(b"x_key", "x\u00e9".encode())
    if name == "65 levels of nesting":
        # top object (1) > ops (2) > op (3) > 62 nested arrays (4..65)
        deep = b"[" * 62 + b"1" + b"]" * 62
        return raw(setop(field="estimate", value=1)).replace(b'"value":1', b'"value":' + deep)
    raise KeyError(name)


def _path_for_bytes(data, fallback):
    """The right path for hand-made bytes: the ID of the bytes (without LF)."""
    if fallback != BASE_PATH:
        return fallback
    body = data[:-1] if data.endswith(b"\n") else data
    from matyan_ref.change import change_id_of_bytes
    cid = change_id_of_bytes(body)
    return BASE_DIR + "/" + BASE_NAME.replace(ID, cid)


def _hlc_mismatch(name):
    if name == "name timestamp differs from hlc":
        return BASE_DIR + "/" + BASE_NAME.replace("T000112004Z", "T000112005Z"), BASE_BYTES
    if name == "name counter differs from hlc":
        return BASE_DIR + "/" + BASE_NAME.replace("Z-0-", "Z-1-"), BASE_BYTES
    if name == "month directory differs from hlc":
        return "ops/2026-11/" + BASE_NAME, BASE_BYTES
    raise KeyError(name)


def _data_field(data):
    try:
        return {"text": data.decode("utf-8")}
    except UnicodeDecodeError:
        return {"hex": data.hex()}


def _expect_invalid(path, data, reason, at=None, sub=None):
    try:
        validate_file(path, data)
    except Invalid as e:
        assert e.code == reason, (path, e.code, reason, e.detail)
        if at is not None:
            assert e.at == at, (path, e.at, at, e.detail)
        if sub is not None:
            assert e.sub == sub, (path, e.sub, sub, e.detail)
        return e
    raise AssertionError("accepted: %s" % path)


def generate():
    valid = []
    for name, obj in VALID:
        path, data, cid = encode_change(obj)
        validate_file(path, data)
        valid.append(dict(_data_field(data), name=name, path=path, id=cid))

    invalid = []
    for name, obj, reason, at, js in SCHEMA_INVALID:
        # The name carries the right ID; its timestamp is the example's,
        # which is fine: name_hlc is checked after schema and version.
        path = BASE_DIR + "/" + BASE_NAME.replace(ID, change_id(obj))
        data = raw(obj)
        e = _expect_invalid(path, data, reason, at)
        case = dict(_data_field(data), name=name, path=path, reason=reason, detail=e.sub, at=e.at)
        if js is not None:
            case["json_schema"] = js
        invalid.append(case)

    for name, path, data, reason, sub in FILE_INVALID:
        if reason == "name_mismatch":
            path, data = _hlc_mismatch(name)
        elif data is None:
            data = _special_bytes(name)
            path = _path_for_bytes(data, path)
        _expect_invalid(path, data, reason, None, sub)
        invalid.append(dict(_data_field(data), name=name, path=path, reason=reason, detail=sub, at=None))

    ignored = []
    for name, path in IGNORED:
        assert classify_path(path) == "ignored", path
        ignored.append({"name": name, "path": path})

    return {"validation/valid.json": {"cases": valid},
            "validation/invalid.json": {"cases": invalid},
            "validation/ignored.json": {"cases": ignored}}
