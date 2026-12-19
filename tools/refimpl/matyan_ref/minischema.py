"""A small JSON Schema (draft 2020-12) validator for the subset that
docs/spec/schemas uses, so `verify` can check the schemas against the
vectors without third-party packages. It refuses keywords it doesn't know,
so a schema can't silently use something this checker ignores.

Regex note: patterns are ECMA-262 in JSON Schema. Python's `re` agrees on
the constructs the schemas use, except that `$` also matches before a final
newline in Python; patterns are translated so `$` means end of string.
"""

import json
import os
import re

KNOWN = {"$schema", "$id", "$defs", "$comment", "title", "description", "$ref", "type",
         "enum", "const", "pattern", "minLength", "maxLength", "minimum", "maximum",
         "minItems", "maxItems", "items", "required", "properties", "additionalProperties",
         "propertyNames", "allOf", "anyOf", "oneOf", "not", "if", "then", "else"}


class SchemaError(Exception):
    pass


def _ecma_to_python(p):
    """Replace a bare `$` (outside classes, unescaped) by `\\Z`."""
    out, i, in_class = [], 0, False
    while i < len(p):
        c = p[i]
        if c == "\\":
            out.append(p[i:i + 2])
            i += 2
            continue
        if in_class:
            in_class = c != "]"
        elif c == "[":
            in_class = True
        elif c == "$":
            c = r"\Z"
        out.append(c)
        i += 1
    return "".join(out)


def json_equal(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return isinstance(a, bool) and isinstance(b, bool) and a == b
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(json_equal(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(json_equal(x, y) for x, y in zip(a, b))
    return type(a) is type(b) and a == b


def _is_type(v, t):
    return {
        "object": isinstance(v, dict), "array": isinstance(v, list), "string": isinstance(v, str),
        "boolean": isinstance(v, bool), "null": v is None,
        "integer": isinstance(v, int) and not isinstance(v, bool),
        "number": isinstance(v, (int, float)) and not isinstance(v, bool),
    }[t]


class Registry:
    def __init__(self, root):
        self.root = root
        self.docs = {}
        self.regex = {}

    def doc(self, path):
        path = os.path.normpath(path)
        if path not in self.docs:
            with open(path, encoding="utf-8") as f:
                self.docs[path] = json.load(f)
        return self.docs[path]

    def for_file(self, rel):
        return Validator(self, os.path.join(self.root, rel))

    def resolve(self, ref, base):
        file_part, _, frag = ref.partition("#")
        path = os.path.normpath(os.path.join(os.path.dirname(base), file_part)) if file_part else base
        node = self.doc(path)
        for tok in [t for t in frag.split("/") if t]:
            node = node[tok.replace("~1", "/").replace("~0", "~")]
        return node, path

    def pattern(self, p):
        if p not in self.regex:
            self.regex[p] = re.compile(_ecma_to_python(p))
        return self.regex[p]


class Validator:
    def __init__(self, registry, path):
        self.reg = registry
        self.path = os.path.normpath(path)

    def validate(self, instance):
        errors = []
        self._check(self.reg.doc(self.path), instance, self.path, "", errors)
        return errors

    def _check(self, s, v, base, at, errors):
        if s is True:
            return
        if s is False:
            errors.append("%s: false schema" % at)
            return
        unknown = set(s) - KNOWN
        if unknown:
            raise SchemaError("%s: unsupported keywords %s" % (base, sorted(unknown)))
        err = lambda msg: errors.append("%s: %s" % (at or "/", msg))  # noqa: E731
        if "$ref" in s:
            target, tbase = self.reg.resolve(s["$ref"], base)
            self._check(target, v, tbase, at, errors)
        if "type" in s:
            types = s["type"] if isinstance(s["type"], list) else [s["type"]]
            if not any(_is_type(v, t) for t in types):
                err("not of type %s" % s["type"])
                return
        if "const" in s and not json_equal(v, s["const"]):
            err("not %r" % (s["const"],))
        if "enum" in s and not any(json_equal(v, e) for e in s["enum"]):
            err("not one of %r" % (s["enum"],))
        if isinstance(v, str):
            if "minLength" in s and len(v) < s["minLength"]:
                err("shorter than %d" % s["minLength"])
            if "maxLength" in s and len(v) > s["maxLength"]:
                err("longer than %d" % s["maxLength"])
            if "pattern" in s and not self.reg.pattern(s["pattern"]).search(v):
                err("does not match %s" % s["pattern"])
        if _is_type(v, "number"):
            if "minimum" in s and v < s["minimum"]:
                err("below %d" % s["minimum"])
            if "maximum" in s and v > s["maximum"]:
                err("above %d" % s["maximum"])
        if isinstance(v, list):
            if "minItems" in s and len(v) < s["minItems"]:
                err("fewer than %d items" % s["minItems"])
            if "maxItems" in s and len(v) > s["maxItems"]:
                err("more than %d items" % s["maxItems"])
            if "items" in s:
                for i, item in enumerate(v):
                    self._check(s["items"], item, base, "%s/%d" % (at, i), errors)
        if isinstance(v, dict):
            for k in s.get("required", []):
                if k not in v:
                    err("missing %s" % k)
            props = s.get("properties", {})
            for k, sub in props.items():
                if k in v:
                    self._check(sub, v[k], base, "%s/%s" % (at, k), errors)
            if "additionalProperties" in s:
                for k in v:
                    if k not in props:
                        self._check(s["additionalProperties"], v[k], base, "%s/%s" % (at, k), errors)
            if "propertyNames" in s:
                for k in v:
                    self._check(s["propertyNames"], k, base, "%s/<%s>" % (at, k), errors)
        for sub in s.get("allOf", []):
            self._check(sub, v, base, at, errors)
        if "anyOf" in s:
            if not any(not self._sub(sub, v, base, at) for sub in s["anyOf"]):
                err("matches none of anyOf")
        if "oneOf" in s:
            n = sum(1 for sub in s["oneOf"] if not self._sub(sub, v, base, at))
            if n != 1:
                err("matches %d of oneOf" % n)
        if "not" in s and not self._sub(s["not"], v, base, at):
            err("matches a 'not' schema")
        if "if" in s:
            if not self._sub(s["if"], v, base, at):
                if "then" in s:
                    self._check(s["then"], v, base, at, errors)
            elif "else" in s:
                self._check(s["else"], v, base, at, errors)

    def _sub(self, s, v, base, at):
        errors = []
        self._check(s, v, base, at, errors)
        return errors


# --------------------------------------------------------------- self test

MANIFESTS_VALID = [
    {"matyan": 1, "project": "matyan", "prefix": "mt", "data": "branch:matyan-data"},
    {"matyan": 1, "project": "a", "prefix": "a", "data": "branch:team/matyan.data", "x": {"kept": 1}},
    {"matyan": 1, "project": "matyan-2", "prefix": "m2", "data": "repo:git@github.com:me/data.git#projects/matyan"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:https://example.com/data.git#."},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:https://h/x#frag.git#p"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "dir:.matyan-data"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "dir:../shared/data"},
]
MANIFESTS_INVALID = [
    {"matyan": 2, "project": "p", "prefix": "p", "data": "dir:d"},
    {"matyan": 1, "project": "Matyan", "prefix": "p", "data": "dir:d"},
    {"matyan": 1, "project": "-p", "prefix": "p", "data": "dir:d"},
    {"matyan": 1, "project": "p", "prefix": "m-t", "data": "dir:d"},
    {"matyan": 1, "project": "p", "prefix": "abcdefghi", "data": "dir:d"},
    {"matyan": 1, "project": "p", "prefix": "p"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "s3:bucket"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:-x"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:a..b"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:a.lock"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:a/"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:.hidden"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:a b"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "branch:a@{1}"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:x#../up"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:x#a/../b"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:x#/abs"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:x#"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:#p"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "repo:https://h/x.git"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "dir:/abs"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "dir:C:\\x"},
    {"matyan": 1, "project": "p", "prefix": "p", "data": "dir:"},
]


def self_test(registry, rep):
    """Sanity checks of the manifest schema, reported under `schemas`."""
    m = registry.for_file("manifest.schema.json")
    for doc in MANIFESTS_VALID:
        errs = m.validate(doc)
        rep.ok("schemas") if not errs else rep.fail("schemas", "manifest %r" % doc, errs)
    for doc in MANIFESTS_INVALID:
        errs = m.validate(doc)
        rep.ok("schemas") if errs else rep.fail("schemas", "manifest %r" % doc, "accepted")
