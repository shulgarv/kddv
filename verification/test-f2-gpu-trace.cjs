// Real GPU-MPR trace and canvas check, using a synthetic CT ZIP with contrast.
// OHIF_PLAYWRIGHT_PATH=… OHIF_CHROMIUM_PATH=… KDDV_TEST_URL=… node verification/test-f2-gpu-trace.cjs <zip>
// Add OHIF_BROWSER_GL=1 for hardware or KDDV_ELECTRON_PATH=… for the desktop shell.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {chromium, _electron} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');

const fixture = process.argv[2];
assert.ok(fixture && fs.statSync(fixture).isFile(), 'pass a synthetic CT ZIP');
const electronPath = process.env.KDDV_ELECTRON_PATH;
assert.ok(!electronPath || process.env.KDDV_TEST_PROFILE, 'set KDDV_TEST_PROFILE to an isolated profile directory');
const gpuArgs = process.env.OHIF_BROWSER_GL === '1' ? [] : ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'];
if (process.env.KDDV_TEST_NO_NORM16 === '1') gpuArgs.push('--disable-gl-extensions=GL_EXT_texture_norm16');

async function launchDesktop() {
  const instance = await _electron.launch({executablePath: electronPath,
    args: [...gpuArgs, path.resolve(__dirname, '../desktop')],
    env: {...process.env, KDDV_PORT: '0', XDG_CONFIG_HOME: process.env.KDDV_TEST_PROFILE},
  });
  const child = instance.process();
  const page = await instance.firstWindow({timeout: 20000});
  const closed = new Promise(resolve => {
    child.once('exit', (code, signal) => resolve({code, signal}));
  });
  return {page, async close() {
    // Close the BrowserWindow; the app's own closed handler requests quit.
    let timer;
    try {
      const shutdown = (async () => {
        if (!page.isClosed()) await page.close();
        return closed;
      })();
      const result = await Promise.race([shutdown, new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('Electron did not quit after closing the window')), 10000);
      })]);
      assert.deepEqual(result, {code: 0, signal: null});
    } finally {
      clearTimeout(timer);
      if (child.exitCode === null && child.signalCode === null) child.kill();
    }
  }};
}

async function run(page, records) {
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const marker = '[kddv] mpr ';
  page.on('console', message => {
    if (message.text().startsWith(marker)) records.push(message.text().slice(marker.length));
  });
  if (!electronPath) await page.goto(process.env.KDDV_TEST_URL || 'http://127.0.0.1:3000');
  await page.getByRole('button', {name: 'Load files / ZIP', exact: true}).waitFor();
  await page.locator('input[type=file]:not([webkitdirectory])').setInputFiles(fixture);
  const visiblePanes = () => [...document.querySelectorAll('[data-viewport-uid] canvas')]
    .filter(canvas => canvas.width > 100 && canvas.height > 100)
    .map(canvas => {
      const ctx = canvas.getContext('2d');
      if (!ctx) return false;
      const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
      let min = 255, max = 0;
      for (let i = 0; i < pixels.length; i += 28) {
        if (pixels[i + 3] && pixels[i] === pixels[i + 1] && pixels[i] === pixels[i + 2]) {
          min = Math.min(min, pixels[i]);
          max = Math.max(max, pixels[i]);
        }
      }
      return max - min > 16;
    });
  const ready = count => page.waitForFunction(`(${visiblePanes})().filter(Boolean).length === ${count}`,
    undefined, {timeout: 60000});
  await ready(1);
  assert.deepEqual(records, [], 'ordinary stack rendering must not start a GPU-MPR trace');
  await page.keyboard.press('F2');
  await ready(3);
  const waitUntil = Date.now() + 25000;
  while (!records.some(line => line.includes(' trace end ')) && Date.now() < waitUntil) {
    // Fail quickly on the baseline, which has no paired upload marker at all.
    if (!records.some(line => line.includes('texSubImage3D before'))) break;
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  const first = needle => {
    const index = records.findIndex(line => line.includes(needle));
    assert.ok(index >= 0, `missing ${needle}: ${JSON.stringify(records)}`);
    return index;
  };
  const pair = (stage, final = 'returned') => {
    assert.equal(records.filter(line => line.includes(`${stage} before`)).length, 1, stage);
    assert.equal(records.filter(line => line.includes(`${stage} ${final}`)).length, 1, stage);
    assert.ok(first(`${stage} before`) < first(`${stage} ${final}`), stage);
  };
  pair('storage');
  pair('texSubImage3D');
  pair('compileShader vertex');
  pair('compileShader fragment');
  pair('linkProgram');
  pair('drawArrays');
  for (const stage of ['compileShader vertex', 'compileShader fragment', 'linkProgram']) {
    const status = first(`${stage} status`);
    assert.ok(first(`${stage} returned`) < status, stage);
    assert.match(records[status], / ok=true$/);
  }
  if (process.env.KDDV_TEST_NO_NORM16 === '1') {
    assert.match(records[first('storage before')], / internalFormat=33326 /);
  }
  assert.ok(first('storage returned') < first('texSubImage3D before'));
  assert.ok(first('linkProgram status') < first('drawArrays before'));
  assert.ok(first('drawArrays returned') < first('IMAGE_RENDERED pane=1'));
  assert.equal(records.filter(line => line.includes(' IMAGE_RENDERED ')).length, 3);
  assert.ok(first(' IMAGE_RENDERED pane=3') < first(' trace end '));
  assert.ok(records.length <= 30, `trace emitted ${records.length} records`);
  assert.equal(new Set(records.map(line => /^#(\d+) /.exec(line)?.[1]).filter(Boolean)).size, 1);
  assert.deepEqual(errors, [], 'page errors');
}

(async () => {
  const instance = electronPath ? await launchDesktop()
    : await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH, args: gpuArgs});
  const records = [];
  try {
    const page = electronPath ? instance.page : await instance.newPage({viewport: {width: 1400, height: 900}});
    await run(page, records);
  } catch (error) {
    console.error(JSON.stringify({records}));
    throw error;
  } finally {
    await instance.close();
  }
  if (electronPath) {
    const logPath = path.join(process.env.KDDV_TEST_PROFILE, 'KDDV', 'logs', 'kddv.log');
    const disk = fs.readFileSync(logPath, 'utf8');
    assert.match(disk, /\[kddv\] run start /);
    assert.match(disk, /\[kddv\] heartbeat \d+ ms/);
    assert.match(disk, /\[kddv\] run end /);
    for (const record of records) {
      const line = disk.split('\n').find(line => line.includes(`[kddv] mpr ${record}`));
      assert.ok(line?.endsWith(`[kddv] mpr ${record}`), `missing or altered disk record: ${record}`);
    }
  }
  console.log(JSON.stringify({result: 'PASS', electron: Boolean(electronPath), visiblePanes: 3, records}));
})().catch(error => { console.error(error); process.exitCode = 1; });
