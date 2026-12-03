#!/usr/bin/env nix-shell
#! nix-shell -i bash -p bash bubblewrap coreutils
# Run a witness's agent process isolated, for witnesses to share:
#   sandbox.sh <workdir> [--setenv NAME VALUE]... -- <command...>
# The process sees: /nix (read-only), /etc (read-only, for TLS certificates and DNS; the shell
# profiles /etc/profile, /etc/bashrc and /etc/set-environment are blanked), <workdir>
# read-write as its cwd, $CLFL_AGENT_HOME read-write as HOME, $CLFL_AGENT_BIN read-only as the whole
# PATH, and each dir in $CLFL_AGENT_BINDS (colon-separated; the clfl broker socket). /home, /tmp, /run
# and /var are empty tmpfs (only systemd-resolved's socket dir is let through, for DNS): no clfl
# source tree, no skills, no ~/.claude, no clfl store, no display, no session bus, no audio. The
# environment starts empty (--clearenv); only HOME, PATH, SHELL, TERM, LANG, TMPDIR and what
# --setenv names are set. The network is shared (the agent needs its model API).
set -euo pipefail
W=$(realpath "$1"); shift
: "${CLFL_AGENT_BIN:?}" "${CLFL_AGENT_HOME:?}"
args=(--ro-bind /nix /nix --ro-bind /etc /etc --dev /dev --proc /proc
	--tmpfs /tmp --tmpfs /home --tmpfs /run --tmpfs /var
	--ro-bind-try /run/systemd/resolve /run/systemd/resolve
	--bind "$CLFL_AGENT_HOME" "$CLFL_AGENT_HOME" --ro-bind "$CLFL_AGENT_BIN" "$CLFL_AGENT_BIN" --bind "$W" "$W")
fd=3
for f in /etc/profile /etc/bashrc /etc/set-environment; do
	[ -e "$f" ] || continue
	eval "exec $fd</dev/null"; args+=(--ro-bind-data "$fd" "$(readlink -f "$f")"); fd=$((fd + 1))
done
IFS=: read -ra binds <<<"${CLFL_AGENT_BINDS:-}"
for b in "${binds[@]}"; do [ -n "$b" ] && args+=(--bind "$b" "$b"); done
args+=(--chdir "$W" --unshare-pid --unshare-ipc --unshare-uts --die-with-parent --clearenv
	--setenv HOME "$CLFL_AGENT_HOME" --setenv PATH "$CLFL_AGENT_BIN" --setenv SHELL "$CLFL_AGENT_BIN/bash"
	--setenv TERM dumb --setenv LANG C.UTF-8 --setenv TMPDIR /tmp)
while [ $# -gt 0 ] && [ "$1" != -- ]; do
	[ "$1" = --setenv ] || { echo "sandbox.sh: unknown option $1" >&2; exit 2; }
	args+=(--setenv "$2" "$3"); shift 3
done
shift
exec bwrap "${args[@]}" "$@"
