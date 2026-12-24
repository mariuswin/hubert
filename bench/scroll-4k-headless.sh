#!/usr/bin/env bash
# Scroll benchmark on a virtual 3840x2160 @ 120 Hz output.
#
# Starts a nested headless sway (no window appears on your desktop), runs
# `hubert --bench-scroll` on a generated 100,000-line file at scale 1 and
# scale 2, writes the reports to bench/results/, and stops the sway it
# started. Run inside the dev shell:
#
#   nix develop -c bench/scroll-4k-headless.sh
#
# BENCH_FILE=path benchmarks that file instead (for example a large source
# file with syntax highlighting); its reports get the file name as a tag.
#
# Needs a GPU usable by Vulkan; sway and grim come from nixpkgs.
set -euo pipefail

cd "$(dirname "$0")/.."
root=$PWD
out_dir=$root/bench/results
mkdir -p "$out_dir"
work=$(mktemp -d /tmp/hubert-bench.XXXXXX)
lines=${LINES_TO_GENERATE:-100000}

cargo build --release -p hubert --bins
if [ -n "${BENCH_FILE:-}" ]; then
  file=$(realpath "$BENCH_FILE")
  tag=-$(basename "$file" | tr . -)
else
  file=$work/text.txt
  tag=
  ./target/release/hubert-gen-text "$file" "$lines"
fi

cat > "$work/sway.conf" <<'EOF'
output HEADLESS-1 mode 3840x2160@120Hz scale 1 position 0 0
default_border none
EOF

sway_bin=$(nix build --no-link --print-out-paths nixpkgs#sway)/bin
before=$(ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' || true)
env -u DISPLAY -u WAYLAND_DISPLAY WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
  "$sway_bin/sway" -c "$work/sway.conf" > "$work/sway.log" 2>&1 &
sway_pid=$!
trap 'kill "$sway_pid" 2>/dev/null || true' EXIT

display=
for _ in $(seq 1 100); do
  for s in $(ls "$XDG_RUNTIME_DIR" | grep -E '^wayland-[0-9]+$' || true); do
    grep -qx "$s" <<<"$before" || display=$s
  done
  [ -n "$display" ] && break
  sleep 0.1
done
[ -n "$display" ] || { echo "nested sway did not start, see $work/sway.log" >&2; exit 1; }
swaysock=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*."$sway_pid".sock 2>/dev/null || ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | tail -1)

stamp=$(date +%Y-%m-%d)
for scale in 1 2; do
  SWAYSOCK=$swaysock "$sway_bin/swaymsg" "output HEADLESS-1 mode 3840x2160@120Hz scale $scale" > /dev/null
  sleep 0.5
  env -u DISPLAY WAYLAND_DISPLAY="$display" ./target/release/hubert "$file" \
    --fullscreen --bench-scroll --bench-out "$out_dir/$stamp-4k-scale$scale$tag.txt"
done
echo "reports in $out_dir"
