<script lang="ts">
    import Toolbar from '$lib/components/Toolbar.svelte';
    import SidePanel from '$lib/components/SidePanel.svelte';
    import AddObjectMenu from '$lib/components/AddObjectMenu.svelte';
    import Workspace from '$lib/components/studio/Workspace.svelte';
    import { bridge } from '$lib/bridge';
    import { onMount } from 'svelte';

    let renderStats = $state({
        fps: 0,
        frameTime: 0,
    });

    let errorMessage = $state('');
    let modelingErrorSince = 0;
    let projectNotice=$state('');
    let noticeTimer: ReturnType<typeof setTimeout> | undefined;
    let paintNotice: string | null = null;

    // Edit mode state
    let editMode = $state<'None' | 'Paint' | 'MeshEdit' | 'Sculpt' | 'Render'>('None');

    // Add object menu state
    let showAddMenu = $state(false);
    let addMenuPosition = $state({ x: 0, y: 0 });

    function handleMousemove(e: MouseEvent) {
        // Track mouse position for menu placement
        if (!showAddMenu) {
            addMenuPosition = { x: e.clientX, y: e.clientY };
        }
    }

    function handleKeydown(e: KeyboardEvent) {
        // The renderer enters and leaves mesh edit mode with Tab. Unless a control has the
        // keyboard already, it must not go to one, which would then take the next keys.
        if (e.key === 'Tab' && !e.shiftKey && document.activeElement === document.body) e.preventDefault();
        // The renderer undoes. The browser would also take back what was last typed into a
        // field, and give that field the keyboard.
        const typing = document.activeElement instanceof HTMLElement && document.activeElement.matches('input:not([type=range], [type=checkbox], [type=radio]), textarea');
        if (typing || e.defaultPrevented || e.isComposing || document.activeElement?.closest('[data-takes-keys], [role="dialog"], [contenteditable="true"]')) return;
        if ((e.ctrlKey || e.metaKey) && ['z', 'y'].includes(e.key.toLowerCase())) e.preventDefault();
        if (!e.repeat && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey
            && (e.key === '.' || e.code === 'NumpadDecimal')) {
            e.preventDefault();
            bridge.cameraFrame();
        }
        // Shift+A opens the add object menu at last known cursor position
        // Note: key is lowercase 'a' because the Bevy keyboard forwarding uses lowercase letters
        if (e.shiftKey && e.key.toLowerCase() === 'a') {
            e.preventDefault();
            showAddMenu = true;
        }
    }

    onMount(() => {
        // Subscribe to messages from Bevy
        const unsubscribe = bridge.subscribe((msg) => {
            switch (msg.type) {
                case 'RenderStats':
                    renderStats = {
                        fps: msg.data.fps,
                        frameTime: msg.data.frame_time_ms,
                    };
                    break;
                case 'Error':
                    errorMessage = msg.data.message;
                    modelingErrorSince = msg.data.code === 'mesh_edit' ? performance.now() : 0;
                    break;
                case 'ModelingStateChanged':
                    // The next step makes a refusal outdated, but not the report that comes with it.
                    if (modelingErrorSince && performance.now() - modelingErrorSince > 500) {
                        errorMessage = '';
                        modelingErrorSince = 0;
                    }
                    break;
                case 'ProjectOperationFinished':
                    projectNotice=msg.data.success?msg.data.message:'';
                    clearTimeout(noticeTimer);
                    noticeTimer = setTimeout(() => (projectNotice = ''), 5000);
                    if(msg.data.success)errorMessage='';
                    break;
                case 'PaintBrushStateChanged': {
                    // A painting refusal is also the panel's notice; both end together.
                    const notice = msg.data.target?.notice ?? null;
                    if (paintNotice && paintNotice === errorMessage && notice !== paintNotice) errorMessage = '';
                    paintNotice = notice;
                    break;
                }
                case 'EditModeChanged':
                    if (msg.data.mode !== editMode) errorMessage = '';
                    editMode = msg.data.mode;
                    break;
            }
        });

        return unsubscribe;
    });
</script>

<svelte:window onkeydown={handleKeydown} onmousemove={handleMousemove} />

<div class="app">
    <Toolbar {renderStats} mode={editMode} />
    <div hidden={editMode !== 'None'}><SidePanel active={editMode === 'None'} /></div>
    <AddObjectMenu
        show={showAddMenu}
        position={addMenuPosition}
        onClose={() => (showAddMenu = false)}
    />
    <Workspace mode={editMode} pointer={addMenuPosition} />
    {#if projectNotice}<div class="global-project-notice panel interactive" data-ui-region="project-notice" role="status"><span>{projectNotice}</span><button type="button" aria-label="Dismiss project notice" onclick={()=>projectNotice=''}>Dismiss</button></div>{/if}
    {#if errorMessage}
        <div class="global-error panel interactive" data-ui-region="global-error" role="alert">
            <span>{errorMessage}</span>
            <button type="button" aria-label="Dismiss error" onclick={() => (errorMessage = '')}>Dismiss</button>
        </div>
    {/if}
</div>

<style>
    .global-project-notice{position:fixed;bottom:18px;left:18px;z-index:290;display:flex;align-items:center;gap:16px;max-width:min(600px,calc(100vw - 36px));padding:12px 16px;background:#242a33;border:1px solid #6d849c;border-radius:6px;color:#e0eaf5;font:13px/1.5 system-ui,sans-serif}.global-project-notice button{padding:5px 8px;background:#334154;border:1px solid #6d849c;border-radius:4px;color:inherit}
    .global-error { position: fixed; bottom: 18px; left: 18px; z-index: 300; display: flex; align-items: center; gap: 16px; max-width: min(580px, calc(100vw - 36px)); padding: 14px 16px; border: 1px solid #bd8767; border-radius: 8px; background: #2f2423; color: #ffe1c7; font: 13px/1.5 system-ui, sans-serif; }
    .global-error button { flex-shrink: 0; color: inherit; background: #48312b; border: 1px solid #bd8767; border-radius: 4px; padding: 5px 8px; cursor: pointer; }
    .global-error button:focus-visible { outline: 2px solid #9abaff; outline-offset: 2px; }
    .app {
        width: 100vw;
        height: 100vh;
        /* Let events pass through to the canvas below */
        pointer-events: none;
    }

    /* Only enable pointer events on actual interactive elements, not wrapper divs */
    .app :global(button),
    .app :global(input),
    .app :global(select),
    .app :global(textarea),
    .app :global(a),
    .app :global(label),
    .app :global([role="button"]),
    .app :global(.interactive),
    .app :global(.toolbar),
    .app :global(.side-panel),
    .app :global(.add-menu-backdrop) {
        pointer-events: auto;
    }
</style>
