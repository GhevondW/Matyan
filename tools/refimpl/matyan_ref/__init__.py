"""Matyan reference implementation (Python, standard library only).

This package is an executable model of docs/spec/format.md, used to generate
and verify the golden test vectors in docs/spec/testvectors/. It is not the
product: the product is the Rust workspace under crates/.

Modules, in the order of format.md:
  canonical  4.1   canonical JSON: strict parser and serializer
  hlc        5     hybrid logical clock: parse, format, order, generate
  change     4.2-4.3, 7   change objects, change IDs, file names, validation
  causality  6     total order, seen, saw, observed, concurrent
  merge3     8.5   line-based 3-way merge
  fold       8     the fold
  query      8.9, 9   query-time views: next, inbox, cycles
  dump       testvectors/README.md   the canonical state dump
  index      8     incremental per-ticket refold (what an index does)
  sim        -     a tiny simulator of replicas, used to build fold vectors
  minischema -     a small JSON Schema subset validator, used to check
                   docs/spec/schemas against the vectors
"""
