// Service series (topogram, dose report, SR) are hidden in the Studies rail by
// default, F6 toggles them, Shift+> never lands on them, keys 1/2 open the load
// pickers and F5 goes back to the load screen.
//
// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright \
//   OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
//   node verification/test-series-filter.cjs /tmp/kddv-fixtures/service-series
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');
const fixture = process.argv[2];

// The app-config override exposes the services, the way test-compact-studies
// does; the rest of the page stays the real build.
const exposeServices = async route => {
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
};

(async () => {
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium', args: [
    '--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader',
  ]});
  const errors = [];
  const open = async () => {
    const page = await browser.newPage({viewport: {width: 1400, height: 1000}});
    page.setDefaultTimeout(20000);
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/app-config.js', exposeServices);
    await page.goto('http://127.0.0.1:3000/localbasic', {waitUntil: 'networkidle'});
    await page.getByRole('button', {name: 'Load folders', exact: true}).waitFor();
    return page;
  };
  try {
    // 1 and 2 answer on the load screen and address the same two inputs the
    // buttons do: files/ZIP first, folders (webkitdirectory) second. Each key
    // gets its own page — one file dialog per page, or the second press is lost.
    const filesPage = await open();
    const filesChooser = filesPage.waitForEvent('filechooser');
    await filesPage.keyboard.press('1');
    const filesChooserHandle = await filesChooser;
    assert.equal(await (await filesChooserHandle.element()).getAttribute('webkitdirectory'), null,
      '1 must open the files picker');
    await filesChooserHandle.setFiles(path.join(fixture, 'ct-1.dcm'));
    await filesPage.waitForFunction(() =>
      new URLSearchParams(location.search).getAll('StudyInstanceUIDs').length > 0);
    // F5 is the browser reload in KDDV's own window: the load screen is back and
    // the imported files are gone.
    await filesPage.keyboard.press('F5');
    await filesPage.getByRole('button', {name: 'Load folders', exact: true}).waitFor({timeout: 30000});
    assert.equal(await filesPage.locator('canvas').count(), 0, 'F5 returned to the load screen');
    assert.equal(new URL(filesPage.url()).pathname, '/localbasic');
    await filesPage.close();

    const page = await open();
    const foldersChooser = page.waitForEvent('filechooser');
    await page.keyboard.press('2');
    const foldersChooserHandle = await foldersChooser;
    // react-dropzone renders webkitdirectory="true", not as a bare attribute.
    assert.equal(await (await foldersChooserHandle.element()).getAttribute('webkitdirectory'), 'true',
      '2 must open the folders picker');
    await foldersChooserHandle.setFiles(fixture);

    const tiles = page.locator('[data-cy="local-series-thumbnail"]');
    const activeState = () => page.evaluate(() => {
      const s = window.__ohifTestContext.servicesManager.services;
      const state = s.viewportGridService.getState();
      const activeUID = state.viewports.get(state.activeViewportId).displaySetInstanceUIDs[0];
      return {
        series: [...s.displaySetService.activeDisplaySets]
          .sort((a, b) => (a.SeriesNumber ?? 0) - (b.SeriesNumber ?? 0))
          .map(ds => [ds.SeriesNumber, ds.Modality]),
        activeUID,
        activeSeries: s.displaySetService.getDisplaySetByUID(activeUID)?.SeriesNumber,
        slice: s.cornerstoneViewportService
          .getCornerstoneViewport(state.activeViewportId).getCurrentImageIdIndex(),
      };
    });
    await page.waitForFunction(() => {
      const s = window.__ohifTestContext?.servicesManager.services;
      if (!s || s.displaySetService.activeDisplaySets.length !== 3) return false;
      const viewport = s.cornerstoneViewportService.getCornerstoneViewport(
        s.viewportGridService.getState().activeViewportId);
      return viewport?.getImageIds?.().length > 0;
    });
    // The default layout would open the scout (series 2); the filter makes the
    // viewer open on the readable series instead of one the rail hides.
    await page.waitForFunction(() => {
      const s = window.__ohifTestContext.servicesManager.services;
      const state = s.viewportGridService.getState();
      const uid = state.viewports.get(state.activeViewportId)?.displaySetInstanceUIDs?.[0];
      return s.displaySetService.getDisplaySetByUID(uid)?.SeriesNumber === 3;
    });
    const loaded = await activeState();
    assert.deepEqual(loaded.series.map(series => series[0]), [2, 3, 10001],
      'fixture has a scout, a readable series and a dose report');
    assert.equal(loaded.activeSeries, 3, 'the viewport opens on the readable series');

    // Only the readable series is in the rail until F6 asks for the rest.
    await page.waitForFunction(() =>
      document.querySelectorAll('[data-cy="local-series-thumbnail"]').length === 1);
    await page.keyboard.press('F6');
    await page.waitForFunction(() =>
      document.querySelectorAll('[data-cy="local-series-thumbnail"]').length === 3);
    await page.keyboard.press('F6');
    await page.waitForFunction(() =>
      document.querySelectorAll('[data-cy="local-series-thumbnail"]').length === 1);
    assert.equal(await page.evaluate(() => window.__kddvSeriesFilter.enabled()), true,
      'the filter is back on after two presses');

    // Make the readable series active, then Shift+> must stay on it: the next
    // display set is the dose report, which the filter hides.
    await tiles.first().dblclick();
    await page.waitForFunction(uid => {
      const s = window.__ohifTestContext.servicesManager.services;
      const state = s.viewportGridService.getState();
      return state.viewports.get(state.activeViewportId).displaySetInstanceUIDs[0] === uid;
    }, loaded.activeUID);
    await page.keyboard.press('Shift+.');
    await page.waitForTimeout(300);
    assert.equal((await activeState()).activeUID, loaded.activeUID,
      'Shift+> skipped the hidden dose report');
    // j/k still pages the readable series.
    await page.locator('canvas').first().click({position: {x: 300, y: 300}});
    const before = (await activeState()).slice;
    await page.keyboard.press('j');
    assert.notEqual((await activeState()).slice, before, 'j scrolls the readable series');

    assert.deepEqual(errors, []);
    console.log(JSON.stringify({result: 'PASS', series: loaded.series, errors: errors.length}));
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error('FAIL:', error.message);
  process.exitCode = 1;
});
