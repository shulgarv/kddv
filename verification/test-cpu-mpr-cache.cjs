// Run with the extracted synthetic directory from make-large-volume-fixture.py
// (341 slices, at least 1024x1024 to exceed the cache budget while scrolling).
// KDDV_TEST_URL defaults to http://127.0.0.1:3000.
const { chromium } = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const origin = process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000';
const fixture = process.argv[2];
const maxBytes = 48 * 1024 * 1024;

(async () => {
  assert.ok(fixture, 'pass the synthetic DICOM directory');
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium', args: [
    '--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader',
  ]});
  try {
    const page = await browser.newPage({viewport: {width: 1280, height: 850}});
    const errors = [], external = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/*', route => {
      const url = route.request().url();
      if (/^https?:/.test(url) && !url.startsWith(origin + '/')) {
        external.push(url);
        return route.abort();
      }
      return route.continue();
    });
    await page.route('**/app-config.js', async route => {
      const response = await route.fetch();
      await route.fulfill({response, body: await response.text() + `
        const cfg = window.config.modesConfiguration['@ohif/mode-longitudinal'].initToolGroups;
        const apply = cfg.$apply;
        cfg.$apply = initialize => {
          const configured = apply(initialize);
          return function (ctx) {
            window.__cpuMprTest = { services: ctx.servicesManager.services,
              cs: ctx.extensionManager.getModuleEntry('@ohif/extension-cornerstone.utilityModule.common')
                .exports.getCornerstoneLibraries().cornerstone };
            return configured.call(this, ctx);
          };
        };
      `});
    });
    await page.goto(origin + '/localbasic', {waitUntil:'domcontentloaded'});
    await page.locator('input[webkitdirectory]').setInputFiles(fixture);
    await page.waitForFunction(() => {
      const s = window.__cpuMprTest?.services;
      const id = s?.viewportGridService.getState().activeViewportId;
      return s?.cornerstoneViewportService.getCornerstoneViewport(id)?.getCornerstoneImage?.()?.columns >= 1024;
    }, null, {timeout: 65000});
    assert.equal(await page.evaluate(() => window.__ohifLocalImportSummary?.failed), 0);
    await page.keyboard.press('F7');
    const ids = ['mprc-axial', 'mprc-sagittal', 'mprc-coronal'];
    await page.waitForFunction(ids => ids.every(id => window.__cpuMprTest.services.cornerstoneViewportService
      .getCornerstoneViewport(id)?.getCornerstoneImage?.()?.imageId?.startsWith('kddv-mpr:')), ids, {timeout: 90000});
    const settle = () => page.waitForTimeout(600);
    await settle();
    const snapshot = () => page.evaluate(ids => {
      const {cs, services} = window.__cpuMprTest;
      const cache = [...cs.cache._imageCache.entries()].filter(([id, e]) => id.startsWith('kddv-mpr:') && e.loaded);
      const panes = ids.map(id => {
        const viewport = services.cornerstoneViewportService.getCornerstoneViewport(id);
        const image = viewport.getCornerstoneImage();
        const {x, y, width, height} = viewport.element.getBoundingClientRect();
        return {imageId: image.imageId, index: Number(image.imageId.split(':').at(-1)),
          cached: cs.cache.isLoaded(image.imageId), x: x + width / 2, y: y + height / 2,
          window: viewport.getProperties().voiRange};
      });
      return {images:cache.map(([id]) => id), bytes:cache.reduce((sum, [, e]) => sum + e.sizeInBytes, 0), panes};
    }, ids);
    const initial = await snapshot();
    assert.equal(initial.images.length, 3, 'idle F7 must not prefetch every stack');
    const sag = initial.panes[1];
    // Keep an unrelated request in the actual pool while the scroll wrapper
    // runs synchronously. The queue is shared with other panels and volumes.
    const unrelatedPreserved = await page.evaluate(id => {
      const {cs, services} = window.__cpuMprTest;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(id);
      const pool = cs.imageLoadPoolManager.requestPool.thumbnail;
      const priority = 900001;
      const sentinel = {additionalDetails:{imageId:'synthetic-unrelated-viewport'}};
      pool[priority] = [sentinel];
      try {
        viewport.scroll(0, false);
        return pool[priority].includes(sentinel);
      } finally { delete pool[priority]; }
    }, ids[1]);
    assert.ok(unrelatedPreserved, 'scroll must not discard a request from another viewport');
    const waitForSlice = index => page.waitForFunction(([id,index]) => {
      const v = window.__cpuMprTest.services.cornerstoneViewportService.getCornerstoneViewport(id);
      return Number(v?.getCornerstoneImage?.()?.imageId?.split(':').at(-1)) === index;
    }, [ids[1], index], {timeout: 8000});
    const report = [];
    const check = (phase, state) => {
      assert.ok(state.bytes <= maxBytes, `${phase}: derived cache grew to ${state.bytes} bytes`);
      assert.ok(state.panes.every(p => p.cached), `${phase}: evicted a visible image`);
      for (const i of [0,2]) assert.equal(state.panes[i].imageId, initial.panes[i].imageId, `${phase}: other plane changed`);
      assert.deepEqual(state.panes[1].window, sag.window, `${phase}: window changed`);
      report.push({phase, planes: state.images.length, bytes: state.bytes, slice: state.panes[1].index});
    };
    await page.mouse.move(sag.x, sag.y);
    await page.mouse.wheel(0,120);
    await waitForSlice(sag.index + 1);
    await settle();
    const first = await snapshot();
    const predictedId = first.panes[1].imageId.replace(/:\d+$/, ':' + (sag.index + 2));
    assert.ok(first.images.includes(predictedId), 'the next plane should be warmed after the first wheel step');
    assert.ok(first.images.length <= 7, 'lookahead is at most three planes');
    const sweep = async direction => {
      for (let i=0; i<96; i++) await page.mouse.wheel(0, direction * 120);
    };
    const next = sag.index + 1 + 96;
    await sweep(1);
    await waitForSlice(next);
    await settle();
    check('forward', await snapshot());
    await sweep(-1);
    await waitForSlice(sag.index + 1);
    await settle();
    check('reverse', await snapshot());
    await page.keyboard.press('b');
    await page.mouse.down();
    await page.mouse.move(sag.x, sag.y + 115, {steps: 16});
    await page.mouse.up();
    await page.waitForFunction(([id,index]) => {
      const v = window.__cpuMprTest.services.cornerstoneViewportService.getCornerstoneViewport(id);
      const value = Number(v?.getCornerstoneImage?.()?.imageId?.split(':').at(-1));
      return Number.isFinite(value) && value !== index;
    }, [ids[1],sag.index + 1], {timeout: 8000});
    await settle();
    check('drag', await snapshot());
    assert.deepEqual(errors, []);
    assert.deepEqual(external, []);
    console.log(JSON.stringify({result: 'PASS', initialPlanes: initial.images.length, report}));
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
