// Baseline for the import barrier: wall clock from choosing files to the first
// rendered diagnostic image, plus the phase breakdown the patched importer
// records in window.__ohifLocalImportTiming.
//
// Run against a server on 127.0.0.1:3000 that serves www:
//   KDDV_SITE=$PWD/www ./result/bin/kddv-local &
//   OHIF_PLAYWRIGHT_PATH=/tmp/ohif-browser-check/node_modules/playwright \
//   OHIF_CHROMIUM_PATH=/run/current-system/sw/bin/brave \
//   node verification/measure-import.cjs <folder|zip> [report.json]
//
// Real GPU instead of SwiftShader: OHIF_BROWSER_GL=1.
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const fs = require('node:fs');

const [input, output] = process.argv.slice(2);
if (!input) throw new Error('usage: measure-import.cjs <folder|zip> [report.json]');
const isZip = fs.statSync(input).isFile();

// Timing lives in the page: performance.now() is the same clock for the marks
// set here, the importer timing and the first painted frame.
const startProbe = () => {
  window.__kddvProbe = {startAt: null, navigateAt: null, firstImageAt: null};
  const sampled = document.createElement('canvas');
  sampled.width = 64;
  sampled.height = 40;
  const context = sampled.getContext('2d', {willReadFrequently: true});
  // A 64x40 copy is cheap enough to run every frame; reading the real viewport
  // canvas at full size would itself distort the measurement.
  const brightRatio = canvas => {
    if (!canvas || !canvas.width || !canvas.height) return 0;
    context.drawImage(canvas, 0, 0, sampled.width, sampled.height);
    const data = context.getImageData(0, 0, sampled.width, sampled.height).data;
    let bright = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (Math.max(data[i], data[i + 1], data[i + 2]) > 5) bright++;
    }
    return bright / (sampled.width * sampled.height);
  };
  const tick = () => {
    const probe = window.__kddvProbe;
    if (probe.startAt === null) return requestAnimationFrame(tick);
    if (probe.navigateAt === null && location.pathname !== '/localbasic') {
      probe.navigateAt = performance.now();
    }
    // Search only after the viewer opened: the importer screen has no viewport.
    if (probe.navigateAt !== null && probe.firstImageAt === null &&
        brightRatio(document.querySelector('canvas')) > 0.01) {
      probe.firstImageAt = performance.now();
    }
    if (probe.navigateAt !== null && probe.firstImageAt !== null) return;
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
};

(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium',
    args: process.env.OHIF_BROWSER_GL === '1'
      ? ['--no-sandbox', '--disable-dev-shm-usage', '--use-gl=angle', '--use-angle=gl']
      : ['--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });
  try {
    const page = await browser.newPage({viewport: {width: 1400, height: 1000}});
    const errors = [];
    const external = [];
    page.on('pageerror', error => errors.push(error.message));
    // The importer reports unreadable files with an alert; a measurement run
    // must not hang on it.
    page.on('dialog', dialog => dialog.accept());
    page.on('request', request => {
      const url = request.url();
      if (/^https?:/.test(url) && !url.startsWith('http://127.0.0.1:3000/')) external.push(url);
    });

    await page.goto('http://127.0.0.1:3000/localbasic', {waitUntil: 'networkidle'});
    await page.getByRole('button', {name: 'Load folders', exact: true}).waitFor();
    await page.evaluate(startProbe);

    await page.evaluate(() => {
      window.__kddvProbe.startAt = performance.now();
    });
    if (isZip) {
      await page.getByRole('button', {name: 'Load files / ZIP', exact: true}).waitFor();
      await page.locator('input[type=file]:not([webkitdirectory])').setInputFiles(input);
    } else {
      await page.locator('input[webkitdirectory]').setInputFiles(input);
    }

    const timeout = Number(process.env.OHIF_IMPORT_TIMEOUT || 300000);
    await page.waitForFunction(() => window.__ohifLocalImportTiming, {}, {timeout});
    const importTiming = await page.evaluate(() => window.__ohifLocalImportTiming);
    await page.waitForFunction(() => window.__kddvProbe.navigateAt !== null, {}, {timeout: 60000});
    await page.waitForFunction(() => window.__kddvProbe.firstImageAt !== null, {}, {timeout: 60000});
    const probe = await page.evaluate(() => window.__kddvProbe);
    const summary = await page.evaluate(() => ({
      imported: window.__ohifLocalImportSummary?.imported ?? null,
      failed: window.__ohifLocalImportSummary?.failed ?? null,
      zip: window.__ohifLocalZipSummary ?? null,
      split: window.__ohifLocalVolumeTextureSplit?.lastSplit ?? null,
    }));
    const heap = await (await page.context().newCDPSession(page)).send('Runtime.getHeapUsage');

    const round = value => Math.round(value * 10) / 10;
    const report = {
      input,
      inputType: isZip ? 'zip' : 'folder',
      inputBytes: isZip ? fs.statSync(input).size : null,
      importedBytes: importTiming.bytes,
      importedFiles: importTiming.files,
      // The barrier: everything the viewer waits for before it opens.
      importBarrierMs: round(importTiming.totalMs),
      phasesMs: {
        archives: round(importTiming.archiveMs),
        read: round(importTiming.readMs),
        load: round(importTiming.loadMs),
        parse: round(importTiming.parseMs),
        store: round(importTiming.storeMs),
      },
      // Select -> viewer -> first diagnostic image, from the page clock.
      selectToNavigateMs: round(probe.navigateAt - probe.startAt),
      selectToFirstImageMs: round(probe.firstImageAt - probe.startAt),
      importToFirstImageMs: round(probe.firstImageAt - importTiming.finishedAt),
      summary,
      heapUsedMiB: round(heap.usedSize / (1024 * 1024)),
      heapBackingMiB: round((heap.backingStorageSize || 0) / (1024 * 1024)),
      errors,
      externalRequests: external,
    };
    const text = JSON.stringify(report, null, 2) + '\n';
    process.stdout.write(text);
    if (output) fs.writeFileSync(output, text);
  } finally {
    await browser.close();
  }
})();
