// MPR builds a 3D GPU texture from the whole series. ANGLE refuses a single
// texture allocation above 1 GiB, so a 1024x1024x629 16-bit CT volume
// (1.23 GiB) cannot be uploaded at once. The installed viewer splits such a
// volume into two textures along Z (see split_volume_texture.py) and keeps
// every voxel, the in-plane resolution, slice thickness and Z increment.
// Only when that split support is absent (an unpatched build) or when even two
// textures are not enough, fall back to reducing the in-plane resolution.
const LOCAL_MPR_VOLUME_TEXTURE_BUDGET = 512 * 1024 * 1024;
function localMprVolumeTextureBytes(imageIds, getMetadata, capabilities) {
  if (!Array.isArray(imageIds) || imageIds.length < 2) return 0;
  const plane = getMetadata('imagePlaneModule', imageIds[0]);
  const pixel = getMetadata('imagePixelModule', imageIds[0]);
  const rows = plane?.rows ?? pixel?.rows;
  const columns = plane?.columns ?? pixel?.columns;
  const bits = pixel?.bitsAllocated ?? 16;
  const samples = pixel?.samplesPerPixel ?? 1;
  if (!rows || !columns) return 0;
  // 16-bit data uses a compact norm16 texture when available; otherwise
  // Cornerstone expands the volume to Float32 for rendering.
  const bytesPerSample = bits > 8 && !capabilities?.norm16 ? 4 :
    Math.max(1, Math.ceil(bits / 8));
  return rows * columns * bytesPerSample * samples * imageIds.length;
}
function localMprVolumeDecimationFactor(imageIds, getMetadata, capabilities,
  budget = LOCAL_MPR_VOLUME_TEXTURE_BUDGET) {
  const textureBytes = localMprVolumeTextureBytes(imageIds, getMetadata, capabilities);
  if (!textureBytes) return 1;
  // The GPU upload is split into two textures by the installed viewer patch.
  // Keep the original resolution and the original geometry whenever both
  // halves fit ANGLE's per-texture limit.
  const split = typeof window === 'undefined' ? null :
    window.__ohifLocalVolumeTextureSplit;
  if (split?.enabled && textureBytes <= 2 * split.limitBytes) return 1;
  return Math.max(1, Math.ceil(Math.sqrt(textureBytes / budget)));
}

// Когда журнал включён, оболочка (desktop/main.js) сохраняет строки с этой
// пометкой рядом с профилем окна. Консоль браузера остаётся независимой.
function kddvLog(message) {
  try {
    console.warn('[kddv] ' + message);
  } catch {
    // Консоль недоступна — сообщать некуда.
  }
}

window.config = {
  name: 'Local DICOM',
  routerBasename: '/',
  // KDDV: no product logo — the header carries only patient data and controls.
  // Returning a Fragment keeps the layout slot empty instead of falling back
  // to the built-in OHIF wordmark (the header uses `logo || <OHIFLogo/>`).
  whiteLabeling: {
    createLogoComponentFn: React => React.createElement(React.Fragment),
  },
  // Keep one-off measurements temporary without asking to track each series.
  measurementTrackingMode: 'none',
  extensions: [],
  modes: [],
  modesConfiguration: {
    '@ohif/mode-longitudinal': {
      onModeEnter: {
        $apply: enter => function (context) {
          enter.call(this, context);
          const {commandsManager, servicesManager} = context;
          const {viewportGridService, cornerstoneViewportService, toolGroupService,
            hangingProtocolService, displaySetService} = servicesManager.services;
          // The stock header menu is removed by kddv_ui.py. Open the same
          // modals from the right rail gear and from F1 instead.
          const openSettings = (customizationId, fallbackTitle, fallbackClassName) => {
            const {customizationService, uiModalService} = servicesManager.services;
            const content = customizationService.getCustomization(customizationId);
            if (!content) return;
            uiModalService.show({
              content,
              title: content.title ?? fallbackTitle,
              containerClassName: content.containerClassName ?? fallbackClassName,
            });
          };
          // The stock Preferences modal lists every binding as an unsorted wall
          // of text. This overlay reads the same customization the manager is
          // seeded from (HotkeysManager is not a service, so there is no live
          // handle) and filters on both the label and the keys.
          const keyNames = {
            arrowup: '↑', arrowdown: '↓', arrowleft: '←', arrowright: '→',
            up: '↑', down: '↓', left: '←', right: '→',
            pageup: 'PageUp', pagedown: 'PageDown', home: 'Home', end: 'End',
            space: 'Space', esc: 'Esc', escape: 'Esc', enter: 'Enter', tab: 'Tab',
            backspace: 'Backspace', del: 'Del', delete: 'Del', insert: 'Ins',
            minus: '−', equal: '=', plus: '+', comma: ',', period: '.', slash: '/',
          };
          const formatKey = key => keyNames[key] ||
            (key.length === 1 ? key.toUpperCase() : key[0].toUpperCase() + key.slice(1));
          // Definitions mix chords in one string ("shift+a") with plain keys;
          // split first so every part gets the same capitalization. A bare "+"
          // is a key of its own (zoom in), not a chord separator.
          const formatKeys = keys => keys.map(key =>
            key === '+' ? '+' : key.split('+').map(formatKey).join('+')).join('+');
          // KDDV settings (F12): hold timings, ruler and pan steps, the cursor
          // hide delay and the window/level presets with their keys. They live
          // in localStorage: www/ is read-only inside the Nix store and in the
          // packaged window, while the browser profile keeps the values across
          // restarts and reloads.
          const settingsKey = 'kddv.settings.v1';
          // The stock 1/2/3/4 bindings point at CT presets from the bundle; this
          // list replaces them and is what those keys act on.
          const defaultSettings = () => ({
            mprMethod: 'gpu',
            speeds: {
              scrollStart: 120, // ms of holding before the repeat starts
              scrollRepeat: 30, // ms between two repeats
              rulerMove: 8,     // canvas pixels per ruler press
              rulerTurn: 5,     // degrees per ruler turn
              panStep: 24,      // canvas pixels per pan press
              crosshairStep: 8, // canvas pixels per MPR crosshair press
              cursorHide: 2000, // ms of pointer stillness before it disappears
            },
            // Not a speed: Ctrl+H/J/K/L moves the image with the key by default,
            // and some readers expect the camera to travel instead.
            panInvert: false,
            windowLevels: [
              {name: 'Мягкие ткани', window: 400, center: 40, key: '1'},
              {name: 'Лёгкие', window: 1500, center: -600, key: '2'},
              {name: 'Кости', window: 2500, center: 480, key: '3'},
              {name: 'Ангио', window: 600, center: 300, key: '4'},
            ],
          });
          // [min, max, step] per speed. The dialog edits inside these and the
          // stored value is clamped on load, so a wrong number cannot freeze a key.
          // The maxima are 3–5× the defaults on purpose: a linear slider over an
          // extreme range squeezes every usable value into the first tenth of the
          // track, and these dials exist to be dragged.
          const speedLimits = {
            scrollStart: [0, 600, 10],
            scrollRepeat: [4, 120, 1],
            rulerMove: [1, 40, 1],
            rulerTurn: [1, 30, 1],
            panStep: [1, 120, 1],
            crosshairStep: [1, 40, 1],
            cursorHide: [0, 10000, 100],
          };
          // What each number does to the image. A bare "ms" does not tell the
          // difference between the two scroll dials, and the difference is the
          // whole question: `scrollStart` is the pause between the first slice
          // and the acceleration, `scrollRepeat` is the gap between two slices
          // once it runs. The hint under each slider carries that split.
          const speedFields = {
            scrollStart: {
              group: 'Прокрутка срезов',
              label: 'Пауза перед разгоном',
              unit: 'мс',
              hint: 'сколько держать клавишу, прежде чем срез начнёт листаться сам; ' +
                'первое нажатие срабатывает сразу, 0 — разгон без паузы',
            },
            scrollRepeat: {
              group: 'Прокрутка срезов',
              label: 'Интервал между срезами',
              unit: 'мс',
              hint: 'пауза между двумя сменами среза при удержании; ' +
                'меньше значение — быстрее листает',
            },
            rulerMove: {
              group: 'Линейка (режим D)',
              label: 'Шаг перемещения',
              unit: 'px',
              hint: 'на сколько пикселей экрана сдвигается линейка за J/K и H/L',
            },
            rulerTurn: {
              group: 'Линейка (режим D)',
              label: 'Шаг поворота',
              unit: '°',
              hint: 'на сколько градусов поворачивается линейка за Shift+H/L',
            },
            panStep: {
              group: 'Панорамирование',
              label: 'Шаг сдвига',
              unit: 'px',
              hint: 'на сколько пикселей уезжает изображение за Ctrl+H/J/K/L',
            },
            crosshairStep: {
              group: 'Перекрестье (MPR, F3)',
              label: 'Шаг сдвига',
              unit: 'px',
              hint: 'на сколько пикселей сдвигается центр перекрестья за H/J/K/L',
            },
            cursorHide: {
              group: 'Курсор',
              label: 'Скрыть после простоя',
              unit: 'мс',
              hint: 'через сколько бездействия мыши курсор исчезает; 0 — не скрывать',
            },
          };
          const numberIn = (value, min, max, fallback) => {
            const number = Number(value);
            return Number.isFinite(number) ? Math.min(max, Math.max(min, number)) : fallback;
          };
          const readSettings = () => {
            const base = defaultSettings();
            let stored = null;
            try {
              stored = JSON.parse(localStorage.getItem(settingsKey) || 'null');
            } catch {
              stored = null; // a broken value must not keep the viewer from opening
            }
            const speeds = {...base.speeds};
            for (const [name, [min, max]] of Object.entries(speedLimits)) {
              speeds[name] = numberIn(stored?.speeds?.[name], min, max, base.speeds[name]);
            }
            const storedLevels = Array.isArray(stored?.windowLevels) ? stored.windowLevels : [];
            const levels = storedLevels.length ? storedLevels.slice(0, 12) : base.windowLevels;
            return {
              mprMethod: stored?.mprMethod === 'cpu' ? 'cpu' : base.mprMethod,
              speeds,
              panInvert: stored?.panInvert === true,
              windowLevels: levels.map((preset, index) => ({
                name: String(preset?.name ?? base.windowLevels[index]?.name ?? `Окно ${index + 1}`).slice(0, 40),
                window: numberIn(preset?.window, -32000, 32000, base.windowLevels[index]?.window ?? 400),
                center: numberIn(preset?.center, -32000, 32000, base.windowLevels[index]?.center ?? 40),
                key: typeof preset?.key === 'string' ? preset.key : '',
              })),
            };
          };
          let kddvSettings = readSettings();
          const speeds = () => kddvSettings.speeds;
          const saveSettings = () => {
            try {
              localStorage.setItem(settingsKey, JSON.stringify(kddvSettings));
              return true;
            } catch (error) {
              console.warn('KDDV: настройки не сохранены', error);
              return false;
            }
          };
          // В Electron сохраняем MPR отдельно от origin: смена порта не должна
          // возвращать проблемный GPU-режим. В браузере используем настройки F12.
          const desktopMpr = window.kddvDesktopMpr;
          const getMprMethod = async () => desktopMpr ? desktopMpr.getMethod() : kddvSettings.mprMethod;
          const getMprMethodForCommand = async () => {
            try {
              return await getMprMethod();
            } catch {
              servicesManager.services.uiNotificationService.show({
                title: 'MPR', message: 'Не удалось прочитать настройки MPR. Используйте F7 для CPU.', type: 'error',
              });
              // Never fall back to GPU on a failed preference read.
              return null;
            }
          };
          const setMprMethod = async method => {
            if (desktopMpr) return desktopMpr.setMethod(method);
            const previous = kddvSettings.mprMethod;
            kddvSettings.mprMethod = method;
            if (saveSettings()) return method;
            kddvSettings.mprMethod = previous;
            throw new Error('Could not save MPR method');
          };
          // A binding is one string in one shape: modifiers in a fixed order,
          // then the key. The settings dialog records keys and the listeners
          // match them with the same function, so both sides always agree.
          const specNames = {' ': 'space', escape: 'esc', arrowup: 'up', arrowdown: 'down',
            arrowleft: 'left', arrowright: 'right'};
          const specModifiers = ['control', 'alt', 'shift', 'meta'];
          const keySpec = event => {
            if (specModifiers.includes(event.key.toLowerCase())) return null;
            const parts = [];
            if (event.ctrlKey) parts.push('ctrl');
            if (event.altKey) parts.push('alt');
            if (event.shiftKey) parts.push('shift');
            parts.push(specNames[event.key.toLowerCase()] ?? event.key.toLowerCase());
            return parts.join('+');
          };
          // "ctrl+shift+h" reads as "Ctrl+Shift+H".
          const specText = spec => {
            if (!spec) return '—';
            if (spec === '+') return '+';
            return spec.split('+').map(part =>
              part.length === 1 ? part.toUpperCase() : part[0].toUpperCase() + part.slice(1)).join('+');
          };
          const openHotkeyWindow = () => {
            const open = document.querySelector('[data-cy="kddv-hotkeys"]');
            if (open) {
              open.querySelector('input')?.focus();
              return;
            }
            const definitions = servicesManager.services.customizationService
              .getCustomization('ohif.hotkeyBindings') || [];
            // j/k scroll through the timer below, not through Mousetrap, so the
            // arrow rows carry the extra keys instead of duplicated rows. The
            // slab gesture is a held key plus the mouse, not a binding at all.
            const scrollAliases = {'Next Image': '↓ / J', 'Previous Image': '↑ / K'};
            const extraRows = [
              {label: 'Открыть свежее исследование (перезагрузка)', keyText: 'F5 · Ctrl+Shift+R'},
              {label: 'Экран загрузки: файлы / ZIP или папки', keyText: '1 / 2'},
              {label: 'Slab / MIP thickness (hold T: drag or press J/K)', keyText: 'T'},
              {label: 'Zoom: hold Z with J/K (yellow frame)', keyText: 'Z + J/K'},
              {label: 'Pan image (both modes)', keyText: 'Ctrl+H/J/K/L'},
              {label: 'Next / previous pane (focus)', keyText: 'L / H'},
              {label: 'Expand pane / restore (Enter)', keyText: 'Enter'},
              {label: 'Measure mode (toggle, purple frame)', keyText: 'D'},
              {label: 'Ruler: move / rotate (measure mode)', keyText: 'J/K/H/L · Shift+H/L'},
              {label: 'Crosshair: move centre (MPR, crosshairs on)', keyText: 'J/K/H/L'},
              {label: 'Scroll slices in measure / crosshair mode', keyText: 'Shift+J/K'},
              ...kddvSettings.windowLevels.filter(preset => preset.key)
                .map(preset => ({label: `W/C: ${preset.name}`, keyText: specText(preset.key)})),
            ];
            const bindings = [...definitions
              .filter(definition => definition?.keys?.length)
              .map(definition => ({
                label: definition.label || definition.commandName || '',
                keys: definition.keys,
                keyText: scrollAliases[definition.label] || formatKeys(definition.keys),
              })), ...extraRows]
              .sort((left, right) => left.label.localeCompare(right.label, 'ru'));
            const overlay = document.createElement('div');
            overlay.dataset.cy = 'kddv-hotkeys';
            overlay.setAttribute('role', 'dialog');
            overlay.setAttribute('aria-modal', 'true');
            overlay.style.cssText = 'position:fixed;inset:0;z-index:1200;display:flex;' +
              'align-items:flex-start;justify-content:center;padding:8vh 16px 16px;' +
              'background:rgba(0,0,0,.55)';
            const panel = document.createElement('div');
            panel.style.cssText = 'width:min(680px,100%);max-height:80vh;display:flex;flex-direction:column;' +
              'background:hsl(var(--popover));color:hsl(var(--popover-foreground));' +
              'border:1px solid hsl(var(--border));border-radius:8px;box-shadow:0 18px 48px rgba(0,0,0,.5)';
            const head = document.createElement('div');
            head.style.cssText = 'display:flex;align-items:center;gap:12px;padding:12px 14px 8px';
            const title = document.createElement('div');
            title.textContent = 'Хоткеи';
            title.style.cssText = 'font:600 15px system-ui;flex:1';
            const hint = document.createElement('div');
            hint.textContent = 'Shift — быстрее · Esc — закрыть';
            hint.style.cssText = 'font:12px system-ui;color:hsl(var(--muted-foreground))';
            head.append(title, hint);
            const search = document.createElement('input');
            search.type = 'search';
            search.placeholder = 'Поиск по названию или клавише';
            search.setAttribute('aria-label', 'Поиск хоткея');
            search.style.cssText = 'margin:0 14px 10px;padding:7px 10px;border-radius:6px;' +
              'background:hsl(var(--background));color:hsl(var(--foreground));' +
              'border:1px solid hsl(var(--input));font:13px system-ui;outline:none';
            const list = document.createElement('div');
            list.style.cssText = 'overflow:auto;padding:0 14px 14px';
            const render = query => {
              const needle = query.trim().toLowerCase();
              list.textContent = '';
              const matches = bindings.filter(binding => !needle ||
                binding.label.toLowerCase().includes(needle) ||
                binding.keyText.toLowerCase().includes(needle));
              if (!matches.length) {
                const empty = document.createElement('div');
                empty.textContent = 'Ничего не найдено';
                empty.style.cssText = 'padding:16px 0;font:13px system-ui;' +
                  'color:hsl(var(--muted-foreground))';
                list.append(empty);
                return;
              }
              for (const binding of matches) {
                const row = document.createElement('div');
                row.style.cssText = 'display:flex;align-items:center;gap:12px;padding:5px 0;' +
                  'border-bottom:1px solid hsl(var(--border) / .5)';
                const label = document.createElement('span');
                label.textContent = binding.label;
                label.style.cssText = 'flex:1;font:13px system-ui';
                const keys = document.createElement('kbd');
                keys.textContent = binding.keyText;
                keys.style.cssText = 'flex-shrink:0;padding:2px 7px;border-radius:4px;' +
                  'background:hsl(var(--muted));color:hsl(var(--muted-foreground));' +
                  'border:1px solid hsl(var(--border));font:12px ui-monospace,monospace;white-space:nowrap';
                row.append(label, keys);
                list.append(row);
              }
            };
            const close = () => {
              overlay.remove();
              document.removeEventListener('keydown', onKeyDown, true);
            };
            const onKeyDown = event => {
              if (event.key === 'Escape') {
                event.preventDefault();
                close();
              }
            };
            search.addEventListener('input', () => render(search.value));
            overlay.addEventListener('mousedown', event => {
              if (event.target === overlay) close();
            });
            document.addEventListener('keydown', onKeyDown, true);
            panel.append(head, search, list);
            overlay.append(panel);
            document.body.append(overlay);
            render('');
            search.focus();
          };
          // KDDV settings window (F12): the speeds from the list above, then the
          // window/level presets with their keys. Every edit is stored and live
          // at once — there is no OK/Cancel split, because the numbers are tuned
          // by looking at the image.
          let closeSettingsWindow = null;
          const openSettingsWindow = () => {
            if (closeSettingsWindow) {
              closeSettingsWindow();
              return;
            }
            let capturing = null;
            const overlay = document.createElement('div');
            overlay.dataset.cy = 'kddv-settings';
            overlay.setAttribute('role', 'dialog');
            overlay.setAttribute('aria-modal', 'true');
            overlay.style.cssText = 'position:fixed;inset:0;z-index:1200;display:flex;' +
              'align-items:flex-start;justify-content:center;padding:6vh 16px 16px;background:rgba(0,0,0,.55)';
            const panel = document.createElement('div');
            panel.style.cssText = 'width:min(720px,100%);max-height:84vh;display:flex;flex-direction:column;' +
              'background:hsl(var(--popover));color:hsl(var(--popover-foreground));' +
              'border:1px solid hsl(var(--border));border-radius:8px;box-shadow:0 18px 48px rgba(0,0,0,.5)';
            const head = document.createElement('div');
            head.style.cssText = 'display:flex;align-items:center;gap:12px;padding:12px 14px 8px';
            const title = document.createElement('div');
            title.textContent = 'Настройки';
            title.style.cssText = 'font:600 15px system-ui;flex:1';
            const hint = document.createElement('div');
            hint.textContent = 'Сохраняется сразу · Esc — закрыть';
            hint.style.cssText = 'font:12px system-ui;color:hsl(var(--muted-foreground))';
            head.append(title, hint);
            const body = document.createElement('div');
            body.style.cssText = 'overflow:auto;padding:0 14px 14px;display:flex;flex-direction:column;gap:16px';
            const section = heading => {
              const wrap = document.createElement('div');
              const caption = document.createElement('div');
              caption.textContent = heading;
              caption.style.cssText = 'font:600 13px system-ui;margin:0 0 6px';
              wrap.append(caption);
              return wrap;
            };
            const row = () => {
              const node = document.createElement('div');
              node.style.cssText = 'display:flex;align-items:center;gap:8px;padding:3px 0';
              return node;
            };
            const field = (type, value, attributes = {}) => {
              const input = document.createElement('input');
              input.type = type;
              input.style.cssText = 'padding:5px 8px;border-radius:5px;background:hsl(var(--background));' +
                'color:hsl(var(--foreground));border:1px solid hsl(var(--input));font:13px system-ui';
              for (const [name, attributeValue] of Object.entries(attributes)) {
                input.setAttribute(name, attributeValue);
              }
              // Value last: a range input clamps to its max, and until the
              // attributes are set that max is the default 100.
              input.value = String(value);
              return input;
            };
            const smallButton = (label, onClick) => {
              const button = document.createElement('button');
              button.type = 'button';
              button.textContent = label;
              button.style.cssText = 'padding:4px 9px;border-radius:5px;border:1px solid hsl(var(--border));' +
                'background:hsl(var(--muted));color:inherit;font:12px system-ui;cursor:pointer;white-space:nowrap';
              button.onclick = onClick;
              return button;
            };
            // Speeds: one slider and one number field per value, both writing
            // through the same store. Dragging is for tuning against the image,
            // typing is for a number the slider cannot land on exactly. The
            // field is not overwritten while typing ("200" would become "4"
            // after the first keystroke); the clamp lands on blur instead, so
            // the number on screen is always the number in force.
            const speedSection = section('Скорость и направление');
            const speedInputs = {};
            const speedSliders = {};
            const speedRefreshers = {};
            const hintStyle = 'font:11px system-ui;color:hsl(var(--muted-foreground))';
            const mprSection = section('MPR');
            const mprLabel = document.createElement('label');
            mprLabel.style.cssText = 'display:flex;align-items:center;gap:8px;font:13px system-ui';
            const mprSelect = document.createElement('select');
            mprSelect.setAttribute('aria-label', 'Способ построения MPR');
            mprSelect.style.cssText = 'padding:5px 8px;border-radius:5px;background:hsl(var(--background));' +
              'color:hsl(var(--foreground));border:1px solid hsl(var(--input));font:13px system-ui';
            mprSelect.append(new Option('GPU (объёмный)', 'gpu'), new Option('CPU (без 3D-текстуры)', 'cpu'));
            mprSelect.selectedIndex = -1;
            mprSelect.disabled = true;
            mprLabel.append('Способ построения MPR', mprSelect);
            const mprStatus = document.createElement('div');
            mprStatus.style.cssText = `${hintStyle};margin:4px 0 0`;
            mprStatus.setAttribute('role', 'status');
            const mprNote = 'F2 использует выбранный способ. Если GPU-режим зависает, выберите CPU. ' +
              'F7 всегда открывает MPR на CPU.';
            mprStatus.textContent = mprNote;
            let savedMprMethod;
            getMprMethod().then(method => {
              mprSelect.value = savedMprMethod = method;
              mprSelect.disabled = false;
            }).catch(() => {
              mprStatus.textContent = 'Не удалось прочитать способ MPR. F7 открывает MPR на CPU.';
            });
            const updateMprMethod = async method => {
              mprSelect.disabled = true;
              try {
                savedMprMethod = await setMprMethod(method);
                mprStatus.textContent = mprNote;
              } catch {
                mprStatus.textContent = 'Не удалось сохранить способ MPR.';
              }
              mprSelect.value = savedMprMethod ?? '';
              mprSelect.disabled = false;
            };
            mprSelect.addEventListener('change', () => updateMprMethod(mprSelect.value));
            mprSection.append(mprLabel, mprStatus);
            body.append(mprSection);
            // Журнал — настройка оболочки, не localStorage конкретного порта.
            const logging = window.kddvDesktopLogging;
            if (logging) {
              const diagnostics = section('Диагностика');
              const label = document.createElement('label');
              label.style.cssText = 'display:flex;align-items:center;gap:8px;font:13px system-ui;cursor:pointer';
              const box = document.createElement('input');
              box.type = 'checkbox';
              box.disabled = true;
              box.style.cssText = 'width:15px;height:15px;margin:0;accent-color:hsl(var(--primary))';
              label.append(box, 'Записывать диагностический журнал');
              const status = document.createElement('div');
              status.style.cssText = `${hintStyle};margin:4px 0 0`;
              status.setAttribute('role', 'status');
              const note = 'Локальный файл kddv.log. Выключение останавливает запись и сохраняет старые записи.';
              status.textContent = note;
              let saved = false;
              logging.getEnabled().then(enabled => {
                box.checked = saved = enabled;
                box.disabled = false;
              }).catch(() => {
                status.textContent = 'Не удалось прочитать настройку журнала.';
              });
              box.addEventListener('change', async () => {
                box.disabled = true;
                try {
                  saved = await logging.setEnabled(box.checked);
                  status.textContent = note;
                } catch {
                  status.textContent = 'Не удалось сохранить настройку журнала.';
                }
                box.checked = saved;
                box.disabled = false;
              });
              diagnostics.append(label, status);
              body.append(diagnostics);
            }
            // Direction, not a speed: some readers expect the camera to travel
            // with the key instead of the image. It sits in the pan group because
            // that is the gesture it flips.
            let panInvertBox = null;
            const panInvertRow = () => {
              const label = document.createElement('label');
              label.style.cssText = 'display:flex;align-items:center;gap:8px;padding:2px 0 8px;' +
                'font:13px system-ui;cursor:pointer';
              const box = document.createElement('input');
              box.type = 'checkbox';
              box.checked = kddvSettings.panInvert;
              box.setAttribute('aria-label', 'Панорамирование: инвертировать направление');
              box.style.cssText = 'width:15px;height:15px;margin:0;accent-color:hsl(var(--primary))';
              box.addEventListener('change', () => {
                kddvSettings.panInvert = box.checked;
                saveSettings();
              });
              const text = document.createElement('span');
              text.textContent = 'Инвертировать: H сдвигает изображение вправо, а не влево';
              panInvertBox = box;
              label.append(box, text);
              return label;
            };
            let speedGroup = null;
            for (const [name, spec] of Object.entries(speedFields)) {
              const [min, max, step] = speedLimits[name];
              if (spec.group !== speedGroup) {
                speedGroup = spec.group;
                const groupTitle = document.createElement('div');
                groupTitle.textContent = spec.group;
                groupTitle.style.cssText = 'font:600 12px system-ui;margin:8px 0 2px;' +
                  'color:hsl(var(--muted-foreground))';
                speedSection.append(groupTitle);
              }
              const wrap = document.createElement('div');
              wrap.style.cssText = 'padding:0 0 8px';
              const line = row();
              line.style.padding = '0';
              const caption = document.createElement('span');
              caption.textContent = spec.label;
              caption.style.cssText = 'flex:1;font:13px system-ui';
              const unit = document.createElement('span');
              unit.textContent = spec.unit;
              unit.style.cssText = hintStyle;
              const input = field('number', kddvSettings.speeds[name],
                // The group goes into the name: "Шаг сдвига" exists twice, for
                // the pan and for the crosshair.
                {min, max, step, 'aria-label': `${spec.group}: ${spec.label}, ${spec.unit}`});
              input.style.width = '76px';
              const slider = field('range', kddvSettings.speeds[name],
                {min, max, step, 'aria-label': `${spec.group}: ${spec.label}, ползунок`});
              slider.style.cssText = 'width:100%;margin:3px 0 0;accent-color:hsl(var(--primary))';
              const store = value => {
                kddvSettings.speeds[name] = numberIn(value, min, max, kddvSettings.speeds[name]);
                saveSettings();
                speedRefreshers[name]?.();
              };
              slider.addEventListener('input', () => {
                store(slider.value);
                input.value = String(kddvSettings.speeds[name]);
              });
              input.addEventListener('input', () => {
                const typed = Number(input.value);
                if (!Number.isFinite(typed)) return; // halfway through "-" or ""
                store(typed);
                slider.value = String(kddvSettings.speeds[name]);
              });
              input.addEventListener('change', () => {input.value = String(kddvSettings.speeds[name]);});
              const hint = document.createElement('div');
              hint.textContent = spec.hint;
              hint.style.cssText = `${hintStyle};margin:3px 0 0`;
              speedInputs[name] = input;
              speedSliders[name] = slider;
              wrap.append(line, slider, hint);
              line.append(caption, input, unit);
              // Slices per second is what the interval actually means, and it is
              // also where Shift lands: it halves both timings.
              if (name === 'scrollRepeat') {
                const rate = document.createElement('div');
                rate.style.cssText = `${hintStyle};margin:1px 0 0`;
                speedRefreshers[name] = () => {
                  const every = kddvSettings.speeds.scrollRepeat;
                  const perSecond = Math.round(1000 / every);
                  rate.textContent = `≈ ${perSecond} срезов в секунду, с Shift ≈ ${perSecond * 2}`;
                };
                speedRefreshers[name]();
                wrap.append(rate);
              }
              speedSection.append(wrap);
              if (name === 'panStep') speedSection.append(panInvertRow());
            }
            // Window/level presets: name, W, C, key. One key addresses one preset,
            // which is why taking a key releases it everywhere else.
            const levelSection = section('Окна (W/C)');
            const levelTable = document.createElement('div');
            const levelHead = row();
            const headCell = (text, cssText) => {
              const cell = document.createElement('span');
              cell.textContent = text;
              cell.style.cssText = `font:11px system-ui;color:hsl(var(--muted-foreground));${cssText}`;
              return cell;
            };
            levelHead.append(headCell('Название', 'flex:1'), headCell('W', 'width:76px'),
              headCell('C', 'width:76px'), headCell('Клавиша', 'width:104px'), headCell('', 'width:76px'));
            const stopCapture = () => {
              capturing = null;
              document.removeEventListener('keydown', onCaptureKey, true);
            };
            const onCaptureKey = event => {
              event.preventDefault();
              event.stopImmediatePropagation();
              const spec = keySpec(event);
              if (!spec) return; // a bare modifier only: keep waiting
              const index = capturing?.index ?? -1;
              stopCapture();
              if (index >= 0 && spec !== 'esc') {
                kddvSettings.windowLevels.forEach((other, otherIndex) => {
                  if (otherIndex !== index && other.key === spec) other.key = '';
                });
                kddvSettings.windowLevels[index].key = spec;
                saveSettings();
              }
              renderLevels();
            };
            const renderLevels = () => {
              levelTable.textContent = '';
              levelTable.append(levelHead);
              kddvSettings.windowLevels.forEach((preset, index) => {
                const line = row();
                const name = field('text', preset.name, {'aria-label': `Название окна ${index + 1}`});
                name.style.flex = '1';
                name.addEventListener('input', () => {
                  preset.name = name.value.slice(0, 40);
                  saveSettings();
                });
                const numeric = (value, position) => {
                  const input = field('number', value, {min: -32000, max: 32000, step: 1,
                    'aria-label': `${position} окна ${index + 1}`});
                  input.style.width = '76px';
                  input.addEventListener('input', () => {
                    preset[position === 'Ширина' ? 'window' : 'center'] =
                      numberIn(input.value, -32000, 32000, value);
                    saveSettings();
                  });
                  input.addEventListener('change', () => {
                    input.value = String(preset[position === 'Ширина' ? 'window' : 'center']);
                  });
                  return input;
                };
                const keyButton = smallButton(specText(preset.key), () => {
                  stopCapture();
                  capturing = {index};
                  keyButton.textContent = 'Нажмите клавишу…';
                  document.addEventListener('keydown', onCaptureKey, true);
                });
                keyButton.style.width = '104px';
                keyButton.title = 'Клавиша этого окна; нажмите и затем нужную комбинацию';
                const applyButton = smallButton('▶', () => applyWindowLevel(preset));
                applyButton.title = 'Применить к активной панели';
                const removeButton = smallButton('×', () => {
                  kddvSettings.windowLevels.splice(index, 1);
                  saveSettings();
                  renderLevels();
                });
                removeButton.title = 'Удалить окно';
                line.append(name, numeric(preset.window, 'Ширина'),
                  numeric(preset.center, 'Центр'), keyButton, applyButton, removeButton);
                levelTable.append(line);
              });
            };
            levelSection.append(levelTable);
            const addLevel = smallButton('Добавить окно', () => {
              if (kddvSettings.windowLevels.length >= 12) return;
              kddvSettings.windowLevels.push({name: `Окно ${kddvSettings.windowLevels.length + 1}`,
                window: 400, center: 40, key: ''});
              saveSettings();
              renderLevels();
            });
            const resetLevels = smallButton('Стандартные окна', () => {
              kddvSettings.windowLevels = defaultSettings().windowLevels;
              saveSettings();
              renderLevels();
            });
            const levelActions = row();
            levelActions.style.marginTop = '6px';
            levelActions.append(addLevel, resetLevels);
            levelSection.append(levelActions);
            body.append(speedSection, levelSection);
            const resetAll = smallButton('Сбросить настройки просмотра', () => {
              const defaults = defaultSettings();
              // MPR сохраняется через свой обработчик и откатывается при ошибке.
              kddvSettings = {...defaults, mprMethod: kddvSettings.mprMethod};
              if (desktopMpr) saveSettings();
              updateMprMethod(defaults.mprMethod);
              for (const [name, input] of Object.entries(speedInputs)) {
                input.value = String(kddvSettings.speeds[name]);
                speedSliders[name].value = input.value;
                speedRefreshers[name]?.();
              }
              if (panInvertBox) panInvertBox.checked = kddvSettings.panInvert;
              renderLevels();
            });
            const closeButton = smallButton('Готово', () => close());
            const footer = document.createElement('div');
            footer.style.cssText = 'display:flex;gap:8px;justify-content:flex-end;padding:0 14px 14px';
            footer.append(resetAll, closeButton);
            const onDialogKeyDown = event => {
              if (capturing) return; // the capture listener owns Esc while it waits
              if (event.key !== 'Escape') return;
              event.preventDefault();
              close();
            };
            const close = () => {
              stopCapture();
              document.removeEventListener('keydown', onDialogKeyDown, true);
              overlay.remove();
              closeSettingsWindow = null;
            };
            overlay.addEventListener('mousedown', event => {
              if (event.target === overlay && !capturing) close();
            });
            document.addEventListener('keydown', onDialogKeyDown, true);
            panel.append(head, body, footer);
            overlay.append(panel);
            document.body.append(overlay);
            // A pointer hidden for idleness must come back for the controls.
            delete document.documentElement.dataset.kddvCursor;
            renderLevels();
            closeSettingsWindow = close;
          };
          let mprOneUpViewports = null;
          let switchingMprProjection = false;
          let commonLayout = false;
          const pendingCommonProjections = new Map();
          this._unsubscriptions.push(() => {
            for (const unsubscribe of pendingCommonProjections.values()) unsubscribe();
            pendingCommonProjections.clear();
          });
          const getCommonProjectionTarget = () => {
            const state = viewportGridService.getState();
            if (!commonLayout && state.isHangingProtocolLayout &&
                hangingProtocolService.getState().protocolId !== 'default') return;
            const entry = state.viewports.get(state.activeViewportId);
            const viewport = cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId);
            const displaySets = entry?.displaySetInstanceUIDs.map(uid => displaySetService.getDisplaySetByUID(uid));
            const derived = displaySets?.[0]?.kddvCpuMprSourceUID ? displaySets[0] : null;
            const source = derived ? displaySetService.getDisplaySetByUID(derived.kddvCpuMprSourceUID)
              : displaySets?.find(ds => ds?.isReconstructable);
            if (!viewport || !source?.isReconstructable ||
                ['volume3d', 'volume3D'].includes(viewport.type)) return;
            return {state, entry, viewport, source, derived};
          };
          const isMprViewport = viewport => viewport?.viewportOptions.toolGroupId === 'mpr';
          const isMprOneUp = state => state.layout.numRows === 1 && state.layout.numCols === 1 &&
            isMprViewport(state.viewports.get(state.activeViewportId));
          // Series switching needs its own command names: HotkeysManager hashes
          // commandName + commandOptions, so a second binding for
          // `updateViewportDisplaySet` would replace PageUp/PageDown instead of
          // adding an alias.
          for (const [name, direction] of [['localPrevSeries', -1], ['localNextSeries', 1]]) {
            commandsManager.registerCommand('DEFAULT', name, {
              commandFn: () => commandsManager.runCommand('updateViewportDisplaySet', {direction}),
            });
          }
          commandsManager.registerCommand('DEFAULT', 'localOpenPreferences', {
            commandFn: () => openHotkeyWindow(),
          });
          commandsManager.registerCommand('DEFAULT', 'localOpenSettings', {
            commandFn: () => openSettingsWindow(),
          });
          // Служебные серии скрыты по умолчанию; F6 возвращает их в панель
          // Studies и в навигацию. Состояние живёт в window.__kddvSeriesFilter
          // (конец файла): его же читают панель Studies и прокрутка j/k.
          commandsManager.registerCommand('DEFAULT', 'localToggleSeriesFilter', {
            commandFn: () => window.__kddvSeriesFilter?.toggle(),
          });
          this._unsubscriptions.push(() => {
            for (const name of ['localPrevSeries', 'localNextSeries', 'localToggleSeriesFilter',
              'localOpenPreferences', 'localOpenSettings']) {
              delete commandsManager.getContext('DEFAULT')[name];
            }
          });
          // D/E arm one measurement. Completion is distinct from annotation
          // creation (mouse down), updates, and restoring measurements with Undo.
          const {cornerstone, cornerstoneTools} = context.extensionManager.getModuleEntry(
            '@ohif/extension-cornerstone.utilityModule.common').exports.getCornerstoneLibraries();
          // Keep MPR volumes within GPU memory. The built-in decimated loader
          // changes only the derived volume; original slices remain untouched.
          const originalVolumeLoader = cornerstone.cornerstoneStreamingImageVolumeLoader;
          if (originalVolumeLoader && cornerstone.decimatedVolumeLoader) {
            const decimationMarker = '#decimation=';
            const decimatedMetadataProvider = (type, imageId) => {
              if (typeof imageId !== 'string') return;
              const markerIndex = imageId.indexOf(decimationMarker);
              if (markerIndex < 0) return;
              return cornerstone.metaData.get(type, imageId.slice(0, markerIndex));
            };
            cornerstone.metaData.addProvider(decimatedMetadataProvider);
            cornerstone.volumeLoader.registerVolumeLoader('cornerstoneStreamingImageVolume',
              (volumeId, options = {}) => {
                const factor = localMprVolumeDecimationFactor(options.imageIds,
                  (type, imageId) => cornerstone.metaData.get(type, imageId),
                  cornerstone.getRenderingCapabilities?.());
                if (factor === 1) return originalVolumeLoader(volumeId, options);
                // In-plane decimation preserves the original Z spacing.
                console.warn(`OHIF local: MPR volume downsampled ${factor}x in-plane; ` +
                  'slice spacing preserved');
                return cornerstone.decimatedVolumeLoader(volumeId,
                  {...options, ijkDecimation: [factor, factor, 1]});
              });
            this._unsubscriptions.push(() => {
              cornerstone.volumeLoader.registerVolumeLoader(
                'cornerstoneStreamingImageVolume', originalVolumeLoader);
              cornerstone.metaData.removeProvider(decimatedMetadataProvider);
            });
          }
          let singleMeasurement = null;
          let measurementMouseDown = false;
          const onMeasurementToolActivated = event => {
            const {toolGroupId, toolBindingsOptions} = event.detail;
            if (singleMeasurement?.group.id === toolGroupId &&
                toolBindingsOptions.bindings?.some(binding => binding.mouseButton === 1)) {
              singleMeasurement = null;
            }
          };
          commandsManager.registerCommand('DEFAULT', 'localMeasureOnce', {
            commandFn: ({toolName}) => {
              singleMeasurement = null;
              commandsManager.runCommand('setToolActive', {toolName});
              const group = toolGroupService.getToolGroupForViewport(
                viewportGridService.getState().activeViewportId);
              if (group?.getActivePrimaryMouseButtonTool() === toolName) {
                singleMeasurement = {group, toolName};
              }
            },
          });
          const finishSingleMeasurement = () => {
            const pending = singleMeasurement;
            if (!pending?.completed || measurementMouseDown) return;
            // Finish the tool's mouse-up callback before making it passive.
            queueMicrotask(() => {
              if (singleMeasurement !== pending || measurementMouseDown || toolGroupService.getToolGroupForViewport(
                  viewportGridService.getState().activeViewportId) !== pending.group ||
                  pending.group.getActivePrimaryMouseButtonTool() !== pending.toolName) return;
              commandsManager.runCommand('setToolActive', {
                toolName: 'StackScroll', toolGroupId: pending.group.id,
              });
            });
          };
          const onMeasurementCompleted = event => {
            if (!singleMeasurement || event.detail?.annotation?.metadata?.toolName !== singleMeasurement.toolName) return;
            singleMeasurement.completed = true;
            finishSingleMeasurement();
          };
          // Freehand can complete when the contour closes before mouse up.
          const onMeasurementMouseDown = event => {
            if (event.button === 0) measurementMouseDown = true;
          };
          const onMeasurementMouseUp = event => {
            if (event.button !== 0) return;
            measurementMouseDown = false;
            finishSingleMeasurement();
          };
          document.addEventListener('mousedown', onMeasurementMouseDown, true);
          document.addEventListener('mouseup', onMeasurementMouseUp, true);
          cornerstone.eventTarget.addEventListener(
            cornerstoneTools.Enums.Events.ANNOTATION_COMPLETED, onMeasurementCompleted);
          cornerstone.eventTarget.addEventListener(
            cornerstoneTools.Enums.Events.TOOL_ACTIVATED, onMeasurementToolActivated);
          this._unsubscriptions.push(() => {
            singleMeasurement = null;
            cornerstone.eventTarget.removeEventListener(
              cornerstoneTools.Enums.Events.ANNOTATION_COMPLETED, onMeasurementCompleted);
            cornerstone.eventTarget.removeEventListener(
              cornerstoneTools.Enums.Events.TOOL_ACTIVATED, onMeasurementToolActivated);
            document.removeEventListener('mousedown', onMeasurementMouseDown, true);
            document.removeEventListener('mouseup', onMeasurementMouseUp, true);
            delete commandsManager.getContext('DEFAULT').localMeasureOnce;
          });
          // KDDV palette lives in kddv-theme.css, which covers both the worklist
          // and the viewer. Here only the state that is specific to the viewer:
          // held Z paints the active viewport frame amber and measure mode purple.
          // `--highlight` is the colour ViewportPane gives that frame (class
          // `border-highlight`): the frame is the pane wrapper's last child while
          // `data-is-active` sits two levels inside it, hence :has().
          // Amber instead of the stock pure yellow, which glares on the dark green
          // chrome. Measure mode stays purple: the mint the ruler now uses is
          // already the stock frame colour of the active pane, so a mint frame
          // would erase the signal that the mode is on. Purple is the one hue the
          // theme does not use elsewhere.
          const kddvStyle = document.createElement('style');
          kddvStyle.dataset.cy = 'kddv-style';
          kddvStyle.textContent = `
            /* Overlay rows sat 34px inside the frame, which read as a second line
               under the corners; the horizontal offsets stay, they clear the scrollbar. */
            .viewport-overlay.overlay-top { top: 0.5rem }
            .viewport-overlay.overlay-bottom { bottom: 0.5rem }
            html[data-kddv-zoom] :has(> div > [data-cy="viewport-pane"][data-is-active="true"]) > div:last-child {
              --highlight: 42 95% 60%;
            }
            html[data-kddv-measure] :has(> div > [data-cy="viewport-pane"][data-is-active="true"]) > div:last-child {
              --highlight: 280 70% 55%;
            }
            /* Idle pointer: the window hides the cursor the way a terminal does.
               The rule needs !important to beat the crosshair cursor Cornerstone
               sets on the canvas inline. */
            html[data-kddv-cursor="idle"], html[data-kddv-cursor="idle"] * {
              cursor: none !important;
            }`;
          document.head.append(kddvStyle);
          // Held keys: scrolling, zooming and panning share one timer. The OS
          // key repeat waits ~500ms before the first repeat, which feels like a
          // dead key; act once on keydown and drive the repeat from a timer.
          // Capture phase keeps Mousetrap's own bindings out of the way.
          const editableTarget = event => event.target?.closest?.(
            'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="dialog"]');
          const scrollKeys = {arrowdown: 1, j: 1, 'о': 1, arrowup: -1, k: -1, 'л': -1};
          // Plain +/- zoom the way the bundle binds them; measure mode takes them
          // over so the ruler centre, not the pane centre, stays put. `=` is the
          // unshifted key, so pressing "+" without Shift works as well.
          const zoomKeys = {'+': 1, '=': 1, '-': -1, '_': -1};
          // Ctrl + physical h/j/k/l pans the image: VIM order, layout independent
          // because the code is, while the Cyrillic letters differ per layout.
          // The sign is the direction the image travels, so h puts it further
          // left and l further right — the first version of this table had it
          // inverted and the image ran against the key.
          const panKeys = {KeyH: [-1, 0], KeyL: [1, 0], KeyJ: [0, 1], KeyK: [0, -1]};
          // Plain h/l walk the panes in layout order, wrapping at both ends.
          const focusKeys = {KeyH: -1, KeyL: 1};
          // Hold timings come from the settings (F12); Shift halves them on top
          // of the configured values, so one dial covers both speeds.
          const zoomStep = 0.9; // per press; the factor scaleUpViewport uses
          const holdTiming = () => {
            const factor = shiftDown ? 0.5 : 1;
            return {
              start: Math.max(0, Math.round(speeds().scrollStart * factor)),
              every: Math.max(4, Math.round(speeds().scrollRepeat * factor)),
            };
          };
          let zoomHeld = false;
          let heldRun = null;
          let holdTimer = null;
          let shiftDown = false;
          const activeViewport = () => cornerstoneViewportService.getCornerstoneViewport(
            viewportGridService.getState().activeViewportId);
          // A 3D viewport has no slice index to page through and no 2D camera.
          const flatViewport = () => {
            const viewport = activeViewport();
            return ['volume3d', 'volume3D'].includes(viewport?.type) ? null : viewport;
          };
          // Z is a held modifier, not a mode: while it is down J/K zoom, and
          // letting go returns J/K to slice scrolling. The yellow frame only
          // marks the held state.
          const setZoomHeld = held => {
            zoomHeld = held;
            if (held) document.documentElement.dataset.kddvZoom = '';
            else delete document.documentElement.dataset.kddvZoom;
          };
          // Служебная серия (топограмма, отчёт о дозе, SR) — не стек, и прокрутка
          // на ней бросает из viewport: OHIF показывает это как «Something went
          // wrong». В панели такие серии скрыты, но активной может остаться
          // серия, открытая до нажатия F6, поэтому j/k здесь молчит.
          const activeSeriesHidden = () => {
            const state = viewportGridService.getState();
            const uid = state.viewports.get(state.activeViewportId)?.displaySetInstanceUIDs?.[0];
            return Boolean(uid && window.__kddvSeriesFilter?.hidden(
              displaySetService.getDisplaySetByUID(uid)));
          };
          const scrollOnce = direction => {
            if (!flatViewport() || activeSeriesHidden()) return;
            // debounceLoading holds an uncached slice back for 40ms, which reads
            // as a dead key on the first press or after a series switch.
            commandsManager.runCommand(direction > 0 ? 'nextImage' : 'previousImage',
              {debounceLoading: false});
          };
          // parallelScale is the planar zoom of both a stack and an MPR viewport.
          // Outside both modes below the camera keeps its focal point, so the
          // image grows around its centre. Measure mode and crosshairs each own a
          // point that must not move: the voxel under the ruler centre, and the
          // voxel under the crosshair centre. Without this a finding slides away
          // exactly when the scale is raised to read it.
          const zoomAnchor = viewport => {
            if (measureMode) {
              const canvas = viewport.canvas || viewport.element?.querySelector('canvas');
              if (!canvas) return null;
              const rect = canvas.getBoundingClientRect();
              return [rect.width / 2 + rulerOffset.x, rect.height / 2 + rulerOffset.y];
            }
            if (!crosshairKeysActive()) return null;
            const tool = configureCrosshair();
            if (!tool) return null;
            try {
              return viewport.worldToCanvas(tool.toolCenter);
            } catch {
              return null; // the pane is being rebuilt under us
            }
          };
          const zoomAboutAnchor = (viewport, camera, parallelScale, anchorCanvas) => {
            const canvas = viewport.canvas || viewport.element?.querySelector('canvas');
            if (!canvas || !camera.focalPoint || !camera.position ||
                typeof viewport.canvasToWorld !== 'function') return false;
            const rect = canvas.getBoundingClientRect();
            const centre = [rect.width / 2, rect.height / 2];
            let anchor;
            let centreWorld;
            try {
              anchor = viewport.canvasToWorld(anchorCanvas);
              centreWorld = viewport.canvasToWorld(centre);
            } catch {
              return false; // the pane is being rebuilt under us
            }
            // A parallel projection is affine: the scale divides the world span
            // by the factor, so a world offset from the canvas centre keeps its
            // direction and grows by that factor. The camera shift that pins the
            // anchor to its voxel is therefore (anchor - centre) * (1 - factor).
            const ratio = 1 - parallelScale / camera.parallelScale;
            const shift = anchor.map((value, index) => (value - centreWorld[index]) * ratio);
            viewport.setCamera({
              parallelScale,
              focalPoint: camera.focalPoint.map((value, index) => value + shift[index]),
              position: camera.position.map((value, index) => value + shift[index]),
            });
            return true;
          };
          const zoomOnce = direction => {
            const viewport = flatViewport();
            const camera = viewport?.getCamera?.();
            if (typeof camera?.parallelScale !== 'number') return;
            const parallelScale = camera.parallelScale * (direction > 0 ? zoomStep : 1 / zoomStep);
            const anchor = zoomAnchor(viewport);
            if (!(anchor && zoomAboutAnchor(viewport, camera, parallelScale, anchor))) {
              viewport.setCamera({parallelScale});
            }
            viewport.render();
          };
          // Keep the stock Zoom tool's drag speed, limits and bindings. Only
          // replace its mouse-down anchor for a right drag in the ruler pane.
          for (const id of ['default', 'mpr']) {
            const tool = toolGroupService.getToolGroup(id)?.getToolInstance('Zoom');
            if (!tool?.mouseDragCallback || !tool.preMouseDownCallback) continue;
            const drag = tool.mouseDragCallback;
            tool.mouseDragCallback = function (event) {
              const {element, mouseButton} = event.detail;
              const viewport = measureMode && mouseButton === cornerstoneTools.Enums.MouseBindings.Secondary
                ? flatViewport() : null;
              if (!viewport || viewport.element !== element) return drag.call(this, event);
              const anchor = zoomAnchor(viewport);
              if (!anchor) return drag.call(this, event);
              const {initialMousePosWorld, dirVec} = this;
              // Re-evaluate the ruler point if the ruler moves during a drag.
              // Restore the real mouse anchor for any subsequent native drag.
              try {
                this.preMouseDownCallback({detail: {element,
                  currentPoints: {world: viewport.canvasToWorld(anchor)}}});
                return drag.call(this, event);
              } finally {
                this.initialMousePosWorld = initialMousePosWorld;
                this.dirVec = dirVec;
              }
            };
            this._unsubscriptions.push(() => {tool.mouseDragCallback = drag;});
          }
          // The world-space shift PanTool applies while dragging, in key steps.
          const panOnce = ([x, y]) => {
            const viewport = flatViewport();
            const camera = viewport?.getCamera?.();
            if (!camera?.focalPoint || !viewport.canvasToWorld) return;
            const step = speeds().panStep;
            // The setting flips the gesture, not the table: panKeys keeps meaning
            // "the side the image travels to".
            const flip = kddvSettings.panInvert ? -1 : 1;
            const [dx, dy] = [x * flip, y * flip];
            const {width, height} = viewport.element.getBoundingClientRect();
            const from = viewport.canvasToWorld([width / 2, height / 2]);
            const to = viewport.canvasToWorld([width / 2 + dx * step, height / 2 + dy * step]);
            const delta = to.map((value, index) => value - from[index]);
            viewport.setCamera({
              focalPoint: camera.focalPoint.map((value, index) => value - delta[index]),
              position: camera.position.map((value, index) => value - delta[index]),
            });
            viewport.render();
          };
          const stopHold = () => {
            clearTimeout(holdTimer);
            holdTimer = null;
            heldRun = null;
          };
          const repeatHold = () => {
            heldRun();
            holdTimer = setTimeout(repeatHold, holdTiming().every);
          };
          const startHold = run => {
            stopHold();
            heldRun = run;
            run();
            holdTimer = setTimeout(repeatHold, holdTiming().start);
          };
          const resetHold = () => {
            stopHold();
            shiftDown = false;
            setZoomHeld(false);
          };
          const heldAction = event => {
            // Ctrl wins over zoom: panning is the same gesture in both.
            const pan = panKeys[event.code];
            if (event.ctrlKey && pan) return () => panOnce(pan);
            if (event.ctrlKey || event.altKey || event.metaKey) return null;
            const direction = scrollKeys[event.key?.toLowerCase()];
            if (!direction) return null;
            return zoomHeld ? () => zoomOnce(direction) : () => scrollOnce(direction);
          };
          // Active pane moves in layout order: the order of the viewports map is
          // the order the grid mounts them, so h/l walk it left-to-right, then
          // top-to-bottom, and wrap at the ends.
          const switchViewport = direction => {
            const state = viewportGridService.getState();
            const ids = [...state.viewports.keys()];
            if (ids.length < 2) return;
            const index = ids.indexOf(state.activeViewportId);
            const next = ids[(index + direction + ids.length) % ids.length];
            if (next !== state.activeViewportId) viewportGridService.setActiveViewportId(next);
          };
          // KDDV measure mode (D): a graduated ruler over the active pane.
          // Tick values are millimetres taken from the viewport's own world
          // geometry, so they stay exact at any zoom and read the same distance
          // the Length tool would report for that span. j/k/h/l move the ruler,
          // Shift+H/L turn it, Shift+J/K (and the arrows) still page slices.
          // Labels sit on multiples of a number from the 1/2/5 series (…, 2, 5,
          // 10, 20, 50 …), so counting between them is arithmetic by tens. The
          // older rule labelled every N-th minor tick, which produced values like
          // 12 and 24 that are slow to count by eye. Minor ticks subdivide the
          // labelled step one decade down: 1→0.2, 2→0.5, 5→1, 20→5.
          const rulerTickSteps = [0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500];
          const rulerSubdivisions = {0.5: 5, 1: 5, 2: 4, 5: 5, 10: 5, 20: 4, 50: 5,
            100: 5, 200: 4, 500: 5};
          const rulerMoveKeys = {KeyH: [-1, 0], KeyL: [1, 0], KeyK: [0, -1], KeyJ: [0, 1]};
          const rulerMinTickGap = 8;          // pixels between minor ticks
          const rulerMinLabelGap = 48;        // pixels between value labels
          // The theme's mint, the same hue as the frame and the logo keys.
          const rulerColour = '#7fd6a4';
          const rulerTextColour = '#c3f5d8';
          let measureMode = false;
          let rulerOffset = {x: 0, y: 0};
          let rulerAngle = 0;                 // radians, clockwise on screen
          let rulerFrame = null;
          let rulerSignature = '';
          const rulerSvg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          rulerSvg.dataset.cy = 'kddv-ruler';
          rulerSvg.setAttribute('aria-hidden', 'true');
          rulerSvg.style.cssText = 'position:fixed;display:none;pointer-events:none;z-index:1100;' +
            'overflow:hidden;filter:drop-shadow(0 0 1px rgba(0,0,0,.9))';
          document.body.append(rulerSvg);
          const rulerNumber = value => Number.isInteger(value) ? String(value) : value.toFixed(1);
          // The smallest label step whose on-screen spacing still fits a value.
          const rulerLabelStep = mmPerPixel => rulerTickSteps.find(
            step => step / mmPerPixel >= rulerMinLabelGap) ?? rulerTickSteps[rulerTickSteps.length - 1];
          const svgNode = (name, attributes) => {
            const node = document.createElementNS('http://www.w3.org/2000/svg', name);
            for (const [attribute, value] of Object.entries(attributes)) node.setAttribute(attribute, value);
            return node;
          };
          const renderRuler = () => {
            rulerFrame = measureMode ? requestAnimationFrame(renderRuler) : null;
            const hide = () => {
              rulerSignature = '';
              rulerSvg.style.display = 'none';
            };
            const viewport = flatViewport();
            const canvas = viewport?.canvas || viewport?.element?.querySelector('canvas');
            if (!canvas || !viewport.canvasToWorld) return hide();
            const rect = canvas.getBoundingClientRect();
            const center = [rect.width / 2 + rulerOffset.x, rect.height / 2 + rulerOffset.y];
            const cos = Math.cos(rulerAngle);
            const sin = Math.sin(rulerAngle);
            let horizontalScale;
            let verticalScale;
            try {
              // Millimetres per canvas pixel along each axis. The two axes are
              // measured separately: row and column pixel spacing may differ,
              // and a turned ruler must not read one of them unevenly.
              const origin = viewport.canvasToWorld([center[0], center[1]]);
              const mmPerPixel = (dx, dy) => {
                const point = viewport.canvasToWorld([center[0] + dx, center[1] + dy]);
                return Math.hypot(...point.map((value, index) => value - origin[index])) /
                  Math.hypot(dx, dy);
              };
              horizontalScale = mmPerPixel(cos * 100, sin * 100);
              verticalScale = mmPerPixel(-sin * 100, cos * 100);
            } catch {
              return hide(); // the pane is being rebuilt under us
            }
            if (!(horizontalScale > 0) || !(verticalScale > 0)) return hide();
            const signature = [rect.left, rect.top, rect.width, rect.height,
              horizontalScale, verticalScale, rulerOffset.x, rulerOffset.y, rulerAngle].join(',');
            if (signature === rulerSignature) return;
            rulerSignature = signature;
            rulerSvg.style.display = 'block';
            rulerSvg.style.left = `${rect.left}px`;
            rulerSvg.style.top = `${rect.top}px`;
            rulerSvg.style.width = `${rect.width}px`;
            rulerSvg.style.height = `${rect.height}px`;
            rulerSvg.textContent = '';
            const reach = Math.hypot(rect.width, rect.height) / 2;
            const horizontalLabel = rulerLabelStep(horizontalScale);
            const verticalLabel = rulerLabelStep(verticalScale);
            const ticks = svgNode('path', {stroke: rulerColour, 'stroke-width': '1.5',
              fill: 'none', d: ''});
            const labels = [];
            const drawAxis = (angle, labelStep, scale) => {
              const ux = Math.cos(angle);
              const uy = Math.sin(angle);
              const nx = -uy;
              const ny = ux;
              rulerSvg.append(svgNode('line', {
                x1: center[0] - ux * reach, y1: center[1] - uy * reach,
                x2: center[0] + ux * reach, y2: center[1] + uy * reach,
                stroke: rulerColour, 'stroke-width': '1.5', 'stroke-linecap': 'round'}));
              // Ticks divide the labelled step; when even one decade down is too
              // tight on screen, only the labelled ticks are drawn.
              let tickStep = labelStep / (rulerSubdivisions[labelStep] ?? 5);
              if (tickStep / scale < rulerMinTickGap) tickStep = labelStep;
              const spacing = tickStep / scale;
              const count = Math.floor(reach / spacing);
              const perLabel = Math.round(labelStep / tickStep);
              let path = ticks.getAttribute('d');
              for (let index = -count; index <= count; index++) {
                if (index === 0) continue;
                const distance = index * spacing;
                const x = center[0] + ux * distance;
                const y = center[1] + uy * distance;
                const major = index % perLabel === 0;
                const half = major ? 7 : 3.5;
                path += `M${(x - nx * half).toFixed(1)} ${(y - ny * half).toFixed(1)}` +
                  `L${(x + nx * half).toFixed(1)} ${(y + ny * half).toFixed(1)}`;
                if (major) {
                  labels.push({x: x + nx * (half + 6), y: y + ny * (half + 6),
                    text: rulerNumber(Math.round(Math.abs(index) * tickStep * 100) / 100)});
                }
              }
              ticks.setAttribute('d', path);
            };
            drawAxis(rulerAngle, horizontalLabel, horizontalScale);
            drawAxis(rulerAngle + Math.PI / 2, verticalLabel, verticalScale);
            rulerSvg.append(ticks);
            for (const label of labels) {
              if (label.x < 14 || label.x > rect.width - 14 ||
                  label.y < 14 || label.y > rect.height - 64) continue;
              const node = svgNode('text', {x: label.x.toFixed(1), y: label.y.toFixed(1),
                fill: rulerTextColour, 'font-size': '10px', 'font-family': 'system-ui',
                'text-anchor': 'middle', 'dominant-baseline': 'middle',
                'paint-order': 'stroke', stroke: 'rgba(0,0,0,.85)', 'stroke-width': '2.5',
                'stroke-linejoin': 'round'});
              node.textContent = label.text;
              rulerSvg.append(node);
            }
            rulerSvg.append(svgNode('circle', {cx: center[0], cy: center[1], r: 2.5,
              fill: rulerColour}));
            // Bottom centre is the one spot the metadata overlays never sit in;
            // the pill keeps the text readable over the image and above the
            // window-level row.
            const stepText = horizontalLabel === verticalLabel ? `${horizontalLabel} мм` :
              `${horizontalLabel}×${verticalLabel} мм`;
            const caption = svgNode('text', {x: (rect.width / 2).toFixed(1),
              y: (rect.height - 52).toFixed(1), fill: rulerTextColour, 'font-size': '12px',
              'font-family': 'system-ui', 'text-anchor': 'middle'});
            caption.textContent = `подпись каждые ${stepText} · 0 в центре · ` +
              `${Math.round(rulerAngle * 180 / Math.PI)}° · j/k/h/l двигать · ` +
              'Shift+H/L поворот · Z+J/K зум';
            caption.dataset.cy = 'kddv-ruler-caption';
            rulerSvg.append(caption);
            const captionBox = caption.getBBox();
            rulerSvg.insertBefore(svgNode('rect', {x: captionBox.x - 6, y: captionBox.y - 3,
              width: captionBox.width + 12, height: captionBox.height + 6, rx: 4,
              fill: 'rgba(0,0,0,.65)'}), caption);
          };
          const setMeasureMode = enabled => {
            if (enabled === measureMode) return;
            if (enabled && !flatViewport()) return;
            measureMode = enabled;
            stopHold();
            if (enabled) {
              setZoomHeld(false);
              // One pane, one guide: the ruler and the MPR crosshair sit on top
              // of each other and both want H/J/K/L, so a mode turns the other
              // off (`setCrosshairs` is initialised further down; this only runs
              // on a keypress, long after the mode has entered).
              setCrosshairs(false);
              rulerOffset = {x: 0, y: 0};
              rulerAngle = 0;
              document.documentElement.dataset.kddvMeasure = '';
              if (rulerFrame === null) rulerFrame = requestAnimationFrame(renderRuler);
            } else {
              delete document.documentElement.dataset.kddvMeasure;
              if (rulerFrame !== null) cancelAnimationFrame(rulerFrame);
              rulerFrame = null;
              rulerSignature = '';
              rulerSvg.style.display = 'none';
              rulerSvg.textContent = '';
            }
          };
          const moveRuler = ([x, y]) => {
            const step = speeds().rulerMove;
            rulerOffset = {x: rulerOffset.x + x * step, y: rulerOffset.y + y * step};
          };
          // Screen y grows downwards, so a growing angle turns clockwise.
          const turnRuler = direction => {
            rulerAngle += direction * speeds().rulerTurn * Math.PI / 180;
          };
          const measureAction = event => {
            if (event.ctrlKey || event.altKey || event.metaKey) return null;
            const direction = scrollKeys[event.key?.toLowerCase()];
            // Held Z zooms here as well; every other key keeps its meaning.
            if (zoomHeld && direction) return () => zoomOnce(direction);
            // The stock +/- zoom keeps the pane centre, which would carry the
            // ruler away from what it measures, so measure mode owns them too.
            const zoomKey = zoomKeys[event.key];
            if (zoomKey) return () => zoomOnce(zoomKey);
            if (event.shiftKey) {
              if (event.code === 'KeyH') return () => turnRuler(-1);
              if (event.code === 'KeyL') return () => turnRuler(1);
              return direction ? () => scrollOnce(direction) : null;
            }
            const move = rulerMoveKeys[event.code];
            if (move) return () => moveRuler(move);
            return direction ? () => scrollOnce(direction) : null;
          };
          const onHoldKeyDown = event => {
            if (event.key === 'Shift') {
              shiftDown = true;
              return;
            }
            if (event.isComposing || editableTarget(event) || document.querySelector('[role="dialog"]')) return;
            // While T is held the slab gesture owns J/K: they change the
            // thickness instead of scrolling. K thickens, J thins.
            if (slabGesture) {
              const direction = slabThicknessKeys[event.key?.toLowerCase()];
              if (direction) {
                event.preventDefault();
                event.stopImmediatePropagation();
                adjustSlabThickness(direction);
                return;
              }
            }
            // Held Z turns J/K into zoom, in measure mode too. B (the scroll
            // tool) drops both. The events stay out of the hotkey manager.
            if (event.code === 'KeyZ' || ['z', 'я'].includes(event.key?.toLowerCase())) {
              if (event.ctrlKey || event.altKey || event.metaKey) return;
              event.preventDefault();
              event.stopImmediatePropagation();
              if (event.repeat) return;
              // A running scroll repeat would keep scrolling under the new
              // modifier; the next J/K press starts the zoom instead.
              stopHold();
              setZoomHeld(true);
              return;
            }
            if (event.code === 'KeyB' || ['b', 'и'].includes(event.key?.toLowerCase())) {
              if (event.ctrlKey || event.altKey || event.metaKey) return;
              setZoomHeld(false);
              setMeasureMode(false);
              return;
            }
            // D enters and leaves measure mode; Shift+D is left alone for the
            // single-shot Length tool from the hotkey manager. The Cyrillic
            // layout puts the same letter on KeyD, so the physical code decides.
            if (event.code === 'KeyD' && !event.shiftKey &&
                !event.ctrlKey && !event.altKey && !event.metaKey) {
              event.preventDefault();
              event.stopImmediatePropagation();
              if (event.repeat) return;
              setMeasureMode(!measureMode);
              return;
            }
            if (measureMode) {
              const run = measureAction(event);
              if (!run) return;
              event.preventDefault();
              event.stopImmediatePropagation();
              if (event.repeat) return;
              startHold(run);
              return;
            }
            // Crosshairs claim the same keys while they are on, so H/L stop
            // walking the panes in that mode — the crosshair is the thing being
            // placed. A click on a pane still makes it active, and F3 gives the
            // keys back.
            if (crosshairKeysActive()) {
              const run = crosshairAction(event);
              if (!run) return;
              event.preventDefault();
              event.stopImmediatePropagation();
              if (event.repeat) return;
              startHold(run);
              return;
            }
            // Plain h/l activate the next/previous pane, one step per press:
            // holding the key must not flip through the grid.
            const focus = !event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey &&
              focusKeys[event.code];
            if (focus) {
              event.preventDefault();
              event.stopImmediatePropagation();
              if (!event.repeat) switchViewport(focus);
              return;
            }
            const run = heldAction(event);
            if (!run) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            // `event.repeat` would add the OS key repeat on top of our timer.
            if (event.repeat) return;
            startHold(run);
          };
          const onHoldKeyUp = event => {
            if (event.key === 'Shift') {
              shiftDown = false;
              return;
            }
            if (event.code === 'KeyZ') {
              stopHold();
              setZoomHeld(false);
              return;
            }
            if (!panKeys[event.code] && !scrollKeys[event.key?.toLowerCase()]) return;
            stopHold();
          };
          const onHoldVisibility = () => {if (document.hidden) resetHold();};
          for (const [name, listener] of [['keydown', onHoldKeyDown], ['keyup', onHoldKeyUp]]) {
            document.addEventListener(name, listener, true);
          }
          window.addEventListener('blur', resetHold);
          document.addEventListener('visibilitychange', onHoldVisibility);
          this._unsubscriptions.push(() => {
            resetHold();
            setZoomHeld(false);
            setMeasureMode(false);
            rulerSvg.remove();
            kddvStyle.remove();
            for (const [name, listener] of [['keydown', onHoldKeyDown], ['keyup', onHoldKeyUp]]) {
              document.removeEventListener(name, listener, true);
            }
            window.removeEventListener('blur', resetHold);
            document.removeEventListener('visibilitychange', onHoldVisibility);
          });
          // Window/level presets answer to their own keys. The stock 1/2/3/4
          // bindings are filtered out of the hotkey manager, so a preset that is
          // renamed or re-keyed in F12 works without a reload.
          const applyWindowLevel = preset => {
            const viewportId = viewportGridService.getState().activeViewportId;
            if (!flatViewport()) return;
            commandsManager.runCommand('setViewportWindowLevel',
              {viewportId, windowWidth: preset.window, windowCenter: preset.center});
          };
          const onWindowLevelKeyDown = event => {
            if (event.isComposing || editableTarget(event) ||
                document.querySelector('[role="dialog"]')) return;
            const spec = keySpec(event);
            const preset = spec && kddvSettings.windowLevels.find(entry => entry.key && entry.key === spec);
            if (!preset) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            if (event.repeat) return;
            applyWindowLevel(preset);
          };
          document.addEventListener('keydown', onWindowLevelKeyDown, true);
          // The pointer disappears after a pause like it does in the terminal:
          // any mouse activity brings it back, and a dialog keeps it visible.
          let cursorTimer = null;
          const hideCursor = () => {
            cursorTimer = null;
            if (document.hidden || !document.hasFocus()) return;
            if (document.querySelector('[role="dialog"]')) return;
            document.documentElement.dataset.kddvCursor = 'idle';
          };
          const wakeCursor = () => {
            clearTimeout(cursorTimer);
            delete document.documentElement.dataset.kddvCursor;
            const delay = speeds().cursorHide;
            cursorTimer = delay > 0 ? setTimeout(hideCursor, delay) : null;
          };
          const cursorListeners = [['mousemove', wakeCursor], ['mousedown', wakeCursor],
            ['wheel', wakeCursor], ['visibilitychange', wakeCursor]];
          for (const [name, listener] of cursorListeners) {
            document.addEventListener(name, listener, {capture: true, passive: true});
          }
          window.addEventListener('focus', wakeCursor);
          this._unsubscriptions.push(() => {
            clearTimeout(cursorTimer);
            delete document.documentElement.dataset.kddvCursor;
            document.removeEventListener('keydown', onWindowLevelKeyDown, true);
            for (const [name, listener] of cursorListeners) {
              document.removeEventListener(name, listener, {capture: true});
            }
            window.removeEventListener('focus', wakeCursor);
          });
          wakeCursor();
          // StackViewport.scroll queues an uncached slice change for 40ms (wheel
          // and drag scrolling still take that path). A layout change inside that
          // window rebuilds the pane, and the queued callback throws "stack
          // viewport has been destroyed", which OHIF shows as the "Something went
          // wrong" banner. Every pane rebuild goes through setLayout, so drop the
          // queued change there — the layout change supersedes it anyway.
          const clearQueuedScrolls = () => {
            for (const viewportId of viewportGridService.getState().viewports.keys()) {
              const viewport = cornerstoneViewportService.getCornerstoneViewport(viewportId);
              if (!viewport?.debouncedTimeout) continue;
              clearTimeout(viewport.debouncedTimeout);
              viewport.debouncedTimeout = null;
            }
          };
          const setLayout = viewportGridService.setLayout;
          viewportGridService.setLayout = function (options) {
            clearQueuedScrolls();
            return setLayout.call(this, options);
          };
          this._unsubscriptions.push(() => {
            viewportGridService.setLayout = setLayout;
          });
          // Momentary slab control on the physical T key (both layouts).
          // Capture before Cornerstone so the existing primary tool stays intact.
          let slabPointer = null;
          let slabGesture = null;
          let slabMouseDown = false;
          const thinSlab = 0.05; // Cornerstone MINIMUM_SLAB_THICKNESS in this pinned build.
          const slabMillimetresPerPixel = 0.1;
          // One J/K press moves the thickness as far as 5 px of mouse travel:
          // fine enough for thin-slab work, coarse enough to cross a volume.
          const slabMillimetresPerKey = 0.5;
          // Slab/blend belong to each projection. OHIF's shared LUT snapshot
          // keeps thickness but omits blend, so carry both with pane position.
          const getPositionPresentation = cornerstoneViewportService._getPositionPresentation;
          const setPositionPresentation = cornerstoneViewportService._setPositionPresentation;
          cornerstoneViewportService._getPositionPresentation = function (viewportId) {
            const presentation = getPositionPresentation.call(this, viewportId);
            const viewport = this.getCornerstoneViewport(viewportId);
            if (presentation && viewport?.type === 'orthographic' &&
                isMprViewport(viewportGridService.getState().viewports.get(viewportId))) {
              return {...presentation, localMprSlab: {
                thickness: viewport.getSlabThickness(), blend: viewport.getBlendMode(),
              }};
            }
            return presentation;
          };
          cornerstoneViewportService._setPositionPresentation = function (viewport, presentation) {
            const result = setPositionPresentation.call(this, viewport, presentation);
            const slab = presentation?.localMprSlab;
            if (slab && viewport.type === 'orthographic' &&
                isMprViewport(viewportGridService.getState().viewports.get(viewport.id))) {
              const blendChanged = viewport.getBlendMode() !== slab.blend;
              const thicknessChanged = viewport.getSlabThickness() !== slab.thickness;
              if (blendChanged) viewport.setBlendMode(slab.blend);
              if (thicknessChanged) {
                if (slab.thickness <= thinSlab) viewport.resetSlabThickness();
                else viewport.setSlabThickness(slab.thickness);
              }
              if (blendChanged || thicknessChanged) viewport.render();
            }
            return result;
          };
          this._unsubscriptions.push(() => {
            cornerstoneViewportService._getPositionPresentation = getPositionPresentation;
            cornerstoneViewportService._setPositionPresentation = setPositionPresentation;
          });
          const slabKey = event => event.code === 'KeyT' || ['t', 'е'].includes(event.key?.toLowerCase());
          // While T is held the keys adjust the same thickness the pointer does:
          // K thicker, J thinner (the request, not the scroll direction).
          const slabThicknessKeys = {j: -1, 'о': -1, k: 1, 'л': 1};
          const slabViewportAt = point => {
            if (!point || commonLayout) return;
            for (const [id, entry] of viewportGridService.getState().viewports) {
              if (!isMprViewport(entry)) continue;
              const viewport = cornerstoneViewportService.getCornerstoneViewport(id);
              const rect = viewport?.element.getBoundingClientRect();
              if (viewport?.type === 'orthographic' && viewport.getImageData() &&
                  point.x >= rect.left && point.x < rect.right &&
                  point.y >= rect.top && point.y < rect.bottom) return viewport;
            }
          };
          // Keyboard only: slabPointer is filled by pointer events, so pressing T
          // and J without ever moving the mouse had no target and fell through to
          // scrolling. The active pane is the target in that case.
          const activeMprViewport = () => {
            if (commonLayout) return;
            const state = viewportGridService.getState();
            const id = state.activeViewportId;
            if (!isMprViewport(state.viewports.get(id))) return;
            const viewport = cornerstoneViewportService.getCornerstoneViewport(id);
            if (viewport?.type !== 'orthographic' || !viewport.getImageData()) return;
            return viewport;
          };
          const applySlabThickness = (viewport, thickness) => {
            // BlendModes: COMPOSITE = 0, MAXIMUM_INTENSITY_BLEND = 1.
            viewport.setBlendMode(thickness <= thinSlab ? 0 : 1);
            if (thickness <= thinSlab) viewport.resetSlabThickness();
            else viewport.setSlabThickness(thickness);
            viewport.render();
          };
          // Shared by the pointer gesture and the held J/K keys, so both stop
          // at the same limits and return to the thin slice the same way.
          const adjustSlabThickness = direction => {
            const {viewport, max} = slabGesture;
            applySlabThickness(viewport, Math.max(thinSlab, Math.min(max,
              viewport.getSlabThickness() + direction * slabMillimetresPerKey)));
          };
          const finishSlabGesture = () => {
            const viewport = slabGesture?.viewport;
            slabGesture = null;
            if (viewport && cornerstoneViewportService.getCornerstoneViewport(viewport.id) === viewport) {
              cornerstoneViewportService.storePresentation({viewportId: viewport.id});
            }
          };
          const onSlabKeyDown = event => {
            if (!slabKey(event) || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey ||
                event.isComposing || editableTarget(event) ||
                document.querySelector('[role="dialog"]')) return;
            const viewport = slabViewportAt(slabPointer) || activeMprViewport();
            if (!slabGesture && (!viewport || slabPointer?.buttons)) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            if (slabGesture || event.repeat) return;
            const {dimensions, spacing} = viewport.getImageData();
            slabGesture = {viewport, y: slabPointer?.y ?? 0,
              max: Math.hypot(...dimensions.map((size, i) => size * spacing[i]))};
            viewportGridService.setActiveViewportId(viewport.id);
          };
          const onSlabKeyUp = event => {
            if (!slabKey(event) || !slabGesture) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            finishSlabGesture();
          };
          const onSlabMove = event => {
            slabPointer = {x: event.clientX, y: event.clientY, buttons: event.buttons};
            if (!slabGesture) return;
            const {viewport, max, y} = slabGesture;
            const state = viewportGridService.getState();
            if (commonLayout || !isMprViewport(state.viewports.get(viewport.id)) ||
                cornerstoneViewportService.getCornerstoneViewport(viewport.id) !== viewport ||
                document.querySelector('[role="dialog"]')) {
              finishSlabGesture();
              return;
            }
            event.preventDefault();
            event.stopImmediatePropagation();
            slabGesture.y = event.clientY;
            applySlabThickness(viewport, Math.max(thinSlab, Math.min(max,
              viewport.getSlabThickness() + (y - event.clientY) * slabMillimetresPerPixel)));
          };
          const onSlabMouseDown = event => {
            slabPointer = {x: event.clientX, y: event.clientY, buttons: event.buttons};
            if (!slabGesture || event.button !== 0) return;
            slabMouseDown = true;
            event.preventDefault();
            event.stopImmediatePropagation();
          };
          const onSlabMouseUp = event => {
            slabPointer = {x: event.clientX, y: event.clientY, buttons: event.buttons};
            if (!slabMouseDown || event.button !== 0) return;
            slabMouseDown = false;
            event.preventDefault();
            event.stopImmediatePropagation();
          };
          const cancelSlabGesture = () => {
            finishSlabGesture();
            slabMouseDown = false;
            slabPointer = null;
          };
          const onSlabVisibility = () => {if (document.hidden) cancelSlabGesture();};
          const slabListeners = [['keydown', onSlabKeyDown], ['keyup', onSlabKeyUp],
            ['mousemove', onSlabMove], ['mousedown', onSlabMouseDown], ['mouseup', onSlabMouseUp]];
          for (const [name, listener] of slabListeners) document.addEventListener(name, listener, true);
          window.addEventListener('blur', cancelSlabGesture);
          document.addEventListener('visibilitychange', onSlabVisibility);
          this._unsubscriptions.push(() => {
            cancelSlabGesture();
            for (const [name, listener] of slabListeners) document.removeEventListener(name, listener, true);
            window.removeEventListener('blur', cancelSlabGesture);
            document.removeEventListener('visibilitychange', onSlabVisibility);
          });
          // The pinned SidePanel has no action slot. Place a real button beside
          // its panel selectors, and reattach when React switches open/closed UI.
          const {measurementService} = servicesManager.services;
          const clearMeasurementsButton = document.createElement('button');
          clearMeasurementsButton.type = 'button';
          clearMeasurementsButton.dataset.cy = 'local-clear-measurements-btn';
          clearMeasurementsButton.setAttribute('aria-label', 'Удалить все измерения');
          clearMeasurementsButton.title = 'Удалить все измерения (можно отменить через Undo)';
          clearMeasurementsButton.className = 'text-primary hover:bg-primary/20 rounded flex items-center justify-center';
          clearMeasurementsButton.style.cssText = 'width:24px;height:28px;flex-shrink:0';
          // pi-lens-ignore: no-inner-html-js — статичная SVG-иконка, внешних данных в разметке нет
          clearMeasurementsButton.innerHTML = '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" ' +
            'stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
            '<path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7M14 10v7"/></svg>';
          clearMeasurementsButton.onclick = () => commandsManager.runCommand('localClearAllMeasurements');
          const refreshClearMeasurements = () => {
            const disabled = measurementService.getMeasurements().length === 0;
            clearMeasurementsButton.disabled = disabled;
            clearMeasurementsButton.style.opacity = disabled ? '0.35' : '1';
            clearMeasurementsButton.style.cursor = disabled ? 'default' : 'pointer';
          };
          const placeClearMeasurements = () => {
            const selector = document.querySelector('[data-cy="trackedMeasurements-btn"]');
            // The collapsed rail renders the tab as a button, the expanded
            // panel as a div: fall back to the tab's own parent.
            const holder = selector?.closest('button')?.parentElement || selector?.parentElement;
            if (!holder) return;
            if (clearMeasurementsButton.parentElement !== holder) holder.append(clearMeasurementsButton);
            if (settingsButton.parentElement !== holder) holder.append(settingsButton);
          };
          // Settings live next to the measurements trash: the header menu is
          // gone, but About/Preferences/Appearance must stay reachable.
          const settingsButton = document.createElement('button');
          settingsButton.type = 'button';
          settingsButton.dataset.cy = 'local-settings-btn';
          settingsButton.setAttribute('aria-label', 'Настройки');
          settingsButton.title = 'Настройки: хоткеи, тема, о программе';
          settingsButton.className = 'text-primary hover:bg-primary/20 rounded flex items-center justify-center';
          settingsButton.style.cssText = 'width:24px;height:28px;flex-shrink:0';
          // pi-lens-ignore: no-inner-html-js — статичная SVG-иконка, внешних данных в разметке нет
          settingsButton.innerHTML = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" ' +
            'stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
            '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1 1.55V21a2 2 0 1 1-4 0v-.09a1.7 1.7 0 0 0-1.11-1.55 1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.7 1.7 0 0 0 4.6 15a1.7 1.7 0 0 0-1.55-1H3a2 2 0 1 1 0-4h.09a1.7 1.7 0 0 0 1.55-1.11 1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.7 1.7 0 0 0 9 4.6a1.7 1.7 0 0 0 1-1.55V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1 1.55 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.7 1.7 0 0 0-.34 1.87V9a1.7 1.7 0 0 0 1.55 1H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.55 1z"/></svg>';
          const settingsMenu = document.createElement('div');
          settingsMenu.dataset.cy = 'local-settings-menu';
          settingsMenu.style.cssText = 'position:fixed;display:none;z-index:1000;min-width:190px;padding:4px;' +
            'background:hsl(var(--popover));color:hsl(var(--popover-foreground));' +
            'border:1px solid hsl(var(--border));border-radius:6px;box-shadow:0 8px 24px rgba(0,0,0,.4)';
          const hideSettingsMenu = () => {
            settingsMenu.style.display = 'none';
            settingsMenu.remove();
            document.removeEventListener('mousedown', onSettingsOutside, true);
            document.removeEventListener('keydown', onSettingsEscape, true);
          };
          const onSettingsOutside = event => {
            if (!settingsMenu.contains(event.target) && event.target !== settingsButton) hideSettingsMenu();
          };
          const onSettingsEscape = event => {
            if (event.key === 'Escape') hideSettingsMenu();
          };
          for (const entry of [
            {label: 'Настройки (F12)', open: openSettingsWindow},
            {label: 'Хоткеи (F1)', open: openHotkeyWindow},
            {label: 'Тема', id: 'ohif.appearanceModal', title: 'Appearance', className: 'max-w-md'},
            {label: 'О программе', id: 'ohif.aboutModal', title: 'About', className: 'max-w-md'},
          ]) {
            const item = document.createElement('button');
            item.type = 'button';
            item.textContent = entry.label;
            item.style.cssText = 'display:block;width:100%;padding:7px 10px;text-align:left;border:0;' +
              'border-radius:4px;background:transparent;color:inherit;font:13px system-ui;cursor:pointer';
            item.onmouseenter = () => { item.style.background = 'rgba(127,127,127,.2)'; };
            item.onmouseleave = () => { item.style.background = 'transparent'; };
            item.onclick = () => {
              hideSettingsMenu();
              if (entry.open) entry.open();
              else openSettings(entry.id, entry.title, entry.className);
            };
            settingsMenu.append(item);
          }
          settingsButton.onclick = event => {
            event.stopPropagation();
            if (settingsMenu.parentElement) {
              hideSettingsMenu();
              return;
            }
            const rect = settingsButton.getBoundingClientRect();
            document.body.append(settingsMenu);
            settingsMenu.style.display = 'block';
            settingsMenu.style.right = `${document.documentElement.clientWidth - rect.left + 6}px`;
            settingsMenu.style.top = `${Math.max(8, rect.top - 4)}px`;
            document.addEventListener('mousedown', onSettingsOutside, true);
            document.addEventListener('keydown', onSettingsEscape, true);
          };
          const clearObserver = new MutationObserver(placeClearMeasurements);
          clearObserver.observe(document.body, {childList: true, subtree: true});
          placeClearMeasurements();
          // React replaces the whole tab bar when the panel opens, and the
          // childList callback can run before the new bar is in the document.
          // A light periodic retry keeps the buttons attached in both states.
          const placementTimer = setInterval(placeClearMeasurements, 500);
          refreshClearMeasurements();
          const clearSubscriptions = ['MEASUREMENT_ADDED', 'MEASUREMENT_REMOVED', 'MEASUREMENTS_CLEARED',
            'RAW_MEASUREMENT_ADDED', 'MEASUREMENT_UPDATED'].map(name =>
            measurementService.subscribe(measurementService.EVENTS[name], refreshClearMeasurements));
          this._unsubscriptions.push(() => {
            clearObserver.disconnect();
            clearInterval(placementTimer);
            hideSettingsMenu();
            document.querySelector('[data-cy="kddv-hotkeys"]')?.remove();
            clearMeasurementsButton.remove();
            settingsButton.remove();
            for (const {unsubscribe} of clearSubscriptions) unsubscribe();
          });
          // Native Crosshairs requires multiple mounted viewports. Keep its
          // world-space center while OHIF replaces panes, and draw reference
          // lines from the saved plane normals when only one pane is mounted.
          let crosshairTransition = null;
          let crosshairFrame = null;
          let crosshairDrag = null;
          const crosshairPlanes = new Map();
          const crosshairRestores = [];
          const crosshairEnabled = () => ['Active', 'Enabled', 'Passive'].includes(
            toolGroupService.getToolGroup('mpr')?.getToolOptions('Crosshairs')?.mode);
          const singleMpr = () => {
            const state = viewportGridService.getState();
            return !commonLayout && isMprOneUp(state) && mprOneUpViewports ?
              cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId) : null;
          };
          const dot = (a, b) => a.reduce((sum, value, i) => sum + value * b[i], 0);
          const cross = (a, b) => [a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
          const projectCenter = (center, viewport) => {
            const {focalPoint, viewPlaneNormal} = viewport.getCamera();
            const distance = dot(focalPoint.map((value, i) => value - center[i]), viewPlaneNormal);
            return center.map((value, i) => value + distance * viewPlaneNormal[i]);
          };
          let configuredCrosshair = null;
          const configureCrosshair = () => {
            const tool = toolGroupService.getToolGroup('mpr')?.getToolInstance('Crosshairs');
            if (!tool || configuredCrosshair === tool) return tool;
            configuredCrosshair = tool;
            const replace = (name, fn) => {
              const originalFn = tool[name];
              tool[name] = fn(originalFn);
              crosshairRestores.push(() => {tool[name] = originalFn;});
            };
            replace('_recomputeToolCenterFromAbsoluteCameras', originalFn => function (options) {
              if (crosshairTransition) return [...crosshairTransition.center];
              const viewport = singleMpr();
              if (viewport) {
                this.toolCenter = projectCenter(this.toolCenter, viewport);
                return this.toolCenter;
              }
              return originalFn.call(this, options);
            });
            replace('renderAnnotation', originalFn => function (enabledElement, helper) {
              const viewport = singleMpr();
              if (!viewport || viewport !== enabledElement.viewport) {
                return originalFn.call(this, enabledElement, helper);
              }
              if (crosshairTransition) return false;
              this.toolCenter = projectCenter(this.toolCenter, viewport);
              const center = viewport.worldToCanvas(this.toolCenter);
              const normal = viewport.getCamera().viewPlaneNormal;
              const length = Math.hypot(viewport.element.clientWidth, viewport.element.clientHeight);
              const gap = this.configuration.referenceLinesCenterGapRadius || 0;
              let rendered = false;
              for (const [id, planeNormal] of crosshairPlanes) {
                const direction = cross(normal, planeNormal);
                if (Math.hypot(...direction) < 1e-3) continue;
                const point = viewport.worldToCanvas(this.toolCenter.map((v, i) => v + direction[i]));
                const delta = point.map((v, i) => v - center[i]);
                const magnitude = Math.hypot(...delta);
                if (magnitude < 1e-3) continue;
                for (const sign of [-1, 1]) {
                  const key = `local-mpr-crosshair:${id}:${sign}`;
                  let line = helper.getSvgNode(key);
                  if (!line) {
                    line = document.createElementNS('http://www.w3.org/2000/svg', 'line');
                    line.setAttribute('data-local-mpr-crosshair', id);
                    helper.appendNode(line, key);
                  } else helper.setNodeTouched(key);
                  const unit = delta.map(v => v / magnitude * sign);
                  const values = {x1: center[0] + unit[0] * gap, y1: center[1] + unit[1] * gap,
                    x2: center[0] + unit[0] * length, y2: center[1] + unit[1] * length,
                    stroke: this._getReferenceLineColor(id), 'stroke-width': 1};
                  for (const [name, value] of Object.entries(values)) line.setAttribute(name, value);
                }
                rendered = true;
              }
              return rendered;
            });
            return tool;
          };
          const beginCrosshairTransition = ids => {
            const tool = configureCrosshair();
            if (!tool) return;
            for (const [id, entry] of viewportGridService.getState().viewports) {
              const viewport = cornerstoneViewportService.getCornerstoneViewport(id);
              if (isMprViewport(entry) && viewport) {
                crosshairPlanes.set(id, [...viewport.getCamera().viewPlaneNormal]);
              }
            }
            if (!crosshairEnabled()) {
              const center = tool._calculateToolCenterFromAbsoluteCameras();
              if (center) tool.toolCenter = [...center];
              return;
            }
            crosshairTransition = {center: [...tool.toolCenter], pending: new Set(ids)};
            if (crosshairFrame !== null) cancelAnimationFrame(crosshairFrame);
            crosshairFrame = requestAnimationFrame(restoreCrosshairWhenReady);
          };
          const restoreCrosshairWhenReady = () => {
            crosshairFrame = null;
            const transition = crosshairTransition;
            if (!transition) return;
            const state = viewportGridService.getState();
            const ready = state.viewports.size === transition.pending.size &&
              [...transition.pending].every(id => {
                const viewport = cornerstoneViewportService.getCornerstoneViewport(id);
                return state.viewports.has(id) && viewport?.getNumberOfSlices?.() > 0 &&
                  viewport.element.querySelector('canvas')?.width > 0;
              });
            if (!ready) {
              crosshairFrame = requestAnimationFrame(restoreCrosshairWhenReady);
              return;
            }
            // The active pane can remain mounted when neighbours are restored,
            // so it will not emit VIEWPORT_DATA_CHANGED. Wait for the actual
            // target layout, then let mounting/presentation restoration finish.
            crosshairFrame = requestAnimationFrame(() => {
              crosshairFrame = requestAnimationFrame(() => {
                crosshairFrame = null;
                if (crosshairTransition !== transition) return;
                crosshairTransition = null;
                if (crosshairEnabled()) configureCrosshair().setToolCenter([...transition.center]);
              });
            });
          };
          const resetCrosshairLayout = () => {
            crosshairTransition = null;
            crosshairDrag = null;
            crosshairPlanes.clear();
            if (crosshairFrame !== null) cancelAnimationFrame(crosshairFrame);
            crosshairFrame = null;
          };
          const moveCrosshair = event => {
            const viewport = singleMpr();
            if (!viewport || !crosshairEnabled()) return;
            const rect = viewport.element.getBoundingClientRect();
            const point = viewport.canvasToWorld([event.clientX - rect.left, event.clientY - rect.top]);
            const tool = configureCrosshair();
            tool.setToolCenter(point);
            viewport.render();
          };
          const onCrosshairDown = event => {
            if (event.button !== 0 || event.ctrlKey || event.altKey || event.metaKey || crosshairTransition) return;
            const viewport = singleMpr();
            if (!viewport || !crosshairEnabled() || !viewport.element.contains(event.target)) return;
            const tool = configureCrosshair();
            const rect = viewport.element.getBoundingClientRect();
            const center = viewport.worldToCanvas(tool.toolCenter);
            const delta = [event.clientX - rect.left - center[0], event.clientY - rect.top - center[1]];
            const nearCenter = Math.hypot(...delta) <= 12;
            const normal = viewport.getCamera().viewPlaneNormal;
            const nearLine = [...crosshairPlanes.values()].some(planeNormal => {
              const direction = cross(normal, planeNormal);
              if (Math.hypot(...direction) < 1e-3) return false;
              const point = viewport.worldToCanvas(tool.toolCenter.map((v, i) => v + direction[i]));
              const vector = point.map((v, i) => v - center[i]);
              return Math.abs(delta[0] * vector[1] - delta[1] * vector[0]) / Math.hypot(...vector) <= 6;
            });
            if (!event.shiftKey && !nearCenter && !nearLine) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            crosshairDrag = viewport.id;
            moveCrosshair(event);
          };
          const onCrosshairMove = event => {
            if (!crosshairDrag) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            moveCrosshair(event);
          };
          const onCrosshairUp = event => {
            if (!crosshairDrag) return;
            crosshairDrag = null;
            event.preventDefault();
            event.stopImmediatePropagation();
          };
          const cancelCrosshairDrag = () => {crosshairDrag = null;};
          // Crosshairs behave like the ruler: while the tool is on, plain
          // H/J/K/L move its centre by one screen step and Shift+J/K still pages
          // slices. The step is in pixels, not millimetres: the same world delta
          // would mean different distances on a different series.
          const crosshairViewport = () => {
            const oneUp = singleMpr();
            if (oneUp) return oneUp;
            const state = viewportGridService.getState();
            const viewport = cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId);
            return isMprViewport(state.viewports.get(state.activeViewportId)) ? viewport : null;
          };
          const crosshairKeysActive = () => Boolean(crosshairEnabled() && crosshairViewport());
          const moveCrosshairBy = ([x, y]) => {
            const viewport = crosshairViewport();
            if (!viewport || !crosshairEnabled()) return;
            const tool = configureCrosshair();
            if (!tool) return;
            const step = speeds().crosshairStep;
            let point;
            try {
              const centre = viewport.worldToCanvas(tool.toolCenter);
              point = viewport.canvasToWorld([centre[0] + x * step, centre[1] + y * step]);
            } catch {
              return; // the pane is being rebuilt under us
            }
            tool.setToolCenter(point);
            viewport.render();
          };
          const setCrosshairs = enabled => {
            if (enabled === crosshairEnabled()) return;
            configureCrosshair();
            commandsManager.runCommand('toggleActiveDisabledToolbar',
              {itemId: 'Crosshairs', toolGroupIds: ['mpr']});
            singleMpr()?.render();
            if (enabled) setMeasureMode(false);
          };
          const crosshairAction = event => {
            if (event.ctrlKey || event.altKey || event.metaKey) return null;
            const direction = scrollKeys[event.key?.toLowerCase()];
            if (zoomHeld && direction) return () => zoomOnce(direction);
            // Arrows keep paging slices; Shift+J/K pages like in measure mode.
            if (event.shiftKey) return direction ? () => scrollOnce(direction) : null;
            const move = rulerMoveKeys[event.code];
            if (move) return () => moveCrosshairBy(move);
            return direction ? () => scrollOnce(direction) : null;
          };
          document.addEventListener('mousedown', onCrosshairDown, true);
          document.addEventListener('mousemove', onCrosshairMove, true);
          document.addEventListener('mouseup', onCrosshairUp, true);
          window.addEventListener('blur', cancelCrosshairDrag);
          this._unsubscriptions.push(() => {
            resetCrosshairLayout();
            for (const restore of crosshairRestores) restore();
            document.removeEventListener('mousedown', onCrosshairDown, true);
            document.removeEventListener('mousemove', onCrosshairMove, true);
            document.removeEventListener('mouseup', onCrosshairUp, true);
            window.removeEventListener('blur', cancelCrosshairDrag);
          });
          const preserveMprTool = () => {
            const {activeViewportId, viewports} = viewportGridService.getState();
            const sourceId = viewports.get(activeViewportId)?.viewportOptions.toolGroupId ||
              toolGroupService.getToolGroupForViewport(activeViewportId)?.id;
            const source = sourceId && toolGroupService.getToolGroup(sourceId);
            const target = toolGroupService.getToolGroup('mpr');
            const toolName = source?.getActivePrimaryMouseButtonTool();
            if (sourceId !== 'mpr' && toolName && target?.hasTool(toolName)) {
              commandsManager.runCommand('setToolActive', {toolName, toolGroupId: 'mpr'});
            }
          };
          // На Windows F2 иногда заканчивается зависанием окна без единой
          // строки в консоли. Три отметки отвечают, где именно оно встало:
          // «mpr open» — нажатие дошло до смены протокола, «first frame» — сцена
          // отрисована, «frames N in 20000 ms» — счётчик кадров за окно
          // наблюдения. Нет третьей строки — заблокирован цикл событий страницы;
          // есть, но N равно нулю — цикл жив, а кадры не доходят до экрана
          // (завис GPU-процесс или композитор).
          const mprFrameWindowMs = 20000;
          const reportMprStart = displaySetInstanceUIDs => {
            const imageIds = displaySetService.getDisplaySetByUID(displaySetInstanceUIDs[0])?.imageIds ?? [];
            const getMetadata = (type, imageId) => cornerstone.metaData.get(type, imageId);
            const capabilities = cornerstone.getRenderingCapabilities?.();
            const bytes = localMprVolumeTextureBytes(imageIds, getMetadata, capabilities);
            const plane = imageIds.length ? getMetadata('imagePlaneModule', imageIds[0]) : null;
            const splitLimit = window.__ohifLocalVolumeTextureSplit?.limitBytes ?? 0;
            kddvLog(`mpr open imageIds=${imageIds.length} rows=${plane?.rows} columns=${plane?.columns}` +
              // Геометрия важнее всего: NaN в PixelSpacing или ImagePositionPatient
              // даёт NaN в spacing объёма, а он в шейдере — невалидный GLSL.
              ` pixelSpacing=${JSON.stringify(plane?.pixelSpacing)}` +
              ` position=${JSON.stringify(plane?.imagePositionPatient)}` +
              ` textureMiB=${Math.round(bytes / 1048576)}` +
              ` factor=${localMprVolumeDecimationFactor(imageIds, getMetadata, capabilities)}` +
              ` splitLimitMiB=${Math.round(splitLimit / 1048576)}`);
            const started = performance.now();
            let frames = 0;
            const countFrame = () => {
              frames += 1;
              if (frames === 1) kddvLog(`mpr frame 1 after ${Math.round(performance.now() - started)} ms`);
              if (performance.now() - started < mprFrameWindowMs) requestAnimationFrame(countFrame);
            };
            requestAnimationFrame(countFrame);
            setTimeout(() => kddvLog(`mpr frames ${frames} in ${mprFrameWindowMs} ms`), mprFrameWindowMs);
          };
          commandsManager.registerCommand('DEFAULT', 'localOpenMprGpu', {
            commandFn: () => {
              const state = viewportGridService.getState();
              // Common layouts leave protocolId unchanged. Only a real MPR
              // layout (including double-click one-up) should make this a no-op.
              if (!commonLayout && hangingProtocolService.getState().protocolId === 'mpr' &&
                  state.isHangingProtocolLayout &&
                  isMprViewport(state.viewports.get(state.activeViewportId))) return;
              const activeSets = state.viewports.get(state.activeViewportId)?.displaySetInstanceUIDs;
              if (!activeSets?.length) return;
              const sourceUID = displaySetService.getDisplaySetByUID(activeSets[0])?.kddvCpuMprSourceUID;
              const displaySetInstanceUIDs = sourceUID ? [sourceUID] : activeSets;
              reportMprStart(displaySetInstanceUIDs);
              preserveMprTool();
              resetCrosshairLayout();
              commonLayout = false;
              mprOneUpViewports = null;
              // Apply a fresh triptych to the selected series, without restoring
              // a cached Common/one-up layout or rematching the first series.
              const {activeStudyUID} = hangingProtocolService.getState();
              const opened = hangingProtocolService.setProtocol('mpr', {
                stageIndex: 0,
                displaySetSelectorMap: {
                  [`${activeStudyUID}:activeDisplaySet:0`]: [...displaySetInstanceUIDs],
                },
              });
              return Promise.resolve(opened).catch(error => {
                kddvLog('mpr failed: ' + error.message);
                throw error;
              });
            },
          });
          // --- MPR без 3D-текстуры ------------------------------------------
          // Плоскости строятся на CPU (mpr-reslice.js) и уходят во вьюпорт
          // обычными срезами: драйвер получает только 2D-текстуры размером с
          // окно, и аллокация на всю серию, которая вешала рендерер на Windows,
          // здесь не появляется. Объём (массив вокселей) при этом в памяти уже
          // есть — его собирает cornerstone.
          //
          // Семья плоскостей — одна ось реформата: направление обхода, шаг,
          // размеры выхода и точка первого пикселя. В imageId лежат только ключ
          // семьи и номер плоскости (kddv-mpr:<ключ>:<номер>), геометрия — в
          // реестре ниже, поэтому imageId не пухнет от наклонной плоскости.
          const cpuMprScheme = 'kddv-mpr';
          const cpuMprFamilies = new Map();
          const cpuMprVolumes = new Map();
          const cpuMprSetsBySource = new Map();
          const cpuMprDisplaySets = [];
          let cpuMprModeActive = true;
          let cpuMprFamilySequence = 0;

          const vectorScale = (a, factor) => [a[0] * factor, a[1] * factor, a[2] * factor];
          const vectorAdd = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];

          // Точка первого пикселя плоскости номер index: шаг вдоль нормали.
          const cpuMprPlaneOrigin = (family, index) =>
            vectorAdd(family.first, vectorScale(family.normal, index * family.step));

          const addCpuMprFamily = family => {
            const key = String(++cpuMprFamilySequence);
            const record = {...family, key};
            cpuMprFamilies.set(key, record);
            return record;
          };

          // Три осевые семьи из геометрии объёма. Оси взяты из MPR_CAMERA_VALUES
          // cornerstone: горизонталь — viewRight, вертикаль — «вниз по экрану»
          // (−viewUp). Для sagittal/coronal первый ряд — со стороны головы,
          // для axial стек тоже идёт от головы к ногам (J — вперёд, K — назад).
          const cpuMprAxisFamilies = view => {
            const u = kddvReslice.axisDirection(view, 0);
            const v = kddvReslice.axisDirection(view, 1);
            const n = kddvReslice.axisDirection(view, 2);
            const [dimX, dimY, dimZ] = view.dimensions;
            const [spacingX, spacingY, spacingZ] = view.spacing;
            const reverseSlices = kddvReslice.sliceIndexIncreasesSuperiorly(view);
            const topSlice = reverseSlices ? vectorAdd(view.origin, vectorScale(n, (dimZ - 1) * spacingZ)) : view.origin;
            const down = reverseSlices ? vectorScale(n, -1) : n;
            return [
              addCpuMprFamily({orientation: 'axial', u, v, normal: down, first: topSlice, reverseSlices,
                step: spacingZ, count: dimZ, columns: dimX, rows: dimY,
                columnSpacing: spacingX, rowSpacing: spacingY}),
              addCpuMprFamily({orientation: 'sagittal', u: v, v: down,
                normal: u, first: topSlice, step: spacingX, count: dimX,
                columns: dimY, rows: dimZ, columnSpacing: spacingY, rowSpacing: spacingZ}),
              addCpuMprFamily({orientation: 'coronal', u, v: down,
                normal: v, first: topSlice, step: spacingY, count: dimY,
                columns: dimX, rows: dimZ, columnSpacing: spacingX, rowSpacing: spacingZ}),
            ];
          };

          const cpuMprImageId = (family, index) => `${cpuMprScheme}:${family.key}:${index}`;

          // Пиксели плоскости: осевые берутся выборкой с шагом, наклонные —
          // трилинейной интерполяцией по произвольной плоскости.
          const cpuMprPlane = (family, index) => {
            const volume = family.volume;
            if (family.orientation) {
              const voxelIndex = family.reverseSlices ? family.count - 1 - index : index;
              return kddvReslice.axisAligned(volume, family.orientation, voxelIndex);
            }
            return kddvReslice.plane(volume, {
              center: vectorAdd(family.first, vectorScale(family.normal,
                (index + (family.count - 1) / 2) * family.step)),
              axisU: family.u, axisV: family.v,
              columns: family.columns, rows: family.rows,
              columnSpacing: family.columnSpacing, rowSpacing: family.rowSpacing,
            });
          };

          // Загрузчик cornerstone: imageId → изображение-срез. Изображение
          // собирается из того же кэша вокселей, который держит объём, поэтому
          // отдельной копии нет.
          // Сводка по сборке плоскостей: без неё видно только «тормозит», а
          // нужно знать, сколько стоит реслайс, сколько — остальной путь
          // cornerstone и не строятся ли одни и те же плоскости повторно.
          const planeStats = new Map();
          const countPlaneBuild = (key, index, orientation, resliceMs, totalMs) => {
            const stats = planeStats.get(key) ??
              {planes: 0, built: new Set(), resliceMs: 0, totalMs: 0};
            stats.planes += 1;
            if (stats.built.has(index)) stats.repeatPlanes = (stats.repeatPlanes ?? 0) + 1;
            stats.built.add(index);
            stats.resliceMs += resliceMs;
            stats.totalMs += totalMs;
            planeStats.set(key, stats);
            if (stats.planes % 100 === 0) {
              kddvLog(`cpu mpr build ${orientation} ${stats.planes} planes: ` +
                `reslice ${Math.round(stats.resliceMs)} ms, ` +
                `total ${Math.round(stats.totalMs)} ms, ` +
                `repeat=${stats.repeatPlanes ?? 0}`);
            }
          };

          const loadCpuMprPlane = imageId => {
            const [, key, indexText] = imageId.split(':');
            const family = cpuMprFamilies.get(key);
            const started = performance.now();
            const promise = new Promise((resolve, reject) => {
              if (!family) {
                reject(new Error(`Unknown CPU MPR plane family in ${imageId}`));
                return;
              }
              const index = Math.max(0, Math.min(Number(indexText), family.count - 1));
              let plane = null;
              try {
                const resliceStarted = performance.now();
                plane = cpuMprPlane(family, index);
                const resliceMs = performance.now() - resliceStarted;
                // Диапазон по плоскости: вырожденный означает, что в массив
                // попали ещё не заполненные воксели (объём не дочитан).
                if (!family.loggedPlanes) family.loggedPlanes = new Set();
                if (family.loggedPlanes.size < 2 && !family.loggedPlanes.has(index)) {
                  family.loggedPlanes.add(index);
                  const planeRange = kddvReslice.range(plane.pixelData);
                  kddvLog(`cpu mpr plane ${family.orientation}:${index} ` +
                    `${plane.columns}x${plane.rows} ` +
                    `range=[${planeRange.min}, ${planeRange.max}]`);
                }
                countPlaneBuild(key, index, family.orientation ?? 'oblique', resliceMs,
                  performance.now() - started);
                resolve({
                  imageId,
                  // Реслайс уже готов целиком: progressive loader ждёт этот статус.
                  imageQualityStatus: cornerstone.Enums.ImageQualityStatus.FULL_RESOLUTION,
                  color: false,
                  columns: plane.columns,
                  rows: plane.rows,
                  // width/height/numberOfComponents и imageFrame нужны
                  // cornerstone: сразу после загрузки он заводит поверх
                  // пикселей VoxelManager и чистит imageFrame.pixelData.
                  width: plane.columns,
                  height: plane.rows,
                  numberOfComponents: 1,
                  imageFrame: {pixelData: plane.pixelData},
                  getPixelData: () => plane.pixelData,
                  minPixelValue: family.scalarRange[0],
                  maxPixelValue: family.scalarRange[1],
                  slope: 1,
                  intercept: 0,
                  windowCenter: family.voi.windowCenter,
                  windowWidth: family.voi.windowWidth,
                  voiLUTFunction: family.voi.voiLUTFunction,
                  columnPixelSpacing: plane.columnPixelSpacing,
                  rowPixelSpacing: plane.rowPixelSpacing,
                  invert: false,
                  dataType: plane.pixelData instanceof Float32Array ? 'Float32' : 'Int16',
                  sizeInBytes: plane.pixelData.byteLength,
                });
              } catch (error) {
                reject(error);
              }
            });
            return {promise};
          };
          cornerstone.imageLoader.registerImageLoader(cpuMprScheme, loadCpuMprPlane);

          // Метаданные для наших imageId. Без них stack-вьюпорт не знает
          // геометрию среза: ориентацию, положение, шаг пикселя и окно.
          const cpuMprMetadataProvider = (type, imageId) => {
            if (typeof imageId !== 'string' || !imageId.startsWith(cpuMprScheme + ':')) return;
            const [, key, indexText] = imageId.split(':');
            const family = cpuMprFamilies.get(key);
            if (!family) return;
            const index = Number(indexText);
            if (type === 'imagePlaneModule') {
              // Кроме DICOM-полей нужны производные: метаданные, отданные
              // провайдером, cornerstone не нормализует — getImagePlaneModule
              // ищет ровно эти имена и, не найдя, подставляет шаг 1 мм и
              // стандартные косинусы (usingDefaultValues: true). С шагом 1
              // сагитталь и корональ рисуются квадратным пикселем, и срез
              // выглядит сплюснутым: 512x343 вместо 206x171 мм.
              return {
                frameOfReferenceUID: family.frameOfReferenceUID,
                rows: family.rows,
                columns: family.columns,
                imageOrientationPatient: [...family.u, ...family.v],
                imagePositionPatient: cpuMprPlaneOrigin(family, index),
                pixelSpacing: [family.rowSpacing, family.columnSpacing],
                rowPixelSpacing: family.rowSpacing,
                columnPixelSpacing: family.columnSpacing,
                // rowCosines — направление строки (растёт индекс столбца), это
                // первые три числа IOP; columnCosines — вторые три.
                rowCosines: [...family.u],
                columnCosines: [...family.v],
                sliceThickness: family.step,
                spacingBetweenSlices: family.step,
              };
            }
            if (type === 'imagePixelModule') {
              return {
                bitsAllocated: 16, bitsStored: 16, highBit: 15, pixelRepresentation: 1,
                samplesPerPixel: 1, photometricInterpretation: 'MONOCHROME2',
              };
            }
            if (type === 'generalSeriesModule') {
              return {modality: family.modality,
                seriesInstanceUID: family.seriesInstanceUID,
                frameOfReferenceUID: family.frameOfReferenceUID};
            }
            if (type === 'generalImageModule') return {instanceNumber: index + 1};
            if (type === 'voiLutModule') return family.voi;
          };
          // Высокий приоритет: провайдеры DICOM видят такой imageId впервые.
          cornerstone.metaData.addProvider(cpuMprMetadataProvider, 10000);

          // Окно берём у исходной серии: иначе каждый срез открывался бы со
          // своим диапазоном и картинка мигала при прокрутке.
          const cpuMprVoi = (cornerstone, sourceImageId, scalarRange) => {
            const voi = cornerstone.metaData.get('voiLutModule', sourceImageId);
            const pick = value => Array.isArray(value) ? value[0] : value;
            const windowCenter = Number(pick(voi?.windowCenter));
            const windowWidth = Number(pick(voi?.windowWidth));
            if (Number.isFinite(windowCenter) && Number.isFinite(windowWidth) && windowWidth > 0) {
              return {windowCenter, windowWidth, voiLUTFunction: voi?.VOILUTFunction ?? 'LINEAR'};
            }
            return {windowCenter: (scalarRange[0] + scalarRange[1]) / 2,
              windowWidth: Math.max(1, scalarRange[1] - scalarRange[0]), voiLUTFunction: 'LINEAR'};
          };

          // Минимум/максимум по объёму: он известен из метаданных срезов ещё до
          // того, как воксели разложены по массиву, и служит признаком «данные
          // пришли» (у пустого объёма диапазон вырожденный).
          const volumeRange = volume => {
            try {
              const range = volume.voxelManager?.getRange?.();
              if (Array.isArray(range) && range.length === 2) return range;
            } catch {
              // Менеджер ещё не готов — считаем объём пустым.
            }
            return [0, 0];
          };
          // load() возвращается через считанные миллисекунды, а срезы ложатся в
          // массив вокселей ещё несколько секунд (на 341-срезовой серии около
          // 4,5 с). Пока пустые срезы есть, сагитталь и корональ вышли бы с
          // серым прямоугольником на незаполненной части, и этот частичный
          // массив осел бы в кеше навсегда. Заполнение идёт монотонно, поэтому
          // ждём, пока пустых не останется, и прекращаем ждать, если их число
          // перестало падать — оставшиеся пустыми и останутся (воздух по краям).
          // Готовность считаем по кешу изображений, а не по массиву вокселей.
          // getCompleteScalarDataArray() каждый раз собирает весь объём: на серии
          // 768x768x838 это почти гигабайт копирования на итерацию, и такой
          // опрос подвешивал главный поток на секунды — прокрутка в это время
          // стоит колом. Кеш изображений отвечает за микросекунды.
          const waitForVolumeVoxels = async volume => {
            const imageIds = volume.imageIds ?? [];
            const total = imageIds.length;
            const loadedCount = () => {
              let loaded = 0;
              for (const imageId of imageIds) {
                if (cornerstone.cache.isLoaded(imageId)) loaded += 1;
              }
              return loaded;
            };
            const deadline = performance.now() + 60000;
            let loaded = loadedCount();
            let waits = 0;
            while (total > 0 && loaded < total && performance.now() < deadline) {
              await new Promise(resolve => setTimeout(resolve, 150));
              const next = loadedCount();
              // Хвост, который не приходит, — это пропущенные/битые срезы:
              // ждать их до минуты бессмысленно.
              if (next === loaded) waits += 4;
              else waits += 1;
              loaded = next;
              if (waits > 200) break;
            }
            return {range: volumeRange(volume), loaded, total};
          };

          // Объём для реслайса: тот же стриминговый загрузчик, что и у MPR, но
          // без вьюпорта — значит и без 3D-текстуры. Воксели собираются в
          // массивы только когда их попросит реслайс.
          const loadCpuMprVolume = async source => {
            const cached = cpuMprVolumes.get(source.SeriesInstanceUID);
            if (cached) return cached;
            const started = performance.now();
            const volumeId = `cornerstoneStreamingImageVolume:kddv-mpr:${source.SeriesInstanceUID}`;
            // Some Cornerstone loaders reverse their input in place. Don't mutate
            // the 2D stack that may still be open in this or another pane.
            const volume = await cornerstone.volumeLoader.createAndCacheVolume(volumeId,
              {imageIds: [...source.imageIds]});
            await volume.load();
            // Срезы дочитываются и раскладываются по массиву после load().
            const {range, loaded, total} = await waitForVolumeVoxels(volume);
            const entry = {volume, volumeId};
            cpuMprVolumes.set(source.SeriesInstanceUID, entry);
            // Первое обращение к вокселям собирает их в один массив. Стоимость
            // пропорциональна объёму, поэтому меряем и платим её здесь, а не на
            // первой прокрутке с уже открытыми панелями.
            const assembleStarted = performance.now();
            if (volume.voxelManager?.numberOfComponents === 1) {
              kddvReslice.cacheMixedScalarSlices(volume, volume.imageIds.map(imageId =>
                cornerstone.cache.getImage(imageId)?.getPixelData()));
            }
            kddvReslice.geometry(volume);
            kddvLog(`cpu mpr volume ${source.imageIds.length} slices ` +
              `loaded=${loaded}/${total} range=[${range[0]}, ${range[1]}] ` +
              `voxels ${Math.round(performance.now() - assembleStarted)} ms, ` +
              `total ${Math.round(performance.now() - started)} ms`);
            return entry;
          };

          const buildCpuMprFamilies = async source => {
            const {volume} = await loadCpuMprVolume(source);
            const view = kddvReslice.geometry(volume);
            const scalarRange = volume.voxelManager?.getRange?.() ?? [0, 1];
            const voi = cpuMprVoi(cornerstone, source.imageIds[0], scalarRange);
            const frameOfReferenceUID = cornerstone.metaData.get('imagePlaneModule',
              source.imageIds[0])?.frameOfReferenceUID;
            const families = cpuMprAxisFamilies(view);
            for (const family of families) {
              family.volume = volume;
              family.scalarRange = scalarRange;
              family.voi = voi;
              family.modality = source.Modality ?? 'CT';
              family.frameOfReferenceUID = frameOfReferenceUID;
              family.seriesInstanceUID = `kddv-mpr-${source.SeriesInstanceUID}-${family.key}`;
              family.imageIds = Array.from({length: family.count},
                (_value, index) => cpuMprImageId(family, index));
              family.name = family.orientation;
              kddvLog(`cpu mpr family ${family.orientation} ` +
                `${family.columns}x${family.rows} planes=${family.count} ` +
                `step=${family.step} iop=[${[...family.u, ...family.v].join(',')}] ` +
                `first=[${cpuMprPlaneOrigin(family, 0).join(',')}]`);
            }
            return families;
          };

          // Набор собирается с нуля, без копирования полей исходного: у того есть
          // load() и instances, через которые OHIF заново выводит imageIds из
          // SOP-инстансов и обнуляет наши плоскости (instances пустые).
          const cpuMprDisplaySet = (family, source) => ({
            displaySetInstanceUID: `${cpuMprScheme}:${family.key}`,
            kddvCpuMprSourceUID: source.displaySetInstanceUID,
            kddvCpuMprOrientation: family.orientation,
            SeriesInstanceUID: family.seriesInstanceUID,
            SeriesDescription: `MPR ${family.name} (CPU)`,
            SeriesNumber: source.SeriesNumber,
            SeriesDate: source.SeriesDate,
            SeriesTime: source.SeriesTime,
            StudyInstanceUID: source.StudyInstanceUID,
            Modality: source.Modality,
            // OHIF выбирает компонент вьюпорта по обработчику SOP-класса: без
            // этого поля панель считает набор неотображаемым.
            SOPClassHandlerId: source.SOPClassHandlerId,
            SOPClassUID: source.SOPClassUID,
            sopClassUids: source.sopClassUids,
            FrameOfReferenceUID: family.frameOfReferenceUID,
            imageIds: family.imageIds,
            instances: [],
            images: [],
            numImageFrames: family.count,
            isMultiFrame: false,
            isReconstructable: false,
            isDerived: true,
            isDerivedWithSource: true,
            madeInClient: true,
            unsupported: false,
          });

          const getCpuMprDisplaySets = source => {
            const sourceUID = source.displaySetInstanceUID;
            const existing = cpuMprSetsBySource.get(sourceUID);
            if (existing) return existing;
            const started = performance.now();
            const ready = buildCpuMprFamilies(source).then(families => {
              if (!cpuMprModeActive) return;
              const byOrientation = {};
              const cacheService = servicesManager.services.cornerstoneCacheService;
              for (const family of families) {
                const set = cpuMprDisplaySet(family, source);
                const uid = set.displaySetInstanceUID;
                // Selectors and viewport lookups resolve by UID. Do not call
                // addDisplaySets: it also publishes the planes as active series.
                displaySetService.getDisplaySetCache().set(uid, set);
                // OHIF would otherwise regenerate imageIds from the empty SOP list.
                cacheService.stackImageIds.set(uid, set.imageIds);
                cpuMprDisplaySets.push(uid);
                byOrientation[family.orientation] = set;
              }
              kddvLog(`cpu mpr planes ${families.map(family =>
                `${family.orientation}=${family.count}`).join(' ')} ` +
                `in ${Math.round(performance.now() - started)} ms`);
              return byOrientation;
            }).catch(error => {
              cpuMprSetsBySource.delete(sourceUID);
              kddvLog('cpu mpr failed: ' + (error?.message ?? error));
              throw error;
            });
            cpuMprSetsBySource.set(sourceUID, ready);
            return ready;
          };

          // Протокол: три stack-вьюпорта, каждый листает свою семью плоскостей.
          // stack, а не volume, — это и есть весь смысл: cornerstone не создаёт
          // 3D-текстуру, а показывает готовый срез.
          const cpuMprProtocol = {
            id: 'mprCpu',
            name: 'MPR CPU 1x3',
            locked: true,
            protocolMatchingRules: [],
            displaySetSelectors: {
              axialPlane: {seriesMatchingRules: []},
              sagittalPlane: {seriesMatchingRules: []},
              coronalPlane: {seriesMatchingRules: []},
            },
            stages: [{
              name: 'MPR 1x3 CPU',
              viewportStructure: {
                layoutType: 'grid',
                properties: {
                  rows: 1,
                  columns: 3,
                  layoutOptions: [
                    {x: 0, y: 0, width: 1 / 3, height: 1},
                    {x: 1 / 3, y: 0, width: 1 / 3, height: 1},
                    {x: 2 / 3, y: 0, width: 1 / 3, height: 1},
                  ],
                },
              },
              viewports: ['axial', 'sagittal', 'coronal'].map(orientation => ({
                viewportOptions: {
                  viewportId: `mprc-${orientation}`,
                  toolGroupId: 'mpr',
                  viewportType: 'stack',
                  initialImageOptions: {preset: 'middle'},
                  syncGroups: [{type: 'voi', id: 'mpr', source: true, target: true,
                    options: {syncColormap: true}}],
                },
                displaySets: [{id: `${orientation}Plane`, matchedDisplaySetsIndex: 0}],
              })),
            }],
          };
          hangingProtocolService.addProtocol('mprCpu', cpuMprProtocol);

          let cpuMprBuilding = false;
          commandsManager.registerCommand('DEFAULT', 'localOpenMprCpu', {
            commandFn: async () => {
              if (cpuMprBuilding) return;
              const state = viewportGridService.getState();
              const activeViewport = state.viewports.get(state.activeViewportId);
              const displaySetInstanceUID = activeViewport?.displaySetInstanceUIDs?.[0];
              if (!displaySetInstanceUID) return;
              const displayed = displaySetService.getDisplaySetByUID(displaySetInstanceUID);
              if (displayed?.kddvCpuMprSourceUID && !commonLayout && state.isHangingProtocolLayout &&
                  hangingProtocolService.getState().protocolId === 'mprCpu' && isMprViewport(activeViewport)) return;
              const source = displayed?.kddvCpuMprSourceUID
                ? displaySetService.getDisplaySetByUID(displayed.kddvCpuMprSourceUID) : displayed;
              if (!source?.imageIds?.length) return;
              let displaySets;
              cpuMprBuilding = true;
              try {
                displaySets = await getCpuMprDisplaySets(source);
              } finally {
                cpuMprBuilding = false;
              }
              if (!displaySets) return;
              const {activeStudyUID} = hangingProtocolService.getState();
              const selectorMap = Object.fromEntries(Object.entries(displaySets).map(([orientation, set]) =>
                [`${activeStudyUID}:${orientation}Plane:0`, [set.displaySetInstanceUID]]));
              commonLayout = false;
              mprOneUpViewports = null;
              return Promise.resolve(hangingProtocolService.setProtocol('mprCpu', {
                stageIndex: 0,
                displaySetSelectorMap: selectorMap,
              })).catch(error => {
                kddvLog('cpu mpr failed: ' + error.message);
                throw error;
              });
            },
          });
          commandsManager.registerCommand('DEFAULT', 'localOpenMpr', {
            commandFn: async () => {
              const method = await getMprMethodForCommand();
              if (!method) return;
              return commandsManager.runCommand(method === 'cpu' ? 'localOpenMprCpu' : 'localOpenMprGpu');
            },
          });
          // Отдельный бюджет для производных плоскостей; исходные DICOM-срезы
          // и буфер объёма сюда не входят. Порядок Map — от старых к свежим.
          const CPU_MPR_CACHE_BYTES = 48 * 1024 * 1024;
          const CPU_MPR_AHEAD = 3;
          const cpuMprPlaneCache = new Map();
          let cpuMprCacheBytes = 0;
          let cpuMprEvictions = 0;
          let cpuMprTrimTimer = null;
          let cpuMprIdle = null;
          const isCpuMprImage = imageId => typeof imageId === 'string' && imageId.startsWith(cpuMprScheme + ':');

          const forgetCpuMprPlane = imageId => {
            cpuMprCacheBytes -= cpuMprPlaneCache.get(imageId) ?? 0;
            cpuMprPlaneCache.delete(imageId);
          };
          const onCpuMprCacheRemoved = ({detail}) => forgetCpuMprPlane(detail?.imageId);
          const touchCpuMprPlane = imageId => {
            const bytes = cpuMprPlaneCache.get(imageId);
            if (bytes === undefined) return;
            cpuMprPlaneCache.delete(imageId);
            cpuMprPlaneCache.set(imageId, bytes);
          };
          const cpuMprVolumePins = () => {
            const pinned = new Set();
            for (const volume of cornerstone.cache.getVolumes()) {
              // Cornerstone запрещает вытеснять изображения, занятые объёмом.
              for (const imageId of volume?.imageIds ?? []) {
                if (cpuMprPlaneCache.has(imageId)) pinned.add(imageId);
              }
            }
            return pinned;
          };
          const trimCpuMprCache = () => {
            cpuMprTrimTimer = null;
            if (cpuMprCacheBytes <= CPU_MPR_CACHE_BYTES) return;
            const pinned = cpuMprVolumePins();
            for (const id of viewportGridService.getState().viewports.keys()) {
              const viewport = cornerstoneViewportService.getCornerstoneViewport(id);
              // StackViewport меняет индекс раньше, чем показывает новый кадр.
              // Защищаем и реально показанный срез, и текущую цель прокрутки.
              pinned.add(viewport?.getCornerstoneImage?.()?.imageId);
              pinned.add(viewport?.getCurrentImageId?.());
              pinned.add(viewport?.getImageIds?.()?.[viewport?.targetImageIdIndex]);
            }
            for (const imageId of cpuMprPlaneCache.keys()) {
              if (pinned.has(imageId)) continue;
              if (cornerstone.cache.getImageLoadObject(imageId)) {
                cornerstone.cache.removeImageLoadObject(imageId);
                cpuMprEvictions += 1;
              }
              forgetCpuMprPlane(imageId);
              if (cpuMprCacheBytes <= CPU_MPR_CACHE_BYTES) break;
            }
          };
          const requestCpuMprTrim = () => {
            if (cpuMprCacheBytes > CPU_MPR_CACHE_BYTES && cpuMprTrimTimer === null) {
              cpuMprTrimTimer = setTimeout(trimCpuMprCache, 0);
            }
          };
          const onCpuMprCacheAdded = ({detail}) => {
            const entry = detail?.image;
            if (!isCpuMprImage(entry?.imageId)) return;
            forgetCpuMprPlane(entry.imageId);
            cpuMprPlaneCache.set(entry.imageId, entry.sizeInBytes);
            cpuMprCacheBytes += entry.sizeInBytes;
            requestCpuMprTrim();
          };
          cornerstone.eventTarget.addEventListener(cornerstone.EVENTS.IMAGE_CACHE_IMAGE_ADDED, onCpuMprCacheAdded);
          cornerstone.eventTarget.addEventListener(cornerstone.EVENTS.IMAGE_CACHE_IMAGE_REMOVED, onCpuMprCacheRemoved);

          const cancelCpuMprPrefetch = () => {
            if (cpuMprIdle !== null) window.cancelIdleCallback(cpuMprIdle);
            cpuMprIdle = null;
          };
          const scheduleCpuMprPrefetch = (viewport, index, imageId, direction) => {
            cancelCpuMprPrefetch();
            if (!direction || !window.requestIdleCallback) return;
            const imageIds = viewport.getImageIds();
            let step = 1;
            const run = deadline => {
              cpuMprIdle = null;
              if (cornerstoneViewportService.getCornerstoneViewport(viewport.id) !== viewport ||
                  viewport.getCurrentImageId?.() !== imageId) return;
              // Один реслайс за вызов, только в свободное время. Новая цель
              // прокрутки отменяет остаток окна, а не догоняет старые запросы.
              if (deadline.timeRemaining() >= 4) {
                while (step <= CPU_MPR_AHEAD) {
                  const nextId = imageIds[index + direction * step++];
                  if (!isCpuMprImage(nextId)) return;
                  if (cornerstone.cache.getImageLoadObject(nextId)) {
                    touchCpuMprPlane(nextId);
                    continue;
                  }
                  cornerstone.imageLoader.loadAndCacheImage(nextId, {requestType: 'prefetch'})
                    .catch(() => {}); // visible image loading reports its own errors
                  break;
                }
              }
              if (step <= CPU_MPR_AHEAD) cpuMprIdle = window.requestIdleCallback(run);
            };
            cpuMprIdle = window.requestIdleCallback(run);
          };

          // Колесо и перетаскивание (B) идут через StackViewport.scroll, который
          // откладывает переход на 40 мс, пока срез не в кеше, и сбрасывает этот
          // таймер на каждом тике: при быстрой протяжке картинка обновляется
          // только когда замедлишься. J/K прокручивают через setImageIdIndex с
          // debounceLoading: false — отсюда «на клавишах плавно, мышью дёргается».
          // Ставим тот же debounceLoading: false стекам.
          //
          // Общая очередь Cornerstone не привязывает запрос к конкретной панели:
          // одинаковые imageId могут быть нужны другой панели или загрузчику объёма.
          // Не фильтруем её по стеку. Поздние ответы не сменят текущий срез:
          // StackViewport сам проверяет currentImageIdIndex.
          // Измеряем Promise перехода, а не время показа кадра на экране.
          const frameStats = new Map();
          const recordFrame = (viewportId, ms, index) => {
            const stats = frameStats.get(viewportId) ?? {count: 0, total: 0, max: 0};
            stats.count += 1;
            stats.total += ms;
            stats.max = Math.max(stats.max, ms);
            frameStats.set(viewportId, stats);
            if (stats.count % 100 === 0) {
              kddvLog(`cpu mpr display ${viewportId}: ${stats.count} frames, ` +
                `avg ${(stats.total / stats.count).toFixed(1)} ms, ` +
                `max ${stats.max.toFixed(1)} ms, last ${ms.toFixed(1)} ms ` +
                `at ${index} cacheMiB=${(cpuMprCacheBytes / 1048576).toFixed(1)} evicted=${cpuMprEvictions}`);
              stats.max = 0;
            }
          };
          const measureFrames = (viewport, viewportId) => {
            const setIndex = viewport.setImageIdIndex;
            viewport.setImageIdIndex = function (index) {
              const started = performance.now();
              const result = setIndex.call(this, index);
              if (!result?.then) return result;
              return result.then(value => {
                recordFrame(viewportId, performance.now() - started, index);
                return value;
              });
            };
          };
          // Момент последнего действия пользователя. Заливка кеша на него
          // оглядывается: на Windows за каждым файлом стоит антивирус, и
          // фоновые чтения встают в ту же очередь, что и срез под курсором.
          let lastInteraction = 0;
          const fastScrollViewports = new WeakSet();

          const applyFastScroll = () => {
            const wrapped = [];
            for (const viewportId of viewportGridService.getState().viewports.keys()) {
              const viewport = cornerstoneViewportService.getCornerstoneViewport(viewportId);
              if (!viewport || fastScrollViewports.has(viewport)) continue;
              // scroll есть только у стека: у объёмных вьюпортов прокрутка идёт
              // через setViewState, и туда лезть нельзя.
              if (typeof viewport.scroll !== 'function' ||
                  typeof viewport.getImageIds !== 'function') continue;
              fastScrollViewports.add(viewport);
              if (viewportId.startsWith('mprc-')) measureFrames(viewport, viewportId);
              const scroll = viewport.scroll;
              viewport.scroll = function (delta, _debounce, loop) {
                lastInteraction = performance.now();
                cancelCpuMprPrefetch();
                return scroll.call(this, delta, false, loop);
              };
              wrapped.push(viewportId);
            }
            if (wrapped.length) kddvLog('stack fast scroll: ' + wrapped.join(','));
          };
          applyFastScroll();
          const {unsubscribe: stopFastScroll} = cornerstoneViewportService.subscribe(
            cornerstoneViewportService.EVENTS.VIEWPORT_DATA_CHANGED, applyFastScroll);

          // Подгрузка вперёд с окном соседних срезов: пока один срез на экране,
          // следующие декодируются/строятся в фоне на низком приоритете. Без неё
          // первый проход по серии (а у CPU-MPR — первый проход по каждой
          // проекции) тратит такт колеса на декодирование и создание текстуры
          // с нуля, отсюда лаг, который проходит после прокрутки.
          const PREFETCH_AHEAD = 8;
          const PREFETCH_BEHIND = 4;
          const prefetchedImageIds = new Set();
          let prefetchLogged = false;
          const prefetchNeighbours = (viewport, index) => {
            const imageIds = viewport?.getImageIds?.();
            if (!imageIds?.length || !Number.isFinite(index)) return;
            // Список растёт на всю серию; чистим на границе, повторная
            // подгрузка уже закешированного отсекается проверкой ниже.
            if (prefetchedImageIds.size > 4000) prefetchedImageIds.clear();
            if (isCpuMprImage(imageIds[index])) return;
            for (let offset = -PREFETCH_BEHIND; offset <= PREFETCH_AHEAD; offset += 1) {
              if (offset === 0) continue;
              const imageId = imageIds[index + offset];
              if (!imageId || prefetchedImageIds.has(imageId)) continue;
              if (cornerstone.cache.getImageLoadObject(imageId)) continue;
              prefetchedImageIds.add(imageId);
              try {
                cornerstone.imageLoader.loadAndCacheImage(imageId, {requestType: 'prefetch'});
              } catch {
                // Схема без поддержки подгрузки: пробовать повторно не нужно.
                prefetchedImageIds.delete(imageId);
              }
            }
            if (!prefetchLogged) {
              prefetchLogged = true;
              kddvLog(`prefetch window ${-PREFETCH_BEHIND}..${PREFETCH_AHEAD} ` +
                `around ${index}`);
            }
          };
          // Заливка всей серии в кеш. Окно соседей прогревает только то, куда
          // вот-вот поедешь, и лаг всё равно виден на первых тактах — пока
          // прочитается первый десяток срезов. Дешевле один раз прочитать файлы
          // в фоне: серия 343x512x512 занимает ~180 МБ при лимите кеша 3 ГБ, а
          // чтение идёт с приоритетом prefetch, то есть видимый срез всё равно
          // грузится первым.
          // Три одновременных чтения — намеренно мало: на Windows за каждым
          // файлом стоит антивирус, и десятки параллельных чтений превращают
          // заливку в ту же очередь, из-за которой всё и тормозило.
          const FILL_CONCURRENCY = 3;
          const FILL_START_DELAY_MS = 1000;
          const FILL_CACHE_SHARE = 0.6;
          const FILL_PAUSE_MS = 250;
          // Поколение отменяет заливку, если серию сменили: воркеры сравнивают
          // своё поколение с текущим и выходят.
          let fillGeneration = 0;
          let fillTimer = null;
          const estimatedSeriesBytes = imageIds => {
            if (!imageIds.length) return 0;
            let pixel = null;
            try {
              pixel = cornerstone.metaData.get('imagePixelModule', imageIds[0]);
            } catch {
              pixel = null;
            }
            const rows = pixel?.rows || 512;
            const columns = pixel?.columns || 512;
            const bytesPerVoxel = (pixel?.bitsAllocated ?? 16) / 8;
            return imageIds.length * rows * columns * bytesPerVoxel;
          };
          const fillCache = async viewport => {
            const imageIds = viewport?.getImageIds?.();
            if (!imageIds?.length) return;
            const generation = ++fillGeneration;
            const estimated = estimatedSeriesBytes(imageIds);
            const cacheMax = cornerstone.cache.getMaxCacheSize?.() ?? Infinity;
            if (estimated > cacheMax * FILL_CACHE_SHARE) {
              kddvLog(`cache fill skipped: series ~${Math.round(estimated / 1048576)} MB ` +
                `of ${Math.round(cacheMax / 1048576)} MB cache`);
              return;
            }
            const index = viewport.getCurrentImageIdIndex?.() ?? 0;
            // Вперёд от текущего среза, затем назад: листают обычно вперёд.
            const order = [];
            for (let i = index + 1; i < imageIds.length; i += 1) order.push(imageIds[i]);
            for (let i = index - 1; i >= 0; i -= 1) order.push(imageIds[i]);
            let cursor = 0;
            const started = Date.now();
            let loaded = 0;
            let cached = 0;
            const worker = async () => {
              while (generation === fillGeneration && cursor < order.length) {
                // Пока листают, фоновые чтения только мешают: ждём паузы, не
                // забирая срез из очереди.
                if (performance.now() - lastInteraction < FILL_PAUSE_MS) {
                  await new Promise(resolve => setTimeout(resolve, 50));
                  continue;
                }
                const imageId = order[cursor];
                cursor += 1;
                // Уже в памяти или уже грузится (окном соседей или самим
                // просмотром) — повторный запрос не нужен.
                if (cornerstone.cache.getImageLoadObject(imageId)) {
                  cached += 1;
                  continue;
                }
                try {
                  await cornerstone.imageLoader.loadAndCacheImage(imageId, {
                    requestType: 'prefetch',
                  });
                  loaded += 1;
                } catch {
                  // Битый файл не должен останавливать заливку остальных.
                }
              }
            };
            kddvLog(`cache fill start n=${order.length} ` +
              `~${Math.round(estimated / 1048576)} MB from ${index}`);
            await Promise.all(Array.from({length: FILL_CONCURRENCY}, worker));
            if (generation === fillGeneration) {
              kddvLog(`cache fill done loaded=${loaded} cached=${cached} ` +
                `of ${order.length} in ${Date.now() - started} ms`);
            }
          };
          // Подпись серии (сколько срезов и первый imageId): заливка нужна одна
          // на серию, а VIEWPORT_DATA_CHANGED летит и на смену раскладки, и на
          // каждую пересборку панели.
          let fillSignature = null;
          let fillWaits = 0;
          const scheduleFill = ({viewportId} = {}) => {
            clearTimeout(fillTimer);
            // Заливаем ту панель, о которой сообщил сервис: активной может быть
            // и панель CPU-MPR, а заливать надо серию, из которой её нарезали.
            const targetId = viewportId ?? viewportGridService.getState().activeViewportId;
            fillTimer = setTimeout(() => {
              fillTimer = null;
              const viewport = cornerstoneViewportService.getCornerstoneViewport(targetId);
              const imageIds = viewport?.getImageIds?.();
              if (!imageIds?.length) {
                // Режим вошёл раньше, чем открылась серия: ждём срезов, но не
                // бесконечно, иначе таймер останется крутиться у пустого окна.
                if (fillWaits < 25) {
                  fillWaits += 1;
                  scheduleFill();
                }
                return;
              }
              // У производных плоскостей отдельный бюджет и окно предзагрузки.
              if (isCpuMprImage(imageIds[0])) return;
              fillWaits = 0;
              const signature = imageIds.length + ':' + imageIds[0];
              if (signature === fillSignature) return;
              fillSignature = signature;
              fillCache(viewport).catch(error => {
                kddvLog('cache fill failed: ' + (error?.message ?? error));
              });
            }, FILL_START_DELAY_MS);
          };
          scheduleFill();
          const prefetchWatched = new WeakSet();
          const cpuMprLastSlice = new WeakMap();
          const prefetchListeners = new AbortController();
          // Подгрузка запускается только когда прокрутка замерла: на быстрой
          // серии тиков чтение 12 соседних файлов на каждый забирает диск, и
          // именно взаимодействие начинает ждать. Так же делает и без нас
          // cornerstone: StackViewport.scroll ждёт паузы, а не грузит каждый
          // пропущенный срез.
          const PREFETCH_IDLE_MS = 150;
          let prefetchTimer = null;
          const schedulePrefetch = (viewport, index) => {
            clearTimeout(prefetchTimer);
            prefetchTimer = setTimeout(() => {
              prefetchTimer = null;
              try {
                prefetchNeighbours(viewport, index);
              } catch (error) {
                kddvLog('prefetch failed: ' + (error?.message ?? error));
              }
            }, PREFETCH_IDLE_MS);
          };
          // Событие нового среза cornerstone шлёт на элемент вьюпорта, поэтому
          // подписываемся на сам элемент и переподписываемся, когда панель
          // пересобрана (об этом сообщает VIEWPORT_DATA_CHANGED).
          const watchPrefetch = ({viewportId}) => {
            const viewport = cornerstoneViewportService.getCornerstoneViewport(viewportId);
            const element = viewport?.element;
            if (!element || prefetchWatched.has(element)) return;
            prefetchWatched.add(element);
            // VIEWPORT_DATA_CHANGED может прийти уже после первого показа.
            const currentImage = viewport.getCornerstoneImage?.()?.imageId;
            if (isCpuMprImage(currentImage) && currentImage === viewport.getCurrentImageId?.()) {
              cpuMprLastSlice.set(viewport, {stack: viewport.getImageIds()[0], index: viewport.getCurrentImageIdIndex()});
            }
            element.addEventListener(cornerstone.EVENTS.STACK_NEW_IMAGE, event => {
              const live = cornerstoneViewportService.getCornerstoneViewport(viewportId);
              if (!live || live.element !== element) return;
              const {imageId, imageIdIndex:index} = event.detail ?? {};
              if (!isCpuMprImage(imageId)) {
                cpuMprLastSlice.delete(live);
                schedulePrefetch(live, index);
                return;
              }
              touchCpuMprPlane(imageId);
              requestCpuMprTrim();
              const stack = live.getImageIds()[0];
              const previous = cpuMprLastSlice.get(live);
              cpuMprLastSlice.set(live, {stack, index});
              if (previous?.stack === stack && previous.index !== index) {
                scheduleCpuMprPrefetch(live, index, imageId, Math.sign(index - previous.index));
              }
            }, {signal: prefetchListeners.signal});
          };
          const {unsubscribe: stopPrefetchWatch} = cornerstoneViewportService.subscribe(
            cornerstoneViewportService.EVENTS.VIEWPORT_DATA_CHANGED, watchPrefetch);
          // Смена серии — новый набор срезов: заливка прежней серии больше не
          // нужна, а новая начинается с той же паузы, что и вход в режим.
          const {unsubscribe: stopFillOnChange} = cornerstoneViewportService.subscribe(
            cornerstoneViewportService.EVENTS.VIEWPORT_DATA_CHANGED, scheduleFill);

          this._unsubscriptions.push(() => {
            cornerstone.imageLoader.registerImageLoader(cpuMprScheme, undefined);
            stopFastScroll();
            stopPrefetchWatch();
            stopFillOnChange();
            prefetchListeners.abort();
            cancelCpuMprPrefetch();
            clearTimeout(cpuMprTrimTimer);
            cornerstone.eventTarget.removeEventListener(cornerstone.EVENTS.IMAGE_CACHE_IMAGE_ADDED, onCpuMprCacheAdded);
            cornerstone.eventTarget.removeEventListener(cornerstone.EVENTS.IMAGE_CACHE_IMAGE_REMOVED, onCpuMprCacheRemoved);
            const pinned = cpuMprVolumePins();
            for (const imageId of cpuMprPlaneCache.keys()) {
              if (!pinned.has(imageId) && cornerstone.cache.getImageLoadObject(imageId)) {
                cornerstone.cache.removeImageLoadObject(imageId);
              }
            }
            cpuMprPlaneCache.clear();
            fillGeneration += 1;
            clearTimeout(prefetchTimer);
            clearTimeout(fillTimer);
            prefetchedImageIds.clear();
            cornerstone.metaData.removeProvider(cpuMprMetadataProvider);
            hangingProtocolService.protocols.delete('mprCpu');
            cpuMprModeActive = false;
            const stackImageIds = servicesManager.services.cornerstoneCacheService.stackImageIds;
            for (const uid of cpuMprDisplaySets.splice(0)) {
              // deleteDisplaySet is for active series; it splices the active list
              // even when a UID exists only in the lookup cache.
              displaySetService.getDisplaySetCache().delete(uid);
              stackImageIds.delete(uid);
            }
            cpuMprSetsBySource.clear();
            cpuMprFamilies.clear();
            cpuMprVolumes.clear();
          });

          // The volume3d renderer and the only3D protocol ship with the build but
          // no control reached them after the toolbar was removed. Open a single
          // 3D viewport for the active series, like localOpenMpr does for MPR.
          //
          // Cornerstone already lowers 3D quality while rotating: the
          // TrackballRotateTool multiplies the mapper's sample distance by
          // rotateSampleDistanceFactor on mousedown and restores the original
          // value on mouseup. The stock factor is 2, which on a full-size volume
          // still leaves long frames, so KDDV raises it before entering 3D. Only
          // the ray-marching step changes: camera, geometry and the final image
          // after release stay exact.
          const volumeRotateSampleFactor = 4;
          commandsManager.registerCommand('DEFAULT', 'localOpen3D', {
            commandFn: () => {
              const state = viewportGridService.getState();
              if (!commonLayout && hangingProtocolService.getState().protocolId === 'only3D') return;
              const displaySetInstanceUIDs = state.viewports.get(state.activeViewportId)?.displaySetInstanceUIDs;
              // only3D matches reconstructable series only; otherwise nothing is shown.
              if (!displaySetInstanceUIDs?.length) return;
              commonLayout = false;
              mprOneUpViewports = null;
              // The volume3d tool group is created with the mode, not with the
              // protocol, so the instance is already there on the first F4.
              const rotate = toolGroupService.getToolGroup('volume3d')?.getToolInstance('TrackballRotate');
              if (rotate) rotate.configuration.rotateSampleDistanceFactor = volumeRotateSampleFactor;
              const {activeStudyUID} = hangingProtocolService.getState();
              return hangingProtocolService.setProtocol('only3D', {
                stageIndex: 0,
                displaySetSelectorMap: {
                  [`${activeStudyUID}:activeDisplaySet:0`]: [...displaySetInstanceUIDs],
                },
              });
            },
          });
          commandsManager.registerCommand('DEFAULT', 'localToggleMprCrosshairs', {
            commandFn: () => {
              const state = viewportGridService.getState();
              if (!isMprViewport(state.viewports.get(state.activeViewportId))) return;
              // The crosshair and the ruler share H/J/K/L and the same pane, so
              // turning one on turns the other off.
              setCrosshairs(!crosshairEnabled());
            },
          });
          commandsManager.registerCommand('DEFAULT', 'localNextMprProjection', {
            commandFn: async () => {
              const state = viewportGridService.getState();
              if (!isMprOneUp(state) || !mprOneUpViewports || switchingMprProjection ||
                  !cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId)) return;
              // У осевого MPR ориентация лежит в viewportOptions, у CPU-реформата
              // её несёт id вьюпорта (mprc-axial и т.д.).
              const projectionOf = viewport => viewport.viewportOptions.orientation
                ?.replace('_reformat', '') ?? /^mprc-(axial|sagittal|coronal)$/
                .exec(viewport.viewportId)?.[1];
              const order = ['coronal', 'sagittal', 'axial'];
              const projections = order.map(orientation => mprOneUpViewports.find(viewport =>
                projectionOf(viewport) === orientation)).filter(Boolean);
              const index = projections.findIndex(viewport => viewport.viewportId === state.activeViewportId);
              if (index < 0 || projections.length < 2) return;
              const next = projections[(index + 1) % projections.length];
              beginCrosshairTransition([next.viewportId]);
              switchingMprProjection = true;
              try {
                cornerstoneViewportService.storePresentation({viewportId: state.activeViewportId});
                await viewportGridService.setLayout({
                  numRows: 1, numCols: 1, activeViewportId: next.viewportId,
                  isHangingProtocolLayout: true,
                  findOrCreateViewport: () => ({
                    displaySetInstanceUIDs: [...next.displaySetInstanceUIDs],
                    displaySetOptions: next.displaySetOptions,
                    viewportOptions: {...next.viewportOptions},
                  }),
                });
              } finally {
                switchingMprProjection = false;
              }
            },
          });
          const replaceCommonProjection = (target, {uids, displaySetOptions, viewportType, orientation}) => {
            const {state, entry, viewport} = target;
            const id = state.activeViewportId;
            // Cancel queued scroll on the old stack before replacing its data.
            if (viewport.debouncedTimeout) clearTimeout(viewport.debouncedTimeout);
            cornerstoneViewportService.storePresentation({viewportId: id});
            const voiRange = viewport.getProperties().voiRange;
            const matches = ids => ids?.length === uids.length && uids.every((uid, index) => uid === ids[index]);
            const {unsubscribe} = cornerstoneViewportService.subscribe(
              cornerstoneViewportService.EVENTS.VIEWPORT_DATA_CHANGED, ({viewportId, viewportData}) => {
                if (viewportId !== id) return;
                const current = matches(viewportGridService.getDisplaySetsUIDsForViewport(id));
                if (current && viewportType === 'stack' && viewportData?.data?.[0]?.displaySetInstanceUID !== uids[0]) return;
                unsubscribe();
                pendingCommonProjections.delete(id);
                const live = cornerstoneViewportService.getCornerstoneViewport(id);
                if (!live || !current) return;
                if (viewportType === 'volume') {
                  commandsManager.runCommand('setViewportOrientation', {viewportId: id, orientation});
                }
                if (voiRange) live.setProperties({voiRange: {...voiRange}});
                live.render();
              });
            pendingCommonProjections.set(id, unsubscribe);
            try {
              return commandsManager.runCommand('setDisplaySetsForViewports', {
                viewportsToUpdate: [{
                  viewportId: id, displaySetInstanceUIDs: uids, displaySetOptions,
                  viewportOptions: {
                    ...entry.viewportOptions, viewportType, orientation,
                    ...(viewportType === 'stack' ? {initialImageOptions: {preset: 'middle'}} : {}),
                    toolGroupId: entry.viewportOptions.toolGroupId || 'default',
                  },
                }],
              });
            } catch (error) {
              unsubscribe();
              pendingCommonProjections.delete(id);
              throw error;
            }
          };
          commandsManager.registerCommand('DEFAULT', 'localNextCommonProjection', {
            commandFn: async () => {
              const target = getCommonProjectionTarget();
              if (!target) return;
              const {state, entry, viewport, source, derived} = target;
              const id = state.activeViewportId;
              if (pendingCommonProjections.has(id)) return;
              const preparing = () => {};
              pendingCommonProjections.set(id, preparing);
              // Loading the CPU volume can take seconds. Never overwrite a
              // different series, pane or layout selected during that time.
              const stillActive = () => {
                const live = getCommonProjectionTarget();
                return pendingCommonProjections.get(id) === preparing && live?.entry === entry &&
                  live.viewport === viewport && live.state.activeViewportId === id;
              };
              try {
                const method = await getMprMethodForCommand();
                if (!method || !stillActive()) return;
                const order = ['axial', 'coronal', 'sagittal'];
                const volumeMode = viewport.type === 'orthographic' || viewport.getCurrentMode?.() === 'volume';
                let current = derived?.kddvCpuMprOrientation ?? cornerstoneViewportService.getOrientation(id);
                if (method === 'cpu' && !volumeMode && !derived) current = 'axial'; // source plane in the CPU basis
                if (!order.includes(current)) {
                  // For GPU the acquisition plane may also be sagittal/coronal.
                  const normal = viewport.getCamera?.().viewPlaneNormal;
                  if (normal) {
                    const axis = normal.map(Math.abs).indexOf(Math.max(...normal.map(Math.abs)));
                    current = ['sagittal', 'coronal', 'axial'][axis];
                  }
                }
                const orientation = order[(Math.max(0, order.indexOf(current)) + 1) % order.length];
                if (method === 'cpu') {
                  const sets = await getCpuMprDisplaySets(source);
                  if (!sets || !stillActive()) return;
                  return replaceCommonProjection(target, {uids: [sets[orientation].displaySetInstanceUID],
                    displaySetOptions: [{}], viewportType: 'stack', orientation});
                }
                if (volumeMode) {
                  return commandsManager.runCommand('setViewportOrientation', {viewportId: id, orientation});
                }
                const uids = derived ? [source.displaySetInstanceUID] : [...entry.displaySetInstanceUIDs];
                return replaceCommonProjection(target, {uids,
                  displaySetOptions: (derived ? null : entry.displaySetOptions) || uids.map(() => ({})),
                  viewportType: 'volume', orientation});
              } finally {
                if (pendingCommonProjections.get(id) === preparing) pendingCommonProjections.delete(id);
              }
            },
          });
          // Scope Tab to image projections; the standard hotkey manager always
          // prevents the browser's default action, even when a command does nothing.
          const onMprTab = event => {
            if (event.key !== 'Tab' || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey ||
                event.target?.closest?.('input, textarea, select, [contenteditable="true"], [role="dialog"]')) return;
            const state = viewportGridService.getState();
            const commandName = !commonLayout && state.isHangingProtocolLayout && isMprOneUp(state) && mprOneUpViewports ?
              'localNextMprProjection' : getCommonProjectionTarget() ? 'localNextCommonProjection' : null;
            if (!commandName) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            if (!event.repeat) commandsManager.runCommand(commandName);
          };
          document.addEventListener('keydown', onMprTab, true);
          this._unsubscriptions.push(() => document.removeEventListener('keydown', onMprTab, true));
          this._unsubscriptions.push(() => {
            for (const name of ['localOpenMpr', 'localOpenMprGpu', 'localOpenMprCpu', 'localOpen3D',
              'localToggleMprCrosshairs',
              'localNextMprProjection', 'localNextCommonProjection']) {
              delete commandsManager.getContext('DEFAULT')[name];
            }
          });
          // MPR has a separate tool group: carry the current primary tool into it
          // on every entry, including when a previously used MPR layout is restored.
          for (const commandName of ['toggleHangingProtocol', 'setHangingProtocol']) {
            const command = commandsManager.getCommand(commandName, 'DEFAULT');
            commandsManager.registerCommand('DEFAULT', commandName, {
              ...command,
              commandFn: options => {
                if (options?.protocolId || options?.reset) resetCrosshairLayout();
                if (options?.protocolId) commonLayout = false;
                if (options?.reset || (options?.protocolId &&
                    options.protocolId !== hangingProtocolService.getState().protocolId)) {
                  mprOneUpViewports = null;
                }
                if (options?.protocolId === 'mpr') {
                  preserveMprTool();
                }
                return command.commandFn(options);
              },
            });
            this._unsubscriptions.push(() =>
              commandsManager.registerCommand('DEFAULT', commandName, command));
          }
          const commonLayoutCommand = commandsManager.getCommand('setViewportGridLayout', 'DEFAULT');
          commandsManager.registerCommand('DEFAULT', 'setViewportGridLayout', {
            ...commonLayoutCommand,
            commandFn: options => {
              resetCrosshairLayout();
              commonLayout = true;
              mprOneUpViewports = null;
              return commonLayoutCommand.commandFn(options);
            },
          });
          this._unsubscriptions.push(() =>
            commandsManager.registerCommand('DEFAULT', 'setViewportGridLayout', commonLayoutCommand));
          const original = commandsManager.getCommand('toggleOneUp', 'DEFAULT');
          // Save the edited MPR presentation before restoring the multi-pane layout.
          commandsManager.registerCommand('DEFAULT', 'toggleOneUp', {
            ...original,
            commandFn: options => {
              const state = viewportGridService.getState();
              const {activeViewportId, viewports, layout} = state;
              if (layout.numRows !== 1 || layout.numCols !== 1) {
                mprOneUpViewports = !getCommonProjectionTarget() && isMprViewport(viewports.get(activeViewportId)) ?
                  [...viewports.values()].filter(isMprViewport) : null;
              }
              if (layout.numRows === 1 && layout.numCols === 1 &&
                  viewports.get(activeViewportId)?.viewportOptions.toolGroupId === 'mpr' &&
                  cornerstoneViewportService.getCornerstoneViewport(activeViewportId)) {
                cornerstoneViewportService.storePresentation({viewportId: activeViewportId});
              }
              if (!commonLayout && mprOneUpViewports && isMprViewport(viewports.get(activeViewportId))) {
                beginCrosshairTransition(layout.numRows === 1 && layout.numCols === 1 ?
                  mprOneUpViewports.map(v => v.viewportId) : [activeViewportId]);
              }
              return original.commandFn(options);
            },
          });
          this._unsubscriptions.push(() =>
            commandsManager.registerCommand('DEFAULT', 'toggleOneUp', original));
        },
      },
      initToolGroups: {
        $apply: initialize => function (context) {
          initialize.call(this, context);
          const toolGroup = context.toolGroupService.getToolGroup('default');
          toolGroup.setToolPassive('WindowLevel');
          // Primary mouse button; StackScroll keeps its wheel/touch bindings.
          toolGroup.setToolActive('StackScroll', {bindings: [{mouseButton: 1}]});
        },
      },
    },
  },
  customizationService: {
    global: {
      // KDDV: OHIF's loading mark (four squares) is replaced by the project's
      // keyboard, whose keys fill up with the import progress. The value is a
      // tag name, not a component: the service passes it straight to
      // React.createElement, and this file runs before React exists, so a
      // custom element is the one shape of markup it can supply. The element
      // is filled and animated by localLoadingMark() at the end of the file.
      'ui.loadingIndicatorProgress': 'kddv-loading',
      // KDDV: the whole primary toolbar and every viewport corner menu are off.
      // Toolbar returns null for an empty section, so nothing is left to draw.
      toolbarSections: {
        primary: [],
        'viewportActionMenu.topLeft': [],
        'viewportActionMenu.topRight': [],
        'viewportActionMenu.bottomLeft': [],
        'viewportActionMenu.bottomMiddle': [],
        AdvancedRenderingControls: [],
        MeasurementTools: [],
        MoreTools: [],
      },
      // Segmentation is not used; the right rail keeps Measurements (it also
      // hosts the local "clear all" button).
      rightPanels: ['@ohif/extension-measurement-tracking.panelModule.trackedMeasurements'],
      'ohif.hotkeyBindings': {
        $apply: bindings => [
          ...bindings.filter(binding => !((binding.commandName === 'setToolActive' &&
            ['CircularBrush', 'CircularEraser'].includes(binding.commandOptions?.toolName)) ||
            ['addNewSegment', 'increaseBrushSize', 'decreaseBrushSize',
              'interpolateScrollForMarkerLabelmap',
              // W/C presets come from the settings now, with their own keys.
              'setWindowLevelPreset'].includes(binding.commandName) ||
            binding.commandOptions?.toolName === 'Crosshairs' ||
            binding.commandOptions?.itemId === 'Crosshairs' ||
            binding.commandOptions?.value === 'Crosshairs' ||
            // 'z' is the zoom-mode switch now, not the Zoom mouse tool; '+' and
            // '-' keep the plain zoom bindings.
            binding.keys?.some(key => ['f2', 'f3', 'j', 'о', 'z', 'я', 'd', 'в', 'e', 'у',
              'a', 'n', '[', ']'].includes(key.toLowerCase())))),
          {commandName: 'localOpen3D', label: 'Open 3D (F4)', keys: ['f4'], isEditable: true},
          {commandName: 'localOpenMpr', label: 'Open MPR (F2)', keys: ['f2'], isEditable: true},
          // Прямой вход в CPU-реформат независимо от настройки F2.
          {commandName: 'localOpenMprCpu', label: 'Open MPR CPU (F7)', keys: ['f7'], isEditable: true},
          {commandName: 'localToggleMprCrosshairs', label: 'Toggle MPR Crosshairs (F3)',
            keys: ['f3'], isEditable: true},
          {commandName: 'setToolActive', commandOptions: {toolName: 'StackScroll'},
            label: 'Stack Scroll (B)', keys: ['b'], isEditable: true},
          // Explicit null preserves the default tool group while giving the alias
          // a distinct command hash; this manager joins keys as chords, not aliases.
          {commandName: 'setToolActive', commandOptions: {toolName: 'StackScroll', toolGroupId: null},
            label: 'Stack Scroll (И)', keys: ['и'], isEditable: true},
          // D is the measure mode now, so the single-shot Length tool moved to
          // Shift+D; the Cyrillic alias keeps its own command hash.
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'Length'},
            label: 'Length (Shift+D)', keys: ['shift+d'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'Length', toolGroupId: null},
            label: 'Length (Shift+В)', keys: ['shift+в'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'PlanarFreehandROI'},
            label: 'Freehand ROI (E)', keys: ['e'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'PlanarFreehandROI', toolGroupId: null},
            label: 'Freehand ROI (У)', keys: ['у'], isEditable: true},
          // Tools that lost their toolbar button keep a keyboard path.
          {commandName: 'setToolActive', commandOptions: {toolName: 'WindowLevel'},
            label: 'Window Level (W)', keys: ['w'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'EllipseROI'},
            label: 'Ellipse (O)', keys: ['o'], isEditable: true},
          // T belongs to the slab gesture; the rectangle keeps the letter with
          // Shift, and the Cyrillic alias needs its own hash (see Length below).
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'RectangleROI'},
            label: 'Rectangle (Shift+T)', keys: ['shift+t'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'RectangleROI', toolGroupId: null},
            label: 'Rectangle (Shift+Е)', keys: ['shift+е'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'Angle'},
            label: 'Angle (A)', keys: ['a'], isEditable: true},
          {commandName: 'localMeasureOnce', commandOptions: {toolName: 'CobbAngle'},
            label: 'Cobb Angle (Shift+A)', keys: ['shift+a'], isEditable: true},
          // Layout used to be a toolbar button only. Alt+1 leaves MPR: the
          // command override resets the MPR state to a common layout.
          {commandName: 'setViewportGridLayout', commandOptions: {numRows: 1, numCols: 1},
            label: 'Layout 1x1 (Alt+1)', keys: ['alt+1'], isEditable: true},
          {commandName: 'setViewportGridLayout', commandOptions: {numRows: 1, numCols: 2},
            label: 'Layout 1x2 (Alt+2)', keys: ['alt+2'], isEditable: true},
          {commandName: 'setViewportGridLayout', commandOptions: {numRows: 2, numCols: 2},
            label: 'Layout 2x2 (Alt+3)', keys: ['alt+3'], isEditable: true},
          // One-up for the active pane and back, in any layout.
          {commandName: 'toggleOneUp', label: 'Expand pane (Enter)',
            keys: ['enter'], isEditable: true},
          // Physical comma/period with Shift: "<" and ">" on a Latin layout,
          // "Б" and "Ю" on a Cyrillic one, so one binding serves both.
          {commandName: 'localPrevSeries', label: 'Previous Series (Shift+<)',
            keys: ['shift+,'], isEditable: true},
          {commandName: 'localNextSeries', label: 'Next Series (Shift+>)',
            keys: ['shift+.'], isEditable: true},
          {commandName: 'localOpenPreferences', label: 'Open hotkeys (F1)',
            keys: ['f1'], isEditable: true},
          {commandName: 'localOpenSettings', label: 'Настройки (F12)',
            keys: ['f12'], isEditable: true},
          // Топограмма, отчёт о дозе и SR не листаются как стек: по умолчанию
          // они не занимают место в панели Studies, F6 показывает их снова.
          {commandName: 'localToggleSeriesFilter', label: 'Служебные серии (F6)',
            keys: ['f6'], isEditable: true},
        ],
      },
    },
  },
  showStudyList: false,
  // KDDV: no patient block in the header; identity stays in the DICOM tags.
  showPatientInfo: 'disabled',
  // Activate another viewport and use the tool with the same mouse press.
  activateViewportBeforeInteraction: false,
  investigationalUseDialog: { option: 'never' },
  maxNumberOfWebWorkers: 3,
  showWarningMessageForCrossOrigin: true,
  showCPUFallbackMessage: true,
  showLoadingIndicator: true,
  strictZSpacingForVolumeViewport: true,
  groupEnabledModesFirst: true,
  maxNumRequests: { interaction: 100, thumbnail: 5, prefetch: 25 },
  showErrorDetails: 'always',
  defaultDataSourceName: 'dicomlocal',
  dataSources: [
    {
      namespace: '@ohif/extension-default.dataSourcesModule.dicomlocal',
      sourceName: 'dicomlocal',
      configuration: { friendlyName: 'Local DICOM files' },
    },
  ],
};

// Диагностика GPU. Отказ аллокации объёма в MPR на Windows не оставляет следа:
// WebGL не бросает исключений, а `texStorage3D` возвращает ошибку через
// gl.getError() или теряет контекст, и окно просто закрывается. Поэтому лимиты
// устройства и каждая потеря контекста пишутся в консоль с пометкой [kddv]:
// оболочка (desktop/main.js) сохраняет такие строки в журнал рядом с профилем.
// Решение о разбиении текстуры (split_volume_texture.py) сравнивает объём с
// константой 900 МиБ — на Windows её надо сверять с этими числами.
(function localGpuDiagnostics() {
  const report = kddvLog;
  const rendererName = context => {
    try {
      const extension = context.getExtension('WEBGL_debug_renderer_info');
      if (!extension) return 'renderer hidden';
      return context.getParameter(extension.UNMASKED_RENDERER_WEBGL) + ' / ' +
        context.getParameter(extension.UNMASKED_VENDOR_WEBGL);
    } catch {
      return 'renderer unknown';
    }
  };
  try {
    // Отдельный canvas: лимиты нужны один раз, а контекстов у Chromium
    // ограниченное число, поэтому пробный освобождается сразу.
    const probe = document.createElement('canvas');
    const context = probe.getContext('webgl2');
    if (!context) {
      report('webgl2 unavailable');
      return;
    }
    report('webgl2 ' + rendererName(context) +
      ' MAX_TEXTURE_SIZE=' + context.getParameter(context.MAX_TEXTURE_SIZE) +
      ' MAX_3D_TEXTURE_SIZE=' + context.getParameter(context.MAX_3D_TEXTURE_SIZE) +
      ' EXT_texture_norm16=' + (context.getExtension('EXT_texture_norm16') ? 'yes' : 'no'));
    context.getExtension('WEBGL_lose_context')?.loseContext();
  } catch (error) {
    report('webgl2 probe failed: ' + error.message);
  }
  // Потеря контекста не всплывает, но фаза захвата доходит до предка: слушатель
  // на window видит её с любого canvas, включая созданные позже.
  const onLost = event => {
    const canvas = event.target;
    report('webglcontextlost ' + (canvas?.width ?? '?') + 'x' + (canvas?.height ?? '?'));
  };
  window.addEventListener('webglcontextlost', onLost, true);
  window.addEventListener('webglcontextrestored', event => {
    report('webglcontextrestored ' + (event.target?.width ?? '?') + 'x' + (event.target?.height ?? '?'));
  }, true);
})();

// Индикатор загрузки: знак сборки OHIF (четыре квадрата) заменён знаком KDDV —
// клавиатурой, клавиши которой заполняются по мере импорта. Компонент OHIF
// подменяется через customizationService ('ui.loadingIndicatorProgress' выше),
// поэтому в DOM приходит пустой элемент <kddv-loading>: своё содержимое он
// получает здесь, потому что app-config.js исполняется раньше React и другого
// способа отдать разметку у него нет. Вид элемента — в kddv-theme.css.
//
// Прогресс берётся из window.__ohifLocalImport (compatibility/files-to-studies.js:
// сколько файлов прочитано из скольких). Пока его нет или импорт уже кончился
// (открывается вьюер), показывается волна без чисел.
(function localLoadingMark() {
  // Раскладка клавиш — та же, что в www/assets/kddv-mark.svg: три ряда по 11
  // клавиш и нижний ряд с пробелом. Порядок важен: по нему идёт заполнение,
  // и он слева направо, сверху вниз, как читается клавиатура.
  const marks = [];
  const key = (x, y, width) => `x="${x}" y="${y}" width="${width}" height="6" rx="2"`;
  for (const y of [33, 43, 53]) {
    for (let column = 0; column < 11; column++) marks.push(key(36 + column * 12, y, 8));
  }
  for (const x of [36, 48, 60, 72]) marks.push(key(x, 63, 8));
  marks.push(key(84, 63, 32)); // пробел
  for (const x of [120, 132, 144, 156]) marks.push(key(x, 63, 8));
  const markup = [
    '<svg class="kddv-loader-mark" viewBox="0 0 200 100" aria-hidden="true">',
    '<rect class="kddv-loader-frame" x="14" y="24" width="172" height="54" rx="14"/>',
    ...marks.map((shape, index) =>
      `<rect class="kddv-loader-key" style="--key:${index}" ${shape}/>`),
    '</svg>',
  ].join('');

  // Доля прочитанных файлов или null, когда числа ничего не значат.
  const progress = () => {
    const report = window.__ohifLocalImport;
    if (!report?.total || report.finishedAt) return null;
    return Math.min(1, report.done / report.total);
  };

  const animate = host => {
    const keys = [...host.querySelectorAll('.kddv-loader-key')];
    let lit = -1;
    // Кадр идёт непрерывно, пока элемент на экране: DOM трогаем только когда
    // значение изменилось, иначе браузер каждый кадр пересчитывает стили.
    const setState = state => {
      if (host.dataset.state !== state) host.dataset.state = state;
    };
    const frame = () => {
      if (!host.isConnected) return; // элемент снят вместе с экраном
      const value = progress();
      if (value === null) {
        setState('loading');
        if (host.hasAttribute('aria-valuenow')) host.removeAttribute('aria-valuenow');
        lit = -1;
      } else {
        setState('progress');
        const percentage = String(Math.round(value * 100));
        if (host.getAttribute('aria-valuenow') !== percentage) host.setAttribute('aria-valuenow', percentage);
        // Клавиши горят до текущей доли; переписываем атрибуты только при
        // переходе через клавишу, а не в каждом кадре.
        const upTo = Math.round(value * keys.length);
        if (upTo !== lit) {
          keys.forEach((node, index) => {
            node.dataset.lit = index < upTo ? '1' : '0';
          });
          lit = upTo;
        }
      }
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  };

  const prepare = host => {
    if (host.dataset.kddvLoader) return;
    host.dataset.kddvLoader = 'ready';
    host.setAttribute('role', 'progressbar');
    host.setAttribute('aria-label', 'Загрузка исследования');
    // pi-lens-ignore: no-inner-html-js — статичная SVG-иконка, внешних данных в разметке нет
    host.insertAdjacentHTML('beforeend', markup);
    animate(host);
  };

  // Подписываемся на добавления, а не опрашиваем документ: разметку React
  // вставляет один раз, и поиск внутри добавленного поддерева дешевле полного
  // обхода DOM на каждой его перерисовке.
  new MutationObserver(records => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node.nodeType !== 1) continue;
        const host = node.matches('kddv-loading') ? node : node.querySelector('kddv-loading');
        if (host) prepare(host);
      }
    }
  }).observe(document.documentElement, {childList: true, subtree: true});
})();

// Служебные серии: топограмма (ImageType LOCALIZER), отчёт о дозе (DOSE_INFO)
// и не-изображения (SR/PR/KO). Листать их как стек нечего, поэтому по умолчанию
// они не занимают место в панели Studies и их пропускает Shift+< / Shift+>.
// Признаки описаны один раз здесь, и `isService` спрашивают: панель Studies
// (compatibility/compact-studies.js), навигация (патч updateViewportDisplaySet
// в viewer_ui.py), прокрутка j/k ниже и сортировка разметки (патч `_matchImages`
// в apply-local-compatibility.py — она решает, какая серия откроется). Список
// признаков нельзя повторять в этих местах: разойдутся. Ключ F6 переключает
// фильтр, выбор остаётся в localStorage.
//
// Файл исполняется раньше сборки (app.bundle грузится с defer), поэтому объект
// существует к моменту, когда бандл создаёт первые display set.
(function localSeriesFilter() {
  // Отдельно от kddv.settings.v1: там объект про F12 (скорости и окна W/C),
  // и его разбирает своя проверка полей.
  const storageKey = 'kddv.seriesFilter.v1';
  const serviceModalities = new Set(['SR', 'PR', 'KO', 'DOC', 'AU']);
  const serviceImageTypes = new Set(['LOCALIZER', 'DOSE_INFO']);
  const listeners = new Set();
  let enabled = true;
  try {
    const stored = JSON.parse(localStorage.getItem(storageKey) || 'null');
    if (typeof stored?.hideService === 'boolean') enabled = stored.hideService;
  } catch {
    // Битое значение — остаться на умолчании: фильтр не должен ломать вьюер.
  }
  const firstInstance = displaySet => displaySet?.instances?.[0] ?? displaySet?.instance ?? displaySet;
  // ImageType есть только у изображений; у SR вместо него пусто. Проверка
  // идёт до первого совпадения: у серии из сотен срезов тип один и тот же.
  const isService = displaySet => {
    if (!displaySet) return false;
    if (serviceModalities.has(String(firstInstance(displaySet)?.Modality ?? '').toUpperCase())) {
      return true;
    }
    const instances = displaySet.instances?.length ? displaySet.instances
      : [displaySet.instance ?? displaySet];
    return instances.some(instance => (Array.isArray(instance?.ImageType) ? instance.ImageType : [])
      .some(type => serviceImageTypes.has(String(type).trim().toUpperCase())));
  };
  const hidden = displaySet => enabled && isService(displaySet);
  const notify = () => {
    for (const listener of listeners) {
      try {
        listener();
      } catch (error) {
        console.warn('KDDV: подписчик фильтра серий упал', error);
      }
    }
  };
  window.__kddvSeriesFilter = {
    hidden,
    isService,
    enabled: () => enabled,
    setEnabled: value => {
      enabled = Boolean(value);
      try {
        localStorage.setItem(storageKey, JSON.stringify({hideService: enabled}));
      } catch (error) {
        console.warn('KDDV: фильтр серий не сохранён', error);
      }
      notify();
    },
    toggle: () => window.__kddvSeriesFilter.setEnabled(!enabled),
    subscribe: listener => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
})();

// Клавиши, которые принадлежат окну, а не вьюеру: свежий старт (F5 или
// Ctrl+Shift+R — как перезагрузка страницы в браузере) и выбор файлов на
// экране загрузки (1 — files/ZIP, 2 — папки). Меню Electron снято целиком
// (desktop/main.js), акселераторов в окне нет, поэтому обработчик на документе
// здесь единственный. Оба обработчика живут вне onModeEnter: до открытия
// исследования режима вьюера ещё нет.
(function localWindowKeys() {
  const reloadToLoadScreen = () => {
    // Адрес '/' — это экран загрузки. Перезагружается тот же документ, поэтому
    // набор файлов в памяти страницы пропадает: со вьюера уходим на '/', а не
    // повторяем текущий адрес, иначе /viewer без данных показал бы пустое окно.
    if (/^\/+$/.test(window.location.pathname) && !window.location.search) {
      window.location.reload();
    } else {
      window.location.assign('/');
    }
  };
  const loadTargets = {'1': 'files', '2': 'folders'};
  // Поля ввода не перебиваем, но сам файловый input — не поле ввода: после
  // пикера фокус остаётся на нём, и вторая клавиша иначе бы не дошла.
  const typing = target => Boolean(target?.closest?.(
    'input:not([type="file"]), textarea, select, [contenteditable]:not([contenteditable="false"])'));
  const onKeyDown = event => {
    if (event.isComposing) return;
    const reloadChord = (event.ctrlKey || event.metaKey) && event.shiftKey &&
      event.code === 'KeyR' && !event.altKey;
    if (event.key === 'F5' || reloadChord) {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) reloadToLoadScreen();
      return;
    }
    if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey || event.repeat) return;
    const target = loadTargets[event.key];
    if (!target || typing(event.target)) return;
    // Кнопки импортёра (патч getLoadButton в apply-local-compatibility.py)
    // несут data-kddv-load, а пикер файлов открывает скрытый input: keydown —
    // это и есть жест пользователя, которого требует диалог.
    const input = document.querySelector(`[data-kddv-load="${target}"] input[type="file"]`);
    if (!input) return; // вьюер открыт, экрана загрузки нет
    event.preventDefault();
    event.stopImmediatePropagation();
    input.click();
  };
  document.addEventListener('keydown', onKeyDown, true);
})();
