// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright OHIF_CHROMIUM_PATH=/path/to/brave \
//        [OHIF_BROWSER_GL=1] node verification/test-3d-drag-quality.cjs <mpr-folder>
//
// LOD вращения 3D: TrackballRotateTool в Cornerstone сам умножает шаг
// сэмплирования на rotateSampleDistanceFactor, когда начинается перетаскивание,
// и возвращает исходный на mouseup; KDDV поднимает этот множитель
// (app-config.js, volumeRotateSampleFactor), потому что стоковый 2 на большом
// объёме оставляет кадры длинными. Проверяем: множитель применён, во время
// вращения шаг именно во столько раз грубее, после отпускания возвращается
// точно, а кадр при этом меняется — то есть объём действительно повернулся.
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const fixture = process.argv[2] || '/tmp/kddv-fixtures/mpr';
// Должен совпадать с volumeRotateSampleFactor в app-config.js.
const expectedFactor = 4;

// Шаг сэмплирования активной 3D-панели и множитель самого инструмента.
const state = () => {
  const services = window.__ohifTestContext.servicesManager.services;
  const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
    services.viewportGridService.getState().activeViewportId);
  const mapper = viewport.getDefaultActor?.()?.actor?.getMapper?.();
  const rotate = services.toolGroupService.getToolGroup('volume3d')?.getToolInstance('TrackballRotate');
  return {sample: mapper?.getSampleDistance?.(), factor: rotate?.configuration?.rotateSampleDistanceFactor};
};

const pixels = () => {
  const services = window.__ohifTestContext.servicesManager.services;
  const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
    services.viewportGridService.getState().activeViewportId);
  const canvas = viewport.element.querySelector('canvas');
  const copy = document.createElement('canvas');
  copy.width = canvas.width;
  copy.height = canvas.height;
  const context = copy.getContext('2d');
  context.drawImage(canvas, 0, 0);
  let hash = 2166136261;
  for (const byte of context.getImageData(0, 0, copy.width, copy.height).data) {
    hash = Math.imul(hash ^ byte, 16777619);
  }
  return hash >>> 0;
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
    page.on('console', message => {
      if (message.type() === 'error') errors.push(message.text());
    });
    // Expose the live services without touching the shipped config.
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
    await page.goto('http://127.0.0.1:3000/localbasic', {waitUntil: 'networkidle'});
    await page.locator('input[webkitdirectory]').setInputFiles(fixture);
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext?.servicesManager.services;
      const viewport = services?.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      return viewport?.getImageIds?.().length === 64;
    }, {}, {timeout: 30000});

    await page.keyboard.press('F4');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      if (state.viewports.size !== 1) return false;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId);
      return ['volume3d', 'volume3D'].includes(viewport?.type);
    }, {}, {timeout: 20000});
    await page.waitForTimeout(2000);

    const idleState = await page.evaluate(state);
    const idle = idleState.sample;
    assert.ok(idle > 0, 'у 3D-панели должен быть шаг сэмплирования');
    assert.equal(idleState.factor, expectedFactor,
      'F4 должен поднять rotateSampleDistanceFactor у TrackballRotateTool');
    const before = await page.evaluate(pixels);

    const box = await page.locator('[data-cy="viewport-pane"]').first().boundingBox();
    const centre = {x: box.x + box.width / 2, y: box.y + box.height / 2};
    await page.mouse.move(centre.x, centre.y);

    // Первое вращение: инструмент включает грубый шаг, отдаёт точный обратно.
    await page.mouse.down();
    await page.mouse.move(centre.x + 30, centre.y + 15, {steps: 5});
    await page.waitForTimeout(200);
    const coarse = (await page.evaluate(state)).sample;
    assert.equal(coarse, idle * expectedFactor,
      `во время вращения шаг должен быть в ${expectedFactor} раза грубее: ${idle} -> ${coarse}`);
    await page.mouse.up();
    await page.waitForTimeout(400);
    assert.equal((await page.evaluate(state)).sample, idle,
      'после отпускания шаг должен вернуться к исходному');

    // Второе вращение: кадр обязан измениться, иначе мы проверяли пустой вид.
    await page.mouse.down();
    await page.mouse.move(centre.x + 140, centre.y + 70, {steps: 10});
    await page.waitForTimeout(200);
    assert.equal((await page.evaluate(state)).sample, idle * expectedFactor,
      'на повторном вращении шаг снова грубеет');
    await page.mouse.up();
    await page.waitForTimeout(500);
    assert.equal((await page.evaluate(state)).sample, idle, 'шаг возвращается и на втором вращении');
    assert.notEqual(await page.evaluate(pixels), before, 'вращение должно менять кадр');

    assert.deepEqual(errors, [], 'ошибки страницы');
    console.log('PASS: 3D вращается с шагом x' + expectedFactor + ' и возвращает точный кадр');
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error('FAIL: ' + error.message);
  process.exit(1);
});
