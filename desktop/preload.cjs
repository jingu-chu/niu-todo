const { contextBridge, ipcRenderer } = require('electron');

window.addEventListener('DOMContentLoaded', () => document.documentElement.classList.add('desktop'));

contextBridge.exposeInMainWorld('aitDesktop', {
  readData: () => ipcRenderer.sendSync('ait:data:read'),
  writeData: (data, restore = false) => ipcRenderer.sendSync('ait:data:write', { data, restore }),
  readBackups: () => ipcRenderer.sendSync('ait:backup:read'),
  savePlan: plan => ipcRenderer.sendSync('ait:backup:plan', plan),
  makeBackup: () => ipcRenderer.sendSync('ait:backup:create'),
  exportBackup: snapshot => ipcRenderer.invoke('ait:backup:export', snapshot),
  controlWindow: action => ipcRenderer.invoke('ait:window:control', action),
  resizeWindow: (width, height) => ipcRenderer.invoke('ait:window:resize', { width, height }),
  onWindowState: callback => { ipcRenderer.on('ait:window:state', (_event, maximized) => callback(maximized)); },
  onDataChanged: callback => { ipcRenderer.on('ait:data:changed', () => callback()); },
  onBackupsChanged: callback => { ipcRenderer.on('ait:backup:changed', () => callback()); }
});
