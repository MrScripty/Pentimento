/** File work the user asked for, wherever its command stands in the interface. */
import { browserAction, browserHost } from './browser-files';
import type { FileUse, ProjectState } from './types';

export type FileOperation = 'Save' | 'Open' | 'New' | 'Import' | 'ImportAtSource' | 'Export' | 'Surroundings' | 'Render' | 'LightPicture';

class Files {
    /** The operation whose dialog is open. */
    notice = $state('');
    operation = $state<FileOperation | null>(null);
    /** As last reported by the renderer. */
    project = $state.raw<ProjectState>({
        generation: '0', path: null, available: false, active: false, blocked: false, notice: null,
    });
    /** Whether the desktop has a file chooser, as far as is known. */
    chooser = $state(true);
    /** The light that the chosen picture is for. */
    light = 0;
    recovery = $state(false);
    private pending = $state(false);
    ready = $derived(this.project.available && !this.project.active && !this.pending);

    ask(operation: FileOperation): void {
        if (!this.ready) return;
        if (browserHost() && operation !== 'New' && operation !== 'Render') this.browser(operation);
        else this.operation = operation;
    }

    browser(operation: string) {
        this.notice = '';
        this.pending = true;
        void browserAction(operation, this.light)
            .catch(error => this.notice = String(error))
            .finally(() => this.pending = false);
    }
}

export const files = new Files();

export const fileUses: Record<Exclude<FileOperation, 'New'>, FileUse> = {
    Save: 'SaveProject', Open: 'OpenProject', Import: 'ImportModel', ImportAtSource: 'ImportModelAtSource', Export: 'ExportModel',
    Surroundings: 'OpenPanorama', Render: 'SavePicture', LightPicture: 'OpenLightPicture',
};
