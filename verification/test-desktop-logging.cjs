// Real Electron, the local Rust server and an isolated userData directory.
// OHIF_PLAYWRIGHT_PATH=… KDDV_ELECTRON_PATH=… node verification/test-desktop-logging.cjs <synthetic mpr-slab directory>
// Set KDDV_TEST_PACKAGED=1 if KDDV_ELECTRON_PATH points to the built app.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {_electron} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');

const fixture = process.argv[2];
assert.ok(fixture, 'pass a synthetic DICOM directory');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'kddv-logging-'));
const profile = path.join(root, 'profile');
const log = path.join(profile, 'logs', 'kddv.log');
const readLog = () => fs.existsSync(log) ? fs.readFileSync(log, 'utf8') : null;

async function withWindow(run) {
  const instance = await _electron.launch({
    executablePath: process.env.KDDV_ELECTRON_PATH || 'electron',
    args: [`--user-data-dir=${profile}`,
      ...(process.env.KDDV_TEST_PACKAGED === '1' ? [] : [path.resolve(__dirname, '../desktop')])],
    timeout: 20000,
    // Use a different origin each time: desktop logging must not depend on localStorage.
    env: {...process.env, KDDV_PORT: '0'},
  });
  const child = instance.process();
  const exit = new Promise(resolve => child.once('exit', (code, signal) => resolve({code, signal})));
  let page, timer;
  try {
    page = await instance.firstWindow({timeout: 20000});
    assert.equal(await instance.evaluate(({app}) => app.getPath('userData')), profile);
    page.setDefaultTimeout(45000);
    await page.getByRole('button', {name: 'Load files / ZIP', exact: true}).waitFor();
    await run(page, instance);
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
}

async function importFixture(page) {
  await page.locator('input[webkitdirectory]').setInputFiles(fixture);
  await page.locator('[data-viewport-uid] canvas').first().waitFor();
}

async function settings(page) {
  await page.keyboard.press('F12');
  const dialog = page.locator('[data-cy="kddv-settings"]');
  const box = dialog.getByRole('checkbox', {name: 'Записывать диагностический журнал', exact: true});
  const ready = () => box.and(dialog.locator('input:not(:disabled)')).waitFor({timeout: 5000});
  await ready();
  return {box, close: async () => {
    await ready();
    await dialog.getByRole('button', {name: 'Готово', exact: true}).click();
    await dialog.waitFor({state: 'detached'});
  }};
}

async function waitForLog(marker) {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (readLog()?.includes(marker)) return;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  assert.fail('missing log marker: ' + marker);
}

const warning = (page, marker) => page.evaluate(marker => console.warn(marker), marker);
const renderF7 = async page => {
  await page.keyboard.press('F7');
  await page.waitForFunction(() => document.querySelectorAll('[data-viewport-uid] canvas').length === 3);
};

(async () => {
  await withWindow(async page => {
    assert.equal(readLog(), null, 'a new profile must not write startup diagnostics');
    await importFixture(page);
    const ui = await settings(page);
    assert.equal(await ui.box.isChecked(), false, 'logging must be off by default');
    await assert.rejects(page.evaluate(() => window.kddvDesktopLogging.setEnabled('true')), /Expected boolean/);
    await ui.close();
    await warning(page, 'KDDV_TEST_DEFAULT_OFF');
    assert.equal(readLog(), null, 'import with logging off must not create kddv.log');

    const on = await settings(page);
    await on.box.check();
    await on.close();
    await warning(page, 'KDDV_TEST_ENABLED');
    await renderF7(page);
    await waitForLog('KDDV_TEST_ENABLED');
    await waitForLog('[kddv] cpu mpr');
    await waitForLog('[gpu-features]');
    assert.doesNotMatch(readLog(), /KDDV_TEST_DEFAULT_OFF/);
  });
  const gpuSnapshots = readLog().split('[gpu-features]').length;
  let beforeOff;
  await withWindow(async page => {
    assert.ok(readLog().split('[gpu-features]').length > gpuSnapshots, 'enabled logging must capture GPU startup after restart');
    await importFixture(page);
    const ui = await settings(page);
    assert.equal(await ui.box.isChecked(), true, 'the checkbox must remain enabled after restart');
    await ui.box.uncheck();
    await ui.close();
    beforeOff = readLog();
    await warning(page, 'KDDV_TEST_DISABLED');
    await renderF7(page);
  });
  assert.equal(readLog(), beforeOff, 'disabling must preserve the existing log byte for byte');
  await withWindow(async page => {
    assert.equal(readLog(), beforeOff, 'disabled state must suppress startup diagnostics after restart');
    await importFixture(page);
    const ui = await settings(page);
    assert.equal(await ui.box.isChecked(), false);
    await ui.close();
    await warning(page, 'KDDV_TEST_RESTART_OFF');
  });
  assert.equal(readLog(), beforeOff, 'restarted viewer must not append while logging is off');
  console.log(JSON.stringify({result: 'PASS', defaultOff: true, activeToggle: true, restartOnOff: true, existingLogUnchangedWhenOff: true}));
})().catch(error => { console.error(error); process.exitCode = 1; });
