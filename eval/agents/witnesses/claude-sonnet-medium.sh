#!/usr/bin/env bash
# Witness: Claude Code, Sonnet, medium reasoning effort, through acpx. Contract: ../run.sh header.
MODEL=sonnet EFFORT=medium exec "$(dirname "$0")/claude-acpx.sh" "$@"
