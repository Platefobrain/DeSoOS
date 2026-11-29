#!/usr/bin/env bash
# IVRS HOST TEST: kernel/iommu/ivrs.rs (the IVRS parser) compiled for this computer and fed
# good, broken and randomly damaged tables (tests/iommu/ivrs-host.rs) – before QEMU, in seconds.
# The QEMU half is IOMMU TEST (the real table of QEMU's amd-iommu).
#
#   tests/iommu/ivrs-host.sh        (tests/test.sh runs it)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
command -v rustc >/dev/null 2>&1 || { echo "[IVRS HOST TEST] FAIL rustc not found"; exit 1; }
OUT="$ROOT/build/ivrs-host"
mkdir -p "$OUT"
rustc --edition=2024 -C overflow-checks=on -C opt-level=1 -o "$OUT/ivrs-host" tests/iommu/ivrs-host.rs
"$OUT/ivrs-host"
