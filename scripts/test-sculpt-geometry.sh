#!/usr/bin/env bash
# CPU geometry and render-asset regressions. No display or GPU is required.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo test --locked -p painting --features bevy --lib --tests
cargo test --locked -p sculpting --features bevy --lib --tests
# Explicit discovery guards prevent feature/filter changes from silently running zero tests.
require() { # require <list of tests> <test>...
    local tests="$1" name
    shift
    for name in "$@"; do
        grep -Fxq "${name}: test" <<< "$tests" || { echo "Missing test: $name" >&2; exit 1; }
    done
}
require "$(cargo test --locked -p sculpting --features bevy --test geometry_regressions -- --list)" \
    dividing_and_joining_preserve_uv_sphere_corners \
    real_sculpt_pipeline_deforms_tessellates_and_exports_without_seam_loss
require "$(cargo test --locked -p sculpting --features bevy --lib trimesh:: -- --list)" \
    trimesh::tests::a_merge_that_turns_or_flattens_a_remaining_face_is_found \
    trimesh::tests::repeated_edits_keep_a_closed_consistent_surface
require "$(cargo test --locked -p pentimento-scene --features sculpting --lib sculpt_mode::tests:: -- --list)" \
    sculpt_mode::tests::chunks_replace_the_target_and_its_outline_until_the_session_ends \
    sculpt_mode::tests::only_changed_chunks_are_shown_again
cargo test --locked -p pentimento-scene --features sculpting --lib sculpt_mode::tests::
