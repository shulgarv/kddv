// Real settings, hotkeys and rendered CPU MPR on the two synthetic ramp series.
// OHIF_PLAYWRIGHT_PATH=… KDDV_TEST_URL=… node verification/test-mpr-method.cjs <fixtures root>
// Set KDDV_ELECTRON_PATH to test Electron across restarts/ports instead of Chromium.
// Set KDDV_TEST_PACKAGED=1 if it points to the built app.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {chromium, _electron} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');

const fixtures = process.argv[2];
assert.ok(fixtures, 'pass the make-import-fixtures.py output directory');
const planes = ['axial', 'sagittal', 'coronal'];
const origin = new URL(process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000').origin;
const timeout = 20000;
const closeTo = (actual, expected, message) => {
  assert.equal(actual.length, expected.length, message);
  assert.ok(actual.every((x, i) => Math.abs(x - expected[i]) < 0.001),
    `${message}: ${actual} vs ${expected}`);
};

async function installProbe(context) {
  await context.addInitScript(() => {
    window.__mprVolumeUploads = 0;
    for (const name of ['texStorage3D', 'texImage3D']) {
      const original = WebGL2RenderingContext.prototype[name];
      WebGL2RenderingContext.prototype[name] = function (target, ...args) {
        if (target === this.TEXTURE_3D) window.__mprVolumeUploads++;
        return original.call(this, target, ...args);
      };
    }
  });
  await context.route('**/app-config.js', async route => {
    const response = await route.fetch();
    await route.fulfill({response, body: await response.text() + `
      const mprGroups = window.config.modesConfiguration['@ohif/mode-longitudinal'].initToolGroups;
      const mprApply = mprGroups.$apply;
      mprGroups.$apply = initialize => {
        const configured = mprApply(initialize);
        return function(ctx) {
          const cs = ctx.extensionManager.getModuleEntry('@ohif/extension-cornerstone.utilityModule.common')
            .exports.getCornerstoneLibraries().cornerstone;
          const {cornerstoneViewportService, viewportGridService, hangingProtocolService} = ctx.servicesManager.services;
          const viewport = id => cornerstoneViewportService.getCornerstoneViewport(id);
          const frames = {}, volumes = new Set();
          window.__mprTest = {cs, viewport, frames, volumes, viewportGridService, hangingProtocolService};
          document.addEventListener(cs.Enums.Events.IMAGE_RENDERED, ({detail}) => {
            const id = detail?.viewportId;
            if (id?.startsWith('mprc-')) {
              const imageId = viewport(id)?.getCornerstoneImage()?.imageId;
              if (imageId) frames[id] = {imageId, n: (frames[id]?.n ?? 0) + 1};
            } else if (id?.startsWith('mpr-') && viewport(id)?.getActors()?.length) {
              volumes.add(id);
            }
          }, true);
          return configured.call(this, ctx);
        };
      };
    `});
  });
}

async function importFixture(page, name) {
  await page.locator('input[webkitdirectory]').setInputFiles(path.join(fixtures, name));
  await page.waitForFunction(() => {
    const probe = window.__mprTest;
    return probe?.viewport(probe.viewportGridService.getState().activeViewportId)?.getCornerstoneImage();
  }, undefined, {timeout});
  assert.equal(await page.evaluate(() => window.__ohifLocalImportSummary?.failed), 0);
}

async function settings(page) {
  await page.keyboard.press('F12');
  const dialog = page.getByRole('dialog').filter({has: page.getByText('Настройки', {exact: true})});
  const select = dialog.getByLabel('Способ построения MPR', {exact: true});
  const ready = () => select.and(dialog.locator('select:enabled')).waitFor({timeout: 5000});
  await ready();
  return {dialog, select, ready, close: async () => {
    await dialog.getByRole('button', {name: 'Готово', exact: true}).click();
    await dialog.waitFor({state: 'detached'});
  }};
}

async function cpuFrame(page, plane, after = 0, changedImageId = null) {
  const result = await page.waitForFunction(({plane, after, changedImageId}) => {
    const {cs, viewport, frames} = window.__mprTest;
    const id = 'mprc-' + plane;
    const v = viewport(id);
    const image = v?.getCornerstoneImage();
    const frame = frames[id];
    if (!frame || frame.n <= after || image?.imageId !== frame.imageId || frame.imageId === changedImageId) return;
    const meta = cs.metaData.get('imagePlaneModule', image.imageId);
    const canvas = v.canvas;
    const ctx = canvas?.getContext('2d');
    if (!ctx || !canvas.width || !canvas.height) return;
    const {rows, columns, rowPixelSpacing, columnPixelSpacing} = meta;
    const height = rows * rowPixelSpacing;
    const scale = Math.min(canvas.width / (columns * columnPixelSpacing), canvas.height / height);
    const intensity = y => ctx.getImageData(canvas.width / 2, canvas.height / 2 + y, 1, 1).data[0];
    const pixels = image.getPixelData();
    return {imageId: frame.imageId, n: frame.n, position: Array.from(meta.imagePositionPatient),
      iop: Array.from(meta.imageOrientationPatient), rawDelta: pixels[0] - pixels[(rows - 1) * columns],
      canvasDelta: intensity(-height * scale / 4) - intensity(height * scale / 4), raw: pixels[0],
      index: v.getImageIds().indexOf(image.imageId), height: rows};
  }, {plane, after, changedImageId}, {timeout});
  try { return await result.jsonValue(); } finally { await result.dispose(); }
}

async function checkOrientation(page, key, reversed) {
  const source = await page.evaluate(() => {
    const {cs, viewport, viewportGridService} = window.__mprTest;
    return viewport(viewportGridService.getState().activeViewportId).getImageIds().map(id => {
      const m = cs.metaData.get('imagePlaneModule', id);
      return {position: Array.from(m.imagePositionPatient), iop: Array.from(m.imageOrientationPatient)};
    });
  });
  await page.keyboard.press(key);
  const [before, sagittal, coronal] = await Promise.all(planes.map(plane => cpuFrame(page, plane)));
  await page.evaluate(() => window.__mprTest.viewportGridService.setActiveViewportId('mprc-axial'));
  await page.keyboard.press('j');
  const down = await cpuFrame(page, 'axial', before.n, before.imageId);
  await page.keyboard.press('k');
  const up = await cpuFrame(page, 'axial', down.n, down.imageId);
  assert.ok(down.raw < before.raw, `j must render a slice closer to the feet: ${before.raw} → ${down.raw}`);
  assert.ok(down.position[2] < before.position[2], 'j must move towards lower patient Z');
  assert.equal(up.imageId, before.imageId, 'k must restore the superior slice');
  for (const [label, frame] of [['axial', before], ['axial after j', down]]) {
    const instance = (frame.raw + 104) / 5; // synthetic modality value at x=y=0
    const reference = source.find(({position}) => Math.abs(position[2] - instance * (reversed ? 1 : 1.25)) < 0.001);
    assert.ok(reference, `${label} must contain a source slice`);
    closeTo(frame.position, reference.position, `${label} patient coordinates`);
    closeTo(frame.iop, reference.iop, `${label} patient orientation`);
  }
  const top = source.find(({position}) => position[2] === 64 * (reversed ? 1 : 1.25));
  const bottom = source.find(({position}) => position[2] === (reversed ? 1 : 1.25));
  const downAxis = bottom.position.map((x, i) => (x - top.position[i]) / (63 * 1.25));
  for (const [label, frame] of [['sagittal', sagittal], ['coronal', coronal]]) {
    assert.equal(frame.height, 64);
    assert.equal(frame.rawDelta, 315, `${label} must preserve the HU difference between the two ends`);
    assert.ok(frame.canvasDelta > 20, `${label} must display the head at the top: Δcanvas ${frame.canvasDelta}`);
    closeTo(frame.iop.slice(3), downAxis, `${label} row direction must point towards the feet`);
    const alongU = label === 'sagittal';
    closeTo(frame.position, top.position.map((x, i) =>
      x + top.iop[i + (alongU ? 0 : 3)] * frame.index * (alongU ? 0.6 : 0.8)),
    `${label} must place the first pixel at the superior end`);
  }
  assert.equal(await page.evaluate(() => window.__mprVolumeUploads), 0, `${key} CPU must not allocate a 3D texture`);
  return {key, reversed, z: [before, down, up].map(frame => frame.position[2]),
    sagittalTopMinusBottom: sagittal.canvasDelta, coronalTopMinusBottom: coronal.canvasDelta};
}

async function waitForGpu(page) {
  await page.waitForFunction(() => {
    const {hangingProtocolService, viewport, volumes} = window.__mprTest;
    return hangingProtocolService.getState().protocolId === 'mpr' && window.__mprVolumeUploads > 0 &&
      ['axial', 'sagittal', 'coronal'].every(plane => {
        const id = 'mpr-' + plane;
        return volumes.has(id) && viewport(id)?.getVolumeId?.();
      });
  }, undefined, {timeout});
}

async function browserRun() {
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium',
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader']});
  try {
    const context = await browser.newContext({viewport: {width: 1440, height: 900}});
    await installProbe(context);
    const page = await context.newPage();
    const open = async name => {
      await page.goto(origin + '/localbasic');
      await importFixture(page, name);
    };
    const report = [];
    await open('mpr-superior');
    report.push(await checkOrientation(page, 'F7', false));
    await open('mpr-inferior');
    report.push(await checkOrientation(page, 'F7', true));
    let ui = await settings(page);
    assert.equal(await ui.select.inputValue(), 'gpu');
    await ui.select.selectOption('cpu');
    await ui.close();
    await open('mpr-inferior');
    // Do not open F12 first: the saved choice must already drive F2 after reload.
    report.push(await checkOrientation(page, 'F2', true));
    ui = await settings(page);
    assert.equal(await ui.select.inputValue(), 'cpu');
    await ui.dialog.getByRole('button', {name: 'Сбросить настройки просмотра'}).click();
    assert.equal(await ui.select.inputValue(), 'gpu');
    await ui.close();
    // Switching back while in CPU MPR must use the original DICOM series.
    await page.keyboard.press('F2');
    await waitForGpu(page);
    await context.addInitScript(() => localStorage.setItem('kddv.settings.v1', '{"mprMethod":"invalid"}'));
    await open('mpr-superior');
    ui = await settings(page);
    assert.equal(await ui.select.inputValue(), 'gpu');
    await ui.close();
    await page.keyboard.press('F2');
    await waitForGpu(page);
    console.log(JSON.stringify({result: 'PASS', environment: 'Chromium', report,
      reloadPreserved: true, resetAndGpu: true, invalidFallsBackToGpu: true}));
  } finally { await browser.close(); }
}

async function electronRun() {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'kddv-mpr-method-'));
  const withWindow = async run => {
    const instance = await _electron.launch({executablePath: process.env.KDDV_ELECTRON_PATH,
      args: [`--user-data-dir=${profile}`,
        ...(process.env.KDDV_TEST_PACKAGED === '1' ? [] : [path.resolve(__dirname, '../desktop')])],
      env: {...process.env, KDDV_PORT: '0'}, timeout: 45000});
    const child = instance.process();
    const exit = new Promise(resolve => child.once('exit', (code, signal) => resolve({code, signal})));
    let page, timer;
    try {
      page = await instance.firstWindow({timeout});
      await installProbe(page);
      // The first window may already have loaded app-config.js before Playwright attached.
      await page.reload();
      await page.getByRole('button', {name: 'Load files / ZIP', exact: true}).waitFor();
      assert.equal(await instance.evaluate(({app}) => app.getPath('userData')), profile);
      await run(page);
      return new URL(page.url()).origin;
    } finally {
      try {
        if (page && !page.isClosed()) await page.close();
        assert.deepEqual(await Promise.race([exit, new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error('Electron did not quit after closing the window')), 10000);
        })]), {code: 0, signal: null});
      } finally {
        clearTimeout(timer);
        if (child.exitCode === null && child.signalCode === null) child.kill();
      }
    }
  };
  const report = [];
  const first = await withWindow(async page => {
    await importFixture(page, 'mpr-superior');
    const ui = await settings(page);
    assert.equal(await ui.select.inputValue(), 'gpu');
    await assert.rejects(page.evaluate(() => window.kddvDesktopMpr.setMethod('invalid')), /Invalid MPR method/);
    await ui.select.selectOption('cpu');
    await ui.ready();
    assert.equal(await ui.select.inputValue(), 'cpu');
    await ui.close();
    report.push(await checkOrientation(page, 'F2', false));
  });
  const second = await withWindow(async page => {
    await importFixture(page, 'mpr-inferior');
    report.push(await checkOrientation(page, 'F2', true));
    const ui = await settings(page);
    assert.equal(await ui.select.inputValue(), 'cpu');
    await ui.dialog.getByRole('button', {name: 'Сбросить настройки просмотра'}).click();
    await ui.ready();
    assert.equal(await ui.select.inputValue(), 'gpu');
    await ui.close();
  });
  assert.notEqual(first, second, 'restart must use another loopback port');
  assert.equal(JSON.parse(fs.readFileSync(path.join(profile, 'mpr-method.json'), 'utf8')), 'gpu');
  console.log(JSON.stringify({result: 'PASS', environment: 'Electron', report, restartOnDifferentPort: true, reset: true}));
}

(process.env.KDDV_ELECTRON_PATH ? electronRun() : browserRun()).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
