"""Canonical JSON vectors (docs/spec/testvectors/canonical/)."""

from matyan_ref import canonical

ACCEPT = [
    # (name, input text) -- the expected canonical text is computed and stored.
    ("empty object", "{}"),
    ("empty array", "[]"),
    ("literals", "[true,false,null]"),
    ("zero", "0"),
    ("negative", "-1"),
    ("max safe integer", "9007199254740991"),
    ("min safe integer", "-9007199254740991"),
    ("key order by bytes", '{"b":1,"a":2,"B":3,"_":4,"1":5,"":6,"aa":7,"a_":8,"~":9}'),
    ("nested key order", '{"z":{"y":1,"x":[{"b":1,"a":2}]},"a":null}'),
    ("whitespace removed", ' {\n  "a" : [ 1 , 2 ] ,\t"b":{ } }\r\n'),
    ("simple escapes", r'"\" \\ \/ \b \f \n \r \t"'),
    ("control characters", r'"\u0000 \u0001 \u001f \u000b \u001F \u0008"'),
    ("escaped ASCII is written literally", r'"\u0041\u007a\u0020"'),
    ("DEL and C1 controls are literal", '"\u007f\u0080\u009f"'),
    ("line and paragraph separators are literal", '"\u2028\u2029"'),
    ("BOM inside a string is literal", '"\ufeff"'),
    ("non-ASCII literal", '"Matenadaran \u0544\u0561\u057f\u0565\u0576 \u65e5\u672c \u00e9"'),
    ("escaped non-ASCII becomes literal", r'"\u00e9\u0544"'),
    ("surrogate pair escape becomes a 4-byte character", r'"\ud83d\ude00"'),
    ("astral character literal", '"\U0001f600"'),
    ("64 levels of nesting around a scalar", "[" * 64 + "1" + "]" * 64),
    ("uppercase hex in escapes", r'"\u00E9\uD83D\uDE00"'),
    ("an already canonical change object",
     '{"actor":{"kind":"agent","machine":"laptop","name":"claude-code"},"hlc":"2026-12-20T00:01:12.004Z/0",'
     '"ops":[{"t":"create","ticket":"mt-7f3k9"}],"replica":"k3m9x2q7pa","seen":{},"v":1}'),
    ("64 levels of nesting", "[" * 64 + "]" * 64),
    ("63 arrays around an object", "[" * 63 + "{}" + "]" * 63),
]

REJECT = [
    # (name, input bytes, code)
    ("not UTF-8", b'"\xc3("', "encoding"),
    ("overlong encoding", b'"\xc0\xaf"', "encoding"),
    ("UTF-8 encoded surrogate", b'"\xed\xa0\x80"', "encoding"),
    ("truncated sequence", b'"\xe2\x82"', "encoding"),
    ("0xFF byte", b'"\xff"', "encoding"),
    ("lone high surrogate escape", rb'"\ud800"', "encoding"),
    ("lone low surrogate escape", rb'"\udc00"', "encoding"),
    ("high surrogate escape followed by a non-surrogate", rb'"\ud800\u0041"', "encoding"),
    ("byte-order mark", b"\xef\xbb\xbf{}", "syntax"),
    ("empty input", b"", "syntax"),
    ("only whitespace", b" \n", "syntax"),
    ("unterminated object", b"{", "syntax"),
    ("trailing comma in array", b"[1,]", "syntax"),
    ("trailing comma in object", b'{"a":1,}', "syntax"),
    ("leading zero", b"01", "syntax"),
    ("plus sign", b"+1", "syntax"),
    ("fraction without digits", b"1.", "syntax"),
    ("leading dot", b".5", "syntax"),
    ("NaN", b"NaN", "syntax"),
    ("Infinity", b"Infinity", "syntax"),
    ("single quotes", b"'a'", "syntax"),
    ("raw control character in a string", b'"a\x01b"', "syntax"),
    ("raw line feed in a string", b'"a\nb"', "syntax"),
    ("two values", b"{}{}", "syntax"),
    ("truncated literal", b"tru", "syntax"),
    ("unknown escape", rb'"\x41"', "syntax"),
    ("short unicode escape", rb'"\u00e"', "syntax"),
    ("unquoted key", b"{a:1}", "syntax"),
    ("comment", b"{} // x", "syntax"),
    ("65 levels of nesting", b"[" * 65 + b"]" * 65, "depth"),
    ("duplicate key", b'{"a":1,"a":1}', "duplicate_key"),
    ("duplicate key after unescaping", rb'{"a":1,"\u0061":2}', "duplicate_key"),
    ("nested duplicate key", b'{"x":{"k":1,"k":2}}', "duplicate_key"),
    ("non-ASCII key", '{"\u00e9":1}'.encode(), "key"),
    ("escaped non-ASCII key", rb'{"\u00e9":1}', "key"),
    ("integral fraction", b"1.0", "number"),
    ("fraction", b"1.5", "number"),
    ("exponent", b"1e2", "number"),
    ("uppercase exponent", b"1E2", "number"),
    ("zero with exponent", b"0e0", "number"),
    ("negative zero", b"-0", "number"),
    ("negative zero fraction", b"-0.0", "number"),
    ("above max safe integer", b"9007199254740992", "number"),
    ("below min safe integer", b"-9007199254740992", "number"),
    ("huge integer", b"12345678901234567890", "number"),
    ("huge exponent", b"1e400", "number"),
]


def _input(b):
    """Store bytes as text when they are valid UTF-8 without lone surrogates."""
    try:
        return {"input": b.decode("utf-8")}
    except UnicodeDecodeError:
        return {"input_hex": b.hex()}


def generate():
    accept = []
    for name, text in ACCEPT:
        data = text.encode("utf-8")
        out = canonical.dumps(canonical.loads(data))
        accept.append(dict(_input(data), name=name, canonical=out,
                           input_is_canonical=(out.encode("utf-8") == data)))
    reject = []
    for name, data, code in REJECT:
        try:
            canonical.loads(data)
            raise AssertionError("accepted: %s" % name)
        except canonical.CanonicalError as e:
            assert e.code == code, (name, e.code, code)
        reject.append(dict(_input(data), name=name, error=code))
    return {"canonical/accept.json": {"cases": accept},
            "canonical/reject.json": {"cases": reject}}
