"""Change files: objects, IDs, file names and validation.

format.md sections 3, 4.2, 4.3, 6 (the `seen` rules) and 7.

`validate_file(path, data)` is the validity gate of section 10 for one file.
It returns a `Change` or raises `Invalid(code, at, detail, sub)`: `code` is a
reason code of docs/spec/testvectors/README.md, `sub` a finer detail code
where there is one, and `at` a JSON pointer into the change object.

Checks run in this order and the first failure wins:
  1. bad_path             from the path alone (section 3); sub: path | name
  2. not_canonical        the bytes are canonical JSON + LF (4.1, 4.3); sub:
                          encoding | syntax | depth | duplicate_key | key |
                          number | not_canonical
  3. id_mismatch          the name's <id> is the change ID (4.3)
  4. unsupported_version  `v` is 1 (4.2); a missing or non-integer `v` is `schema`
  5. schema, unknown_op, structure
                          sections 4.2, 6 (`seen`) and 7, key by key; an
                          unknown op type is `unknown_op`; the op count and
                          two creates or descs for one ticket are `structure`
  6. name_mismatch        the path agrees with the change's hlc (3, 4.3);
                          sub: name_hlc | dir_month
"""

import hashlib
import re

from . import canonical
from .hlc import HLC, HLCError, format_hlc, parse_hlc, wall_to_datetime

# ------------------------------------------------------------------ patterns

REPLICA = re.compile(r"[0-9a-z]{4,32}")
TICKET_ID = re.compile(r"[a-z][a-z0-9]{0,7}-[0-9a-hjkmnp-tv-z]{4,12}")
NAME = re.compile(r"[a-z][a-z0-9_]{0,31}")
CONFIG_KEY = re.compile(r"[a-z][a-z0-9_]{0,31}(\.[a-z][a-z0-9_]{0,31})*")
CHANGE_ID = re.compile(r"[0-9a-f]{32}")
OP_ID = re.compile(r"[0-9a-f]{32}/(0|[1-9][0-9]{0,2})")
CONFLICT_ID = re.compile(r"cf-[0-9a-f]{12}")
MONTH_DIR = re.compile(r"[0-9]{4}-[0-9]{2}")
FILE_NAME = re.compile(r"([0-9]{8})T([0-9]{9})Z-(0|[1-9][0-9]*)-([0-9a-f]{32})\.json")

# Unicode White_Space (labels and link targets have no whitespace, section 7).
WHITESPACE = frozenset(
    [chr(c) for c in range(0x09, 0x0E)] + [" ", "\u0085", "\u00a0", "\u1680"]
    + [chr(c) for c in range(0x2000, 0x200B)]
    + ["\u2028", "\u2029", "\u202f", "\u205f", "\u3000"])


def is_control(ch):
    """Unicode general category Cc: U+0000-U+001F and U+007F-U+009F."""
    o = ord(ch)
    return o < 0x20 or 0x7F <= o <= 0x9F


TICKET_OPS = ("create", "set", "add", "remove", "desc", "note", "claim",
              "release", "resolve")
PROJECT_OPS = ("ask", "answer", "config")
OP_TYPES = TICKET_OPS + PROJECT_OPS

LWW_FIELDS = ("title", "status", "priority", "assignee", "type", "deleted")
SET_FIELDS = ("labels", "deps", "links")
CATEGORIES = ("todo", "active", "blocked", "review", "done", "cancelled")
CHOICES = ("keep", "ours", "theirs", "edit", "dismiss")

MAX_OPS = 1000
MAX_TEXT_BYTES = 65536
MAX_QUESTION_BYTES = 4096


class Invalid(Exception):
    def __init__(self, code, at=None, detail="", sub=None):
        super().__init__("%s%s%s: %s" % (code, "" if sub is None else "/" + sub,
                                         "" if at is None else " at " + at, detail))
        self.code = code
        self.at = at
        self.detail = detail
        self.sub = sub


# --------------------------------------------------------------- the model

class Change:
    """A valid change (section 4.2), with the derived values the fold needs."""

    def __init__(self, obj, cid, path):
        self.obj = obj
        self.id = cid
        self.path = path
        self.hlc = parse_hlc(obj["hlc"])
        self.replica = obj["replica"]
        self.actor = obj["actor"]
        self.actor_id = actor_id(obj["actor"])
        self.seen = {r: parse_hlc(h) for r, h in obj["seen"].items()}
        # Section 6, total order: hlc, then replica (bytes), then change ID (bytes).
        self.sort_key = (self.hlc, self.replica.encode(), self.id.encode())
        self.ops = [Op(self, i, op) for i, op in enumerate(obj["ops"])]

    def __repr__(self):
        return "Change(%s %s %s)" % (self.id[:8], format_hlc(self.hlc), self.replica)


class Op:
    """One op of a change. `ticket` is None for project ops (section 7):
    an `ask` may name a ticket, but only as a reference (`ref_ticket`)."""

    def __init__(self, change, index, data):
        self.change = change
        self.index = index
        self.data = data
        self.t = data["t"]
        self.ticket = data["ticket"] if self.t in TICKET_OPS else None
        self.id = "%s/%d" % (change.id, index)          # section 6, op ID
        self.sort_key = (change.sort_key, index)

    @property
    def actor_id(self):
        return self.change.actor_id

    @property
    def hlc(self):
        return self.change.hlc

    def __repr__(self):
        return "Op(%s %s)" % (self.id[:10] + self.id[32:], self.t)


def actor_id(actor):
    """Section 4.2: `<machine>/<name>`, plus `#<session>` when there is one."""
    s = "%s/%s" % (actor["machine"], actor["name"])
    if "session" in actor:
        s += "#" + actor["session"]
    return s


# ------------------------------------------------- IDs, names and building

def change_id_of_bytes(canonical_bytes):
    """Section 4.3: hex of the first 16 bytes of SHA-256, without the final LF."""
    return hashlib.sha256(canonical_bytes).digest()[:16].hex()


def change_id(obj):
    return change_id_of_bytes(canonical.dumpb(obj))


def file_name(hlc, cid):
    """Section 3: `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`."""
    d = wall_to_datetime(hlc.wall)
    return "%04d%02d%02dT%02d%02d%02d%03dZ-%d-%s.json" % (
        d.year, d.month, d.day, d.hour, d.minute, d.second,
        d.microsecond // 1000, hlc.counter, cid)


def month_dir(hlc):
    d = wall_to_datetime(hlc.wall)
    return "%04d-%02d" % (d.year, d.month)


def change_path(hlc, cid):
    """The one path a change may have, relative to the project directory."""
    return "ops/%s/%s" % (month_dir(hlc), file_name(hlc, cid))


def encode_change(obj):
    """(path, bytes, change ID) of a change object."""
    body = canonical.dumpb(obj)
    cid = change_id_of_bytes(body)
    return change_path(parse_hlc(obj["hlc"]), cid), body + b"\n", cid


def build_change(obj):
    """Encode, validate and return a Change. Used by writers (simulator)."""
    path, data, _ = encode_change(obj)
    return validate_file(path, data)


# ----------------------------------------------------------------- the gate

def classify_path(path):
    """'change' for a path that must be a valid change file; 'ignored' for
    paths the validation of ops/ skips. Raises Invalid('bad_path').

    Section 3: names under `ops/` that begin with `.` are temporary files,
    not changes. Paths outside `ops/` (the root `.gitattributes`, reserved
    names) are not change files either; an incoming merge that adds a
    reserved name is refused by the merge rule of section 10, which looks
    at the merge, not at single files."""
    seg = path.split("/")
    if seg[0] != "ops":
        return "ignored"
    if any(s.startswith(".") for s in seg[1:]):
        return "ignored"
    if len(seg) != 3 or not MONTH_DIR.fullmatch(seg[1]):
        raise Invalid("bad_path", None, "not ops/<YYYY-MM>/<file>: %s" % path, "path")
    if not FILE_NAME.fullmatch(seg[2]):
        raise Invalid("bad_path", None, "not <YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json: %s"
                      % seg[2], "name")
    return "change"


def validate_file(path, data):
    """Validate one file under ops/ (section 4.3). Returns a Change."""
    if classify_path(path) != "change":
        raise ValueError("not a change file path: %s" % path)
    seg = path.split("/")
    m = FILE_NAME.fullmatch(seg[2])

    try:
        obj = canonical.is_canonical_file(data)
    except canonical.CanonicalError as e:
        raise Invalid("not_canonical", None, e.detail, e.code)

    cid = change_id_of_bytes(bytes(data)[:-1])
    if m.group(4) != cid:
        raise Invalid("id_mismatch", None, "name has %s, change ID is %s" % (m.group(4), cid))

    if not isinstance(obj, dict):
        raise Invalid("schema", "", "a change is an object")
    if "v" not in obj or not _is_int(obj["v"]):
        raise Invalid("schema", "/v", "v is a required integer")
    if obj["v"] != 1:
        raise Invalid("unsupported_version", "/v", "change format version %d" % obj["v"])

    check_change_object(obj)
    check_one_create_one_desc(obj)

    h = parse_hlc(obj["hlc"])
    if file_name(h, cid) != seg[2]:
        raise Invalid("name_mismatch", None, "name timestamp/counter do not match hlc %s"
                      % obj["hlc"], "name_hlc")
    if month_dir(h) != seg[1]:
        raise Invalid("name_mismatch", None, "directory %s does not match hlc %s"
                      % (seg[1], obj["hlc"]), "dir_month")
    return Change(obj, cid, path)


# ------------------------------------------------- sections 4.2, 6 and 7

def _is_int(v):
    return isinstance(v, int) and not isinstance(v, bool)


def _ptr(*parts):
    return "".join("/" + str(p).replace("~", "~0").replace("/", "~1") for p in parts)


def _fail(at, detail):
    raise Invalid("schema", at, detail)


def _string(v, at, min_chars=None, max_chars=None, max_bytes=None, min_bytes=None):
    if not isinstance(v, str):
        _fail(at, "must be a string")
    if min_chars is not None and len(v) < min_chars:
        _fail(at, "shorter than %d characters" % min_chars)
    if max_chars is not None and len(v) > max_chars:
        _fail(at, "longer than %d characters" % max_chars)
    n = len(v.encode("utf-8")) if (max_bytes or min_bytes) else 0
    if min_bytes is not None and n < min_bytes:
        _fail(at, "shorter than %d bytes" % min_bytes)
    if max_bytes is not None and n > max_bytes:
        _fail(at, "longer than %d bytes" % max_bytes)
    return v


def _pattern(v, rx, at, what):
    if not isinstance(v, str) or not rx.fullmatch(v):
        _fail(at, "must be %s" % what)


def _bool(v, at):
    if not isinstance(v, bool):
        _fail(at, "must be a boolean")


def _int_range(v, lo, hi, at):
    if not _is_int(v) or not lo <= v <= hi:
        _fail(at, "must be an integer from %d to %d" % (lo, hi))


def _actor_text(v, at):
    """1-64 characters, no `/`, `#` or control characters (section 4.2)."""
    _string(v, at, 1, 64)
    if any(ch in "/#" or is_control(ch) for ch in v):
        _fail(at, "must not contain '/', '#' or control characters")


def check_change_object(obj):
    for key in ("hlc", "replica", "actor", "seen", "ops"):
        if key not in obj:
            _fail(_ptr(key), "required key is missing")
    try:
        own_hlc = parse_hlc(obj["hlc"])
    except HLCError as e:
        _fail("/hlc", str(e))
    _pattern(obj["replica"], REPLICA, "/replica", "a replica ID")

    actor = obj["actor"]
    if not isinstance(actor, dict):
        _fail("/actor", "must be an object")
    for key in ("kind", "name", "machine"):
        if key not in actor:
            _fail(_ptr("actor", key), "required key is missing")
    if actor["kind"] not in ("human", "agent"):
        _fail("/actor/kind", "must be 'human' or 'agent'")
    _actor_text(actor["name"], "/actor/name")
    _actor_text(actor["machine"], "/actor/machine")
    if "model" in actor:
        _string(actor["model"], "/actor/model", 1, 64)
    if "session" in actor:
        _actor_text(actor["session"], "/actor/session")
    if "via" in actor:
        _string(actor["via"], "/actor/via")          # informational (4.2)

    check_seen(obj["seen"], obj["replica"], own_hlc)

    ops = obj["ops"]
    if not isinstance(ops, list):
        _fail("/ops", "must be an array")
    if not 1 <= len(ops) <= MAX_OPS:
        raise Invalid("structure", "/ops", "a change holds 1 to %d ops, not %d" % (MAX_OPS, len(ops)))
    for i, op in enumerate(ops):
        check_op(op, _ptr("ops", i))


def check_seen(seen, own_replica, own_hlc):
    """Section 6. Keys are other replicas; values are HLCs.

    Not stated as validity rules in format.md 4.3 (proposed in the report):
    the writer's own replica MUST NOT appear (section 6 says so), and every
    value is less than the change's own hlc (section 5 guarantees it for
    every honest writer). The second rule keeps `saw` acyclic."""
    if not isinstance(seen, dict):
        _fail("/seen", "must be an object")
    for r in sorted(seen):
        at = _ptr("seen", r)
        _pattern(r, REPLICA, at, "keyed by replica IDs")
        if r == own_replica:
            _fail(at, "the writer's own replica must not appear in seen")
        try:
            h = parse_hlc(seen[r])
        except HLCError as e:
            _fail(at, str(e))
        if not h < own_hlc:
            _fail(at, "a seen HLC must be less than the change's own hlc")


def check_op(op, at):
    if not isinstance(op, dict):
        _fail(at, "an op is an object")
    if "t" not in op:
        _fail(at + "/t", "required key is missing")
    t = op["t"]
    if not isinstance(t, str):
        _fail(at + "/t", "must be a string")
    if t not in OP_TYPES:
        raise Invalid("unknown_op", at + "/t", "unknown op type %r (invalid in version 1)" % (t,))

    def need(key):
        if key not in op:
            _fail(at + "/" + key, "required key is missing")
        return op[key]

    if t in TICKET_OPS:
        _pattern(need("ticket"), TICKET_ID, at + "/ticket", "a ticket ID")
    elif t != "ask" and "ticket" in op:
        # Section 7: "Project ops have no ticket, except ask".
        _fail(at + "/ticket", "a project op has no ticket")

    if t == "set":
        field = need("field")
        _pattern(field, NAME, at + "/field", "a name")
        if field in SET_FIELDS:
            _fail(at + "/field", "%s is a set field: use add/remove" % field)
        check_set_value(field, need("value"), at + "/value")
    elif t in ("add", "remove"):
        field = need("field")
        _pattern(field, NAME, at + "/field", "a name")
        if field in LWW_FIELDS:
            _fail(at + "/field", "%s is a last-writer-wins field: use set" % field)
        check_set_element(field, need("value"), at + "/value")
    elif t == "desc":
        base = need("base")
        if base is not None:
            _pattern(base, CHANGE_ID, at + "/base", "a change ID or null")
        _string(need("text"), at + "/text", max_bytes=MAX_TEXT_BYTES)
    elif t == "note":
        _pattern(need("kind"), NAME, at + "/kind", "a name")
        if op["kind"] == "revision":
            _fail(at + "/kind", "kind revision is reserved for synthetic notes (8.5)")
        _string(need("body"), at + "/body", min_bytes=1, max_bytes=MAX_TEXT_BYTES)
    elif t == "claim":
        _int_range(need("lease_s"), 60, 86400, at + "/lease_s")
        if "takeover" in op:
            _bool(op["takeover"], at + "/takeover")
    elif t == "release":
        if "force" in op:
            _bool(op["force"], at + "/force")
    elif t == "resolve":
        _pattern(need("conflict"), CONFLICT_ID, at + "/conflict", "a conflict ID")
        if need("choice") not in CHOICES:
            _fail(at + "/choice", "must be one of %s" % ", ".join(CHOICES))
        if "pick" in op:
            _pattern(op["pick"], OP_ID, at + "/pick", "an op ID")   # informational
    elif t == "ask":
        _string(need("question"), at + "/question", min_bytes=1, max_bytes=MAX_QUESTION_BYTES)
        if "options" in op:
            options = op["options"]
            if not isinstance(options, list) or len(options) > 10:
                _fail(at + "/options", "must be an array of 0 to 10 strings")
            for j, o in enumerate(options):
                _string(o, "%s/options/%d" % (at, j), 1, 200)
        if "ticket" in op:
            _pattern(op["ticket"], TICKET_ID, at + "/ticket", "a ticket ID")
    elif t == "answer":
        _pattern(need("ask"), OP_ID, at + "/ask", "an op ID")
        _string(need("text"), at + "/text", min_bytes=1, max_bytes=MAX_QUESTION_BYTES)
    elif t == "config":
        key = need("key")
        _pattern(key, CONFIG_KEY, at + "/key", "a config key")
        check_config_value(key, need("value"), at + "/value")


def check_set_value(field, v, at):
    """Section 7, `set` fields."""
    if field == "title":
        _string(v, at, 1, 200)
        if "\n" in v or "\r" in v:
            _fail(at, "a title has no line breaks")
    elif field in ("status", "type"):
        _pattern(v, NAME, at, "a name")
    elif field == "priority":
        _int_range(v, 0, 4, at)
    elif field == "assignee":
        if v is not None:
            _string(v, at, 1, 64)
    elif field == "deleted":
        _bool(v, at)
    # Any other name: any JSON value.


def _no_space(v, at):
    if any(ch in WHITESPACE for ch in v):
        _fail(at, "must not contain whitespace")


def check_set_element(field, v, at):
    """Section 7, `add`/`remove` fields."""
    if field == "labels":
        _string(v, at, 1, 64)
        _no_space(v, at)
        if "," in v:
            _fail(at, "a label has no ','")
    elif field == "deps":
        _pattern(v, TICKET_ID, at, "a ticket ID")
    elif field == "links":
        if not isinstance(v, str) or ":" not in v:
            _fail(at, "a link is <kind>:<target>")
        kind, target = v.split(":", 1)
        _pattern(kind, NAME, at, "a link whose kind is a name")
        _string(target, at, 1, 200)
        _no_space(target, at)
    else:
        _string(v, at)  # any other name: string values


def check_config_value(key, v, at):
    """Section 9 value shapes for the well-known keys. Not in format.md 7
    (proposed in the report): they are checked at validation time, and
    `null` means "back to the default" for every well-known key."""
    if v is None:
        return
    if key == "statuses":
        if not isinstance(v, list):
            _fail(at, "statuses is an array")
        names = set()
        for j, s in enumerate(v):
            sat = "%s/%d" % (at, j)
            if not isinstance(s, dict) or "name" not in s or "category" not in s:
                _fail(sat, "a status is {name, category}")
            _pattern(s["name"], NAME, sat + "/name", "a name")
            if s["category"] not in CATEGORIES:
                _fail(sat + "/category", "must be one of %s" % ", ".join(CATEGORIES))
            if s["name"] in names:
                _fail(sat + "/name", "duplicate status name")
            names.add(s["name"])
    elif key == "default_status":
        _pattern(v, NAME, at, "a status name")
    elif key == "human_only":
        if not isinstance(v, list):
            _fail(at, "human_only is an array of status names")
        for j, s in enumerate(v):
            _pattern(s, NAME, "%s/%d" % (at, j), "a status name")
    elif key == "lease_s":
        _int_range(v, 60, 86400, at)
    elif key == "sync_before_claim":
        _bool(v, at)
    elif key == "context":
        _string(v, at)


def check_one_create_one_desc(obj):
    """Section 7: within one change, at most one create and one desc per ticket."""
    seen = set()
    for i, op in enumerate(obj["ops"]):
        if op["t"] in ("create", "desc"):
            k = (op["t"], op["ticket"])
            if k in seen:
                raise Invalid("structure", _ptr("ops", i),
                              "second %s for %s in one change" % k)
            seen.add(k)
