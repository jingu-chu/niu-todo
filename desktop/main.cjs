const {
  app, BrowserWindow, dialog, ipcMain, Menu, nativeImage, powerMonitor, screen, shell, Tray
} = require('electron');
const { mkdirSync } = require('node:fs');
const { writeFile } = require('node:fs/promises');
const path = require('node:path');
const { WorkbenchStore, normalizeData, safeUrl } = require('./store.cjs');

const name = '牛马工作台';
// Keep the original data location so an upgrade opens the existing SQLite database.
const dataFolder = 'AIT Workbench';
const iconPath = path.join(__dirname, 'icon.png');
app.setName(name);
const customData = app.commandLine.getSwitchValue('user-data-dir');
const dataDirectory = customData ? path.resolve(customData) : path.join(app.getPath('appData'), dataFolder);
mkdirSync(dataDirectory, { recursive: true });
app.setPath('userData', dataDirectory);
if (process.platform === 'win32') app.setAppUserModelId('local.ait.workbench');

let store;
let window;
let popup;
let tray;
let timer;
let quitting = false;
let backupError = false;

function emit(channel) {
  if (window && !window.isDestroyed()) window.webContents.send(channel);
}

function desktopState() {
  return { ...store.backupState(), failed: backupError };
}

function verifySender(event) {
  if (!window || event.sender !== window.webContents || event.senderFrame !== window.webContents.mainFrame) {
    throw new Error('无效的工作台请求。');
  }
}

function handleSync(channel, handler) {
  ipcMain.on(channel, (event, payload) => {
    try {
      verifySender(event);
      event.returnValue = { ok: true, value: handler(payload) };
    } catch (error) {
      event.returnValue = { ok: false, message: error.message };
    }
  });
}

function registerBridge() {
  handleSync('ait:data:read', () => store.data);
  handleSync('ait:data:write', ({ data, restore }) => store.saveData(data, { restore: restore === true }));
  handleSync('ait:backup:read', desktopState);
  handleSync('ait:backup:plan', plan => {
    store.setPlan(plan);
    backupError = false;
    return desktopState();
  });
  handleSync('ait:backup:create', () => {
    store.createBackup();
    return desktopState();
  });
  ipcMain.handle('ait:window:control', (event, action) => {
    verifySender(event);
    switch (action) {
      case 'minimize': window.minimize(); break;
      case 'maximize':
        if (window.isMaximized()) window.unmaximize();
        else window.maximize();
        break;
      case 'close': window.close(); break;
      default: throw new Error('无效的窗口操作。');
    }
  });
  ipcMain.handle('ait:window:resize', (event, size) => {
    verifySender(event);
    if (process.platform !== 'win32' || window.isMaximized() || window.isFullScreen()) return;
    const { width, height } = size;
    if (!Number.isInteger(width) || !Number.isInteger(height)) return;
    const [minWidth, minHeight] = window.getMinimumSize();
    window.setSize(Math.max(minWidth, Math.min(8192, width)), Math.max(minHeight, Math.min(8192, height)));
  });
  ipcMain.handle('ait:backup:export', async (event, payload) => {
    verifySender(event);
    const snapshot = normalizeData(payload);
    const date = new Date();
    const stamp = [date.getFullYear(), date.getMonth() + 1, date.getDate()].map(part => String(part).padStart(2, '0')).join('-');
    const result = await dialog.showSaveDialog(window, {
      title: '导出工作台数据',
      defaultPath: path.join(app.getPath('documents'), `牛马工作台备份-${stamp}.json`),
      filters: [{ name: 'JSON 备份', extensions: ['json'] }]
    });
    if (result.canceled) return false;
    await writeFile(result.filePath, JSON.stringify(snapshot, null, 2), 'utf8');
    return true;
  });
}

function openWindow() {
  if (window && !window.isDestroyed()) {
    if (window.isMinimized()) window.restore();
    window.show();
    window.focus();
    return;
  }
  window = new BrowserWindow({
    title: name, width: 1320, height: 870, minWidth: 475, minHeight: 500, show: false,
    frame: false, backgroundColor: '#f3f5f4', icon: iconPath,
    ...(process.platform === 'win32' ? { thickFrame: false, hasShadow: false } : {}),
    webPreferences: { preload: path.join(__dirname, 'preload.cjs'), sandbox: true, contextIsolation: true, nodeIntegration: false }
  });
  window.webContents.setWindowOpenHandler(({ url }) => {
    if (safeUrl(url)) shell.openExternal(url).catch(error => console.error(error));
    return { action: 'deny' };
  });
  window.webContents.on('will-navigate', event => event.preventDefault());
  window.on('page-title-updated', event => event.preventDefault());
  window.on('maximize', () => window?.webContents.send('ait:window:state', true));
  window.on('unmaximize', () => window?.webContents.send('ait:window:state', false));
  if (process.platform === 'win32') {
    const target = window;
    for (const event of ['ready-to-show', 'resize', 'maximize', 'unmaximize', 'enter-full-screen', 'leave-full-screen']) {
      target.on(event, () => updateWindowCorners(target));
    }
  }
  window.once('ready-to-show', () => window?.show());
  window.on('close', event => {
    if (!quitting && tray) {
      event.preventDefault();
      window.hide();
    }
  });
  window.on('closed', () => { window = null; });
  window.loadFile(path.join(__dirname, '..', 'index.html')).catch(error => console.error(error));
}

function updateWindowCorners(target) {
  if (target.isMaximized() || target.isFullScreen()) {
    target.setShape([]);
    return;
  }
  const [width, height] = target.getSize();
  const radius = 12;
  if (width < radius * 2 || height < radius * 2) return;
  const bands = [{ x: 0, y: radius, width, height: height - 2 * radius }];
  for (let y = 0; y < radius; y++) {
    const x = Math.round(radius - Math.sqrt(radius ** 2 - (radius - y - 0.5) ** 2));
    bands.push({ x, y, width: width - 2 * x, height: 1 },
      { x, y: height - y - 1, width: width - 2 * x, height: 1 });
  }
  target.setShape(bands);
}

function showPopup(titles, ready) {
  if (popup && !popup.isDestroyed()) return;
  const display = screen.getDisplayNearestPoint(screen.getCursorScreenPoint());
  const area = display.workArea;
  const width = 390;
  const height = Math.min(450, 175 + titles.length * 27);
  const notice = new BrowserWindow({
    title: '牛马工作台 · 待办提醒', width, height, resizable: false, maximizable: false, minimizable: false,
    x: area.x + area.width - width - 18, y: area.y + area.height - height - 18,
    show: false, alwaysOnTop: true, skipTaskbar: true, icon: iconPath,
    webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false }
  });
  popup = notice;
  let dismissTimer;
  notice.webContents.on('will-navigate', event => event.preventDefault());
  notice.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  notice.once('ready-to-show', () => {
    notice.showInactive();
    dismissTimer = setTimeout(() => {
      if (!notice.isDestroyed()) notice.close();
    }, 25000);
    try {
      ready?.();
    } catch (error) {
      console.error('Could not mark reminders as shown', error);
    }
  });
  notice.on('closed', () => {
    clearTimeout(dismissTimer);
    popup = null;
  });
  notice.loadFile(path.join(__dirname, 'reminder.html'), { query: { titles: JSON.stringify(titles) } })
    .catch(error => {
      console.error(error);
      if (!notice.isDestroyed()) notice.destroy();
    });
}

function tick() {
  if (quitting) return;
  try {
    if (store.checkBackup()) {
      backupError = false;
      emit('ait:backup:changed');
    }
  } catch (error) {
    if (!backupError) {
      console.error('Scheduled backup failed', error);
      backupError = true;
      emit('ait:backup:changed');
    }
  }
  if (popup) return;
  const due = store.due().slice(0, 8);
  if (!due.length) return;
  const labels = due.map(task => task.name + ' · ' + task.notices
    .map(notice => notice.label + (notice.lead ? ' ' + notice.value.slice(11) : '')).join('、'));
  showPopup(labels, () => {
    store.recordReminders(due);
    emit('ait:data:changed');
  });
}

function createTray() {
  const size = process.platform === 'darwin' ? 18 : 24;
  tray = new Tray(nativeImage.createFromPath(iconPath).resize({ width: size, height: size }));
  tray.setToolTip('牛马工作台 · 提醒与备份');
  tray.setContextMenu(Menu.buildFromTemplate([
    { label: '打开工作台', click: openWindow },
    { label: '退出工作台', click: () => app.quit() }
  ]));
  tray.on('click', openWindow);
}

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on('second-instance', () => { if (app.isReady() && store) openWindow(); });
  app.on('activate', () => { if (store) openWindow(); });
  app.on('before-quit', () => { quitting = true; });
  app.on('will-quit', () => {
    clearInterval(timer);
    tray?.destroy();
    store?.close();
  });
  app.whenReady().then(() => {
    store = new WorkbenchStore(path.join(dataDirectory, 'workbench.sqlite'));
    registerBridge();
    if (process.platform !== 'darwin') Menu.setApplicationMenu(null);
    createTray();
    openWindow();
    powerMonitor.on('resume', tick);
    timer = setInterval(tick, 3000);
    tick();
  }).catch(error => {
    dialog.showErrorBox('牛马工作台启动失败', error.message);
    app.quit();
  });
}
