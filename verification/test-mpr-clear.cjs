// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright node verification/test-mpr-clear.cjs <mpr-folder>
// The right-rail trash removes every measurement in one click, collapsed and
// expanded, and Undo brings them back. (Slab/MIP gestures were removed with the
// j/k scroll keys, so only the clear path is guarded here.)
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const fixture = process.argv[2] || '/tmp/kddv-fixtures/mpr';

(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium',
    args: process.env.OHIF_BROWSER_GL === '1'
      ? ['--disable-dev-shm-usage', '--use-gl=angle', '--use-angle=gl']
      : ['--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });
  try {
    const page = await browser.newPage({viewport: {width: 1400, height: 1000}});
    const errors = [], external = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => {
      if (/^https?:/.test(request.url()) && !request.url().startsWith('http://127.0.0.1:3000/')) {
        external.push(request.url());
      }
    });
    // Expose services and the two stores the clear command touches.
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
    await page.route('**/89.bundle.195151dd43a14c57.js', async route => {
      const response = await route.fetch();
      const body = await response.text();
      const marker = 'const connectMeasurementServiceToTools = ({';
      assert.ok(body.includes(marker));
      await route.fulfill({response, body: body.replace(marker,
        'window.__ohifAnnotations = dist_esm.annotation;\n' + marker)});
    });
    await page.route('**/3760.bundle.bc58ee8705a94523.js', async route => {
      const response = await route.fetch();
      const body = await response.text();
      const marker = '  return /*#__PURE__*/react.createElement(TrackedMeasurementsContext.Provider';
      assert.ok(body.includes(marker));
      await route.fulfill({response, body: body.replace(marker,
        '  window.__ohifTracking = trackedMeasurements;\n' + marker)});
    });
    await page.goto('http://127.0.0.1:3000/localbasic', {waitUntil: 'networkidle'});
    await page.locator('input[webkitdirectory]').setInputFiles(fixture);
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext?.servicesManager.services;
      const viewport = services?.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      if (viewport?.getImageIds?.().length !== 64) return false;
      // F2 replaces the stack viewport; destroying one that is still drawing
      // logs a "destroyed" warning, so wait for real pixels first.
      const canvas = viewport.element.querySelector('canvas');
      if (!canvas?.width || !canvas.height) return false;
      const copy = document.createElement('canvas');
      copy.width = canvas.width;
      copy.height = canvas.height;
      const context = copy.getContext('2d');
      context.drawImage(canvas, 0, 0);
      return context.getImageData(0, 0, copy.width, copy.height).data.some(
        (value, index) => index % 4 !== 3 && value > 5);
    }, {}, {timeout: 30000});

    const command = name => page.evaluate(name =>
      window.__ohifTestContext.commandsManager.runCommand(name), name);
    const center = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const id = services.viewportGridService.getState().activeViewportId;
      const rect = services.cornerstoneViewportService.getCornerstoneViewport(id)
        .element.getBoundingClientRect();
      return {x: rect.x + rect.width / 2, y: rect.y + rect.height / 2};
    });
    const measurements = () => page.evaluate(() =>
      window.__ohifTestContext.servicesManager.services.measurementService.getMeasurements().length);
    const drawLength = async () => {
      const v = await center();
      await page.keyboard.press('Shift+d');
      await page.mouse.move(v.x - 40, v.y + 50);
      await page.mouse.down();
      await page.mouse.move(v.x + 40, v.y + 50, {steps: 8});
      await page.mouse.up();
      await page.waitForFunction(() => window.__ohifTestContext.servicesManager.services
        .measurementService.getMeasurements().length > 0);
    };

    await page.keyboard.press('F2');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      return state.viewports.size === 3 && [...state.viewports.keys()].every(id =>
        services.cornerstoneViewportService.getCornerstoneViewport(id)?.getNumberOfSlices?.() === 64);
    });

    const clear = page.getByRole('button', {name: 'Удалить все измерения', exact: true});
    assert.equal(await clear.count(), 1, 'Right rail must have a clear button');
    assert.equal(await clear.isDisabled(), true, 'Clear starts disabled without measurements');
    await drawLength();
    assert.equal(await clear.isEnabled(), true);

    // Tracked mode is off (`measurementTrackingMode: 'none'`), so the panel
    // keeps no study context; the command still clears measurements.
    await page.waitForFunction(() => window.__ohifTracking.context.trackedStudy !== undefined);
    const ids = await page.evaluate(() => window.__ohifTestContext.servicesManager.services
      .measurementService.getMeasurements().map(measurement => measurement.uid));
    await clear.click();
    assert.equal(await page.getByRole('dialog').count(), 0, 'Clear must not open a dialog');
    assert.equal(await measurements(), 0);
    assert.equal(await page.evaluate(ids => ids.some(id => window.__ohifAnnotations.state.getAnnotation(id)), ids),
      false, 'Annotations must be removed with their measurements');
    await command('undo');
    await page.waitForFunction(() => window.__ohifTestContext.servicesManager.services
      .measurementService.getMeasurements().length > 0);
    await command('redo');
    await page.waitForFunction(() => window.__ohifTestContext.servicesManager.services
      .measurementService.getMeasurements().length === 0);
    await command('undo');
    await page.waitForFunction(() => window.__ohifTestContext.servicesManager.services
      .measurementService.getMeasurements().length > 0);

    await page.locator('[data-cy=trackedMeasurements-btn]').click();
    await clear.click();
    assert.equal(await clear.isDisabled(), true, 'Clear must work with the expanded sidebar too');
    assert.equal(await measurements(), 0);

    assert.deepEqual(errors, []);
    assert.deepEqual(external, []);
    console.log(JSON.stringify({result: 'PASS', expandedMpr: true, oneClickClearCollapsedAndExpanded: true,
      undoRedo: true, javascriptErrors: errors.length, externalRequests: external.length}));
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error('FAIL:', error.stack);
  process.exitCode = 1;
});
