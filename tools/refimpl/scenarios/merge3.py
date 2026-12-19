"""merge3 vectors (docs/spec/testvectors/merge3/). Results come from the
algorithm of format.md 8.5; `want` pins the cases checked by hand."""

from matyan_ref.merge3 import lines, merge3

BASE = "one\ntwo\nthree\nfour\n"

CASES = [
    # (name, base, ours, theirs, want_result or None, want_overlap)
    ("nothing changed", BASE, BASE, BASE, BASE, False),
    ("fast-forward: ours is the base", BASE, BASE, "one\nTWO\nthree\nfour\n",
     "one\nTWO\nthree\nfour\n", False),
    ("only ours changed", BASE, "one\nTWO\nthree\nfour\n", BASE, "one\nTWO\nthree\nfour\n", False),
    ("both made the same change", BASE, "one\nTWO\nthree\nfour\n", "one\nTWO\nthree\nfour\n",
     "one\nTWO\nthree\nfour\n", False),
    ("different lines changed", BASE, "ONE\ntwo\nthree\nfour\n", "one\ntwo\nthree\nFOUR\n",
     "ONE\ntwo\nthree\nFOUR\n", False),
    ("insert at start and at end", BASE, "zero\n" + BASE, BASE + "five\n",
     "zero\n" + BASE + "five\n", False),
    ("both insert different lines at the start", BASE, "zero\n" + BASE, "nil\n" + BASE,
     "nil\n" + BASE, True),
    ("both insert the same line at the end", BASE, BASE + "five\n", BASE + "five\n",
     BASE + "five\n", False),
    ("deletion and an edit elsewhere", BASE, "one\nthree\nfour\n", "one\ntwo\nthree\nFOUR\n",
     "one\nthree\nFOUR\n", False),
    ("deletion against an edit of the same line", BASE, "one\nthree\nfour\n",
     "one\nTWO\nthree\nfour\n", "one\nTWO\nthree\nfour\n", True),
    ("edits of the same line", BASE, "one\n2\nthree\nfour\n", "one\nII\nthree\nfour\n",
     "one\nII\nthree\nfour\n", True),
    ("adjacent edits overlap", BASE, "one\nTWO\nthree\nfour\n", "one\ntwo\nTHREE\nfour\n",
     "one\ntwo\nTHREE\nfour\n", True),
    ("edits separated by a stable line", BASE, "ONE\ntwo\nthree\nfour\n", "one\ntwo\nTHREE\nfour\n",
     "ONE\ntwo\nTHREE\nfour\n", False),
    ("ours deletes everything, theirs edits", BASE, "", "one\nTWO\nthree\nfour\n",
     "one\nTWO\nthree\nfour\n", True),
    ("both delete everything", BASE, "", "", "", False),
    ("all empty", "", "", "", "", False),
    ("empty base, only theirs has text", "", "", "text\n", "text\n", False),
    ("empty base, both add different text", "", "a\n", "b\n", "b\n", True),
    ("empty base, both add the same text", "", "same\n", "same\n", "same\n", False),
    ("missing final newline on the last line", "a\nb", "a\nb\n", "A\nb", None, None),
    ("theirs removes the final newline", BASE, BASE, BASE[:-1], BASE[:-1], False),
    ("ours removes the final newline, theirs edits line one", BASE, BASE[:-1],
     "ONE\ntwo\nthree\nfour\n", "ONE\ntwo\nthree\nfour", False),
    ("both append to a last line without newline", "a\nb", "a\nb\nc", "a\nb\nd", None, None),
    ("CRLF lines differ from LF lines", "a\r\nb\r\n", "a\r\nB\r\n", "a\nb\n", None, None),
    ("repeated lines: the fixed LCS decides", "x\nx\n", "x\n", "x\nx\nx\n", None, None),
    ("repeated lines with edits", "a\nx\nb\nx\nc\n", "a\nx\nb\nc\n", "a\nx\nB\nx\nc\n", None, None),
    ("moved line", BASE, "two\none\nthree\nfour\n", "one\ntwo\nthree\nFOUR\n", None, None),
    ("non-ASCII lines", "\u0544\u0561\u057f\u0575\u0561\u0576\n--\n\u65e5\u672c\n",
     "\u0544\u0561\u057f\u0575\u0561\u0576!\n--\n\u65e5\u672c\n", "\u0544\u0561\u057f\u0575\u0561\u0576\n--\n\u65e5\u672c\u8a9e\n",
     "\u0544\u0561\u057f\u0575\u0561\u0576!\n--\n\u65e5\u672c\u8a9e\n", False),
    ("adjacent non-ASCII edits overlap", "\u0544\u0561\u057f\u0575\u0561\u0576\n\u65e5\u672c\n",
     "\u0544\u0561\u057f\u0575\u0561\u0576!\n\u65e5\u672c\n", "\u0544\u0561\u057f\u0575\u0561\u0576\n\u65e5\u672c\u8a9e\n",
     "\u0544\u0561\u057f\u0575\u0561\u0576\n\u65e5\u672c\u8a9e\n", True),
    ("single line without newline, both edit", "a", "b", "c", "c", True),
    ("blank lines are lines", "a\n\nb\n", "a\n\n\nb\n", "a\nb\n", None, None),
]


def seq(a, b):
    """The lines "a\n", "a+1\n", ..., "b-1\n"."""
    return "".join("%d\n" % i for i in range(a, b))


def expand(text):
    """A text field of cost-bound.json: a string, or a list of segments that
    are strings or {"seq": [a, b]} (see testvectors/README.md)."""
    if isinstance(text, str):
        return text
    return "".join(x if isinstance(x, str) else seq(*x["seq"]) for x in text)


def compress(text):
    """The inverse of expand: runs of consecutive number lines become seq."""
    out, lit, i = [], [], 0
    ls = text.splitlines(True)
    while i < len(ls):
        j = i
        if ls[i].endswith("\n") and ls[i][:-1].isdigit() and (ls[i] == "0\n" or ls[i][0] != "0"):
            start = int(ls[i][:-1])
            while j < len(ls) and ls[j] == "%d\n" % (start + j - i):
                j += 1
        if j - i >= 2:
            if lit:
                out.append("".join(lit))
                lit = []
            out.append({"seq": [start, start + j - i]})
            i = j
        else:
            lit.append(ls[i])
            i += 1
    if lit:
        out.append("".join(lit))
    assert expand(out) == text
    return out


N = 4097                     # 4097 x 4097 lines is over 16,777,216; 4096 x 4096 is not
EDIT0 = lambda n: "changed\n" + seq(1, n)                              # noqa: E731
EDIT4000 = lambda n: seq(0, 4000) + "also changed\n" + seq(4001, n)   # noqa: E731

BOUND_CASES = [
    # (name, base, ours, theirs, want result, want overlap)
    ("over the bound: ours equals theirs", seq(0, N), EDIT0(N), EDIT0(N), EDIT0(N), False),
    ("over the bound: theirs equals base", seq(0, N), EDIT0(N), seq(0, N), EDIT0(N), False),
    ("over the bound: ours equals base", seq(0, N), seq(0, N), EDIT4000(N), EDIT4000(N), False),
    ("over the bound: both changed, no line matching (theirs wins, overlap)",
     seq(0, N), EDIT0(N), EDIT4000(N), EDIT4000(N), True),
    ("over the bound by one longer side", seq(0, 4096), "inserted\n" + seq(0, 4096), EDIT4000(4096),
     EDIT4000(4096), True),
    ("at the bound (4096 x 4096): the full algorithm merges", seq(0, 4096), EDIT0(4096), EDIT4000(4096),
     "changed\n" + seq(1, 4000) + "also changed\n" + seq(4001, 4096), False),
]


def generate():
    bound = []
    for name, base, ours, theirs, want, want_overlap in BOUND_CASES:
        result, overlap = merge3(base, ours, theirs)
        assert (result, overlap) == (want, want_overlap), name
        bound.append({"name": name, "lines": [len(lines(base)), len(lines(ours)), len(lines(theirs))],
                      "base": compress(base), "ours": compress(ours), "theirs": compress(theirs),
                      "result": compress(result), "overlap": overlap})
    out = []
    for name, base, ours, theirs, want, want_overlap in CASES:
        result, overlap = merge3(base, ours, theirs)
        if want is not None:
            assert (result, overlap) == (want, want_overlap), (name, result, overlap)
        out.append({"name": name, "base": base, "ours": ours, "theirs": theirs,
                    "result": result, "overlap": overlap})
    return {"merge3/merge3.json": {"cases": out},
            "merge3/cost-bound.json": {"cases": bound}}
