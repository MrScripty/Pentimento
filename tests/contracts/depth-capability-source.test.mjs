// Structural guard only: GPU and Rust behavior tests are separate qualification gates.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const source = readFileSync('crates/scene/src/depth_view/mod.rs', 'utf8');

// Backend admission, sample count and state restoration are exercised in
// depth_view::capability_tests and by real Chromium and native pixel reads.
test('per-view depth schedule and outline ordering survive unavailable depth view', () => {
  const build = source.slice(source.indexOf('fn build('), source.indexOf('fn finish('));
  // Bevy 20 replaces render graph nodes with systems in each view's Core3d schedule.
  // Registration must remain unconditional; unsupported depth still orders outlines.
  // Both steps exchange the pictures of the view, so smoothing must not run beside them.
  assert.match(build, /render_app\.add_systems\(Core3d, pass\(\)\)/);
  assert.match(source, /fn pass\(\)[^{]*\{\s*render_depth_view\s*\.in_set\(Core3dSystems::PostProcess\)\s*\.in_set\(DepthViewLabel\)\s*\.after\(tonemapping\)\s*\.before\(fxaa\)\s*\.run_if\(show_depth\)\s*\}/);
  assert.doesNotMatch(build, /if !supported/);
  const edge = readFileSync('crates/scene/src/outline/edge_detection.rs', 'utf8');
  assert.match(edge, /render_app\.add_systems\(Core3d, pass\(\)\)/);
  assert.match(edge, /fn pass\(\)[^{]*\{\s*render_edge_detection\s*\.in_set\(Core3dSystems::PostProcess\)\s*\.in_set\(EdgeDetectionLabel\)\s*\.after\(crate::DepthViewLabel\)\s*\.before\(fxaa\)\s*\}/);
  const render = source.slice(source.indexOf('fn render_depth_view('), source.indexOf('pub struct DepthViewPipeline'));
  assert.match(render, /pipeline: Option<Res<DepthViewPipeline>>/);
  assert.match(render, /let Some\(pipeline\) = pipeline else \{\s*return;/);
});

test('WASM and native use the same admission helper and state query', () => {
  for (const path of ['crates/app-wasm/src/lib.rs', 'crates/app/src/render/ui_commands.rs']) {
    assert.match(readFileSync(path, 'utf8'), /dispatch_ui_commands/);
  }
  const handler = readFileSync('crates/scene/src/ui_commands.rs', 'utf8');
  assert.match(handler, /UiToBevy::GetDepthViewState/);
  assert.match(handler, /capability.set_enabled\(&mut settings, enabled\)/);
  assert.match(handler, /capability.state_message\(&settings\)/);
});
