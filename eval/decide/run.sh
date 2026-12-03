#!/usr/bin/env nix-shell
#! nix-shell -i bash -p python313 stdenv.cc.cc.lib curl
# One-command rerun of the decision-model eval. Venv, spec and model cache live in eval/decide/scratch (ignored).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
S="$HERE/scratch"
mkdir -p "$S"
export LD_LIBRARY_PATH="$(nix-build '<nixpkgs>' -A stdenv.cc.cc.lib --no-out-link)/lib"
if [ ! -x "$S/venv/bin/python" ]; then
  python3 -m venv "$S/venv"
  "$S/venv/bin/pip" install --index-url https://download.pytorch.org/whl/cpu torch
  "$S/venv/bin/pip" install --extra-index-url https://download.pytorch.org/whl/cpu strands-decider
  "$S/venv/bin/pip" uninstall -y torchvision
fi
export HF_HOME="$S/hf" OMP_NUM_THREADS=4
if [ "${1:-}" = "k" ]; then shift; exec "$S/venv/bin/python" -I "$HERE/run_k.py" "$@"; fi
if [ "${1:-}" = "xp" ]; then shift; exec "$S/venv/bin/python" -I "$HERE/run_xp.py" "$@"; fi
exec "$S/venv/bin/python" -I "$HERE/run.py" "$@"
