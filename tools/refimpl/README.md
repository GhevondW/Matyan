# Matyan reference model (Python)

An executable model of the data format in `docs/spec/format.md`, used to generate and verify the golden test vectors in `docs/spec/testvectors/`. **It is not the product**: Matyan is the Rust workspace under `crates/`. This model exists so the spec has a second, independent reading that is short enough to review, and so the vectors come from one place.

It uses Python 3.9+ and the standard library only. Run it in isolated mode:

```sh
python3 -I tools/refimpl/vectors.py generate   # rewrite docs/spec/testvectors/** from the scenarios
python3 -I tools/refimpl/vectors.py verify     # check every vector, the schemas, and random convergence
```

Both exit 0 on success. `verify` takes a few seconds. It checks that the vector files are current, runs every vector through the model (fold vectors in the given, reverse and 20 shuffled orders and in random partitions, see `docs/spec/testvectors/README.md`), checks `docs/spec/schemas` against the vectors with a small built-in JSON Schema validator, and runs a randomized convergence check: 200 random multi-replica histories (fixed seed), each folded in random orders and partitions, must give one state dump. That check also confirms that every causality question the fold asks compares two changes that share a ticket, and that the answer matches the simulated history, which is what makes the minimal `seen` vector of section 6 exact.

## Layout

| Path | Contents |
|---|---|
| `matyan_ref/canonical.py` | 4.1 canonical JSON: a strict parser and the serializer |
| `matyan_ref/hlc.py` | 5 HLC parse, format, order, generation |
| `matyan_ref/change.py` | 3, 4.2, 4.3, 7 change IDs, file names, validation with reason codes |
| `matyan_ref/causality.py` | 6 total order, saw, observed, concurrent |
| `matyan_ref/merge3.py` | 8.5 merge3, line for line as specified |
| `matyan_ref/fold.py` | 8 the fold: existence, LWW, add-wins sets, notes, descriptions, claims, conflicts, resolution, project state |
| `matyan_ref/query.py` | 8.9, 9 settings, `next`, inbox, cycle conflicts |
| `matyan_ref/dump.py` | the canonical state dump of the vectors |
| `matyan_ref/index.py` | an incremental per-ticket refold, as an index would do it |
| `matyan_ref/sim.py` | a replica simulator: clocks with skew, the HLC and `seen` rules, syncs |
| `matyan_ref/minischema.py` | a JSON Schema subset validator, for checking the schemas |
| `scenarios/*.py` | the vector definitions, one module per category, and the random history generator |
| `vectors.py` | the `generate` / `verify` command |

Comments cite format.md section numbers. Where the model implements a reading that format.md doesn't state (yet), the code says `READING`; the list is in `docs/spec/testvectors/README.md`.

## Adding a vector

Fold and query scenarios are small histories on the simulator. For example:

```python
@scenario
def my_case():
    s, a, b = two()                        # replicas alpha and bravo
    make_ticket(s, a, A1)                  # alpha creates mt-0001
    s.sync(a, b)
    a.write(A1, [set_(T1, "status", "done")])
    b.write(B1, [set_(T1, "status", "blocked")])
    s.sync(a, b)
    return finish(s.vector("my-case", "What it shows."), check=lambda d: ...)
```

Each scenario asserts what it claims to show, so a change to the model that breaks a scenario fails `generate`. Then run `generate` and `verify`, and commit the regenerated files.
