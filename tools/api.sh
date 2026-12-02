#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Writes the contract's public surface to contract/api.txt, so a change to it shows in a
# diff. cargo-public-api needs a nightly toolchain installed beside the stable one.
set -eu
cd "$(dirname "$0")/../contract"
export PATH="$HOME/.cargo/bin:$PATH"
cargo public-api -sss >api.txt
echo "api: contract/api.txt has $(wc -l <api.txt | tr -d ' ') lines"
