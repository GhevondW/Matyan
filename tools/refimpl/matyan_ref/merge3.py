"""Line-based 3-way merge, exactly as specified in format.md section 8.5."""

from array import array

# Section 8.5, cost bound: above this, merge3 doesn't match lines.
MAX_COST = 16777216


def lines(text):
    """A line is a maximal substring ending in LF (LF included), or the
    trailing text after the last LF if that is not empty."""
    out, start = [], 0
    while True:
        i = text.find("\n", start)
        if i < 0:
            break
        out.append(text[start:i + 1])
        start = i + 1
    if start < len(text):
        out.append(text[start:])
    return out


def matches(a, b):
    """One fixed longest common subsequence: map index in a -> index in b."""
    n, m = len(a), len(b)
    # L[i][j] = length of an LCS of a[i:] and b[j:]. Under the cost bound
    # min(n, m) <= 4096, so 16-bit cells are enough.
    L = [array("H", bytes(2 * (m + 1))) for _ in range(n + 1)]
    for i in range(n - 1, -1, -1):
        row, below = L[i], L[i + 1]
        ai = a[i]
        for j in range(m - 1, -1, -1):
            if ai == b[j]:
                row[j] = below[j + 1] + 1
            else:
                row[j] = below[j] if below[j] >= row[j + 1] else row[j + 1]
    i = j = 0
    M = {}
    while i < n and j < m:
        if a[i] == b[j]:
            M[i] = j
            i += 1
            j += 1
        elif L[i + 1][j] >= L[i][j + 1]:
            i += 1
        else:
            j += 1
    return M


def merge3(base, ours, theirs):
    """Returns (merged text, overlap). On overlap the later side (theirs) wins."""
    O, A, B = lines(base), lines(ours), lines(theirs)
    if len(O) * max(len(A), len(B)) > MAX_COST:
        # Cost bound: the first three answers are the full algorithm's too.
        if ours == theirs or theirs == base:
            return ours, False
        if ours == base:
            return theirs, False
        return theirs, True
    MA, MB = matches(O, A), matches(O, B)
    common = sorted(k for k in MA if k in MB)
    out, overlap = [], False
    o = a = b = 0
    ci = 0  # index into `common` of the smallest common key >= o
    while True:
        while o < len(O) and MA.get(o) == a and MB.get(o) == b:  # stable lines
            out.append(O[o])
            o += 1
            a += 1
            b += 1
        if o == len(O) and a == len(A) and b == len(B):
            break
        while ci < len(common) and common[ci] < o:
            ci += 1
        if ci < len(common):
            k = common[ci]
            o2, a2, b2 = k, MA[k], MB[k]
        else:
            o2, a2, b2 = len(O), len(A), len(B)
        chunk_o, chunk_a, chunk_b = O[o:o2], A[a:a2], B[b:b2]
        if chunk_a == chunk_o:
            out += chunk_b            # only theirs changed
        elif chunk_b == chunk_o:
            out += chunk_a            # only ours changed
        elif chunk_a == chunk_b:
            out += chunk_a            # both made the same change
        else:
            out += chunk_b            # overlap: the later one wins
            overlap = True
        o, a, b = o2, a2, b2
    return "".join(out), overlap
