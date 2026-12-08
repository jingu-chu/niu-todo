(() => {
  const { core, event, window: tauriWindow } = window.__TAURI__;
  const invoke = core.invoke;
  const request = async (command, args) => {
    try { return { ok: true, value: await invoke(command, args) }; }
    catch (error) { return { ok: false, message: String(error) }; }
  };
  const listen = (name, callback) => {
    event.listen(name, callback).catch(console.error);
  };
  const openLink = url => invoke('open_link', { url }).catch(error => { throw new Error(String(error)); });
  const main = tauriWindow.getCurrentWindow();
  const windowState = callback => {
    main.isMaximized().then(callback).catch(console.error);
  };
  document.documentElement.classList.add('desktop');
  document.getElementById('window-drag').addEventListener('mousedown', event => {
    if (event.button !== 0) return;
    if (event.detail === 2) invoke('control_window', { action: 'maximize' }).catch(console.error);
    else main.startDragging().catch(console.error);
  });
  for (const type of ['click', 'auxclick']) {
    document.addEventListener(type, event => {
      if (event.defaultPrevented || ![0, 1].includes(event.button)) return;
      const link = event.target.closest('a[target="_blank"]');
      if (!link) return;
      event.preventDefault();
      openLink(link.href).catch(console.error);
    });
  }
  window.aitDesktop = {
    asyncWrites: true,
    readData: () => request('read_data'),
    writeData: (data, restore) => request('write_data', { data, restore }),
    readBackups: () => request('read_backups'),
    savePlan: plan => request('save_plan', { plan }),
    makeBackup: () => request('make_backup'),
    openLink,
    exportBackup: snapshot => invoke('export_backup', { snapshot }).catch(error => { throw new Error(String(error)); }),
    controlWindow: action => invoke('control_window', { action }).catch(error => { throw new Error(String(error)); }),
    resizeWindow: (width, height) => invoke('resize_window', { width, height }),
    onWindowState: callback => {
      listen('tauri://resize', () => windowState(callback));
      windowState(callback);
    },
    onDataChanged: callback => listen('workbench-data-changed', callback),
    onBackupsChanged: callback => listen('workbench-backups-changed', callback)
  };
})();
