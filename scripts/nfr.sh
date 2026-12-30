#!/bin/sh
# Reproducible NFR measurements (see examples/nfr_bench.rs). Usage: scripts/nfr.sh [records ...]
# Synthetic data in a temp dir; touches nothing outside it. Peak memory from /usr/bin/time.
set -eu
cd "$(dirname "$0")/.."
cargo build --release --example nfr_bench --bin wai >/dev/null 2>&1
BENCH=target/release/examples/nfr_bench
export WAI_BIN="$PWD/target/release/wai"
OS=$(uname -s); TIME="/usr/bin/time -l"; [ "$OS" = Linux ] && TIME="/usr/bin/time -v"
peak() { if [ "$OS" = Linux ]; then awk '/Maximum resident/{printf "%.0f MB", $6/1024}'; else awk '/maximum resident/{printf "%.0f MB", $1/1048576}'; fi; }
echo "machine: $(uname -sm), $(sysctl -n machdep.cpu.brand_string 2>/dev/null || grep -m1 'model name' /proc/cpuinfo | cut -d: -f2), rustc $(rustc --version | cut -d' ' -f2), wai $($WAI_BIN --version | cut -d' ' -f2)"
for n in ${@:-20000 100000 300000}; do
  d=$(mktemp -d); echo; echo "### $n records"; echo "| measurement | result |"; echo "| --- | --- |"
  $TIME $BENCH ingest "$d" "$n" 2>"$d/t" ; echo "| peak memory, ingest | $(peak <"$d/t") |"
  $TIME $BENCH query "$d" 2>"$d/t" ; echo "| peak memory, query/changes/graph (scoped loading) | $(peak <"$d/t") |"
  NFR_FULL=1 $TIME $BENCH query "$d" 2>"$d/t" ; echo "| peak memory, same with every event loaded (reference) | $(peak <"$d/t") |"
  rm -rf "$d"
done
d=$(mktemp -d); echo; echo "### live capture (real processes)"; echo "| measurement | result |"; echo "| --- | --- |"
$BENCH hook "$d" 400 1; rm -rf "$d"; d=$(mktemp -d)
$BENCH hook "$d" 800 8; rm -rf "$d"
d=$(mktemp -d); echo; echo "### oversize record"; echo "| measurement | result |"; echo "| --- | --- |"
$TIME $BENCH oversize "$d" 2>"$d/t"; echo "| peak memory | $(peak <"$d/t") |"; rm -rf "$d"
