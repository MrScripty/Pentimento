#!/usr/bin/env bash
# Exercise the engine with the sculpt-only feature set.
set -euo pipefail
exec "$(dirname "${BASH_SOURCE[0]}")/test-paint-sculpt-tools.sh" --geometry-only
