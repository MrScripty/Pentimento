<script lang="ts">
    import { onMount } from 'svelte';
    import { restoreBrowserProject } from '$lib/browser-files';
    import { listCopies, removeCopy } from '$lib/browser-recovery';
    import type { StoredEntry } from '$lib/browser-recovery';

    let { onclose }: { onclose: () => void } = $props();
    let dialog: HTMLDialogElement;
    let copies = $state.raw<StoredEntry[]>([]);
    let pending = $state(true);
    let error = $state('');
    let choice = $state<{entry: StoredEntry; remove: boolean} | null>(null);
    const date = (entry: StoredEntry) => new Date(entry.created).toLocaleString();
    const size = (entry: StoredEntry) => entry.size < 1048576
        ? Math.ceil(entry.size / 1024) + ' KiB'
        : (entry.size / 1048576).toFixed(1) + ' MiB';

    async function refresh() {
        pending = true;
        error = '';
        choice = null;
        try {
            copies = await listCopies();
        } catch (problem) {
            error = 'Could not read browser storage. ' + problem;
        } finally {
            pending = false;
        }
    }

    async function apply() {
        if (!choice || pending) return;
        pending = true;
        error = '';
        try {
            if (choice.remove) {
                await removeCopy(choice.entry);
                await refresh();
            } else {
                await restoreBrowserProject(choice.entry);
                dialog.close();
            }
        } catch (problem) {
            error = String(problem);
            choice = null;
        } finally {
            pending = false;
        }
    }

    onMount(() => {
        dialog.showModal();
        void refresh();
    });
</script>

<dialog bind:this={dialog} data-ui-region="browser-projects" data-takes-keys
    aria-labelledby="recovery-heading" {onclose}
    oncancel={event => {
        if (pending || choice) event.preventDefault();
        if (!pending) choice = null;
    }}>
    <h2 id="recovery-heading">Browser projects</h2>
    <p>Copies are kept on this device. Keep a downloaded .pentimento file before clearing browser data.</p>
    {#if error}<p role="alert">{error}</p>{/if}
    {#if choice}
        <section>
            <strong>{choice.entry.name ?? 'Recovered project'}</strong>
            <p>{date(choice.entry)} · {size(choice.entry)}</p>
            <p>{choice.remove
                ? 'Delete this copy from browser storage? This cannot be undone.'
                : 'Replace the open project? Unsaved edits and undo history will be lost.'}</p>
        </section>
        <footer>
            <button type="button" disabled={pending} onclick={() => choice = null}>Cancel</button>
            <button type="button" disabled={pending} onclick={apply}>
                {choice.remove ? 'Delete copy' : 'Replace and open'}
            </button>
        </footer>
    {:else}
        {#if pending}
            <p role="status">Reading browser projects…</p>
        {:else if copies.length}
            <ul>
                {#each copies as entry (entry.id)}
                    <li>
                        <div><strong>{entry.name ?? 'Recovered project'}</strong>
                            <span>{entry.kind === 'save' ? 'Saved' : 'Autosaved'} · {date(entry)} · {size(entry)}</span>
                        </div>
                        <button type="button" onclick={() => choice = {entry, remove: false}}>Open</button>
                        <button type="button" onclick={() => choice = {entry, remove: true}}>Delete</button>
                    </li>
                {/each}
            </ul>
        {:else if !error}
            <p role="status">No projects have been saved in this browser.</p>
        {/if}
        <footer>
            <button type="button" disabled={pending} onclick={refresh}>Refresh</button>
            <button type="button" onclick={() => dialog.close()}>Close</button>
        </footer>
    {/if}
</dialog>

<style>
    dialog {
        pointer-events: auto;
        width: min(510px, 90vw);
        max-height: 85vh;
        margin: auto;
        padding: 20px;
        border: 1px solid #535457;
        border-radius: 6px;
        background: #2c2d30;
        color: #f3f1eb;
        font-size: 13px;
    }
    dialog::backdrop { background: #0008; }
    h2 { font-size: 17px; font-weight: 600; }
    p { margin: 10px 0; line-height: 1.5; }
    ul { max-height: 45vh; overflow: auto; }
    section, li { padding: 12px; background: #202124; border-bottom: 1px solid #414247; }
    li, footer { display: flex; align-items: center; gap: 8px; }
    li div { flex: 1; min-width: 0; }
    strong { overflow-wrap: anywhere; }
    span { display: block; margin-top: 4px; font-size: 12px; color: #c3c3c3; }
    footer { justify-content: flex-end; margin-top: 15px; }
    button { padding: 6px 12px; border: 1px solid #67686b; border-radius: 4px; background: #38393d; color: inherit; }
    button:hover { background: #494a50; }
    button:focus-visible { outline: 2px solid #adc48f; }
    button:disabled { opacity: 0.5; }
    [role=alert] { color: #ffb3a6; }
</style>
