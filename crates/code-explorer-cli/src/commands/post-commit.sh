#!/bin/sh
# Managed by code-explorer hook install.
# Git must be able to close its pipes as soon as the foreground hook returns.
(
    __CODE_EXPLORER_EXE__ hook run || echo 'Code Explorer incremental analysis failed.'
) </dev/null >>"$0.code-explorer/analysis.log" 2>&1 &

if [ -x "$0.code-explorer-original" ]; then
    "$0.code-explorer-original" "$@"
fi
exit 0
