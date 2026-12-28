#!/usr/bin/env bash
# Engine/contract qualification. Native CEF rendering remains a separate gate.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
mode="${1:---all}"
case "$mode" in
    --all|--engine-only|--frontend-only|--geometry-only) ;;
    *) echo "Usage: $0 [--all|--engine-only|--frontend-only|--geometry-only]" >&2; exit 2 ;;
esac
# One Cargo invocation gives the selected packages the same Bevy features.
# Check the results of the actual run so a filtered or ignored test cannot
# satisfy a required regression. The standalone geometry command still
# exercises the smaller sculpt-only scene feature set.
if [[ "$mode" != --frontend-only ]]; then
    profile="${PENTIMENTO_TEST_PROFILE:-test}"
    tests=(--profile "$profile" -p painting -p sculpting -p pentimento-scene --lib --tests)
    required=(
        dividing_and_joining_preserve_uv_sphere_corners
        real_sculpt_pipeline_deforms_tessellates_and_exports_without_seam_loss
        trimesh::tests::a_merge_that_turns_or_flattens_a_remaining_face_is_found
        trimesh::tests::repeated_edits_keep_a_closed_consistent_surface
        sculpt_mode::tests::chunks_replace_the_target_and_its_outline_until_the_session_ends
        sculpt_mode::tests::only_changed_chunks_are_shown_again
    )
    if [[ "$mode" == --geometry-only ]]; then
        tests+=(--features painting/bevy,sculpting/bevy,pentimento-scene/sculpting)
    else
        tests+=(-p pentimento-frontend-core -p pentimento-egui-ui -p pentimento-ipc --all-features)
        required+=(
            sculpt_mode::tests::exit_commits_dirty_geometry_and_reentry_preserves_brush_and_uv_corners
            depth_view::target_format_tests::destination_format_is_the_specialization_key
            depth_view::target_format_tests::mixed_views_and_format_changes_cannot_reuse_another_views_choice
            outline::edge_detection::target_format_tests::destination_format_is_the_specialization_key
            outline::edge_detection::target_format_tests::mixed_views_and_format_changes_cannot_reuse_another_views_choice
        )
    fi
    report="$(mktemp)"
    trap 'rm -f -- "$report"' EXIT
    cargo test --locked "${tests[@]}" -- --color never --format pretty | tee "$report"
    for name in "${required[@]}"; do
        grep -Fxq "test $name ... ok" "$report" || { echo "Missing passed test: $name" >&2; exit 1; }
    done
    if [[ "$mode" == --geometry-only ]]; then
        exit 0
    fi
    for suite in projection_painting brush_ui; do
        grep -Eq "^test ${suite}::tests::.* \.\.\. ok$" "$report" || { echo "Missing tests: $suite" >&2; exit 1; }
    done
    cargo check --locked --profile "$profile" -p pentimento-ipc --examples
fi
if [[ "$mode" != --engine-only ]]; then
    ./scripts/check-source-readmes.sh --all
    npm run verify
    npm run build
fi
