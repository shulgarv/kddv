// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright node verification/test-3d-hotkey.cjs <mpr-folder>
// F4 opens the shipped volume3d renderer as a single 3D viewport; F2 still
// returns to MPR from there. Scrolling keys must stay quiet in a 3D viewport.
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
    page.on('console', message => {
      if (message.type() === 'error') errors.push(message.text());
    });
    page.on('request', request => {
      if (/^https?:/.test(request.url()) && !request.url().startsWith('http://127.0.0.1:3000/')) {
        external.push(request.url());
      }
    });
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
      if (viewport?.getImageIds?.().length !== 64) return false;
      // Switching the layout destroys the viewport; doing that mid-render makes
      // cornerstone log a "destroyed viewport" warning, so wait for pixels.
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

    const viewportTypes = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      return [...state.viewports.keys()].map(id => {
        const viewport = services.cornerstoneViewportService.getCornerstoneViewport(id);
        return {id, type: viewport?.type, toolGroup: state.viewports.get(id).viewportOptions.toolGroupId};
      });
    });

    await page.keyboard.press('F4');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      if (state.viewports.size !== 1) return false;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId);
      return ['volume3d', 'volume3D'].includes(viewport?.type);
    }, {}, {timeout: 20000});
    const opened = await viewportTypes();
    assert.equal(opened.length, 1, 'F4 must open exactly one viewport');
    assert.equal(opened[0].toolGroup, 'volume3d', '3D viewport must use the volume3d tool group');

    // TrackballRotate is the primary tool in the volume3d group: dragging must
    // change the rendering, which also proves the volume actually drew.
    const pixels = () => page.evaluate(() => {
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
    });
    await page.waitForTimeout(1500);
    const before = await pixels();
    const box = await page.locator('[data-cy="viewport-pane"]').first().boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 120, box.y + box.height / 2 + 60, {steps: 10});
    await page.mouse.up();
    await page.waitForTimeout(400);
    assert.notEqual(await pixels(), before, 'dragging must rotate the 3D volume');
    // Scrolling keys must not touch a viewport without slices.
    await page.keyboard.press('j');
    await page.keyboard.press('ArrowDown');
    await page.waitForTimeout(150);

    await page.keyboard.press('F2');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      return state.viewports.size === 3 && [...state.viewports.keys()].every(id =>
        services.cornerstoneViewportService.getCornerstoneViewport(id)?.type === 'orthographic');
    }, {}, {timeout: 20000});

    // Alt+1 leaves the 3D-only layout too: the grid command reuses the pane in
    // the active position, so a volume3d pane had to be rebuilt as a 2D stack.
    await page.keyboard.press('F4');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      return state.viewports.size === 1 && ['volume3d', 'volume3D'].includes(
        services.cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId)?.type);
    }, {}, {timeout: 20000});
    const beforeAlt = await pixels();
    await page.keyboard.press('Alt+1');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      if (state.viewports.size !== 1) return false;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId);
      if (viewport?.type !== 'stack') return false;
      const canvas = viewport.element.querySelector('canvas');
      return canvas?.width > 0 && canvas.height > 0;
    }, {}, {timeout: 20000});
    const left3d = await viewportTypes();
    assert.equal(left3d.length, 1, 'Alt+1 must leave a single pane');
    assert.equal(left3d[0].type, 'stack', 'Alt+1 from 3D must give a 2D stack viewport');
    assert.equal(left3d[0].toolGroup, 'default', 'the 2D pane must use the common tool group');
    const flatPixels = await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const canvas = viewport.element.querySelector('canvas');
      const copy = document.createElement('canvas');
      copy.width = canvas.width;
      copy.height = canvas.height;
      const context = copy.getContext('2d');
      context.drawImage(canvas, 0, 0);
      const data = context.getImageData(0, 0, copy.width, copy.height).data;
      return data.filter((value, index) => index % 4 !== 3 && value > 5).length;
    });
    // The 3D renderer painted a volume; the 2D pane must draw the slice instead.
    assert.ok(flatPixels > 1000, `the pane after Alt+1 is empty (${flatPixels} lit subpixels)`);
    console.log('alt+1 pane', JSON.stringify(left3d[0]), 'lit subpixels', flatPixels, '3D hash', beforeAlt);

    await page.keyboard.press('F4');
    await page.waitForFunction(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const state = services.viewportGridService.getState();
      return state.viewports.size === 1 && ['volume3d', 'volume3D'].includes(
        services.cornerstoneViewportService.getCornerstoneViewport(state.activeViewportId)?.type);
    }, {}, {timeout: 20000});

    await page.screenshot({path: 'verification/kddv-3d.png'});
    assert.deepEqual(errors, []);
    assert.deepEqual(external, []);
    console.log(JSON.stringify({result: 'PASS', viewport: opened[0], backToMpr: true,
      javascriptErrors: errors.length, externalRequests: external.length}));
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error('FAIL:', error.stack);
  process.exitCode = 1;
});
