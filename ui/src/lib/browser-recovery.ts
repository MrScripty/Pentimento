/** One manual copy and one recovery slot per project. Tabs never share a
 * write destination, even when both opened the same downloaded project. */
export type StoredProject = {
    id: string;
    created: number;
    bytes: Uint8Array;
    name?: string;
    kind?: 'save' | 'autosave';
};

export type StoredEntry = Omit<StoredProject, 'bytes'> & {size: number};

/** Resolve only once the complete transaction commits, including indexes. */
async function transact<T>(mode: IDBTransactionMode, work: (store: IDBObjectStore) => () => T): Promise<T> {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
        const request = indexedDB.open('pentimento', 1);
        request.onupgradeneeded = () => {
            const store = request.result.createObjectStore('recovery', {keyPath: 'id'});
            store.createIndex('created', 'created');
        };
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    });
    try {
        return await new Promise<T>((resolve, reject) => {
            const tx = db.transaction('recovery', mode);
            tx.onabort = () => reject(tx.error ?? new Error('Storage transaction aborted.'));
            try {
                const result = work(tx.objectStore('recovery'));
                tx.oncomplete = () => resolve(result());
            } catch (error) {
                tx.abort();
                reject(error);
            }
        });
    } finally {
        db.close();
    }
}

export async function storeProject(project: string, kind: 'save' | 'autosave', name: string, bytes: Uint8Array) {
    await transact('readwrite', store => {
        const copy: StoredProject = {id: project + '/' + kind, created: Date.now(), bytes, name, kind};
        store.put(copy);
        if (kind === 'save') store.delete(project + '/autosave');
        return () => undefined;
    });
}

export function loadCopy(id: string): Promise<StoredProject | undefined> {
    return transact('readonly', store => {
        const request = store.get(id);
        return () => request.result;
    });
}

export function listCopies(): Promise<StoredEntry[]> {
    return transact('readonly', store => {
        // Visit one file at a time. Keep only its label and size for the list.
        const entries: StoredEntry[] = [];
        const request = store.index('created').openCursor(null, 'prev');
        request.onsuccess = () => {
            const cursor = request.result;
            if (cursor === null) return;
            const {id, created, name, kind, bytes} = cursor.value as StoredProject;
            entries.push({id, created, name, kind, size: bytes.byteLength});
            cursor.continue();
        };
        return () => entries;
    });
}

/** A later autosave in another tab invalidates a pending deletion. */
export async function removeCopy(entry: StoredEntry) {
    const removed = await transact('readwrite', store => {
        const request = store.get(entry.id);
        let unchanged = false;
        request.onsuccess = () => {
            const current = request.result as StoredProject | undefined;
            if (current?.created !== entry.created) return;
            store.delete(entry.id);
            unchanged = true;
        };
        return () => unchanged;
    });
    if (!removed) throw new Error('This copy changed. Refresh the list and try again.');
}

/** An input may precede its engine update. Guard the tab immediately, then
 * ask Rust to compare the document at rest. Do not hash it on every frame. */
export class BrowserSession {
    id = '';
    name = 'Untitled';
    private version = 0;
    private verifiedDirty = false;
    private guarded = false;
    private needsCopy = false;
    private checkTimer?: number;
    private idleTimer?: number;

    private warn = (event: BeforeUnloadEvent) => {
        event.preventDefault();
        event.returnValue = true;
    };

    private guard(required: boolean) {
        if (required === this.guarded) return;
        this.guarded = required;
        if (required) window.addEventListener('beforeunload', this.warn);
        else window.removeEventListener('beforeunload', this.warn);
    }

    replace(name: string, recovered = false) {
        this.id = crypto.randomUUID();
        this.name = name;
        this.confirm(recovered);
    }

    confirm(dirty: boolean) {
        ++this.version;
        window.clearTimeout(this.checkTimer);
        this.verifiedDirty = dirty;
        this.needsCopy = dirty;
        this.guard(dirty);
    }

    watch(
        check: () => Promise<boolean | undefined>,
        autosave: () => Promise<boolean>,
        report: (problem: string) => void,
    ) {
        const verify = async () => {
            const before = this.version;
            // A stroke, pending work or a failed capture cannot clear the warning.
            const dirty = await check().catch(() => undefined);
            if (this.version !== before) return;
            // Ask again, or the warning would stay for a click that changed nothing.
            if (dirty === undefined) this.checkTimer = window.setTimeout(verify, 750);
            else this.confirm(dirty);
        };
        const checkpoint = async () => {
            if (!this.needsCopy) return;
            const before = this.version;
            try {
                if (await autosave() && this.version === before) this.needsCopy = false;
            } catch (error) {
                report('Browser recovery copy failed. ' + error);
            }
        };
        const changed = () => {
            ++this.version;
            this.needsCopy = true;
            this.guard(true);
            if (!this.verifiedDirty) {
                window.clearTimeout(this.checkTimer);
                this.checkTimer = window.setTimeout(verify, 750);
            }
            window.clearTimeout(this.idleTimer);
            this.idleTimer = window.setTimeout(checkpoint, 20000);
        };
        const visibility = () => {
            if (document.hidden) void checkpoint();
        };
        const events = ['pointerdown', 'pointerup', 'keydown', 'wheel', 'input'];
        for (const type of events) window.addEventListener(type, changed, {capture: true, passive: true});
        document.addEventListener('visibilitychange', visibility);
        window.addEventListener('blur', checkpoint);
        const timer = window.setInterval(checkpoint, 120000);
        return () => {
            ++this.version;
            this.guard(false);
            for (const type of events) window.removeEventListener(type, changed, true);
            document.removeEventListener('visibilitychange', visibility);
            window.removeEventListener('blur', checkpoint);
            window.clearTimeout(this.checkTimer);
            window.clearTimeout(this.idleTimer);
            window.clearInterval(timer);
        };
    }
}
