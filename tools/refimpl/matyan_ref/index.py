"""An incremental index: ingest changes one at a time, refold only what they
touch (format.md section 8: tickets are independent).

This is what a real index does (the SQLite index of the product). The test
harness feeds changes to it in many orders and partitions and checks that
the dump always equals the batch fold of the whole set.
"""

from collections import defaultdict

from .fold import State, fold_project, fold_ticket


class Index:
    def __init__(self):
        self.changes = {}                       # change ID -> Change
        self._ticket_ops = defaultdict(list)    # ticket -> ops naming it
        self._project_ops = []
        self.tickets = {}                       # ticket -> TicketState
        self.project = fold_project([])

    def ingest(self, changes):
        """Add changes (in any order, duplicates ignored); refold what they touch."""
        touched, project = set(), False
        for c in changes:
            if c.id in self.changes:
                continue
            self.changes[c.id] = c
            for op in c.ops:
                if op.ticket is not None:
                    self._ticket_ops[op.ticket].append(op)
                    touched.add(op.ticket)
                else:
                    self._project_ops.append(op)
                    project = True
        for t in touched:
            self.tickets[t] = fold_ticket(t, self._ticket_ops[t])
        if project:
            self.project = fold_project(self._project_ops)

    def state(self):
        return State(dict(self.tickets), self.project)
