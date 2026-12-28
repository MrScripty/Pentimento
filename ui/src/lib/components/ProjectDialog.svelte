<script lang="ts">
    import { onMount,tick } from 'svelte';
    import { browserHost, browserRender, cancelBrowserRender } from '$lib/browser-files';
    import { look } from '$lib/look.svelte';
    import { bridge } from '$lib/bridge';
    import { files, fileUses } from '$lib/files.svelte';
    import type { FileOperation } from '$lib/files.svelte';
    import type { ProjectState } from '$lib/types';
    let { operation, project, onclose }: { operation:FileOperation;project:ProjectState;onclose:()=>void } = $props();
    const texts: Record<FileOperation, { title: string; about: string; action: string; example: string }> = {
        New: { title: 'New project', action: 'Discard and create new', example: '', about: 'Create an empty project? Any unsaved changes and all local Undo/Redo history will be discarded. Existing project files will remain on disk.' },
        Save: { title: 'Save project', action: 'Save', example: '/home/me/artwork.pentimento', about: 'Save editable geometry and paint layers to a local .pentimento file.' },
        Open: { title: 'Open project', action: 'Open', example: '/home/me/artwork.pentimento', about: 'Open a local .pentimento file and replace this document. Undo history starts fresh; live projection opens paused.' },
        Import: { title: 'Import model', action: 'Import', example: '/home/me/chair.glb', about: 'Add the objects of a glTF, OBJ, STL or PLY file to the scene, with their materials and textures.' },
        Surroundings: { title: 'Choose a panorama', action: 'Use', example: '/home/me/studio.hdr', about: 'Light the scene with a picture of real surroundings. It is a .hdr or .exr file, twice as wide as it is high, and becomes part of the project.' },
        LightPicture: { title: 'Choose a picture for the light', action: 'Use', example: '/home/me/leaves.png', about: 'The light shines through the picture, like a slide in a projector. It is a .png, .jpg, .webp, .tga or .bmp file and becomes part of the project.' },
        Render: { title: 'Save picture', action: 'Save', example: '/home/me/chair.png', about: 'Save what the camera sees, without handles and signs of lights. A .png file looks as it does here; an .exr file holds the light itself in 16-bit floating point, before the tone curve, for grading.' },
        ImportAtSource: { title: 'Import at file coordinates', action: 'Import', example: '/home/me/part.glb', about: 'Keep the file’s scale, origins and placement so parts of an assembly line up. Objects can overlap.' },
        Export: { title: 'Export model', action: 'Export', example: '/home/me/chair.glb', about: 'Write objects as they look now. A .glb file holds everything; .obj is written with a material file and images beside it.' },
    };
    const sizes = [[1280, 720], [1920, 1080], [2560, 1440], [3840, 2160], [2048, 2048], [1080, 1350]];
    const download = $derived(browserHost() && operation === 'Render');
    let progress = $state(0);
    let text = $derived(texts[operation]);
    // Freeze the owner at confirmation creation; later state receipts cannot retarget it.
    let generation="";
    let light=0;
    let path=$state('');
    let selectedOnly=$state(false);
    /** Objects displaced by their painted height, among all that are exported and the selected ones. */
    let displaced=$state({all:0,selected:0});
    let ownGeometry=$state(false);
    const shapes=[
        {own:false,label:'As displayed',about:'Painted height becomes triangles. Details finer than those stay in the normal map.'},
        {own:true,label:'Own geometry',about:'Objects keep the triangles they have. All painted height stays in the normal map.'},
    ];
    let replace=$state(false);
    let width=$state(1920);
    let height=$state(1080);
    let transparent=$state(false);
    let choosing=$state(false);
    let pending=$state(false);
    let error=$state<string|null>(null);
    let input=$state<HTMLInputElement>();
    let dialog:HTMLDivElement;
    onMount(()=>{
        const previous=document.activeElement;
        generation=project.generation;
        light=files.light;
        if (operation === 'Render') {
            if (look.state?.render) ({width, height, transparent} = look.state.render);
            if (download) path = 'picture.png';
        }
        if(operation==='Save'||operation==='Open')path=project.path ?? '';
        if(operation==='New')dialog.querySelector<HTMLButtonElement>('button')?.focus();else input?.focus();
        const unsubscribe=bridge.subscribe(message=>{
            if(message.type==='DisplacedObjects')displaced=message.data;
            if(pending && message.type==='ProjectOperationFinished' && message.data.operation===operation){
                pending=false;
                if(message.data.success) onclose(); else error=message.data.message;
            }
            if(choosing && message.type==='FileChosen' && operation!=='New' && message.data.purpose===fileUses[operation]){
                choosing=false;
                if(!message.data.available){
                    files.chooser=false;
                    error='This desktop offers no file chooser. Type the path instead.';
                    void tick().then(()=>input?.focus());
                }else if(message.data.path){
                    path=message.data.path;
                    if(path.trim()!==path){
                        error='Choose a path without leading or trailing whitespace.';
                        return;
                    }
                    send(message.data.replace);
                }
            }
        });
        if(operation==='Export')bridge.modelCommand('GetDisplaced');
        return ()=>{unsubscribe();if(previous instanceof HTMLElement && previous.isConnected && previous!==document.body && previous!==document.documentElement)previous.focus();else document.querySelector<HTMLButtonElement>('.toolbar .nav-button')?.focus();};
    });
    function keyboard(event:KeyboardEvent){
        event.stopPropagation();
        if(event.key==='Escape'){event.preventDefault();if(!pending)onclose();}
        if(event.key==='Tab'){
            const controls=Array.from(dialog.querySelectorAll<HTMLElement>('input:not(:disabled),button:not(:disabled)'));
            if(!controls.length){event.preventDefault();dialog.focus();return;}
            const first=controls[0],last=controls.at(-1);
            if(event.shiftKey&&document.activeElement===first){event.preventDefault();last?.focus();}
            else if(!event.shiftKey&&document.activeElement===last){event.preventDefault();first?.focus();}
        }
    }
    let ready=$derived(!pending && !choosing && !project.active && project.available);
    function browse(){
        if(!ready || operation==='New')return;
        choosing=true;error=null;
        bridge.chooseFile(fileUses[operation],path);
        // The disabled button gives up the keyboard, and Escape has to reach the dialog.
        void tick().then(()=>{if(choosing)dialog.focus();});
    }
    // Chooser consent covers this submission only. A retry needs fresh consent.
    function send(over=false){
        const file=path.trim();
        if(!ready || (operation!=='New' && !file))return;
        pending=true;error=null;
        void tick().then(()=>{if(pending)dialog.focus();});
        if (download) {
            progress = 0;
            void browserRender(file, width, height, transparent, value => progress = value)
                .then(onclose)
                .catch(reason => { error = String(reason); pending = false; });
            return;
        }
        if(operation==='New')bridge.projectCommand({New:{expected_generation:generation,confirm_discard:true}});
        else if(operation==='Open')bridge.projectCommand({Open:{path:file}});
        else if(operation==='Save')bridge.projectCommand(over?{SaveOver:{path:file}}:{Save:{path:file}});
        else if(operation==='Import')bridge.modelCommand({Import:{path:file}});
        else if(operation==='ImportAtSource')bridge.modelCommand({ImportAtSource:{path:file}});
        else if(operation==='Surroundings')bridge.lookCommand({LoadSurroundings:{path:file}});
        else if(operation==='LightPicture')bridge.lookCommand({LoadLightPicture:{id:light,path:file}});
        else if(operation==='Render')bridge.lookCommand({SavePicture:{path:file,width,height,transparent,replace:replace||over}});
        else bridge.modelCommand({Export:{path:file,selected_only:selectedOnly,replace:replace||over,own_geometry:ownGeometry}});
    }
</script>
<div class="project-backdrop" data-ui-region="project-dialog">
    <div bind:this={dialog} class="project-dialog" role="dialog" aria-modal="true" aria-labelledby="project-title" tabindex="-1" onkeydown={keyboard}>
        <h2 id="project-title">{text.title}</h2>
        <p>{text.about}</p>
        <form onsubmit={event=>{event.preventDefault();send();}}>
            {#if operation!=='New'}<label for="project-path">{download ? 'Download name' : 'Absolute local file path'}</label>
            <div class="path"><input id="project-path" bind:this={input} bind:value={path} placeholder={text.example} required disabled={pending||choosing} />
            {#if files.chooser && !download}<button type="button" title="Choose the file in a window of the desktop" onclick={browse} disabled={!ready}>{choosing?'Choosing…':'Browse…'}</button>{/if}</div>{/if}
            {#if operation==='Export'}
                <label class="option"><input type="checkbox" bind:checked={selectedOnly} disabled={pending} />Only selected objects</label>
                {#if (selectedOnly?displaced.selected:displaced.all)>0}
                    <p class="heading">Shape of displaced objects</p>
                    <div class="sizes" role="group" aria-label="Shape of displaced objects">{#each shapes as shape}<button type="button" aria-pressed={ownGeometry===shape.own} disabled={pending} onclick={()=>ownGeometry=shape.own}>{shape.label}</button>{/each}</div>
                    <p class="hint">{shapes[ownGeometry?1:0].about}</p>
                {/if}
                <label class="option"><input type="checkbox" bind:checked={replace} disabled={pending} />Replace existing files</label>
            {/if}
            {#if operation==='Render'}
                <div class="size"><label>Width<input type="number" min="16" max="8192" step="1" required bind:value={width} disabled={pending} /></label><label>Height<input type="number" min="16" max="8192" step="1" required bind:value={height} disabled={pending} /></label></div>
                <div class="sizes" role="group" aria-label="Usual sizes">{#each sizes as [w,h]}<button type="button" aria-pressed={width===w&&height===h} disabled={pending} onclick={()=>{width=w;height=h;}}>{w} × {h}</button>{/each}</div>
                <label class="option"><input type="checkbox" bind:checked={transparent} disabled={pending} />Transparent background, without the ground</label>
                {#if !download}<label class="option"><input type="checkbox" bind:checked={replace} disabled={pending} />Replace an existing file</label>{/if}
                {#if download && pending}<p class="progress" role="status">Rendering on this device {Math.floor(100 * progress)}%</p>{/if}
            {/if}
            {#if pending && project.notice}<p role="status" class="progress">{project.notice}</p>{/if}
            {#if error}<p role="alert" class="error">{error}</p>{/if}
            <div class="actions">
                <button type="button" onclick={() => pending && download ? cancelBrowserRender() : onclose()} disabled={pending && !download}>Cancel</button>
                <button type="submit" disabled={!ready || (operation!=='New' && !path.trim())}>{pending ? 'Working…' : text.action}</button>
            </div>
        </form>
    </div>
</div>
<style>
    .project-backdrop{position:fixed;inset:0;z-index:200;background:#0009;display:flex;align-items:center;justify-content:center}
    .project-dialog{width:min(560px,90vw);max-height:calc(100vh - 32px);overflow:auto;padding:24px;border:1px solid #555;border-radius:8px;background:#25262a;box-shadow:0 12px 40px #0008;color:#eee}
    h2{font-size:20px;margin:0 0 12px}p{font-size:13px;line-height:1.5;margin:0 0 16px;color:#ccc}
    label{display:block;font-size:13px;margin-bottom:6px}input{box-sizing:border-box;width:100%;padding:10px;border:1px solid #666;border-radius:4px;background:#16171a;color:#fff}
    .actions{display:flex;justify-content:flex-end;gap:10px;margin-top:20px}button{padding:8px 16px;border:1px solid #666;border-radius:4px;background:#383b43;color:#fff}button:disabled{opacity:.5}.error{color:#ffb0a8;margin-top:14px}.progress{margin:14px 0 0}
    .size{display:flex;gap:12px;margin-top:14px}.size label{flex:1;margin:0}.sizes{display:flex;flex-wrap:wrap;gap:6px;margin-top:8px}.sizes button{padding:4px 8px;font-size:12px}.sizes button[aria-pressed='true']{border-color:var(--accent)}
    .heading{margin:14px 0 0;color:#eee}.hint{margin:6px 0 0;font-size:12px}
    .path{display:flex;gap:8px}.path button{flex-shrink:0}.option{display:flex;align-items:center;gap:8px;margin:12px 0 0}.option input{width:auto}
    input:focus-visible,button:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
</style>
