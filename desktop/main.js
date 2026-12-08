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
const { app, BrowserWindow, Menu, dialog, crashReporter } = require('electron');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const net = require('node:net');
const path = require('node:path');

// Корень репозитория при запуске из исходников; в упакованном виде www и
// сервер лежат в resources (см. "build" в package.json).
const APP_ROOT = path.join(__dirname, '..');
const SERVER_START_TIMEOUT = 30000;
const SERVER_URL_PATTERN = /KDDV: (http:\/\/\S+)/;
// Порт постоянный, а не выбранный ОС (KDDV_PORT=0), потому что localStorage
// привязан к origin: со случайным портом каждый запуск был новым профилем, и
// настройки F12 (kddv.settings.v1) выглядели потерянными. Лестница оставляет
// постоянный origin и второму окну — первому достаётся 3128, второму 3129.
// 3000 не берём: там живёт kddv-local, браузерная дорога.
const PORT_CANDIDATES = [3128, 3129, 3130, 3131];
const WINDOW_WIDTH = 1600;
const WINDOW_HEIGHT = 1000;

let serverProcess = null;
let mainWindow = null;

// Диагностика падений. На Windows MPR закрывал окно без следа: отличить
// падение GPU-процесса от нехватки памяти, от потери WebGL-контекста и от
// ошибки в странице было нечем. Журнал лежит рядом с профилем окна
// (app.getPath('userData')/logs/kddv.log) и никуда не отправляется.
// Сообщения движка при включённой записи могут содержать пути и UID.
const LOG_MAX_BYTES = 4 * 1024 * 1024;
let logFilePath = null;
let diagnosticLogging = false;

// Настройку читает главный процесс ещё до запуска сервера и измерений GPU.
// Порт окна и localStorage на неё не влияют.
const diagnosticPreference = () => path.join(app.getPath('userData'), 'diagnostic-logging.json');

function readDiagnosticLogging() {
  try {
    return JSON.parse(fs.readFileSync(diagnosticPreference(), 'utf8')) === true;
  } catch {
    return false;
  }
}

function writePreference(file, value) {
  const pending = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(pending, JSON.stringify(value) + '\n');
  fs.renameSync(pending, file);
}

function setDiagnosticLogging(enabled) {
  if (typeof enabled !== 'boolean') throw new TypeError('Expected boolean for diagnostic logging');
  if (enabled === diagnosticLogging) return diagnosticLogging;
  try {
    writePreference(diagnosticPreference(), enabled);
  } catch {
    throw new Error('Could not save diagnostic logging preference');
  }
  diagnosticLogging = enabled;
  if (enabled) {
    logLine('[kddv] diagnostic logging enabled');
    logGpuInfo();
  } else {
    stopHeartbeat();
  }
  return diagnosticLogging;
}

const mprPreference = () => path.join(app.getPath('userData'), 'mpr-method.json');

function readMprMethod() {
  try {
    return JSON.parse(fs.readFileSync(mprPreference(), 'utf8')) === 'cpu' ? 'cpu' : 'gpu';
  } catch (error) {
    if (error.code === 'ENOENT' || error instanceof SyntaxError) return 'gpu';
    throw new Error('Could not read MPR method');
  }
}

function setMprMethod(method) {
  if (method !== 'cpu' && method !== 'gpu') throw new TypeError('Invalid MPR method');
  try {
    writePreference(mprPreference(), method);
  } catch {
    throw new Error('Could not save MPR method');
  }
  return method;
}

function logFile() {
  if (logFilePath) return logFilePath;
  try {
    const directory = path.join(app.getPath('userData'), 'logs');
    fs.mkdirSync(directory, {recursive: true});
    logFilePath = path.join(directory, 'kddv.log');
  } catch {
    return null;
  }
  return logFilePath;
}

function logLine(...parts) {
  if (!diagnosticLogging) return;
  const rendered = parts.map(part => (typeof part === 'string' ? part : JSON.stringify(part)));
  const line = new Date().toISOString() + ' ' + rendered.join(' ');
  console.log(line);
  const file = logFile();
  if (!file) return;
  try {
    // Прошлый запуск не должен занимать место бесконечно: одна ротация.
    // existsSync обязателен: statSync на ещё не созданном журнале бросает,
    // и первая же запись терялась бы в catch.
    if (fs.existsSync(file) && fs.statSync(file).size > LOG_MAX_BYTES) fs.renameSync(file, file + '.1');
    fs.appendFileSync(file, line + '\n');
  } catch {}
}

function logGpuInfo() {
  // Запрос идёт фоном и не задерживает окно.
  app.getGPUInfo('complete')
    .then(info => logLine('[gpu-info]', info))
    .catch(error => logLine('[gpu-info] failed', error.message));
  try { logLine('[gpu-features]', app.getGPUFeatureStatus()); } catch {}
}

// Свидетельство жизни главного процесса. Когда окно зависает, вопрос уже не в
// том, что напечатала страница (она молчит), а в том, жив ли процесс окна:
// отметки каждые 5 с после входа в MPR отвечают на него. Пока отметки идут,
// заблокирован рендерер; если они кончились вместе со страницей — завис или
// умер весь процесс.
const HEARTBEAT_INTERVAL_MS = 5000;
const HEARTBEAT_TOTAL_MS = 60000;
let heartbeatTimer = null;

function stopHeartbeat() {
  if (!heartbeatTimer) return;
  clearInterval(heartbeatTimer);
  heartbeatTimer = null;
}

function startHeartbeat() {
  stopHeartbeat();
  const startedAt = Date.now();
  heartbeatTimer = setInterval(() => {
    const elapsed = Date.now() - startedAt;
    if (elapsed >= HEARTBEAT_TOTAL_MS) {
      logLine('[kddv] heartbeat end', elapsed);
      stopHeartbeat();
      return;
    }
    logLine('[kddv] heartbeat ' + elapsed + ' ms');
  }, HEARTBEAT_INTERVAL_MS);
}

// Минидампы остаются на диске рядом с журналом: без них падение GPU-процесса
// не отличить от ошибки драйвера.
crashReporter.start({uploadToServer: false});
app.on('child-process-gone', (_event, details) => {
  // Сюда попадают падения GPU-процесса, утилиты и сети — то, что на Windows
  // убивает MPR, не задевая саму страницу.
  logLine('[child-process-gone]', details);
});
app.on('render-process-gone', (_event, _contents, details) => {
  logLine('[render-process-gone]', details);
});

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

// Свободен ли порт: сервер не умеет отступать на следующий, а bind-конфликт
// он встречает паникой. Проба держит сокет миллисекунды.
function portIsFree(port) {
  return new Promise(resolve => {
    const probe = net.createServer();
    probe.once('error', () => resolve(false));
    probe.once('listening', () => probe.close(() => resolve(true)));
    probe.listen(port, '127.0.0.1');
  });
}

// Явный KDDV_PORT важнее лестницы (KDDV_PORT=0 вернёт выбор ОС). Занятые подряд
// порты — это несколько окон KDDV на одной машине: последнее берёт случайный
// порт и живёт с отдельными настройками, о чём пишет в журнал.
async function choosePort() {
  if (process.env.KDDV_PORT) return process.env.KDDV_PORT;
  for (const port of PORT_CANDIDATES) {
    if (await portIsFree(port)) return String(port);
  }
  logLine('[kddv] ports ' + PORT_CANDIDATES.join(', ') + ' are busy: settings will not persist for this window');
  return '0';
}

// Фактический адрес сервер печатает сам после bind, поэтому оболочка его
// читает, а не вычисляет.
async function startServer() {
  const {command, args} = serverCommand();
  return spawnServer(command, args, await choosePort());
}

function spawnServer(command, args, port) {
  const child = spawn(command, args, {
    cwd: APP_ROOT,
    env: {...process.env, KDDV_PORT: port, KDDV_SITE: siteDirectory()},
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

// Меню снимается целиком: его роли и есть те акселераторы (перезагрузка,
// devtools, закрытие окна, зум), которые перехватывают клавиши у приложения.
function createWindow(url) {
  Menu.setApplicationMenu(null);

  const window = new BrowserWindow({
    width: WINDOW_WIDTH,
    height: WINDOW_HEIGHT,
    // Цвет окна до первой отрисовки — фон темы KDDV (kddv-theme.css),
    // иначе между запуском и загрузкой вьюера видна чёрная вспышка.
    backgroundColor: '#08120f',
    // Значок окна под Linux; под Windows иконку вшивает electron-builder из
    // build/icon.ico. В dev-режиме файл лежит рядом, в пакете — в app.asar.
    icon: path.join(__dirname, 'build/icon.png'),
    autoHideMenuBar: true,
    webPreferences: {
      // Node недоступен странице; preload даёт только типизированные настройки.
      nodeIntegration: false,
      contextIsolation: true,
      sandbox: true,
      preload: path.join(__dirname, 'preload.js'),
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
  const assertViewerSender = event => {
    const frame = event.senderFrame;
    if (!frame || frame !== window.webContents.mainFrame || new URL(frame.url).origin !== origin) {
      throw new Error('Untrusted viewer settings sender');
    }
  };
  window.webContents.ipc.handle('kddv:diagnostic-logging', (event, ...args) => {
    assertViewerSender(event);
    return args.length === 0 ? diagnosticLogging : setDiagnosticLogging(args[0]);
  });
  window.webContents.ipc.handle('kddv:mpr-method', (event, ...args) => {
    assertViewerSender(event);
    return args.length === 0 ? readMprMethod() : setMprMethod(args[0]);
  });

  // Сообщения страницы нужны для отладки GPU: WebGL не бросает исключений,
  // отказ аллокации текстуры приходит как gl.INVALID_OPERATION или потеря
  // контекста, а их app-config.js пишет в консоль с пометкой [kddv].
  window.webContents.on('console-message', (...args) => {
    if (!diagnosticLogging) return;
    const details = args[1] && typeof args[1] === 'object' ? args[1]
      : {level: args[1], message: args[2], lineNumber: args[3], sourceId: args[4]};
    const message = String(details.message ?? '');
    const level = details.level;
    const reportable = message.startsWith('[kddv]') || level === 'error' || level === 'warning' ||
      level === 2 || level === 3;
    if (reportable) logLine('[renderer]', message, details.sourceId ? '(' + details.sourceId + ':' + details.lineNumber + ')' : '');
    // Вход в MPR включает отметки, подтверждение кадров — выключает: в штатном
    // сценарии остаётся три строки, в зависшем — они идут, пока жив процесс.
    if (message.startsWith('[kddv] mpr open')) startHeartbeat();
    else if (message.startsWith('[kddv] mpr frames')) stopHeartbeat();
  });
  window.webContents.on('unresponsive', () => logLine('[renderer] unresponsive'));
  window.webContents.on('responsive', () => logLine('[renderer] responsive'));
  window.webContents.on('did-fail-load', (_event, code, description, url) =>
    logLine('[did-fail-load]', code, description, url));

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
  stopHeartbeat();
  if (serverProcess && !serverProcess.killed) serverProcess.kill();
});

app.whenReady().then(async () => {
  diagnosticLogging = readDiagnosticLogging();
  if (diagnosticLogging) logGpuInfo();
  try {
    createWindow(await startServer());
  } catch (error) {
    fail(error.message);
  }
});
