import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

function loadSamples() {
  const result = spawnSync(
    'cargo',
    ['run', '--locked', '--quiet', '-p', 'pentimento-ipc', '--example', 'contract_samples'],
    {
      cwd: process.cwd(),
      encoding: 'utf8'
    }
  );

  if (result.status !== 0) {
    throw result.error ?? new Error(result.stderr || 'failed to generate contract samples');
  }

  return JSON.parse(result.stdout);
}

function assertTuple(value, length, label) {
  assert.ok(Array.isArray(value), `${label} must be an array`);
  assert.equal(value.length, length, `${label} must have ${length} entries`);
}

const LIGHT_MIX = {
  lights: [{ light: 1, gain: { enabled: true, strength: 2, tint: [1, 1, 1], temperature: 3200 } }],
  groups: { Warm: { enabled: false, strength: 1, tint: [1, 1, 1] } },
  surroundings: 1, glow: 1, exposure: 0,
};

function assertTracedView(view) {
  const { pass, ...rest } = view;
  if (pass !== undefined) assert.match(pass, /^(Albedo|Normal|Depth|Direct|Indirect|Noise)$/);
  assert.deepEqual(Object.keys(rest).sort(), ['coarseness', 'device', 'paused', 'region', 'samples', 'traced']);
  assert.match(view.device, /^(Cpu|Gpu)$/);
  if (view.region !== null) assertTuple(view.region, 4, 'region');
}

function assertLayerInfo(layer) {
  assert.equal(typeof layer.id, 'number');
  assert.equal(typeof layer.name, 'string');
  assert.equal(typeof layer.visible, 'boolean');
  assert.equal(typeof layer.opacity, 'number');
  assert.equal(typeof layer.is_active, 'boolean');
  assert.equal(typeof layer.blend_mode, 'string');
  for (const field of ['locked', 'alpha_locked']) assert.equal(typeof layer[field], 'boolean');
}

// The browser tests draw the tools the renderer really offers, from this copy.
test('the tool catalog used by the browser tests matches the renderer', () => {
  const sent = loadSamples().bevy_to_ui.find(message => message.type === 'ToolCatalog').data;
  const copy = JSON.parse(readFileSync(new URL('../ui/fixtures/tool-catalog.json', import.meta.url), 'utf8'));
  assert.deepEqual(copy, sent, 'copy the ToolCatalog sample of contract_samples to tests/ui/fixtures/tool-catalog.json');
});

function assertMedium(medium, kind) {
  assert.equal(medium.kind, kind);
  if (kind === 'ClearWater') assertTuple(medium.color, 3, 'medium color');
  else assert.equal(medium.color, null);
  assertTuple(medium.tint, 3, 'medium tint');
  for (const field of ['visibility', 'start', 'scattering', 'glow', 'shafts', 'specks', 'speck_size', 'drift']) assert.equal(typeof medium[field], 'number');
}

function assertBevyToUiMessage(message) {
  assert.equal(typeof message.type, 'string');

  switch (message.type) {
    case 'DepthViewState':
      assert.equal(typeof message.data.available, 'boolean');
      assert.equal(typeof message.data.enabled, 'boolean');
      assert.ok(message.data.reason === null || typeof message.data.reason === 'string');
      return;
    case 'FileChosen':
      assert.equal(typeof message.data.purpose, 'string');
      assert.ok(message.data.path === null || typeof message.data.path === 'string');
      for (const flag of ['replace', 'available']) assert.equal(typeof message.data[flag], 'boolean');
      return;
    case 'ObjectsChanged': {
      const { generation, reset, updated, removed, selected_ids } = message.data;
      assert.equal(generation, '9007199254740993');
      if (reset) {
        assert.deepEqual(selected_ids, ['object-1']);
        assert.deepEqual(removed, []);
        assert.equal(updated[0].id, 'object-1');
        assert.deepEqual(updated[0].transform, {
          position: [0, 0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1]
        });
      } else {
        assert.equal(selected_ids, null);
        assert.deepEqual(updated, []);
        assert.deepEqual(removed, ['object-2']);
      }
      return;
    }
    case 'SequenceClips':
      assert.deepEqual(message.data, {
        generation: '9007199254740993', object: 'box',
        others: [{ id: 'lamp', name: 'Lamp', current: 'Turn', clips: [{ name: 'Turn', end: 1.5 }] }]
      });
      return;
    case 'TimelineChanged': {
      const state = message.data;
      if (state === null) return;
      assert.equal(state.object, 'box');
      assert.deepEqual(state.clips[0], {
        name: 'Lift', keys: [0, 1],
        tracks: [{ target: { property: 'translation', bone: 0 }, interpolation: 'linear', keys: [0, 1] }]
      });
      assert.deepEqual(state.bones[0].rotation, [0, 0, 0, 1]);
      assert.deepEqual(state.shapes[0], { name: 'Stretch', weight: 0.5 });
      assert.equal(state.seconds, 0.5);
      return;
    }
    case 'LookStateChanged': {
      const [light] = message.data.lights;
      assert.equal(light.light.kind, 'Spot');
      assert.equal(light.light.temperature, null);
      assertTuple(light.light.color, 3, 'light color');
      assert.equal(light.picture, 'leaves.png');
      assert.equal(light.light.pattern.kind, 'Caustics');
      for (const field of ['size', 'strength', 'sharpness', 'turn', 'drift']) assert.equal(typeof light.light.pattern[field], 'number');
      assert.equal(light.light.pattern.repeat, false);
      assert.equal(light.light.group, 'Rims');
      const [saved] = message.data.cameras;
      assertTuple(saved.target, 3, 'saved camera target');
      for (const field of ['id', 'yaw', 'pitch', 'distance', 'field_of_view', 'aperture']) assert.equal(typeof saved[field], 'number');
      assertMedium(message.data.medium, 'ClearWater');
      assert.equal(message.data.surroundings.kind, 'Sky');
      assert.equal(message.data.view.tone, 'Aces');
      assert.equal(message.data.view.focus, null);
      assert.equal(typeof message.data.material.material.roughness, 'number');
      assert.equal(message.data.material.owner, '4294967331');
      assert.equal(message.data.material.surface.edit, 7);
      assert.equal(message.data.material.surface.graph.links[0].input, 'surface');
      assert.deepEqual(message.data.turntable, { lights: false, seconds: 20 });
      assert.deepEqual(message.data.bounce, {enabled:false, resolution:16, rays:64, strength:1, seed:1});
      assert.equal(message.data.bounce_status,'Off');
      assert.deepEqual(message.data.render, {
        renderer: 'Viewport', width: 1920, height: 1080, transparent: false, samples: 8, bounces: 3, seed: 1, denoise: true,
      });
      for (const flag of ['ground', 'can_undo', 'can_redo', 'picking_focus', 'busy', 'light_patterns']) assert.equal(typeof message.data[flag], 'boolean');
      return;
    }
    case 'DepthViewRejected':
      assert.equal(typeof message.data.reason, 'string');
      return;
    case 'ProjectStateChanged':
      assert.match(message.data.generation,/^(0|[1-9][0-9]*)$/);
      for(const field of ['available','active','blocked'])assert.equal(typeof message.data[field],'boolean');
      assert.ok(message.data.path===null||typeof message.data.path==='string');
      assert.ok(message.data.notice===null||typeof message.data.notice==='string');return;
    case 'ProjectOperationFinished':
      assert.match(message.data.operation,/^(Save|Open|New)$/);assert.equal(typeof message.data.success,'boolean');assert.equal(typeof message.data.message,'string');return;
    case 'Initialize':
      assert.ok(message.data);
      assert.ok(Array.isArray(message.data.scene_info.objects));
      assert.equal(typeof message.data.settings.render_scale, 'number');
      return;
    case 'ShowAddObjectMenu':
      assert.equal(typeof message.data.show, 'boolean');
      if (message.data.position !== null) {
        assertTuple(message.data.position, 2, 'ShowAddObjectMenu.position');
      }
      return;
    case 'AmbientOcclusionChanged':
      assert.equal(typeof message.data.settings.enabled, 'boolean');
      assert.equal(typeof message.data.settings.quality_level, 'number');
      return;
    case 'EditModeChanged':
      assert.match(message.data.mode, /^(None|Paint|MeshEdit|Sculpt|Render)$/);
      return;
    case 'RenderQueueChanged':
      assert.deepEqual(message.data, {
        paused: false,
        jobs: [
          { id: 3, kind: 'Picture', name: 'chair.png', phase: { Running: { share: 0.5, seconds: 8, left: 8 } }, message: null },
          { id: 4, kind: 'LightMap', name: 'light.exr', phase: 'Failed', message: 'There is no room' },
        ],
      });
      return;
    case 'RenderPageChanged':
      assertTracedView(message.data.view);
      assert.match(message.data.tool, /^(Select|Region|Focus|Aim|Highlight)$/);
      assert.match(message.data.progress.phase, /^(Idle|Preparing|Tracing|Paused|Done|Failed)$/);
      assertTuple(message.data.progress.size, 2, 'RenderPageChanged.progress.size');
      assert.deepEqual(message.data.devices, ['Cpu', 'Gpu']);
      assert.deepEqual(message.data.solo, { lights: [1], surroundings: false });
      assert.deepEqual(message.data.snapshots, [{ id: 2, name: 'Snapshot 2', size: [1280, 720], samples: 64 }]);
      assert.deepEqual(message.data.comparison, { snapshot: 2, divider: 0.5 });
      assert.deepEqual(message.data.mixer, {
        captured: 1, ready: true, outdated: false, moved: false, mix: LIGHT_MIX,
        lights: [{ id: 1, name: 'Key', group: 'Warm' }],
      });
      return;
    case 'MeshEditModeChanged':
      assert.equal(typeof message.data.active, 'boolean');
      assert.match(message.data.selection_mode, /^(Vertex|Edge|Face)$/);
      assert.match(message.data.tool, /^(Select|Move|Rotate|Scale|Extrude|Inset|Bevel|LoopCut|Knife)$/);
      return;
    case 'ModelingStateChanged':
      assertTuple(message.data.totals, 3, 'ModelingStateChanged.totals');
      for (const field of ['can_undo', 'can_redo', 'see_through']) assert.equal(typeof message.data[field], 'boolean');
      assert.equal(typeof message.data.soft_radius, 'number');
      assert.deepEqual(Object.keys(message.data.last), ['Inset']);
      return;
    case 'LayerStateChanged':
      assert.ok(Array.isArray(message.data.layers));
      message.data.layers.forEach(assertLayerInfo);
      return;
    case 'PaintColorSamplingChanged':
      assert.equal(typeof message.data.enabled, 'boolean');
      assert.equal(typeof message.data.active, 'boolean');
      assert.match(message.data.source, /^(VisibleLayers|ActiveLayer)$/);
      return;
    case 'PaintBrushStateChanged':
      assertTuple(message.data.settings.color, 4, 'paint color');
      for (const field of ['size', 'opacity', 'hardness', 'spacing', 'preset_id']) assert.equal(typeof message.data.settings[field], 'number');
      assert.match(message.data.settings.blend_mode, /^(Normal|Erase)$/);
      assert.equal(message.data.settings.dynamics.tip, 'Round');
      assert.equal(message.data.settings.tools.tool, 'Brush');
      assert.deepEqual(message.data.settings.tools.material, { color: true, roughness: null, metallic: null, height: null, level: false });
      assert.equal(typeof message.data.settings.customized, 'boolean');
      assert.ok(Array.isArray(message.data.presets));
      assert.equal(typeof message.data.can_undo, 'boolean');
      assert.equal(typeof message.data.can_redo, 'boolean');
      assert.equal(typeof message.data.source_visible, 'boolean');
      const target = message.data.target;
      assert.match(target.mode, /^(Canvas|DirectUv)$/);
      for (const field of ['direct_available', 'active']) assert.equal(typeof target[field], 'boolean');
      for (const field of ['retained_bytes', 'pending_bytes', 'limit_bytes', 'evicted_strokes']) assert.equal(typeof target[field], 'number');
      for (const field of ['target_name', 'notice']) assert.ok(target[field] === null || typeof target[field] === 'string');
      return;
    case 'SavedBrushPresetsChanged':
      for (const mode of ['paint', 'sculpt']) {
        assert.ok(Array.isArray(message.data[mode]));
        for (const preset of message.data[mode]) { assert.equal(typeof preset.id, 'number'); assert.equal(typeof preset.name, 'string'); }
        assert.ok(message.data[`selected_${mode}`] === null || typeof message.data[`selected_${mode}`] === 'number');
      }
      assert.equal(typeof message.data.active, 'boolean');
      assert.equal(typeof message.data.available, 'boolean');
      assert.ok(message.data.notice === null || typeof message.data.notice === 'string');
      return;
    case 'SculptBrushStateChanged':
      if (message.data.settings !== null) {
        assert.equal(message.data.settings.tool, 'Push');
        assert.deepEqual(message.data.settings.detail, { Screen: { pixels: 6 } });
        assertTuple(message.data.settings.symmetry, 3, 'sculpt symmetry');
        assert.match(message.data.settings.falloff, /^(Linear|Smooth|Sharp|Constant|Sphere)$/);
        for (const field of ['radius', 'strength', 'hardness', 'autosmooth']) assert.equal(typeof message.data.settings[field], 'number');
      }
      return;
    case 'SculptMeshChanged':
      assert.equal(message.data.mesh.faces, 5_000_000);
      assert.equal(message.data.mesh.busy, 'Remeshing');
      assert.deepEqual(message.data.mesh.guides, { count: 2, drawing: true });
      assert.deepEqual(message.data.mesh.levels, { current: 2, total: 3, next_faces: 80_000_000, max_faces: 24_000_000 });
      return;
    case 'ToolCatalog':
      for (const tool of [...message.data.paint_tools, ...message.data.sculpt_tools]) {
        for (const field of ['tool', 'label', 'hint', 'group']) assert.ok(tool[field].length > 0);
        assert.match(tool.icon, /^M[\dMLCZ. ]+$/);
      }
      assert.equal(message.data.blend_modes.length, 18);
      return;
    case 'MaterialCatalog':
      assert.ok(Array.isArray(message.data.catalog.nodes));
      for (const field of ['key', 'label', 'hint']) assert.ok(message.data.materials[0][field].length > 0);
      return;
    case 'MaterialPictures':
      assert.match(message.data.pictures[0].image, /^data:image\/png;base64,/);
      return;
    case 'MaterialProgress':
      assert.deepEqual(message.data, { done: 3, total: 29 });
      return;
    case 'LiveLayerChanged':
      assert.equal(message.data.layer.graph, null);
      assert.equal(message.data.layer.masks[0].kind, 'Edges');
      assert.equal(typeof message.data.layer.edit, 'number');
      assert.equal(typeof message.data.layer.working, 'boolean');
      return;
    case 'NodePictures':
      assert.equal(message.data.mask, null);
      assert.equal(typeof message.data.pictures[0].node, 'number');
      return;
    case 'SurfacePictures':
      assert.equal(message.data.owner, '4294967331');
      assert.equal(typeof message.data.pictures[0].node, 'number');
      return;
    case 'BrushPreviews':
      assert.equal(message.data.built_in[0].coverage.length, 2 * message.data.width * message.data.height);
      return;
    case 'PaintedHeightChanged':
      if (message.data.object === null) return;
      assertPaintedHeightSettings(message.data.object.settings);
      assert.equal(typeof message.data.object.painted, 'boolean');
      assert.ok(message.data.object.detailed < message.data.object.faces.length);
      return;
    case 'DisplacedObjects':
      for (const field of ['all', 'selected']) assert.equal(typeof message.data[field], 'number');
      return;
    case 'SculptHistoryChanged':
      for (const field of ['undo_strokes', 'redo_strokes']) assert.equal(typeof message.data[field], 'number');
      assert.equal(typeof message.data.active, 'boolean');
      assert.ok(message.data.notice === null || typeof message.data.notice === 'string');
      return;
    case 'ProjectionModeChanged':
      assert.equal(typeof message.data.live_projection, 'boolean');
      return;
    case 'CloseMenus':
      assert.equal(message.data, undefined);
      return;
    default:
      throw new Error(`Unhandled BevyToUi sample type: ${message.type}`);
  }
}

function assertPaintedHeightSettings(settings) {
  assert.match(settings.view, /^(Hidden|Relief|Displaced)$/);
  assert.equal(typeof settings.amount, 'number');
  assert.equal(typeof settings.finer, 'boolean');
}

function assertUiToBevyMessage(message) {
  assert.equal(typeof message.type, 'string');

  switch (message.type) {
    case 'ProjectCommand':
      if(message.data==='GetState')return;
      if(message.data.New){assert.equal(typeof message.data.New.confirm_discard,'boolean');assert.match(message.data.New.expected_generation,/^(0|[1-9][0-9]*)$/);return;}
      assert.equal(typeof (message.data.Save??message.data.Open??message.data.SaveOver)?.path,'string');return;
    case 'ModelCommand':
      if (message.data === 'GetDisplaced') return;
      assert.equal(typeof (message.data.Import ?? message.data.ImportAtSource ?? message.data.Export).path, 'string');
      if (message.data.Export) for (const flag of ['selected_only', 'replace', 'own_geometry']) assert.equal(typeof message.data.Export[flag], 'boolean');
      return;
    case 'RenderQueue':
      if (['GetState', 'Clear'].includes(message.data)) return;
      assert.deepEqual(message.data, {
        AddBake: { AddBake: {
          path: '/tmp/light.exr', size: 1024, samples: 128, padding: 4,
          coordinates: 'Shared', directional: true, openness: 1, replace: false,
        } },
        Pause: { Pause: true },
        Remove: { Remove: { id: 3 } },
      }[Object.keys(message.data)[0]]);
      return;
    case 'RenderPage':
      if (['GetState', 'Restart', 'TakeSnapshot', 'ApplyMix', 'CloseMixer'].includes(message.data)) return;
      if (message.data.SetView) { assertTracedView(message.data.SetView); return; }
      assert.deepEqual(message.data, {
        SetTool: { SetTool: 'Region' },
        SetSolo: { SetSolo: { lights: [1], surroundings: false } },
        RenameSnapshot: { RenameSnapshot: { id: 2, name: 'Warm' } },
        RemoveSnapshot: { RemoveSnapshot: { id: 2 } },
        RestoreSnapshot: { RestoreSnapshot: { id: 2 } },
        Compare: { Compare: { snapshot: 2, divider: 0.5 } },
        CaptureLights: { CaptureLights: { samples: 64 } },
        SetMix: { SetMix: LIGHT_MIX },
      }[Object.keys(message.data)[0]]);
      return;
    case 'PaintedHeight':
      if (message.data === 'GetState') return;
      if (message.data.Set) { assertPaintedHeightSettings(message.data.Set); return; }
      assert.deepEqual(message.data, { Bake: { splits: 1, keep_height: false } });
      return;
    case 'WatchObjects':
      assert.deepEqual(message.data, { enabled: true });
      return;
    case 'EditObjects':
      assert.equal(message.data.expected_generation, '9007199254740993');
      assert.deepEqual(message.data.command, { Rename: { id: 'object-1', name: 'Panel' } });
      return;
    case 'GetSequenceClips':
      assert.deepEqual(message.data, { object: 'box' });
      return;
    case 'RenderSequence':
      assert.deepEqual(message.data.additional, [{ id: 'lamp', clip: 'Turn' }]);
      assert.equal(message.data.object, 'box');
      assert.equal(message.data.clip, 'Lift');
      assert.equal(message.data.expected_generation, '9007199254740993');
      assert.equal(message.data.path, '/tmp/lift.exr');
      assert.equal(message.data.profile.renderer, 'PathTracer');
      assert.deepEqual(message.data.range, { start_seconds: 0.5, fps: 23.976, frames: 48 });
      return;
    case 'Timeline': {
      const { action, object } = message.data;
      assert.equal(object, 'box');
      if (action.op === 'play') assert.equal(action.clip, 'Lift');
      else assert.deepEqual(action.edit, {op: 'key', clip: 'Lift', seconds: 1, target: {property: 'translation', bone: 0}, values: [0, 1, 0], interpolation: null});
      return;
    }
    case 'LookCommand':
      if (message.data === 'GetState' || message.data === 'SaveCamera') return;
      assert.match(Object.keys(message.data)[0], /^(SwitchLights|GroupLights|UseCamera|UpdateCamera|RenameCamera|RemoveCamera|AddLight|SetLight|SetSurroundings|SetView|SetRender|SetBounce|AdjustBounce|SetMaterial|SetTurntable|SavePicture|Object|SetSurface|ShowSurface|LoadLightPicture|SetMedium|StartMedium)$/);
      if (message.data.SetSurface) {
        const { graph, edit } = message.data.SetSurface;
        assert.equal(message.data.SetSurface.owner, '4294967331');
        assert.equal(typeof edit, 'number');
        assert.ok(graph === null || graph.nodes.length === 2);
      }
      if (message.data.SwitchLights) assert.deepEqual(message.data.SwitchLights, { ids: [1, 2], enabled: false });
      if (message.data.GroupLights) assert.deepEqual(message.data.GroupLights, { ids: [1, 2], group: 'Rims' });
      if (message.data.RenameCamera) assert.deepEqual(message.data.RenameCamera, { id: 3, name: 'Close' });
      if ('SetTurntable' in message.data) assert.equal(message.data.SetTurntable, null);
      if (message.data.Object) assert.equal(message.data.Object, 'Duplicate');
      if (message.data.SetMedium) assertMedium(message.data.SetMedium, 'Mist');
      if (message.data.StartMedium) assert.equal(message.data.StartMedium, 'Dust');
      if (message.data.LoadLightPicture) assert.deepEqual(message.data.LoadLightPicture, { id: 1, path: '/tmp/leaves.png' });
      return;
    case 'ChooseFile':
      for (const field of ['purpose', 'current']) assert.equal(typeof message.data[field], 'string');
      return;
    case 'AddObject':
      assert.equal(typeof message.data.primitive_type, 'string');
      if (message.data.position !== null) {
        assertTuple(message.data.position, 3, 'AddObject.position');
      }
      return;
    case 'UpdateLighting':
      assert.equal(typeof message.data.time_of_day, 'number');
      assert.equal(typeof message.data.moon_phase, 'number');
      assert.equal(typeof message.data.azimuth_angle, 'number');
      assert.equal(typeof message.data.pollution, 'number');
      assertTuple(message.data.sun_direction, 3, 'UpdateLighting.sun_direction');
      return;
    case 'GetDepthViewState':
      assert.equal(message.data, undefined);
      return;
    case 'SetDepthView':
      assert.equal(typeof message.data.enabled, 'boolean');
      return;
    case 'SetEditMode':
      assert.match(message.data.mode, /^(None|Paint|MeshEdit|Sculpt|Render)$/);
      return;
    case 'AddPaintCanvas':
      assert.ok(message.data.width === null || typeof message.data.width === 'number');
      assert.ok(message.data.height === null || typeof message.data.height === 'number');
      return;
    case 'PaintCommand':
      if (typeof message.data === 'string') assert.ok(['Undo', 'Redo', 'CancelStroke', 'CancelUvProjection', 'ProjectToScene', 'SwapColors'].includes(message.data));
      else {
        assert.equal(typeof message.data, 'object');
        if (message.data.SetTarget) assert.match(message.data.SetTarget.target, /^(Canvas|DirectUv)$/);
      }
      return;
    case 'SculptCommand':
      if (typeof message.data === 'string') { assert.ok(['Undo', 'Redo', 'ResetTool'].includes(message.data)); return; }
      assert.equal(typeof message.data, 'object');
      assert.ok(['SetTool', 'SetRadius', 'SetStrength', 'SetHardness', 'SetFalloff', 'SetAutoSmooth', 'SaveBrushPreset', 'SelectSavedBrushPreset', 'SetDetail', 'Operation', 'Level', 'Flow', 'Preview'].includes(Object.keys(message.data)[0]));
      if (message.data.Preview?.command.Show) assert.ok(['Flow', 'Reduce'].includes(Object.keys(message.data.Preview.command.Show.rebuild)[0]));
      if (message.data.Level) assert.deepEqual(message.data.Level.change, { Show: { level: 1 } });
      return;
    case 'CancelSequence':
    case 'RequestBrushState':
      assert.equal(message.data, undefined);
      return;
    case 'SetUiInputCapture':
      assert.equal(typeof message.data.keyboard, 'boolean');
      return;
    case 'GizmoCommand':
      assert.equal(typeof message.data, 'object');
      return;
    case 'MeshEditCommand':
      assert.equal(typeof message.data, 'object');
      return;
    case 'Modeling':
      if (typeof message.data === 'string') assert.equal(message.data, 'Undo');
      else assert.match(Object.keys(message.data)[0], /^(Adjust|Act)$/);
      return;
    case 'StartDiffusion':
      assert.equal(typeof message.data.prompt, 'string');
      assert.equal(typeof message.data.guidance_scale, 'number');
      return;
    default:
      throw new Error(`Unhandled UiToBevy sample type: ${message.type}`);
  }
}

test('rust ipc samples cover the active frontend contract surface', () => {
  const samples = loadSamples();

  assert.ok(Array.isArray(samples.bevy_to_ui));
  assert.ok(Array.isArray(samples.ui_to_bevy));

  const inboundTypes = new Set(samples.bevy_to_ui.map((message) => message.type));
  const outboundTypes = new Set(samples.ui_to_bevy.map((message) => message.type));

  assert.ok(inboundTypes.has('DepthViewState'));
  assert.ok(inboundTypes.has('DepthViewRejected'));
  assert.ok(outboundTypes.has('GetDepthViewState'));
  assert.ok(inboundTypes.has('ShowAddObjectMenu'));
  assert.ok(inboundTypes.has('LayerStateChanged'));
  assert.ok(inboundTypes.has('MeshEditModeChanged'));
  assert.ok(inboundTypes.has('ModelingStateChanged'));
  assert.ok(inboundTypes.has('ObjectsChanged'));
  assert.ok(outboundTypes.has('WatchObjects'));
  assert.ok(outboundTypes.has('EditObjects'));
  assert.ok(outboundTypes.has('Modeling'));
  assert.ok(outboundTypes.has('UpdateLighting'));
  assert.ok(outboundTypes.has('SetDepthView'));
  assert.ok(outboundTypes.has('SetEditMode'));
  assert.ok(outboundTypes.has('PaintCommand'));
  assert.ok(outboundTypes.has('SculptCommand'));
  assert.ok(inboundTypes.has('PaintBrushStateChanged'));
  assert.ok(inboundTypes.has('SculptBrushStateChanged'));
  assert.ok(inboundTypes.has('SculptHistoryChanged'));
});

test('rust ipc samples satisfy the JavaScript consumer expectations', () => {
  const samples = loadSamples();

  samples.bevy_to_ui.forEach(assertBevyToUiMessage);
  samples.ui_to_bevy.forEach(assertUiToBevyMessage);
});

test('native keyboard samples preserve physical keys, native text, and additive modifiers', () => {
  const { native_keyboard } = loadSamples();
  assert.deepEqual(native_keyboard.map(({ key, code, text }) => ({ key, code, text })), [
    { key: '3', code: 'Digit3', text: '#' },
    { key: 'Enter', code: 'Enter', text: null }
  ]);
  for (const event of native_keyboard) {
    assert.equal(event.pressed, true);
    for (const name of ['shift', 'ctrl', 'alt', 'meta', 'alt_graph']) assert.equal(typeof event.modifiers[name], 'boolean');
  }
  assert.equal(native_keyboard[0].modifiers.shift, true);
});

 test('color sampling commands carry explicit native source and enabled state', () => {
  const samples = loadSamples();
  assert.ok(samples.bevy_to_ui.some(m => m.type === 'PaintColorSamplingChanged'));
  const paint = samples.ui_to_bevy.filter(m => m.type === 'PaintCommand').map(m => m.data);
  assert.deepEqual(paint.find(m => m.SetColorSampling), { SetColorSampling: { enabled: true } });
  assert.deepEqual(paint.find(m => m.SetColorSampleSource), { SetColorSampleSource: { source: 'ActiveLayer' } });
 });

 test('DirectUV shares paint commands and reports snapshot payload bounds', () => {
  const samples = loadSamples();
  const commands = samples.ui_to_bevy.filter(m => m.type === 'PaintCommand').map(m => m.data);
  assert.ok(commands.includes('CancelStroke'));
  for (const target of ['Canvas', 'DirectUv']) assert.ok(commands.some(m => m?.SetTarget?.target === target));
  const target = samples.bevy_to_ui.find(m => m.type === 'PaintBrushStateChanged').data.target;
  assert.equal(target.mode, 'DirectUv');
  assert.equal(target.limit_bytes, 1024 * 1024 * 1024);
  assert.ok(target.retained_bytes <= target.limit_bytes);
  assert.ok(target.pending_bytes <= 32 * 1024 * 1024);
 });

 test('shared UV protocol keeps selected receiver and layers separate from Canvas source history', () => {
  const samples=loadSamples();
  const commands=samples.ui_to_bevy.filter(m=>m.type==='PaintCommand' && m.data?.UvLayers).map(m=>m.data.UvLayers.command);
  assert.ok(commands.includes('Enable'));assert.ok(commands.includes('Undo'));assert.ok(commands.includes('Redo'));
  assert.ok(commands.some(c=>c.SelectReceiver?.mesh_id===12));assert.ok(commands.some(c=>c.Select?.layer_id===3));
  const state=samples.bevy_to_ui.find(m=>m.type==='PaintBrushStateChanged').data.target.uv_layers;
  assert.equal(state.receiver,12);assert.equal(state.enabled,true);assert.equal(state.layers[0].is_active,true);
  assert.equal(state.layers[0].locked,false);assert.equal(state.layers[0].opacity,0.5);
  assert.equal(state.layers[0].blend_mode,'Overlay');
  assert.ok(commands.some(c=>c.BlendMode?.layer_id===3 && c.BlendMode.mode==='Multiply'));
  assert.equal(state.can_undo,true);assert.equal(state.can_redo,false);assert.equal(state.conflicted,false);
 });

 test('live UV preview cancellation is distinct from source stroke cancellation',()=>{
   const samples=loadSamples();const commands=samples.ui_to_bevy.filter(m=>m.type==='PaintCommand').map(m=>m.data);
   assert.ok(commands.includes('CancelStroke'));assert.ok(commands.includes('CancelUvProjection'));
   const state=samples.bevy_to_ui.find(m=>m.type==='PaintBrushStateChanged').data.target.uv_layers;
   assert.equal(state.projection_preview,false);
 });

 test('mask protocol exposes canonical state and explicit channel operations',()=>{
   const samples=loadSamples();
   const state=samples.bevy_to_ui.find(m=>m.type==='PaintBrushStateChanged').data.target.uv_layers.layers[0];
   assert.equal(state.has_mask,true);assert.equal(state.mask_enabled,true);assert.equal(state.paint_target,'Mask');
   const commands=samples.ui_to_bevy.filter(m=>m.type==='PaintCommand' && m.data?.UvLayers).map(m=>m.data.UvLayers.command);
   assert.ok(commands.some(c=>c.AddMask?.layer_id===3));assert.ok(commands.some(c=>c.RemoveMask?.layer_id===3));
   assert.ok(commands.some(c=>c.MaskEnabled?.layer_id===3 && c.MaskEnabled.enabled===false));
   assert.ok(commands.some(c=>c.PaintTarget?.layer_id===3 && c.PaintTarget.target==='Mask'));
 });
