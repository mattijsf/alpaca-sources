#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The gate before a push: formatting, lints with warnings as errors, the docs and their
# links, and every test. A check whose tool is not installed is skipped and named.
set -eu
cd "$(dirname "$0")/.."
# rustup's toolchain, not another cargo on the PATH
export PATH="$HOME/.cargo/bin:$PATH"

cargo fmt --all -- --check
cargo clippy --workspace --release --all-targets -- -D warnings
# the contract without the desktop's transport builds for every system
cargo clippy -p alpaca-sources --release --no-default-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --quiet
cargo test --workspace --release

missing=""
if command -v cargo-machete >/dev/null 2>&1; then cargo machete; else missing="$missing cargo-machete"; fi
if command -v typos >/dev/null 2>&1; then typos; else missing="$missing typos"; fi
if command -v shellcheck >/dev/null 2>&1; then shellcheck tools/*.sh; else missing="$missing shellcheck"; fi
if [ -n "$missing" ]; then
    echo "gate: not installed, so not checked:$missing"
fi
echo "gate: passed"
