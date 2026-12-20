#!/usr/bin/env bash
# M0 demo: the workspace builds, lints and tests on this machine, and the binary runs.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
echo "== toolchain";      rustc --version; cargo --version
echo "== fmt";            cargo fmt --all --check
echo "== clippy";         cargo clippy --workspace --all-targets -- -D warnings
echo "== tests";          cargo test --workspace --quiet
echo "== binary";         cargo run --quiet -p matyan-cli --bin matyan -- --version
if [ -f tools/refimpl/vectors.py ]; then
  echo "== golden test vectors (Python reference implementation)"
  python3 -I tools/refimpl/vectors.py verify
fi
echo "M0 demo OK"
