#!/usr/bin/env bash
# Witness: Claude Code, Opus, low reasoning effort, through acpx. Contract: ../run.sh header.
MODEL=opus EFFORT=low exec "$(dirname "$0")/claude-acpx.sh" "$@"
