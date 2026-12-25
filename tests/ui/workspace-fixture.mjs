// Opens the real interface with the renderer's catalog and plausible reports.
import { readFileSync } from 'node:fs';
export const catalog = JSON.parse(readFileSync(new URL('./fixtures/tool-catalog.json', import.meta.url), 'utf8'));
export const dynamics = { tip: 'Round', flow: 1, angle: 0, follow_path: false, roundness: 1, size_jitter: 0, flow_jitter: 0, angle_jitter: 0, color_jitter: 0, scatter: 0, pressure_size: true, pressure_flow: false, grain: 0, grain_scale: 4 };
export const tools = { tool: 'Brush', secondary: [1, 1, 1, 1], blend: 'Normal', symmetry: [false, false, false], stabilizer: 0, fill: { area: 'Similar', tolerance: 0.1, sample_all: false, radial: false, fade: false }, material: { color: true, roughness: null, metallic: null, height: null, level: false }, clone_source: false };
export const paintSettings = { preset_id: 0, customized: true, color: [0.2158605, 0.2158605, 0.2158605, 1], size: 50, opacity: 1, hardness: 0.8, spacing: 0.25, blend_mode: 'Normal', dynamics, tools };
export const sculptSettings = { tool: 'Push', radius: 0.5, strength: 1, hardness: 0.5, autosmooth: 0.5, falloff: 'Smooth', spacing: 0.1, subtract: false, symmetry: [false, false, false], stabilizer: 0, front_faces_only: false, pressure_size: false, pressure_strength: true, alpha: 'None', detail: { Screen: { pixels: 6 } }, shading: 'Object', wireframe: false, painted_height: true };
export const presets = ['Hard Round', 'Soft Round', 'Pencil', 'Airbrush', 'Ink', 'Marker', 'Bristle', 'Flat', 'Chalk', 'Charcoal', 'Sponge', 'Clouds', 'Spray can', 'Splatter', 'Square'].map((name, id) => ({ id, name }));
export const layer = (id, name, change = {}) => ({ id, name, visible: true, opacity: 1, locked: false, alpha_locked: false, is_active: false, blend_mode: 'Normal', has_mask: false, mask_enabled: false, paint_target: 'Color', ...change });
export const target = (change = {}) => ({ mode: 'Canvas', direct_available: true, target_name: null, active: false, notice: null, retained_bytes: 0, pending_bytes: 0, limit_bytes: 1 << 30, evicted_strokes: 0, ...change });
export const objectLayers = (layers, change = {}) => ({ receivers: [{ mesh_id: 12, name: 'Sphere', layered: true }, { mesh_id: 13, name: 'Cube', layered: false }], receiver: 12, enabled: true, size: [1024, 1024], layers, can_undo: true, can_redo: false, active: false, projection_preview: false, conflicted: false, notice: null, ...change });

export async function openWorkspace(viewport = { width: 1600, height: 900 }) {
    const { chromium } = await import(process.env.PLAYWRIGHT_MODULE ?? 'playwright-core');
    const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH ?? '/usr/bin/chromium', headless: true, args: ['--no-sandbox'] });
    const page = await browser.newPage({ viewport });
    page.setDefaultTimeout(4000);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.addInitScript(() => {
        window.commands = [];
        window.__PENTIMENTO_IPC__ = { postMessage: message => window.commands.push(JSON.parse(message)) };
    });
    await page.goto(process.env.PENTIMENTO_UI_URL ?? 'http://127.0.0.1:5187');
    await page.waitForFunction(() => window.commands.some(message => message.type === 'RequestBrushState'));
    const receive = (type, data) => page.evaluate(message => window.__PENTIMENTO_RECEIVE__(JSON.stringify(message)), { type, data });
    const last = type => page.evaluate(type => window.commands.filter(message => message.type === type).at(-1)?.data, type);
    const reportPaint = (settings = paintSettings, change = {}) => receive('PaintBrushStateChanged', { settings, presets, can_undo: true, can_redo: true, source_visible: true, target: target(), ...change });
    const reportSculpt = (settings = sculptSettings) => receive('SculptBrushStateChanged', { settings });
    const enter = mode => receive('EditModeChanged', { mode });
    await receive('ToolCatalog', catalog);
    return { browser, page, errors, receive, last, reportPaint, reportSculpt, enter };
}
