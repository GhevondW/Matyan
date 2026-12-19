"""merge3 vectors (docs/spec/testvectors/merge3/). Results come from the
algorithm of format.md 8.5; `want` pins the cases checked by hand."""

from matyan_ref.merge3 import merge3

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


def generate():
    out = []
    for name, base, ours, theirs, want, want_overlap in CASES:
        result, overlap = merge3(base, ours, theirs)
        if want is not None:
            assert (result, overlap) == (want, want_overlap), (name, result, overlap)
        out.append({"name": name, "base": base, "ours": ours, "theirs": theirs,
                    "result": result, "overlap": overlap})
    return {"merge3/merge3.json": {"cases": out}}
