// Оболочка KDDV: окно Electron поверх локального сервера.
//
// Сервер остаётся отдельным процессом на loopback: он же выставляет COOP/COEP
// (без них нет SharedArrayBuffer и wasm-воркеров Cornerstone) и разбирает
// метаданные DICOM, которые не осилил dcmjs. Оболочка запускает его, ждёт
// напечатанный адрес и показывает его в окне без браузерной оболочки.
//
// Почему это чинит конфликт хоткеев: акселераторы браузера (Ctrl+L — адресная
// строка, Ctrl+H — история, Ctrl+R/F5 — перезагрузка) живут в browser process
// и странице не отдаются. В своём окне их нет вовсе: меню снято целиком
// (Menu.setApplicationMenu(null) убирает и Ctrl+R, и Ctrl+W, и Ctrl+Shift+I),
// а переход на другой документ запрещён обработчиком will-navigate. Заодно
// исчезает класс поломок «после горячей клавиши вьюер пуст»: перезагрузка
// документа теряет набор файлов, который живёт в памяти страницы.
const { app, BrowserWindow, Menu, dialog } = require('electron');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

// Корень репозитория при запуске из исходников; в упакованном виде www и
// сервер лежат в resources (см. "build" в package.json).
const APP_ROOT = path.join(__dirname, '..');
const SERVER_START_TIMEOUT = 30000;
const SERVER_URL_PATTERN = /KDDV: (http:\/\/\S+)/;
const WINDOW_WIDTH = 1600;
const WINDOW_HEIGHT = 1000;

let serverProcess = null;
let mainWindow = null;

// NixOS: chrome-sandbox лежит в /nix/store, где бит setuid не выставить, поэтому
// GPU-процесс не может войти в песочницу и падает с FATAL до первого кадра
// (WebGL2 при этом остаётся живым). Флаг снимает песочницу только с GPU-процесса.
if (process.platform === 'linux') app.commandLine.appendSwitch('disable-gpu-sandbox');

// Команда сервера: всегда исполняемый файл Rust-сервера (server/).
//   KDDV_SERVER_BIN — готовый файл (обёртка Nix, упакованное окно, свой бинарь);
//   в упаковке — resources/server/kddv-server[.exe];
//   из исходников — server/target/{release,debug}/kddv-server после cargo build.
function serverCommand() {
  if (process.env.KDDV_SERVER_BIN) {
    return {command: process.env.KDDV_SERVER_BIN, args: []};
  }
  const name = process.platform === 'win32' ? 'kddv-server.exe' : 'kddv-server';
  if (app.isPackaged) {
    return {command: path.join(process.resourcesPath || '', 'server', name), args: []};
  }
  for (const profile of ['release', 'debug']) {
    const candidate = path.join(APP_ROOT, 'server', 'target', profile, name);
    if (fs.existsSync(candidate)) return {command: candidate, args: []};
  }
  // Не собрано: пусть spawn упадёт с ENOENT, адрес в сообщении покажет, где искать.
  return {command: path.join(APP_ROOT, 'server', 'target', 'debug', name), args: []};
}

// Каталог со сборкой вьюера. В упаковке он рядом с сервером, в исходниках —
// корень репозитория; явный KDDV_SITE имеет приоритет над обоими.
function siteDirectory() {
  if (process.env.KDDV_SITE) return process.env.KDDV_SITE;
  return app.isPackaged ? path.join(process.resourcesPath, 'www') : path.join(APP_ROOT, 'www');
}

function fail(message) {
  dialog.showErrorBox('KDDV', message);
  app.quit();
}

// Порт 0 отдаёт выбор операционной системе: два окна KDDV (или окно рядом
// с уже поднятым kddv-local.service) не конфликтуют за 3000. Фактический адрес
// сервер печатает сам, поэтому оболочка его читает, а не вычисляет.
function startServer() {
  const {command, args} = serverCommand();
  const child = spawn(command, args, {
    cwd: APP_ROOT,
    env: {...process.env, KDDV_PORT: '0', KDDV_SITE: siteDirectory()},
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  serverProcess = child;

  return new Promise((resolve, reject) => {
    let buffered = '';
    let settled = false;
    const timer = setTimeout(
      () => reject(new Error('Сервер не сообщил адрес за ' + SERVER_START_TIMEOUT / 1000 + ' с.')),
      SERVER_START_TIMEOUT);

    const settle = (error, url) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (error) reject(error); else resolve(url);
    };

    child.stdout.setEncoding('utf8');
    child.stdout.on('data', chunk => {
      buffered += chunk;
      const match = buffered.match(SERVER_URL_PATTERN);
      if (match) settle(null, match[1]);
      // Строки сервера дальше не нужны, но и терять их нельзя: они попадают
      // в терминал, из которого запущено приложение.
      process.stdout.write(chunk);
    });
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', chunk => process.stderr.write(chunk));
    child.on('error', error => settle(
      new Error('Не удалось запустить сервер «' + command + '»: ' + error.message)));
    child.on('exit', code => {
      serverProcess = null;
      if (settled && mainWindow) {
        fail('Сервер KDDV завершился с кодом ' + code + '.');
        return;
      }
      settle(new Error('Сервер KDDV завершился с кодом ' + code + ' до открытия окна.'));
    });
  });
}

function createWindow(url) {
  // Меню снимается целиком: его роли и есть те акселераторы (перезагрузка,
  // devtools, закрытие окна, зум), которые перехватывают клавиши у приложения.
  Menu.setApplicationMenu(null);

  const window = new BrowserWindow({
    width: WINDOW_WIDTH,
    height: WINDOW_HEIGHT,
    backgroundColor: '#000000',
    autoHideMenuBar: true,
    webPreferences: {
      // Страница общается с сервером по HTTP, Node ей не нужен.
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
    },
  });

  // Единственный документ, который окну разрешено показывать, — экран вьюера.
  // Уход с него теряет набор файлов в памяти: сервер не может восстановить его
  // по запросу документа (так устроен ответ на / и /viewer/dicomlocal).
  const origin = new URL(url).origin;
  const denyForeign = (event, target) => {
    if (new URL(target).origin !== origin) event.preventDefault();
  };
  window.webContents.on('will-navigate', denyForeign);
  window.webContents.on('will-redirect', denyForeign);
  window.webContents.setWindowOpenHandler(() => ({action: 'deny'}));

  window.webContents.on('did-finish-load', () => {
    console.log('KDDV desktop: loaded ' + url);
    if (process.env.KDDV_DEVTOOLS) window.webContents.openDevTools({mode: 'detach'});
  });
  window.on('closed', () => {
    mainWindow = null;
    app.quit();
  });

  window.loadURL(url);
  window.maximize();
  mainWindow = window;
}

app.on('window-all-closed', () => app.quit());
app.on('before-quit', () => {
  if (serverProcess && !serverProcess.killed) serverProcess.kill();
});

app.whenReady().then(async () => {
  try {
    createWindow(await startServer());
  } catch (error) {
    fail(error.message);
  }
});
