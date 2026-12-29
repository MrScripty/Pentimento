<script lang="ts">
    import { onMount } from 'svelte';
    import { bridge } from '$lib/bridge';
    import { studio } from '$lib/studio.svelte';
    import { connectDepthView, initialDepthViewState } from '$lib/depth-view';
    import type { DepthViewController } from '$lib/depth-view';
    import type { EditMode, MaterialProgress, SculptHistoryState } from '$lib/types';
    import RecoveryDialog from './RecoveryDialog.svelte';
    import { browserHost, newBrowserProject } from '$lib/browser-files';
    import { files } from '$lib/files.svelte';
    import { look, objectsWith } from '$lib/look.svelte';
    import ProjectDialog from './ProjectDialog.svelte';

    interface Props {
        mode: EditMode;
        renderStats: {
            fps: number;
            frameTime: number;
        };
    }

    let { renderStats, mode }: Props = $props();
    let project = $derived(files.project);
    let projectOperation = $derived(files.operation);
    let materials = $state.raw<MaterialProgress>({ done: 0, total: 0 });
    let paintUndo = $state(false);
    let paintRedo = $state(false);
    let sculptHistory = $state<SculptHistoryState>({ undo_strokes: 0, redo_strokes: 0, active: false, notice: null });
    let canUndo = $derived(mode === 'None' ? !!look.state?.can_undo : mode === 'MeshEdit' ? !!studio.modeling?.can_undo : mode === 'Paint' ? paintUndo : mode === 'Sculpt' && !sculptHistory.active && sculptHistory.undo_strokes > 0);
    let chosen = $derived(mode === 'None' && (look.state?.selected ?? 0) > 0);
    let canRedo = $derived(mode === 'None' ? !!look.state?.can_redo : mode === 'MeshEdit' ? !!studio.modeling?.can_redo : mode === 'Paint' ? paintRedo : mode === 'Sculpt' && !sculptHistory.active && sculptHistory.redo_strokes > 0);

    onMount(() => bridge.subscribe(message => {
        if (message.type === 'PaintBrushStateChanged') {
            paintUndo = message.data.can_undo;
            paintRedo = message.data.can_redo;
        } else if (message.type === 'SculptHistoryChanged') {
            sculptHistory = message.data;
        } else if(message.type==='ProjectStateChanged'){
            files.project = message.data;
        } else if (browserHost() && message.type === 'ProjectOperationFinished'
                && message.data.operation === 'New' && message.data.success) {
            newBrowserProject();
        } else if (message.type === 'MaterialProgress') {
            materials = message.data;
        }
    }));

    // Track which dropdown is open
    let openMenu = $state<string | null>(null);

    const modes: { mode: EditMode; label: string; hint: string }[] = [
        { mode: 'None', label: 'Object', hint: 'Select, move and add objects' },
        { mode: 'Paint', label: 'Paint', hint: 'Paint on objects or a canvas (Shift+Tab)' },
        { mode: 'Sculpt', label: 'Sculpt', hint: 'Shape the selected object (Ctrl+Tab)' },
        { mode: 'MeshEdit', label: 'Edit mesh', hint: 'Model the selected object from vertices, edges and faces (Tab)' },
    ];

    // Only backend messages can change the displayed depth state.
    let depthView = $state(initialDepthViewState());
    let depthController: DepthViewController | null = null;
    let depthViewReason = $derived(depthView.reason ?? (
        depthView.available ? null : 'Depth view is unavailable.'
    ));

    onMount(() => {
        depthController = connectDepthView(bridge, (state) => { depthView = state; });
        return () => {
            depthController?.dispose();
            depthController = null;
        };
    });
    let toolbarElement: HTMLElement | null = null;

    function handleResetCamera() {
        bridge.cameraReset();
    }

    function toggleMenu(menu: string) {
        if(menu==='file')bridge.projectCommand('GetState');
        openMenu = openMenu === menu ? null : menu;
    }

    function closeMenu() {
        openMenu = null;
    }

    function handleWindowClick(event: MouseEvent) {
        if (!openMenu || !toolbarElement || !(event.target instanceof Node)) {
            return;
        }

        if (!toolbarElement.contains(event.target)) {
            closeMenu();
        }
    }

    function handleWindowKeydown(event: KeyboardEvent) {
        if (event.key === 'Escape' && openMenu) {
            event.preventDefault();
            closeMenu();
        }
        if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.repeat && !projectOperation && !files.recovery) {
            const key = event.key.toLowerCase();
            const action = key === 's' ? (event.shiftKey ? 'save-as' : 'save') : key === 'o' && !event.shiftKey ? 'open' : null;
            if (action) {
                event.preventDefault();
                handleMenuAction(action);
            }
        }
    }

    function handleMenuAction(action: string) {
        if (action === 'save' && project.available && project.path && !project.blocked) {
            // Right after a stroke the editor may still be busy; it saves as soon as it can.
            bridge.projectCommand({ Save: { path: project.path } });
        } else if((action==='new'||action==='save'||action==='open'||action==='save-as') && project.available && !project.active){
            files.ask(action === 'new' ? 'New' : action === 'open' ? 'Open' : 'Save');
        }
        if (action === 'import') files.ask('Import');
        if (action === 'import-source') files.ask('ImportAtSource');
        if (action === 'export-model') files.ask('Export');
        if ((action === 'undo' && canUndo) || (action === 'redo' && canRedo)) {
            const command = action === 'undo' ? 'Undo' : 'Redo';
            if (mode === 'Paint') bridge.paintCommand(command);
            else if (mode === 'Sculpt') bridge.sculptCommand(command);
            else if (mode === 'MeshEdit') bridge.modelingCommand(command);
            else objectsWith(command);
        }
        if (action === 'duplicate' && chosen) objectsWith('Duplicate');
        if (action === 'editableCopy' && chosen) objectsWith('EditableCopy');
        if (action === 'delete' && chosen) objectsWith('Delete');
        if (action === 'picture') files.ask('Render');
        if (action === 'export') studio.exporting = true;
        if (action === 'zoom-in') bridge.cameraZoom(2);
        if (action === 'zoom-out') bridge.cameraZoom(-2);
        if (action === 'frame') bridge.cameraFrame();
        closeMenu();
    }
</script>

<svelte:window onclick={handleWindowClick} onkeydown={handleWindowKeydown} />
{#if projectOperation}<ProjectDialog operation={projectOperation} {project} onclose={() => (files.operation = null)}/>{/if}

{#if files.recovery}<RecoveryDialog onclose={() => files.recovery = false} />{/if}

{#if files.notice}
    <div role="alert" style="position:absolute;top:55px;left:12px;z-index:30;background:#24262c;color:white;padding:12px;pointer-events:auto">
        {files.notice} <button type="button" onclick={() => files.notice = ''}>Dismiss</button>
    </div>
{/if}
<header bind:this={toolbarElement} class="toolbar panel">
    <div class="toolbar-left">
        <h1 class="title">Pentimento</h1>
        <nav class="nav">
            <div class="menu-container">
                <button
                    type="button"
                    class="nav-button"
                    class:active={openMenu === 'file'}
                    aria-haspopup="menu"
                    aria-expanded={openMenu === 'file'}
                    onclick={() => toggleMenu('file')}
                >
                    File
                </button>
                {#if openMenu === 'file'}
                    <div class="dropdown" role="menu" aria-label="File">
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => handleMenuAction('new')}>New Project</button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => handleMenuAction('open')}>Open...<kbd aria-hidden="true">Ctrl O</kbd></button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => handleMenuAction('save')}>Save<kbd aria-hidden="true">Ctrl S</kbd></button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => handleMenuAction('save-as')}>Save As...<kbd aria-hidden="true">Ctrl Shift S</kbd></button>
                        <div class="dropdown-divider"></div>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} title={browserHost() ? 'Select one model together with its materials, images and buffers' : undefined} onclick={() => handleMenuAction('import')}>Import model...</button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} title="Keep the file’s scale, origins and placement so parts of an assembly line up. Objects can overlap." onclick={() => handleMenuAction('import-source')}>Import at file coordinates...</button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => handleMenuAction('export-model')}>Export model...</button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={mode !== 'Paint'} onclick={() => handleMenuAction('export')}>Export images...</button>
                        {#if look.state}<button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready || look.state.busy} onclick={() => handleMenuAction('picture')}>Save picture...</button>{/if}
                        {#if browserHost()}<button type="button" class="dropdown-item" role="menuitem" disabled={!files.ready} onclick={() => { closeMenu(); files.recovery = true; }}>Recover browser copy...</button>{/if}
                        {#if project.notice}<p class="project-notice" role="status">{project.notice}</p>{/if}
                    </div>
                {/if}
            </div>
            <div class="menu-container">
                <button
                    type="button"
                    class="nav-button"
                    class:active={openMenu === 'edit'}
                    aria-haspopup="menu"
                    aria-expanded={openMenu === 'edit'}
                    onclick={() => toggleMenu('edit')}
                >
                    Edit
                </button>
                {#if openMenu === 'edit'}
                    <div class="dropdown" role="menu" aria-label="Edit">
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!canUndo} onclick={() => handleMenuAction('undo')}>Undo<kbd aria-hidden="true">Ctrl Z</kbd></button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!canRedo} onclick={() => handleMenuAction('redo')}>Redo<kbd aria-hidden="true">Ctrl Shift Z</kbd></button>
                        <div class="dropdown-divider"></div>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!chosen} onclick={() => handleMenuAction('duplicate')}>Duplicate<kbd aria-hidden="true">Shift D</kbd></button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!chosen} onclick={() => handleMenuAction('editableCopy')}>Make editable copy</button>
                        <button type="button" class="dropdown-item" role="menuitem" disabled={!chosen} onclick={() => handleMenuAction('delete')}>Delete<kbd aria-hidden="true">Del</kbd></button>
                    </div>
                {/if}
            </div>
            <div class="menu-container">
                <button
                    type="button"
                    class="nav-button"
                    class:active={openMenu === 'view'}
                    aria-haspopup="menu"
                    aria-expanded={openMenu === 'view'}
                    onclick={() => toggleMenu('view')}
                >
                    View
                </button>
                {#if openMenu === 'view'}
                    <div class="dropdown" role="menu" aria-label="View">
                        <button type="button" class="dropdown-item" role="menuitem" onclick={() => handleMenuAction('zoom-in')}>Zoom In</button>
                        <button type="button" class="dropdown-item" role="menuitem" onclick={() => handleMenuAction('zoom-out')}>Zoom Out</button>
                        <button type="button" class="dropdown-item" role="menuitem" onclick={() => handleMenuAction('frame')}>Frame Object<kbd aria-hidden="true">.</kbd></button>
                    </div>
                {/if}
            </div>
        </nav>
    </div>

    <div class="toolbar-center">
        <div class="tool-group" role="group" aria-label="Editing mode">
            {#each modes as item}
                <button
                    type="button"
                    class="mode-button"
                    class:selected={mode === item.mode}
                    title={item.hint}
                    aria-pressed={mode === item.mode}
                    onclick={() => { if (mode !== item.mode) bridge.setEditMode(item.mode); }}
                >
                    {item.label}
                </button>
            {/each}
        </div>
    </div>

    <div class="toolbar-right">
        {#if materials.done < materials.total}
            <span
                class="material-progress"
                role="progressbar"
                aria-label="Working out materials"
                aria-valuemin="0"
                aria-valuemax={materials.total}
                aria-valuenow={materials.done}
                title="You can go on working. Pictures wait for the materials."
            >Working out materials: {materials.done} of {materials.total}</span>
        {/if}
        <button
            type="button"
            class="tool-button"
            class:selected={depthView.enabled}
            title={depthViewReason ?? 'Depth View'}
            aria-label="Toggle depth view"
            aria-pressed={depthView.enabled}
            aria-describedby="depth-view-status"
            disabled={!depthView.available}
            onclick={() => depthController?.toggle()}
        >
            <span class="icon">D</span>
        </button>
        <span id="depth-view-status" class="depth-view-status" role="status" hidden={!depthViewReason} title={depthViewReason ?? undefined}>
            {depthViewReason ?? ''}
        </span>
        <button type="button" class="nav-button" onclick={handleResetCamera}>Reset Camera</button>
        <div class="stats">
            {#if renderStats.fps > 0}
                <span class="stat">{renderStats.fps.toFixed(0)} FPS</span>
                <span class="stat">{renderStats.frameTime.toFixed(1)}ms</span>
            {/if}
        </div>
    </div>
</header>

<style>
    .tool-button:disabled {
        cursor: not-allowed;
        opacity: 0.5;
    }

    .depth-view-status {
        max-width: 220px;
        font-size: 11px;
        color: rgba(255, 255, 255, 0.7);
    }

    .material-progress {
        white-space: nowrap;
        font-size: 12px;
        color: rgba(255, 255, 255, 0.8);
    }

    .toolbar {
        background: #1e1e1e;
        border: none;
        backdrop-filter: none;
        position: fixed;
        top: 0;
        left: 0;
        right: 0;
        height: 48px;
        display: flex;
        align-items: center;
        justify-content: space-between;
        padding: 0 16px;
        z-index: 140;
    }

    .toolbar-left,
    .toolbar-center,
    .toolbar-right {
        display: flex;
        align-items: center;
        gap: 16px;
    }

    /* Equal sides keep the mode buttons in the middle whatever stands beside them. */
    .toolbar-left,
    .toolbar-right {
        flex: 1;
    }

    .toolbar-right {
        justify-content: flex-end;
    }

    .title {
        font-size: 16px;
        font-weight: 600;
        color: white;
        margin: 0;
    }

    .nav {
        display: flex;
        gap: 4px;
    }

    .nav-button {
        background: transparent;
        border: none;
        color: rgba(255, 255, 255, 0.8);
        padding: 6px 12px;
        border-radius: 4px;
        font-size: 13px;
        cursor: pointer;
        transition: background 0.15s;
    }

    @media (max-width: 999px) {
        .toolbar .title { display: none; }
        .toolbar-left, .toolbar-right { gap: 5px; }
        .nav-button { padding: 6px; }
    }

    .nav-button:hover,
    .nav-button.active {
        background: rgba(255, 255, 255, 0.1);
        color: white;
    }

    .nav-button:focus-visible,
    .dropdown-item:focus-visible,
    .mode-button:focus-visible,
    .tool-button:focus-visible {
        outline: 2px solid var(--accent);
        outline-offset: 2px;
    }

    .menu-container {
        position: relative;
    }

    .dropdown {
        position: absolute;
        top: 100%;
        left: 0;
        margin-top: 4px;
        min-width: 160px;
        background: rgba(30, 30, 30, 0.95);
        backdrop-filter: blur(10px);
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 6px;
        padding: 4px;
        z-index: 200;
    }

    .dropdown-item {
        display: flex;
        align-items: baseline;
        white-space: nowrap;
        width: 100%;
        padding: 8px 12px;
        background: transparent;
        border: none;
        color: rgba(255, 255, 255, 0.9);
        font-size: 13px;
        text-align: left;
        cursor: pointer;
        border-radius: 4px;
        transition: background 0.1s;
    }

    .dropdown-item kbd {
        margin-left: auto;
        padding-left: 24px;
        font: inherit;
        opacity: 0.55;
    }

    .dropdown-item:hover {
        background: rgba(255, 255, 255, 0.1);
    }

    .dropdown-item:disabled {
        opacity: 0.45;
        cursor: default;
        background: transparent;
    }

    .dropdown-divider {
        height: 1px;
        background: rgba(255, 255, 255, 0.1);
        margin: 4px 0;
    }

    .tool-group {
        display: flex;
        gap: 2px;
        background: rgba(0, 0, 0, 0.3);
        padding: 4px;
        border-radius: 6px;
    }

    .tool-button {
        background: transparent;
        border: none;
        color: rgba(255, 255, 255, 0.7);
        width: 32px;
        height: 32px;
        border-radius: 4px;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: center;
        transition: all 0.15s;
    }

    .tool-button:hover {
        background: rgba(255, 255, 255, 0.15);
        color: white;
    }

    .tool-button.selected {
        background: var(--accent);
        color: var(--on-accent);
    }

    .mode-button {
        background: transparent;
        border: none;
        color: rgba(255, 255, 255, 0.75);
        padding: 7px 14px;
        border-radius: 4px;
        font-size: 13px;
        cursor: pointer;
    }

    .mode-button:hover {
        background: rgba(255, 255, 255, 0.15);
        color: white;
    }

    .mode-button.selected {
        background: var(--accent);
        color: var(--on-accent);
    }

    .icon {
        font-size: 16px;
    }

    .stats {
        display: flex;
        gap: 12px;
        font-size: 12px;
        color: rgba(255, 255, 255, 0.5);
        font-family: monospace;
    }

    .stat {
        min-width: 60px;
    }
</style>
