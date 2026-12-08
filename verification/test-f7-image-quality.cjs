// Real F7 rendering and wheel input. Use the synthetic mpr-slab directory from
// make-import-fixtures.py, or a ZIP with contrast and distinct neighbouring slices.
// OHIF_PLAYWRIGHT_PATH=… OHIF_CHROMIUM_PATH=… KDDV_TEST_URL=… node verification/test-f7-image-quality.cjs <dir|zip>
const assert = require('node:assert/strict');
const fs = require('node:fs');
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');

const origin = new URL(process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000').origin;
const planes = ['axial', 'sagittal', 'coronal'];
const ids = planes.map(plane => `mprc-${plane}`);
const timeout = 60000;

async function run(page, fixture) {
  const pageErrors = [], external = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (/^https?:$/.test(url.protocol) && url.origin !== origin) {
      external.push(url.origin);
      return route.abort();
    }
    return route.continue();
  });
  // Expose services and listen to the real events; don't change the loader,
  // the app's error handlers, or the renderer under test.
  await page.route('**/app-config.js', async route => {
    const response = await route.fetch();
    await route.fulfill({response, body: await response.text() + `
      const f7Groups = window.config.modesConfiguration['@ohif/mode-longitudinal'].initToolGroups;
      const f7Apply = f7Groups.$apply;
      f7Groups.$apply = initialize => {
        const configured = f7Apply(initialize);
        return function(ctx) {
          const cs = ctx.extensionManager.getModuleEntry('@ohif/extension-cornerstone.utilityModule.common')
            .exports.getCornerstoneLibraries().cornerstone;
          const services = ctx.servicesManager.services;
          const viewport = id => services.cornerstoneViewportService.getCornerstoneViewport(id);
          const frames = {}, errors = {};
          window.__f7Test = {cs, services, viewport, frames, errors};
          cs.eventTarget.addEventListener(cs.Enums.Events.IMAGE_LOAD_ERROR, ({detail}) => {
            if (detail?.imageId?.startsWith('kddv-mpr:')) {
              const reason = detail.error?.message ?? String(detail.error);
              errors[reason] = (errors[reason] || 0) + 1;
            }
          });
          // IMAGE_RENDERED does not bubble from the dynamically mounted panes.
          document.addEventListener(cs.Enums.Events.IMAGE_RENDERED, ({detail}) => {
            const id = detail?.viewportId;
            if (!id?.startsWith('mprc-')) return;
            const imageId = viewport(id)?.getCornerstoneImage()?.imageId;
            if (!imageId?.startsWith('kddv-mpr:')) return;
            frames[id] = {imageId, serial: (frames[id]?.serial || 0) + 1};
          }, true);
          return configured.call(this, ctx);
        };
      };
    `});
  });
  await page.goto(origin + '/localbasic');
  const input = fs.statSync(fixture).isDirectory()
    ? 'input[webkitdirectory]' : 'input[type=file]:not([webkitdirectory])';
  await page.locator(input).setInputFiles(fixture);
  await page.waitForFunction(() => {
    const probe = window.__f7Test;
    return probe?.viewport(probe.services.viewportGridService.getState().activeViewportId)
      ?.getCornerstoneImage();
  }, undefined, {timeout});
  assert.equal(await page.evaluate(() => window.__ohifLocalImportSummary?.failed), 0);
  const source = await page.evaluate(() => {
    const {cs, services, viewport} = window.__f7Test;
    const imageIds = viewport(services.viewportGridService.getState().activeViewportId).getImageIds();
    const [a, b] = imageIds.slice(0, 2).map(id => cs.metaData.get('imagePlaneModule', id));
    return {columns: a.columns, rows: a.rows, slices: imageIds.length,
      sx: a.columnPixelSpacing, sy: a.rowPixelSpacing,
      sz: Math.abs(a.imagePositionPatient[2] - b.imagePositionPatient[2])};
  });
  await page.keyboard.press('F7');
  const snapshot = (id, index = null, after = 0) => page.waitForFunction(({id, index, after}) => {
    const {cs, viewport, frames} = window.__f7Test;
    const v = viewport(id);
    const image = v?.getCornerstoneImage();
    const frame = frames[id];
    if (!image || !frame || frame.imageId !== image.imageId || frame.serial <= after) return;
    const current = Number(image.imageId.split(':').at(-1));
    if (index !== null && current !== index) return;
    const canvas = v.element.querySelector('canvas');
    const ctx = canvas?.getContext('2d');
    if (!ctx || !canvas.width || !canvas.height) return;
    const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    let min = 255, max = 0, checksum = 0;
    for (let i = 0; i < pixels.length; i += 28) {
      if (!pixels[i + 3] || pixels[i] !== pixels[i + 1] || pixels[i] !== pixels[i + 2]) continue;
      min = Math.min(min, pixels[i]);
      max = Math.max(max, pixels[i]);
      checksum = Math.imul(checksum ^ pixels[i], 16777619);
    }
    const {x, y, width, height} = v.element.getBoundingClientRect();
    const geometry = [image.columns, image.rows, ...v.getImageData().spacing.slice(0, 2)];
    const full = image.imageQualityStatus === cs.Enums.ImageQualityStatus.FULL_RESOLUTION;
    return {index: current, serial: frame.serial, contrast: max - min, checksum, geometry, full,
      x: x + width / 2, y: y + height / 2};
  }, {id, index, after}, {timeout}).then(async handle => {
    const value = await handle.jsonValue();
    await handle.dispose();
    return value;
  });
  const initial = await Promise.all(ids.map(id => snapshot(id)));
  // Several steps in both directions. Allow enough travel to cross a broad
  // constant-intensity band in the 512x512 synthetic CT.
  const maxSteps = Math.max(8, Math.floor(source.columns / 8));
  const shifted = [], restored = [];
  for (const [i, id] of ids.entries()) {
    let state = initial[i], steps = 0;
    // The asymmetric mpr-slab marker lies superior to the middle axial slice.
    // Axial now starts at the superior end, so go backwards to reach it.
    const firstDirection = i === 0 ? -1 : 1;
    await page.mouse.move(state.x, state.y);
    const wheel = async direction => {
      await page.mouse.wheel(0, 120 * direction);
      state = await snapshot(id, state.index + direction, state.serial);
    };
    do {
      await wheel(firstDirection);
      steps++;
    } while (steps < 6 || (steps < maxSteps && state.checksum === initial[i].checksum));
    shifted.push(state);
    for (let step = 0; step < steps; step++) await wheel(-firstDirection);
    restored.push(state);
  }
  assert.deepEqual(await page.evaluate(() => window.__f7Test.errors), {}, 'Cornerstone F7 IMAGE_LOAD_ERROR');
  const geometries = [[source.columns, source.rows, source.sx, source.sy],
    [source.rows, source.slices, source.sy, source.sz], [source.columns, source.slices, source.sx, source.sz]];
  const report = planes.map((plane, i) => {
    const states = [initial[i], shifted[i], restored[i]];
    for (const state of states) {
      assert.deepEqual(state.geometry, geometries[i], `${plane} dimensions and spacing`);
      assert.ok(state.contrast > 16, `${plane} must draw a non-blank image`);
      assert.ok(state.full, `${plane} image must be marked complete`);
    }
    assert.notEqual(shifted[i].checksum, initial[i].checksum, `${plane} canvas did not change on wheel`);
    assert.notEqual(shifted[i].checksum, restored[i].checksum, `${plane} canvas did not change on reverse wheel`);
    return {plane, indices: states.map(state => state.index), geometry: geometries[i]};
  });
  assert.deepEqual(pageErrors, [], 'page errors');
  assert.deepEqual(external, [], 'external requests');
  console.log(JSON.stringify({result: 'PASS', imageLoadErrors: 0, planes: report}));
}

module.exports = {run};
if (require.main === module) (async () => {
  const fixture = process.argv[2];
  assert.ok(fixture, 'pass a synthetic CT directory or ZIP');
  const gpuArgs = process.env.OHIF_BROWSER_GL === '1' ? [] : ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'];
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium', args: gpuArgs});
  try {
    const page = await browser.newPage({viewport: {width: 1280, height: 850}});
    await run(page, fixture);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
