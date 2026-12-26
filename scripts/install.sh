#!/usr/bin/env bash
# Build the commit at HEAD of main and install it as `hubert` on PATH.
#
# Builds in a separate git worktree (~/.cache/hubert/build) so uncommitted
# changes in the main checkout never end up in the installed binary. The
# binary goes to ~/.local/lib/hubert/, a small wrapper to ~/.local/bin/hubert
# that sets the libraries and tree-sitter runtime from the dev shell. The dev
# shell is kept as a Nix profile (a GC root), so `nix-collect-garbage` does
# not remove what the wrapper points at.
#
# Run by the git hooks in .githooks after commits and pulls on main; run it
# by hand with `scripts/install.sh`. Log: ~/.local/state/hubert/install.log
set -euo pipefail

# Git hooks export GIT_DIR, GIT_INDEX_FILE and friends; they would point the
# worktree commands below at the main checkout.
unset $(env | sed -n 's/^\(GIT_[A-Z_]*\)=.*/\1/p')

repo=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/hubert
state=${XDG_STATE_HOME:-$HOME/.local/state}/hubert
bin_dir=$HOME/.local/bin
lib_dir=$HOME/.local/lib/hubert
mkdir -p "$cache" "$state" "$bin_dir" "$lib_dir"

# One build at a time; a commit made during a build waits and builds next.
exec 9>"$cache/lock"
flock 9

commit=$(git -C "$repo" rev-parse main)
if [ -f "$lib_dir/commit" ] && [ "$(cat "$lib_dir/commit")" = "$commit" ]; then
  echo "hubert $commit is already installed"
  exit 0
fi

build=$cache/build
if [ ! -e "$build/.git" ]; then
  rm -rf "$build"
  git -C "$repo" worktree prune
  git -C "$repo" worktree add --detach "$build" "$commit"
else
  # The build tree is ours alone: drop whatever a build changed (Cargo.lock).
  git -C "$build" checkout --quiet --force --detach "$commit"
fi

echo "$(date -Is) building $commit"
profile=$state/devshell
nix develop "$build" --profile "$profile" -c bash -c '
  set -euo pipefail
  cd "$1"
  cargo build --release --bin hubert
  # Record the run-time environment the wrapper needs.
  printf "%s\n" "$LD_LIBRARY_PATH" > "$2/ld_library_path.new"
  printf "%s\n" "$HELIX_RUNTIME" > "$2/helix_runtime.new"
' _ "$build" "$lib_dir"

install -m 755 "$build/target/release/hubert" "$lib_dir/hubert.new"
mv "$lib_dir/hubert.new" "$lib_dir/hubert"
mv "$lib_dir/ld_library_path.new" "$lib_dir/ld_library_path"
mv "$lib_dir/helix_runtime.new" "$lib_dir/helix_runtime"

cat > "$bin_dir/hubert.new" <<WRAPPER
#!/usr/bin/env bash
# Installed by $repo/scripts/install.sh
lib=$lib_dir
export LD_LIBRARY_PATH="\$(cat "\$lib/ld_library_path")\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}"
export HELIX_RUNTIME="\${HELIX_RUNTIME:-\$(cat "\$lib/helix_runtime")}"
exec "\$lib/hubert" "\$@"
WRAPPER
chmod 755 "$bin_dir/hubert.new"
mv "$bin_dir/hubert.new" "$bin_dir/hubert"

echo "$commit" > "$lib_dir/commit"
echo "$(date -Is) installed hubert $commit"
