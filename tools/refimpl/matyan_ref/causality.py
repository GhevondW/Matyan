"""Order and causality (format.md section 6)."""

# A test hook: when set to a callable, every `saw(b, a)` call reports the
# pair. The randomized check uses it to prove that the fold only compares
# changes that share a ticket, which is what makes a minimal `seen` exact.
SAW_HOOK = None


def sort_changes(changes):
    """Total order: by hlc, then replica (bytes), then change ID (bytes)."""
    return sorted(changes, key=lambda c: c.sort_key)


def sort_ops(ops):
    """Ops follow their change's total order, then their index in the array."""
    return sorted(ops, key=lambda o: o.sort_key)


def saw(b, a):
    """Change b saw change a (a != b).

    Same replica: a's HLC is less than b's. Otherwise b.seen[a.replica]
    exists and a's HLC is less than or equal to it."""
    if SAW_HOOK is not None:
        SAW_HOOK(b, a)
    if a.id == b.id:
        return False
    if a.replica == b.replica:
        return a.hlc < b.hlc
    s = b.seen.get(a.replica)
    return s is not None and a.hlc <= s


def concurrent(a, b):
    """Neither change saw the other."""
    return not saw(a, b) and not saw(b, a)


def observed(y, x):
    """Op y observed op x: y's change saw x's change, or both are in the same
    change and y comes later in the array."""
    if y.change.id == x.change.id:
        return y.index > x.index
    return saw(y.change, x.change)
