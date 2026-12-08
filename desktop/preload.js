const { contextBridge, ipcRenderer } = require('electron');

if (process.isMainFrame) {
  contextBridge.exposeInMainWorld('kddvDesktopLogging', {
    getEnabled: () => ipcRenderer.invoke('kddv:diagnostic-logging'),
    setEnabled: enabled => ipcRenderer.invoke('kddv:diagnostic-logging', enabled),
  });
}