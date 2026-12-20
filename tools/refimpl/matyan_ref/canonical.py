"""Canonical JSON (format.md section 4.1).

Two functions matter:

  dumps(value) -> str      the canonical text of a value
  loads(data)  -> value    a strict parser: RFC 8259 JSON plus the
                           restrictions of section 4.1

`loads` accepts any RFC 8259 text that only uses values canonical JSON can
represent (it allows insignificant whitespace, escapes, any key order). A
document is canonical when dumps(loads(data)) reproduces it byte for byte.

Errors carry one of these codes (defined in docs/spec/testvectors/README.md):

  encoding       bytes are not UTF-8, or a string escape is a lone surrogate
  syntax         not RFC 8259 JSON (includes a byte-order mark, trailing data)
  depth          arrays and objects nest deeper than MAX_DEPTH
  duplicate_key  an object has the same key twice (after unescaping)
  key            an object key is not ASCII
  number         a number with a fraction or exponent, -0, or out of range
  not_canonical  valid, but the bytes are not the canonical serialization
"""

MAX_INT = 2 ** 53 - 1

# Section 4.1: arrays and objects nest at most 64 deep; the top-level value
# is depth 1. (Implementations whose parser has another recursion limit,
# like serde_json's 128, must enforce this one.)
MAX_DEPTH = 64

_WS = " \t\n\r"
_SIMPLE_ESCAPES = {'"': '"', "\\": "\\", "/": "/", "b": "\b", "f": "\f",
                   "n": "\n", "r": "\r", "t": "\t"}
# Section 4.1: control characters use the short escapes where they exist.
_SHORT_OUT = {"\b": "\\b", "\t": "\\t", "\n": "\\n", "\f": "\\f", "\r": "\\r"}


class CanonicalError(ValueError):
    def __init__(self, code, detail):
        super().__init__("%s: %s" % (code, detail))
        self.code = code
        self.detail = detail


# ---------------------------------------------------------------- serializer

def dumps(value):
    """Canonical JSON text of `value` (section 4.1)."""
    out = []
    _write(value, out, 1, MAX_DEPTH)
    return "".join(out)


def dumps_unbounded(value):
    """`dumps` without the nesting limit: for the state dump, whose values sit 2 to 4 levels
    deeper than in their change files (testvectors/README.md, "The state dump")."""
    out = []
    _write(value, out, 1, None)
    return "".join(out)


def dumpb(value):
    """Canonical JSON bytes of `value` (UTF-8, no BOM, no final line feed)."""
    return dumps(value).encode("utf-8")


def _write(v, out, depth, limit):
    # Only arrays and objects count toward the nesting limit (format.md 4.1).
    if isinstance(v, (list, tuple, dict)) and limit is not None and depth > limit:
        raise CanonicalError("depth", "nesting deeper than %d" % MAX_DEPTH)
    if v is None:
        out.append("null")
    elif v is True:
        out.append("true")
    elif v is False:
        out.append("false")
    elif isinstance(v, int):
        if not -MAX_INT <= v <= MAX_INT:
            raise CanonicalError("number", "integer out of range: %d" % v)
        out.append(str(v))
    elif isinstance(v, float):
        raise CanonicalError("number", "floats are not allowed")
    elif isinstance(v, str):
        _write_string(v, out)
    elif isinstance(v, (list, tuple)):
        out.append("[")
        for i, item in enumerate(v):
            if i:
                out.append(",")
            _write(item, out, depth + 1, limit)
        out.append("]")
    elif isinstance(v, dict):
        for k in v:
            if not isinstance(k, str):
                raise CanonicalError("key", "object key is not a string")
            if not k.isascii():
                raise CanonicalError("key", "object key is not ASCII: %r" % k)
        out.append("{")
        # ASCII keys: code point order == byte order == UTF-16 order (4.1).
        for i, k in enumerate(sorted(v)):
            if i:
                out.append(",")
            _write_string(k, out)
            out.append(":")
            _write(v[k], out, depth + 1, limit)
        out.append("}")
    else:
        raise TypeError("not a JSON value: %r" % (v,))


def _write_string(s, out):
    out.append('"')
    for ch in s:
        o = ord(ch)
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif o < 0x20:
            out.append(_SHORT_OUT.get(ch) or "\\u%04x" % o)
        elif 0xD800 <= o <= 0xDFFF:
            # Cannot be written literally in UTF-8.
            raise CanonicalError("encoding", "lone surrogate U+%04X" % o)
        else:
            out.append(ch)  # everything else literally, including non-ASCII
    out.append('"')


# -------------------------------------------------------------------- parser

def loads(data):
    """Parse bytes strictly. Returns the value or raises CanonicalError."""
    if isinstance(data, str):
        text = data
    else:
        try:
            text = bytes(data).decode("utf-8")  # strict: no surrogates, no overlongs
        except UnicodeDecodeError as e:
            raise CanonicalError("encoding", "not UTF-8: %s" % e.reason)
    p = _Parser(text)
    p.ws()
    value = p.value(1)
    p.ws()
    if p.i != len(text):
        raise p.error("syntax", "trailing data")
    return value


def is_canonical_file(data):
    """Section 4.3: bytes == canonical(parse(bytes)) + LF. Returns the value."""
    value = loads(data)
    if dumpb(value) + b"\n" != bytes(data):
        raise CanonicalError("not_canonical", "bytes are not canonical JSON + LF")
    return value


class _Parser:
    def __init__(self, text):
        self.s = text
        self.i = 0

    def error(self, code, detail):
        return CanonicalError(code, "%s at offset %d" % (detail, self.i))

    def ws(self):
        while self.i < len(self.s) and self.s[self.i] in _WS:
            self.i += 1

    def peek(self):
        return self.s[self.i] if self.i < len(self.s) else ""

    def value(self, depth):
        c = self.peek()
        if c == "{":
            return self.obj(depth)
        if c == "[":
            return self.arr(depth)
        if c == '"':
            return self.string()
        if c == "-" or "0" <= c <= "9":
            return self.number()
        for lit, val in (("true", True), ("false", False), ("null", None)):
            if self.s.startswith(lit, self.i):
                self.i += len(lit)
                return val
        raise self.error("syntax", "unexpected character %r" % c if c else "unexpected end")

    def obj(self, depth):
        if depth > MAX_DEPTH:
            raise self.error("depth", "nesting deeper than %d" % MAX_DEPTH)
        self.i += 1
        result = {}
        self.ws()
        if self.peek() == "}":
            self.i += 1
            return result
        while True:
            self.ws()
            if self.peek() != '"':
                raise self.error("syntax", "expected a string key")
            key = self.string()
            if not key.isascii():
                raise self.error("key", "object key is not ASCII")
            if key in result:
                raise self.error("duplicate_key", "duplicate key %r" % key)
            self.ws()
            if self.peek() != ":":
                raise self.error("syntax", "expected ':'")
            self.i += 1
            self.ws()
            result[key] = self.value(depth + 1)
            self.ws()
            c = self.peek()
            self.i += 1
            if c == "}":
                return result
            if c != ",":
                self.i -= 1
                raise self.error("syntax", "expected ',' or '}'")

    def arr(self, depth):
        if depth > MAX_DEPTH:
            raise self.error("depth", "nesting deeper than %d" % MAX_DEPTH)
        self.i += 1
        result = []
        self.ws()
        if self.peek() == "]":
            self.i += 1
            return result
        while True:
            self.ws()
            result.append(self.value(depth + 1))
            self.ws()
            c = self.peek()
            self.i += 1
            if c == "]":
                return result
            if c != ",":
                self.i -= 1
                raise self.error("syntax", "expected ',' or ']'")

    def string(self):
        self.i += 1  # opening quote
        out = []
        s = self.s
        while True:
            if self.i >= len(s):
                raise self.error("syntax", "unterminated string")
            c = s[self.i]
            if c == '"':
                self.i += 1
                return "".join(out)
            if c == "\\":
                self.i += 1
                e = s[self.i] if self.i < len(s) else ""
                if e in _SIMPLE_ESCAPES:
                    out.append(_SIMPLE_ESCAPES[e])
                    self.i += 1
                elif e == "u":
                    out.append(self.unicode_escape())
                else:
                    raise self.error("syntax", "bad escape")
            elif ord(c) < 0x20:
                raise self.error("syntax", "raw control character in string")
            else:
                out.append(c)
                self.i += 1

    def hex4(self):
        h = self.s[self.i + 1:self.i + 5]
        if len(h) != 4 or any(ch not in "0123456789abcdefABCDEF" for ch in h):
            raise self.error("syntax", "bad \\u escape")
        self.i += 5
        return int(h, 16)

    def unicode_escape(self):
        cp = self.hex4()
        if 0xD800 <= cp <= 0xDBFF:  # high surrogate: a low one must follow
            if self.s.startswith("\\u", self.i):
                save = self.i
                self.i += 1
                lo = self.hex4()
                if 0xDC00 <= lo <= 0xDFFF:
                    return chr(0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00))
                self.i = save
            raise self.error("encoding", "lone surrogate escape")
        if 0xDC00 <= cp <= 0xDFFF:
            raise self.error("encoding", "lone surrogate escape")
        return chr(cp)

    def number(self):
        s, start = self.s, self.i
        if self.peek() == "-":
            self.i += 1
        if self.peek() == "0":
            self.i += 1
        elif "1" <= self.peek() <= "9":
            while "0" <= self.peek() <= "9":
                self.i += 1
        else:
            raise self.error("syntax", "bad number")
        frac = exp = False
        if self.peek() == ".":
            self.i += 1
            if not "0" <= self.peek() <= "9":
                raise self.error("syntax", "bad fraction")
            while "0" <= self.peek() <= "9":
                self.i += 1
            frac = True
        if self.peek() in ("e", "E"):
            self.i += 1
            if self.peek() in ("+", "-"):
                self.i += 1
            if not "0" <= self.peek() <= "9":
                raise self.error("syntax", "bad exponent")
            while "0" <= self.peek() <= "9":
                self.i += 1
            exp = True
        token = s[start:self.i]
        # Section 4.1: integers only, no fraction, no exponent, no -0, |n| <= 2^53-1.
        if frac or exp:
            raise self.error("number", "not an integer: %s" % token)
        if token == "-0":
            raise self.error("number", "-0 is not allowed")
        n = int(token)
        if not -MAX_INT <= n <= MAX_INT:
            raise self.error("number", "integer out of range: %s" % token)
        return n
