/**
 * IPC Bridge for communication between Svelte UI and Bevy backend
 *
 * Supports multiple modes:
 * - Native modes (capture/overlay/cef): Uses __PENTIMENTO_IPC__ injected by Rust
 * - WASM modes (Tauri/Electron): Uses CustomEvents for WASM <-> JS communication
 */

import type { BevyToUi, UiToBevy, EditMode, LayoutInfo, PaintCommand, SculptCommand, ProjectCommand, ModelCommand, FileUse } from './types';

// Declare the IPC interface injected by Rust (native modes)
declare global {
    interface Window {
        __PENTIMENTO_IPC__?: {
            postMessage: (msg: string) => void;
        };
        __PENTIMENTO_RECEIVE__?: (msg: string) => void;
        ipc?: {
            postMessage: (msg: string) => void;
        };
        __TAURI__?: unknown;
        __TAURI_INTERNALS__?: unknown;
        __ELECTRON__?: boolean;
    }
}

type MessageHandler = (msg: BevyToUi) => void;
type DisposeFn = () => void;

let activeAutoMarkDirtyCleanup: DisposeFn | null = null;

function parseBevyMessage(raw: unknown): BevyToUi | null {
    if (!raw || typeof raw !== 'object') {
        return null;
    }

    const candidate = raw as Record<string, unknown>;
    if (typeof candidate.type !== 'string') {
        return null;
    }

    return candidate as BevyToUi;
}

/** Check if running in WASM mode (Tauri or Electron with Bevy WASM) */
function isWasmMode(): boolean {
    return '__TAURI__' in window ||
           '__TAURI_INTERNALS__' in window ||
           '__ELECTRON__' in window;
}

function getNativeIpc(): { postMessage: (msg: string) => void } | null {
    if (window.__PENTIMENTO_IPC__) {
        return window.__PENTIMENTO_IPC__;
    }
    if (window.ipc) {
        return window.ipc;
    }
    return null;
}

class BevyBridge {
    private handlers: Set<MessageHandler> = new Set();
    private pendingLayout: LayoutInfo | null = null;
    private layoutDebounceTimer: ReturnType<typeof setTimeout> | null = null;
    private readonly wasmMode: boolean;
    private disposed = false;
    private readonly nativeReadyListener: EventListener | null = null;
    // Only coalesced, idempotent bootstrap state is replayable. Never queue
    // painting, geometry, undo, creation, or other mutation commands.
    private readonly pendingNativeState = new Map<string, UiToBevy>();
    private readonly wasmMessageListener: EventListener | null = null;
    private readonly nativeMessageReceiver: ((msg: string) => void) | null = null;
    private readonly previousNativeMessageReceiver: ((msg: string) => void) | undefined;

    constructor() {
        this.wasmMode = isWasmMode();

        if (this.wasmMode) {
            // WASM mode (Tauri/Electron): Listen for CustomEvents from Bevy WASM
            this.wasmMessageListener = ((event: Event) => {
                try {
                    const msg = parseBevyMessage(JSON.parse((event as CustomEvent<string>).detail));
                    if (!msg) {
                        throw new Error('Invalid Bevy WASM message shape');
                    }
                    this.handlers.forEach(handler => handler(msg));
                } catch (e) {
                    console.error('Failed to parse Bevy WASM message:', e);
                }
            }) as EventListener;
            window.addEventListener('pentimento:bevy-to-ui', this.wasmMessageListener);
        } else {
            const ipc = getNativeIpc();
            if (!window.__PENTIMENTO_IPC__ && ipc) {
                window.__PENTIMENTO_IPC__ = ipc;
            }
            // Native modes: Set up message receiver (called from Rust)
            this.previousNativeMessageReceiver = window.__PENTIMENTO_RECEIVE__;
            this.nativeMessageReceiver = (msgJson: string) => {
                try {
                    const msg = parseBevyMessage(JSON.parse(msgJson));
                    if (!msg) {
                        throw new Error('Invalid IPC message shape');
                    }
                    this.handlers.forEach(handler => handler(msg));
                } catch (e) {
                    console.error('Failed to parse IPC message:', e);
                }
            };
            window.__PENTIMENTO_RECEIVE__ = this.nativeMessageReceiver;
            this.nativeReadyListener = () => this.flushNativeBootstrap();
            window.addEventListener('pentimento:ipc-ready', this.nativeReadyListener);
            // CEF hears this console signal even before window.ipc exists and
            // responds with the explicit ready event. It also works on reload.
            console.log('__PENTIMENTO_UI_RECEIVER_READY__');
        }
    }

    /**
     * Subscribe to messages from Bevy
     * Returns an unsubscribe function
     */
    subscribe(handler: MessageHandler): () => void {
        this.handlers.add(handler);
        return () => this.handlers.delete(handler);
    }

    private flushNativeBootstrap(): void {
        if (this.disposed || window.__PENTIMENTO_RECEIVE__ !== this.nativeMessageReceiver) return;
        const ipc = getNativeIpc();
        if (!ipc) return;
        const pending = [...this.pendingNativeState.values()];
        this.pendingNativeState.clear();
        for (const message of pending) ipc.postMessage(JSON.stringify(message));
    }

    private send(msg: UiToBevy): void {
        if (this.disposed) return;
        if (this.wasmMode) {
            // WASM mode (Tauri/Electron): Send via CustomEvent to Bevy WASM
            window.dispatchEvent(new CustomEvent('pentimento:ui-to-bevy', {
                detail: JSON.stringify(msg)
            }));
        } else {
            // Native modes: Use IPC injected by Rust
            const ipc = getNativeIpc();
            if (ipc) {
                // A fresh direct state supersedes any older startup snapshot.
                this.pendingNativeState.delete(msg.type);
                ipc.postMessage(JSON.stringify(msg));
            } else if (['RequestBrushState', 'GetDepthViewState', 'LayoutUpdate', 'SetUiInputCapture', 'UiDirty'].includes(msg.type)) {
                this.pendingNativeState.set(msg.type, msg);
            } else {
                console.warn('IPC not available; mutation command was not queued.');
            }
        }
    }

    /**
     * Mark UI as dirty (needs re-capture)
     */
    markDirty(): void {
        this.send({ type: 'UiDirty' });
    }

    /**
     * Update layout info for input routing (debounced)
     */
    updateLayout(layout: LayoutInfo): void {
        if (this.disposed) return;
        this.pendingLayout = layout;
        if (this.layoutDebounceTimer !== null) return;
        // Keep the latest rectangles without postponing delivery indefinitely.
        this.layoutDebounceTimer = setTimeout(() => {
            this.layoutDebounceTimer = null;
            const pending = this.pendingLayout;
            this.pendingLayout = null;
            if (pending) this.send({ type: 'LayoutUpdate', data: pending });
        }, 16); // ~60fps max
    }

    dispose(): void {
        this.disposed = true;
        this.pendingNativeState.clear();
        this.pendingLayout = null;
        if (this.nativeReadyListener) {
            window.removeEventListener('pentimento:ipc-ready', this.nativeReadyListener);
        }
        if (this.layoutDebounceTimer) {
            clearTimeout(this.layoutDebounceTimer);
            this.layoutDebounceTimer = null;
        }

        if (this.wasmMessageListener) {
            window.removeEventListener('pentimento:bevy-to-ui', this.wasmMessageListener);
        }

        if (
            this.nativeMessageReceiver &&
            window.__PENTIMENTO_RECEIVE__ === this.nativeMessageReceiver
        ) {
            if (this.previousNativeMessageReceiver) {
                window.__PENTIMENTO_RECEIVE__ = this.previousNativeMessageReceiver;
            } else {
                delete window.__PENTIMENTO_RECEIVE__;
            }
        }

        this.handlers.clear();
    }

    // Camera controls
    cameraOrbit(deltaX: number, deltaY: number): void {
        this.send({
            type: 'CameraCommand',
            data: { Orbit: { delta_x: deltaX, delta_y: deltaY } }
        });
    }

    cameraPan(deltaX: number, deltaY: number): void {
        this.send({
            type: 'CameraCommand',
            data: { Pan: { delta_x: deltaX, delta_y: deltaY } }
        });
    }

    cameraZoom(delta: number): void {
        this.send({
            type: 'CameraCommand',
            data: { Zoom: { delta } }
        });
    }

    /** Show the whole object being worked on. */
    cameraFrame(): void {
        this.send({ type: 'CameraCommand', data: { Frame: null } });
    }

    cameraReset(): void {
        this.send({
            type: 'CameraCommand',
            data: { Reset: null }
        });
    }

    // Object manipulation
    selectObjects(ids: string[]): void {
        this.send({
            type: 'ObjectCommand',
            data: { Select: { ids } }
        });
    }

    deleteObjects(ids: string[]): void {
        this.send({
            type: 'ObjectCommand',
            data: { Delete: { ids } }
        });
    }

    // Material editing
    updateMaterialProperty(materialId: string, property: string, value: unknown): void {
        this.send({
            type: 'MaterialCommand',
            data: {
                UpdateProperty: {
                    material_id: materialId,
                    property,
                    value
                }
            }
        });
    }

    // Diffusion
    startDiffusion(request: {
        taskId: string;
        prompt: string;
        negativePrompt?: string;
        width: number;
        height: number;
        steps: number;
        guidanceScale: number;
        seed?: number;
    }): void {
        this.send({
            type: 'StartDiffusion',
            data: {
                task_id: request.taskId,
                prompt: request.prompt,
                negative_prompt: request.negativePrompt ?? null,
                width: request.width,
                height: request.height,
                steps: request.steps,
                guidance_scale: request.guidanceScale,
                seed: request.seed ?? null,
                target_material_slot: null,
            }
        });
    }

    cancelDiffusion(taskId: string): void {
        this.send({ type: 'CancelDiffusion', data: { task_id: taskId } });
    }

    // Lighting controls
    updateLighting(settings: {
        sunDirection?: [number, number, number];
        sunColor?: [number, number, number];
        sunIntensity?: number;
        ambientColor?: [number, number, number];
        ambientIntensity?: number;
        timeOfDay?: number;
        cloudiness?: number;
        useTimeOfDay?: boolean;
        moonPhase?: number;
        azimuthAngle?: number;
        pollution?: number;
    }): void {
        this.send({
            type: 'UpdateLighting',
            data: {
                sun_direction: settings.sunDirection ?? [-0.5, -0.7, -0.5],
                sun_color: settings.sunColor ?? [1.0, 0.98, 0.95],
                sun_intensity: settings.sunIntensity ?? 10000.0,
                ambient_color: settings.ambientColor ?? [0.6, 0.7, 1.0],
                ambient_intensity: settings.ambientIntensity ?? 500.0,
                time_of_day: settings.timeOfDay ?? 12.0,
                cloudiness: settings.cloudiness ?? 0.0,
                use_time_of_day: settings.useTimeOfDay ?? true,
                moon_phase: settings.moonPhase ?? 0.5,
                azimuth_angle: settings.azimuthAngle ?? 0.0,
                pollution: settings.pollution ?? 0.0,
            }
        });
    }

    // Ambient occlusion controls
    updateAmbientOcclusion(settings: {
        enabled: boolean;
        qualityLevel: number;
        constantObjectThickness: number;
    }): void {
        this.send({
            type: 'UpdateAmbientOcclusion',
            data: {
                enabled: settings.enabled,
                quality_level: settings.qualityLevel,
                constant_object_thickness: settings.constantObjectThickness,
            }
        });
    }

    // Add object to scene
    addObject(request: {
        primitiveType: string;
        position?: [number, number, number];
        name?: string;
    }): void {
        this.send({
            type: 'AddObject',
            data: {
                primitive_type: request.primitiveType,
                position: request.position ?? null,
                name: request.name ?? null,
            }
        });
    }

    paintCommand(data: PaintCommand): void {
        this.send({ type: 'PaintCommand', data });
    }

    sculptCommand(data: SculptCommand): void {
        this.send({ type: 'SculptCommand', data });
    }

    setUiInputCapture(keyboard: boolean): void {
        this.send({ type: 'SetUiInputCapture', data: { keyboard } });
    }

    requestBrushState(): void {
        this.send({ type: 'RequestBrushState' });
    }

    projectCommand(data:ProjectCommand):void {this.send({type:"ProjectCommand",data});}

    modelCommand(data: ModelCommand): void {
        this.send({ type: 'ModelCommand', data });
    }

    /** Open the file chooser of the desktop; `FileChosen` answers. */
    chooseFile(purpose: FileUse, current: string): void {
        this.send({ type: 'ChooseFile', data: { purpose, current } });
    }

    // Depth view
    getDepthViewState(): void {
        this.send({ type: 'GetDepthViewState' });
    }

    setDepthView(enabled: boolean): void {
        this.send({ type: 'SetDepthView', data: { enabled } });
    }

    setEditMode(mode: EditMode): void {
        this.send({ type: 'SetEditMode', data: { mode } });
    }

    // Add paint canvas
    addPaintCanvas(options?: { width?: number; height?: number }): void {
        this.send({
            type: 'AddPaintCanvas',
            data: {
                width: options?.width ?? null,
                height: options?.height ?? null,
            }
        });
    }
}

export const bridge = new BevyBridge();

/**
 * Set up automatic dirty marking on DOM mutations
 */
export function setupAutoMarkDirty(target: Node = document.body): DisposeFn {
    activeAutoMarkDirtyCleanup?.();

    const observer = new MutationObserver(() => {
        bridge.markDirty();
    });
    const handleResize = () => {
        bridge.markDirty();
    };
    let cleanedUp = false;

    observer.observe(target, {
        childList: true,
        subtree: true,
        attributes: true,
        characterData: true,
    });

    // Also mark dirty on window resize
    window.addEventListener('resize', handleResize);

    const cleanup = () => {
        if (cleanedUp) {
            return;
        }

        cleanedUp = true;
        observer.disconnect();
        window.removeEventListener('resize', handleResize);

        if (activeAutoMarkDirtyCleanup === cleanup) {
            activeAutoMarkDirtyCleanup = null;
        }
    };

    activeAutoMarkDirtyCleanup = cleanup;

    return cleanup;
}
