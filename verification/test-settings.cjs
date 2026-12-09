// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright node test-settings.cjs <synthetic-folder>
//
// Covers what the F12 settings window and the keys around it changed:
//   - a W/C preset applies its own window/centre, and the stock 1/2/3/4
//     bindings are gone (one preset list, not two);
//   - the key recorded in the dialog takes effect and is stored in
//     localStorage, which is what survives a restart;
//   - Ctrl+H moves the image left, i.e. the image travels with the key;
//   - key and right-button zoom in measure mode keep the voxel under the
//     ruler centre on the same pixel; outside it, dragging keeps the pointer anchor;
//   - the pointer disappears after the configured pause and comes back on move.
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const fixture = process.argv[2];
const PRESET_KEY = 'kddv.settings.v1';
const SEEDED = {
  speeds: {
    scrollStart: 120, scrollRepeat: 30, rulerMove: 8, rulerTurn: 5, panStep: 24, cursorHide: 300,
  },
  windowLevels: [
    // No key on purpose: 1 must then stay unbound, not fall back to the
    // bundle's CT preset.
    {name: 'Мягкие ткани', window: 400, center: 40, key: ''},
    {name: 'Лёгкие', window: 1500, center: -600, key: '2'},
    {name: 'Кости', window: 2500, center: 480, key: '3'},
    {name: 'Ангио', window: 600, center: 300, key: '4'},
    {name: 'Тест', window: 200, center: 100, key: '5'},
  ],
};

(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium',
    args: process.env.OHIF_BROWSER_GL === '1'
      ? ['--disable-dev-shm-usage', '--use-gl=angle', '--use-angle=gl']
      : ['--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });
  try {
    const page = await browser.newPage({viewport: {width: 1400, height: 1000}});
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    // Expose the services to the test; the mode itself still initialises normally.
    await page.route('**/app-config.js', async route => {
      const response = await route.fetch();
      const source = await response.text();
      await route.fulfill({response, body: source + `
        const config = window.config.modesConfiguration['@ohif/mode-longitudinal'].initToolGroups;
        const apply = config.$apply;
        config.$apply = initialize => {
          const configured = apply(initialize);
          return function (context) {
            window.__ohifTestContext = context;
            return configured.call(this, context);
          };
        };
      `});
    });
    // Seed once: a reload has to see what the first load wrote, not this seed.
    await page.addInitScript(seed => {
      if (localStorage.getItem('kddv.settings.v1')) return;
      localStorage.setItem('kddv.settings.v1', JSON.stringify(seed));
    }, SEEDED);

    const importFixture = async () => {
      await page.locator('input[webkitdirectory]').setInputFiles(fixture);
      await page.waitForFunction(() => {
        const services = window.__ohifTestContext?.servicesManager.services;
        const viewport = services?.cornerstoneViewportService.getCornerstoneViewport(
          services.viewportGridService.getState().activeViewportId);
        if (viewport?.getImageIds?.().length !== 64) return false;
        const canvas = viewport.element.querySelector('canvas');
        if (!canvas?.width || !canvas.height) return false;
        const copy = document.createElement('canvas');
        copy.width = canvas.width; copy.height = canvas.height;
        const context = copy.getContext('2d');
        context.drawImage(canvas, 0, 0);
        return context.getImageData(0, 0, copy.width, copy.height).data.some(
          (value, index) => index % 4 !== 3 && value > 5);
      }, {}, {timeout: 30000});
      await page.evaluate(() => new Promise(resolve =>
        requestAnimationFrame(() => requestAnimationFrame(resolve))));
    };
    const voi = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      return viewport.getProperties().voiRange;
    });
    const expectedVoi = ({window: width, center}) => ({lower: center - width / 2, upper: center + width / 2});
    const assertVoi = async (preset, message) => {
      const {lower, upper} = expectedVoi(preset);
      const {voiRange} = {voiRange: await voi()};
      // Cornerstone may answer with the width/centre pair rounded to integers.
      assert.ok(Math.abs(voiRange.lower - lower) < 2 && Math.abs(voiRange.upper - upper) < 2,
        `${message}: expected ${lower}..${upper}, got ${voiRange.lower}..${voiRange.upper}`);
    };
    const storedSettings = () => page.evaluate(key => JSON.parse(localStorage.getItem(key)), PRESET_KEY);

    await page.goto(new URL('/localbasic', process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000').href,
      {waitUntil: 'networkidle'});
    await importFixture();

    // W/C presets: a key from the settings applies its own numbers...
    await page.keyboard.press('5');
    await assertVoi(SEEDED.windowLevels[4], 'seeded preset key 5');
    // ...and the stock bindings are filtered out, so 1 no longer jumps to the
    // bundle's CT preset while the settings say otherwise.
    await page.keyboard.press('1');
    await assertVoi(SEEDED.windowLevels[4], 'stock key 1 must be gone');

    // Panning: the image travels with the key, so Ctrl+H must move it left.
    const geometry = await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const rect = viewport.element.getBoundingClientRect();
      window.__panProbe = viewport.canvasToWorld([rect.width / 2, rect.height / 2]);
      return {width: rect.width, height: rect.height};
    });
    await page.keyboard.down('Control');
    await page.keyboard.press('h');
    await page.keyboard.up('Control');
    const panned = await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      return viewport.worldToCanvas(window.__panProbe);
    });
    assert.ok(panned[0] < geometry.width / 2 - 4,
      `Ctrl+H must move the image left: probe went to x=${panned[0]}, centre ${geometry.width / 2}`);

    // Measure mode: zoom has to pin the voxel under the ruler centre.
    await page.keyboard.press('d');
    await page.keyboard.press('j');
    await page.keyboard.press('j');
    await page.keyboard.press('l');
    const rulerAnchor = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const canvas = viewport.element.querySelector('canvas');
      const rect = canvas.getBoundingClientRect();
      // sample the displayed crosshair, not the mouse-down point or pane centre
      const circle = document.querySelector('[data-cy="kddv-ruler"] circle');
      const point = [Number(circle.getAttribute('cx')), Number(circle.getAttribute('cy'))];
      return {point, world: viewport.canvasToWorld(point), scale: viewport.getCamera().parallelScale,
        mouse: {x: Math.round(rect.left + rect.width * 0.3), y: Math.round(rect.top + rect.height * 0.35)},
        measure: document.documentElement.dataset.kddvMeasure !== undefined};
    });
    await page.waitForFunction(() => {
      const ruler = document.querySelector('[data-cy="kddv-ruler"]');
      const circle = ruler?.querySelector('circle');
      return circle && Number(circle.getAttribute('cx')) === ruler.getBoundingClientRect().width / 2 + 8;
    });
    const before = await rulerAnchor();
    assert.ok(before.measure, 'D must enter measure mode');
    await page.keyboard.down('z');
    await page.keyboard.press('k');
    await page.keyboard.up('z');
    const after = await rulerAnchor();
    assert.notEqual(after.scale, before.scale, 'Z+K must change the scale');
    const drift = (a, b) => Math.hypot(...a.map((value, index) => value - b[index]));
    assert.ok(drift(after.world, before.world) < 0.01, 'Z+K must pin the ruler centre');
    const rightDrag = async ({x, y}, dy) => {
      await page.mouse.move(x, y);
      await page.mouse.down({button: 'right'});
      await page.mouse.move(x, y + dy, {steps: 8});
      await page.mouse.up({button: 'right'});
    };
    for (const dy of [90, -90]) {
      const start = await rulerAnchor();
      await rightDrag(start.mouse, dy);
      const end = await rulerAnchor();
      assert.ok(dy > 0 ? end.scale < start.scale : end.scale > start.scale,
        'right drag must retain the native zoom direction');
      assert.deepEqual(end.point, start.point, 'right drag must not move the ruler');
      const mm = drift(end.world, start.world);
      assert.ok(mm < 0.01, `right drag must pin the ruler centre, drifted ${mm} mm`);
    }
    await page.keyboard.press('d');
    const pointerAnchor = ({x, y}) => page.evaluate(({x, y}) => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const {left, top} = viewport.canvas.getBoundingClientRect();
      return {world: viewport.canvasToWorld([x - left, y - top]), scale: viewport.getCamera().parallelScale};
    }, {x, y});
    const normalStart = await pointerAnchor(before.mouse);
    await rightDrag(before.mouse, 90);
    const normalEnd = await pointerAnchor(before.mouse);
    assert.ok(normalEnd.scale < normalStart.scale, 'right drag outside D must still zoom');
    assert.ok(drift(normalStart.world, normalEnd.world) < 0.01, 'normal right drag must use the pointer anchor');

    // Settings window: rows come from the stored list, capture re-keys a preset.
    await page.keyboard.press('F12');
    await page.waitForSelector('[data-cy="kddv-settings"]');
    assert.equal(await page.getByRole('checkbox', {name: 'Записывать диагностический журнал'}).count(),
      0, 'a browser tab has no desktop log file');
    const keyButton = index => page.evaluate(index => {
      const row = [...document.querySelectorAll('[data-cy="kddv-settings"] input[aria-label]')]
        .find(input => input.getAttribute('aria-label') === `Ширина окна ${index}`)?.parentElement;
      return row?.querySelectorAll('button')[0]?.textContent ?? null;
    }, index);
    assert.equal(await keyButton(5), '5', 'the seeded preset must be listed with its key');

    // Speeds: the slider and the number field are two faces of one value, so a
    // drag has to reach localStorage and a typed number outside the range has
    // to be clamped back to it.
    const panSlider = '[data-cy="kddv-settings"] input[aria-label="Панорамирование: Шаг сдвига, ползунок"]';
    const panField = '[data-cy="kddv-settings"] input[aria-label="Панорамирование: Шаг сдвига, px"]';
    await page.locator(panSlider).fill('60');
    await page.locator(panSlider).dispatchEvent('input');
    assert.equal(await page.locator(panField).inputValue(), '60', 'the field must follow the slider');
    assert.equal((await storedSettings()).speeds.panStep, 60, 'a slider drag must be stored');
    await page.locator(panField).fill('999');
    await page.locator(panField).dispatchEvent('change');
    assert.equal(await page.locator(panField).inputValue(), '120', 'a typed number must be clamped');
    assert.equal((await storedSettings()).speeds.panStep, 120, 'the clamped value must be stored');
    await page.click('[data-cy="kddv-settings"] input[aria-label="Ширина окна 3"]');
    await page.evaluate(() => {
      const row = [...document.querySelectorAll('[data-cy="kddv-settings"] input[aria-label]')]
        .find(input => input.getAttribute('aria-label') === 'Ширина окна 3').parentElement;
      row.querySelectorAll('button')[0].click();
    });
    await page.keyboard.press('7');
    assert.equal(await keyButton(3), '7', 'the captured key must be shown');
    const captured = await storedSettings();
    assert.equal(captured.windowLevels[2].key, '7', 'the captured key must be stored');
    await page.keyboard.press('Escape');
    await page.waitForSelector('[data-cy="kddv-settings"]', {state: 'detached'});

    // The new key works and the old one is free.
    await page.keyboard.press('Space');
    await page.keyboard.press('7');
    await assertVoi(SEEDED.windowLevels[2], 'captured key 7');
    await page.keyboard.press('Space');
    await page.keyboard.press('3');
    assert.notDeepEqual(await voi(), expectedVoi(SEEDED.windowLevels[2]),
      'key 3 must not apply the preset it no longer names');

    // Direction: the F12 checkbox turns Ctrl+H from "the image travels left"
    // into "the camera travels left".
    const probe = async () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const rect = viewport.element.getBoundingClientRect();
      window.__panProbe = viewport.canvasToWorld([rect.width / 2, rect.height / 2]);
      return {width: rect.width, height: rect.height};
    });
    const where = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      return viewport.worldToCanvas(window.__panProbe);
    });
    const panLeft = async () => {
      await page.keyboard.down('Control');
      await page.keyboard.press('h');
      await page.keyboard.up('Control');
      return where();
    };
    await page.keyboard.press('F12');
    await page.waitForSelector('[data-cy="kddv-settings"]');
    const invertBox = '[data-cy="kddv-settings"] input[aria-label="Панорамирование: инвертировать направление"]';
    await page.locator(invertBox).check();
    assert.equal((await storedSettings()).panInvert, true, 'the checkbox must be stored');
    await page.keyboard.press('Escape');
    await page.waitForSelector('[data-cy="kddv-settings"]', {state: 'detached'});
    const invertedGeometry = await probe();
    const invertedPosition = await panLeft();
    assert.ok(invertedPosition[0] > invertedGeometry.width / 2 + 4,
      `with the inversion on, Ctrl+H must push the image right: probe went to x=${invertedPosition[0]}`);

    // Pointer: hidden after the seeded 300 ms of stillness, back on movement.
    await page.mouse.move(600, 400);
    await page.waitForTimeout(700);
    const idle = await page.evaluate(() => document.documentElement.dataset.kddvCursor);
    assert.equal(idle, 'idle', 'the pointer must hide after the idle delay');
    await page.mouse.move(620, 420);
    const awake = await page.evaluate(() => document.documentElement.dataset.kddvCursor);
    assert.equal(awake, undefined, 'mouse movement must bring the pointer back');

    // Persistence: a fresh load reads the same list out of localStorage.
    await page.reload({waitUntil: 'networkidle'});
    assert.equal((await storedSettings()).windowLevels[2].key, '7', 'settings must survive a reload');
    await importFixture();
    await page.keyboard.press('F12');
    await page.waitForSelector('[data-cy="kddv-settings"]');
    assert.equal(await keyButton(3), '7', 'the reloaded page must list the stored key');
    await page.keyboard.press('Escape');
    await page.waitForSelector('[data-cy="kddv-settings"]', {state: 'detached'});

    // F1 lists the same presets with the keys that are actually in force.
    await page.keyboard.press('F1');
    await page.waitForSelector('[data-cy="kddv-hotkeys"]');
    const hotkeysText = await page.locator('[data-cy="kddv-hotkeys"]').innerText();
    assert.match(hotkeysText, /W\/C: Кости\s+7/, 'F1 must list the preset with its key');
    await page.keyboard.press('Escape');

    assert.deepEqual(errors, [], `page errors: ${errors.join(' | ')}`);
    console.log('test-settings: ok');
  } finally {
    await browser.close();
  }
})();
