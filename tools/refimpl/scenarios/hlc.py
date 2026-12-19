"""HLC vectors (docs/spec/testvectors/hlc/)."""

from matyan_ref.hlc import (HLC, HLCError, MAX_COUNTER, MAX_WALL, format_hlc,
                            generate as gen, parse_hlc)

VALID = [
    "1970-01-01T00:00:00.000Z/0",
    "2026-12-20T00:01:12.004Z/3",
    "2026-12-20T00:01:12.004Z/10",
    "2024-02-29T12:00:00.500Z/0",
    "2000-02-29T23:59:59.999Z/1",
    "2026-12-31T23:59:59.999Z/4294967295",
    "9999-12-31T23:59:59.999Z/4294967295",
    "1999-12-31T23:59:59.999Z/7",
]

INVALID = [
    ("not a leap year", "2026-02-29T00:00:00.000Z/0"),
    ("1900 is not a leap year", "1900-02-29T00:00:00.000Z/0"),
    ("month 13", "2026-13-01T00:00:00.000Z/0"),
    ("month 00", "2026-00-10T00:00:00.000Z/0"),
    ("day 32", "2026-12-32T00:00:00.000Z/0"),
    ("day 00", "2026-12-00T00:00:00.000Z/0"),
    ("hour 24", "2026-12-20T24:00:00.000Z/0"),
    ("minute 60", "2026-12-20T23:60:00.000Z/0"),
    ("leap second", "2016-12-31T23:59:60.000Z/0"),
    ("lowercase z", "2026-12-20T00:01:12.004z/0"),
    ("lowercase t", "2026-12-20t00:01:12.004Z/0"),
    ("no milliseconds", "2026-12-20T00:01:12Z/0"),
    ("two-digit milliseconds", "2026-12-20T00:01:12.00Z/0"),
    ("four-digit milliseconds", "2026-12-20T00:01:12.0040Z/0"),
    ("offset instead of Z", "2026-12-20T00:01:12.004+00:00/0"),
    ("counter with leading zero", "2026-12-20T00:01:12.004Z/01"),
    ("negative counter", "2026-12-20T00:01:12.004Z/-1"),
    ("counter above 2^32-1", "2026-12-20T00:01:12.004Z/4294967296"),
    ("counter with plus", "2026-12-20T00:01:12.004Z/+1"),
    ("no counter", "2026-12-20T00:01:12.004Z"),
    ("empty counter", "2026-12-20T00:01:12.004Z/"),
    ("before 1970", "1969-12-31T23:59:59.999Z/0"),
    ("five-digit year", "10000-01-01T00:00:00.000Z/0"),
    ("space separator", "2026-12-20 00:01:12.004Z/0"),
    ("trailing space", "2026-12-20T00:01:12.004Z/0 "),
    ("full-width digits", "\uff12\uff10\uff12\uff16-12-20T00:01:12.004Z/0"),
    ("empty", ""),
]

FORMAT_INVALID = [
    ("negative wall", -1, 0),
    ("wall after 9999-12-31", MAX_WALL + 1, 0),
    ("counter above 2^32-1", 0, MAX_COUNTER + 1),
    ("negative counter", 0, -1),
]

ORDER = [
    ("2026-12-20T00:01:12.004Z/9", "2026-12-20T00:01:12.004Z/10"),   # text order disagrees
    ("2026-12-20T00:01:12.004Z/3", "2026-12-20T00:01:12.004Z/3"),
    ("2026-12-20T00:01:12.005Z/0", "2026-12-20T00:01:12.004Z/4294967295"),
    ("1999-12-31T23:59:59.999Z/0", "2000-01-01T00:00:00.000Z/0"),
    ("2026-12-20T00:01:12.004Z/100", "2026-12-20T00:01:12.004Z/20"),
]

GENERATE = [
    ("no changes held", None, 1797724872004),
    ("clock ahead of last", "2026-12-20T00:01:12.004Z/3", 1797724872005),
    ("clock equal to last wall", "2026-12-20T00:01:12.004Z/3", 1797724872004),
    ("clock behind last (skew)", "2026-12-20T00:01:12.004Z/3", 1797724800000),
    ("counter at its maximum", "2026-12-20T00:01:12.004Z/4294967295", 1797724872004),
]


def _cmp(a, b):
    return (a > b) - (a < b)


def generate():
    parse = [{"text": t, "wall": parse_hlc(t).wall, "counter": parse_hlc(t).counter} for t in VALID]
    for p in parse:
        assert format_hlc(HLC(p["wall"], p["counter"])) == p["text"]
    invalid = []
    for name, t in INVALID:
        try:
            parse_hlc(t)
            raise AssertionError("accepted: %s" % name)
        except HLCError:
            invalid.append({"name": name, "text": t})
    fmt_invalid = []
    for name, w, c in FORMAT_INVALID:
        try:
            format_hlc(HLC(w, c))
            raise AssertionError(name)
        except HLCError:
            fmt_invalid.append({"name": name, "wall": w, "counter": c})
    order = [{"a": a, "b": b, "cmp": _cmp(parse_hlc(a), parse_hlc(b))} for a, b in ORDER]
    generate_cases = []
    for name, last, now in GENERATE:
        h = gen(None if last is None else parse_hlc(last), now)
        generate_cases.append({"name": name, "last": last, "now_ms": now, "hlc": format_hlc(h)})
    return {
        "hlc/parse.json": {"cases": parse},
        "hlc/invalid.json": {"cases": invalid},
        "hlc/format-invalid.json": {"cases": fmt_invalid},
        "hlc/order.json": {"cases": order},
        "hlc/generate.json": {"cases": generate_cases},
    }
