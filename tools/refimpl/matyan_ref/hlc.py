"""Hybrid logical clock (format.md section 5).

An HLC is a pair (wall, counter). Python tuples compare element by element,
numerically, which is exactly the order of section 5: by wall, then counter.
"""

import datetime
import re
from collections import namedtuple

MIN_WALL = 0                      # 1970-01-01T00:00:00.000Z
MAX_WALL = 253402300799999        # 9999-12-31T23:59:59.999Z
MAX_COUNTER = 2 ** 32 - 1

_EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
# [0-9], not \d: \d matches non-ASCII digits in Python.
_TEXT = re.compile(
    r"([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{3})Z"
    r"/(0|[1-9][0-9]*)")


class HLCError(ValueError):
    pass


class HLC(namedtuple("HLC", "wall counter")):
    __slots__ = ()

    def __str__(self):
        return format_hlc(self)


def check(h):
    """Raise HLCError unless h is in range (section 5)."""
    wall, counter = h
    if not (isinstance(wall, int) and not isinstance(wall, bool) and MIN_WALL <= wall <= MAX_WALL):
        raise HLCError("wall out of range: %r" % (wall,))
    if not (isinstance(counter, int) and not isinstance(counter, bool) and 0 <= counter <= MAX_COUNTER):
        raise HLCError("counter out of range: %r" % (counter,))
    return HLC(wall, counter)


def wall_to_datetime(wall):
    return _EPOCH + datetime.timedelta(milliseconds=wall)


def format_wall(wall):
    """`YYYY-MM-DDTHH:MM:SS.mmmZ` for a wall time in ms."""
    d = wall_to_datetime(wall)
    return "%04d-%02d-%02dT%02d:%02d:%02d.%03dZ" % (
        d.year, d.month, d.day, d.hour, d.minute, d.second, d.microsecond // 1000)


def format_hlc(h):
    """Text form (section 5): `YYYY-MM-DDTHH:MM:SS.mmmZ/<counter>`."""
    h = check(h)
    return "%s/%d" % (format_wall(h.wall), h.counter)


def parse_hlc(text):
    """Parse the text form strictly. Calendar dates must exist; no leap seconds."""
    if not isinstance(text, str):
        raise HLCError("not a string")
    m = _TEXT.fullmatch(text)
    if not m:
        raise HLCError("not of the form YYYY-MM-DDTHH:MM:SS.mmmZ/<counter>: %r" % text)
    year, month, day, hour, minute, second, milli = (int(g) for g in m.groups()[:7])
    try:
        d = datetime.datetime(year, month, day, hour, minute, second, milli * 1000,
                              tzinfo=datetime.timezone.utc)
    except ValueError as e:
        raise HLCError("not a valid date or time: %s" % e)
    delta = d - _EPOCH
    wall = (delta.days * 86400 + delta.seconds) * 1000 + delta.microseconds // 1000
    return check((wall, int(m.group(8))))


def generate(last, now_ms):
    """Section 5, generation. `last` is the greatest HLC held, or None.

    (now, 0) if now > last.wall, else (last.wall, last.counter + 1).
    Not in format.md (proposed in the report): when last.counter is already
    MAX_COUNTER, the next HLC is (last.wall + 1, 0), which is still greater.
    """
    if last is None or now_ms > last.wall:
        return check((now_ms, 0))
    if last.counter == MAX_COUNTER:
        return check((last.wall + 1, 0))
    return check((last.wall, last.counter + 1))
