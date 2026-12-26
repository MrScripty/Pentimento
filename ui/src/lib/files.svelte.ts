/** File work the user asked for, wherever its command stands in the interface. */
import type { FileUse, ProjectState } from './types';

export type FileOperation = 'Save' | 'Open' | 'New' | 'Import' | 'Export' | 'Surroundings' | 'Render' | 'LightPicture';

class Files {
    /** The operation whose dialog is open. */
    operation = $state<FileOperation | null>(null);
    /** As last reported by the renderer. */
    project = $state.raw<ProjectState>({
        generation: '0', path: null, available: false, active: false, blocked: false, notice: null,
    });
    /** Whether the desktop has a file chooser, as far as is known. */
    chooser = $state(true);
    /** The light that the chosen picture is for. */
    light = 0;
    ready = $derived(this.project.available && !this.project.active);

    ask(operation: FileOperation): void {
        if (this.ready) this.operation = operation;
    }
}

export const files = new Files();

export const fileUses: Record<Exclude<FileOperation, 'New'>, FileUse> = {
    Save: 'SaveProject', Open: 'OpenProject', Import: 'ImportModel', Export: 'ExportModel',
    Surroundings: 'OpenPanorama', Render: 'SavePicture', LightPicture: 'OpenLightPicture',
};
