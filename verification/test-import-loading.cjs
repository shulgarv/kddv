// Run with Playwright against KDDV_TEST_URL, passing a synthetic DICOM folder.
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const fixture = process.argv[2];
if (!fixture) throw new Error('usage: test-import-loading.cjs <synthetic-folder>');

(async () => {
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium', args: [
    '--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader',
  ]});
  try {
    const page = await browser.newPage({viewport: {width: 1280, height: 900}});
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.addInitScript(() => {
      let reads = 0;
      const realRead = Blob.prototype.arrayBuffer;
      const hold = new Promise(resolve => {window.releaseImportReads = resolve;});
      Blob.prototype.arrayBuffer = async function () {
        // Let the real importer finish its first batch, then hold the next reads
        // so we can inspect a real partial progress frame without a timing race.
        const report = window.__ohifLocalImport;
        if (report && !report.finishedAt && ++reads > 8) await hold;
        return realRead.call(this);
      };
    });
    await page.goto(new URL('/localbasic', process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000').href);
    const card = page.locator('div.bg-muted.border-dashed');
    assert.equal(await card.evaluate(node => getComputedStyle(node).borderTopStyle), 'dashed',
      'the drop zone should retain its border before import');
    await page.locator('input[webkitdirectory]').setInputFiles(fixture);
    await page.waitForFunction(() => {
      const value = window.__ohifLocalImport;
      return value?.done > 0 && value.done < value.total &&
        document.querySelector('kddv-loading[data-state="progress"] [data-lit="1"]');
    });
    const appearance = await card.evaluate(node => {
      const style = getComputedStyle(node);
      const loader = node.querySelector('kddv-loading');
      const bounds = loader.getBoundingClientRect();
      const {done, total} = window.__ohifLocalImport;
      return {border: style.borderTopColor, shadow: style.boxShadow, filter: style.filter,
        background: style.backgroundColor, cover: [bounds.left, bounds.top, bounds.width, bounds.height],
        screen: [0, 0, innerWidth, innerHeight], children: Array.from(loader.children, child => child.tagName),
        label: loader.innerText, lit: loader.querySelectorAll('[data-lit="1"]').length,
        expectedLit: Math.round(done / total * loader.querySelectorAll('.kddv-loader-key').length),
        ariaValue: Number(loader.getAttribute('aria-valuenow')), percentage: Math.round(done / total * 100)};
    });
    assert.equal(appearance.border, 'rgba(0, 0, 0, 0)', 'no visible drop-zone border during import');
    assert.equal(appearance.shadow, 'none');
    assert.equal(appearance.filter, 'none');
    assert.equal(appearance.background, 'rgba(0, 0, 0, 0)');
    assert.deepEqual(appearance.cover, appearance.screen, 'the loader background covers the entire screen');
    assert.deepEqual(appearance.children, ['svg'], 'only the KDDV mark should be visible');
    assert.equal(appearance.label, '');
    assert.equal(appearance.lit, appearance.expectedLit);
    assert.equal(appearance.ariaValue, appearance.percentage, 'progress remains accessible without visible text');
    if (process.env.KDDV_IMPORT_SCREENSHOT) await page.screenshot({path: process.env.KDDV_IMPORT_SCREENSHOT});
    await page.evaluate(() => window.releaseImportReads());
    await page.waitForFunction(() => {
      if (!window.__ohifLocalImport?.finishedAt) return false;
      const canvas = document.querySelector('canvas');
      if (!canvas?.width || !canvas.height) return false;
      const copy = document.createElement('canvas');
      copy.width = copy.height = 32;
      const context = copy.getContext('2d');
      context.drawImage(canvas, 0, 0, copy.width, copy.height);
      return context.getImageData(0, 0, copy.width, copy.height).data.some(
        (value, index) => index % 4 !== 3 && value > 5);
    });
    assert.deepEqual(errors, []);
    console.log(`PASS: plain import screen at ${appearance.percentage}% (${appearance.lit} lit keys), then a rendered slice`);
  } finally {
    await browser.close();
  }
})().catch(error => {console.error(error); process.exitCode = 1;});
