import { app, BrowserWindow, dialog } from 'electron';
import path from 'path';

let mainWindow: BrowserWindow | null = null;

function createWindow() {
    mainWindow = new BrowserWindow({
        width: 1920,
        height: 1080,
        webPreferences: {
            nodeIntegration: false,
            contextIsolation: true,
            sandbox: true,
            preload: path.join(__dirname, 'preload.js'),
        },
    });

    // File actions and shortcuts belong to the editor. The default Chromium
    // menu captures Alt and editing accelerators on Windows and Linux.
    if (process.platform !== 'darwin') mainWindow.removeMenu();
    mainWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    mainWindow.webContents.on('will-navigate', event => event.preventDefault());
    const editor = mainWindow;
    editor.webContents.on('will-prevent-unload', event => {
        const answer = dialog.showMessageBoxSync(editor, {
            type: 'warning',
            title: 'Pentimento',
            message: 'Close without saving the latest changes?',
            detail: 'Keep editing to save your work before closing.',
            buttons: ['Keep editing', 'Discard and close'],
            defaultId: 0,
            cancelId: 0,
        });
        // In Electron this event cancels the renderer's request to stay open.
        if (answer === 1) event.preventDefault();
    });

    // Load from Vite dev server or production build
    if (!app.isPackaged && process.env.VITE_DEV_SERVER_URL) {
        mainWindow.loadURL(process.env.VITE_DEV_SERVER_URL);
        mainWindow.webContents.openDevTools();
    } else {
        mainWindow.loadFile(path.join(__dirname, '../../dist/ui/index.html'));
    }

    mainWindow.on('closed', () => {
        mainWindow = null;
    });
}

app.whenReady().then(createWindow);

app.on('window-all-closed', () => {
    app.quit();
});

app.on('activate', () => {
    if (mainWindow === null) {
        createWindow();
    }
});
