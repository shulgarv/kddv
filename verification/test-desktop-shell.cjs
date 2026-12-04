// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright KDDV_ELECTRON_PATH=/path/to/electron \
//        node verification/test-desktop-shell.cjs <two-series-folder>
//
// Проверяет оболочку Electron, а не вьюер: окно поднимает сервер, вьюер
// открывается в нём, клавиши KDDV доходят до страницы, а акселераторы браузера
// (Ctrl+R, Ctrl+W) ничего не делают с документом.
//
// Слабое место проверки: клавиши Playwright отправляет в рендерер через CDP,
// минуя обработку акселераторов в browser process. Отсутствие меню — гарантия
// структурная (Menu.setApplicationMenu(null) в desktop/main.js): акселератора
// нет вовсе, поэтому нажатие некуда маршрутизировать.
const {_electron: electron} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const path = require('node:path');

const fixture = process.argv[2] || '/tmp/kddv-fixtures/two-series';
const appDir = path.join(__dirname, '..', 'desktop');

(async () => {
  const app = await electron.launch({
    executablePath: process.env.KDDV_ELECTRON_PATH || 'electron',
    args: [appDir],
  });
  try {
    const page = await app.firstWindow();
    page.setDefaultTimeout(60000);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));

    await page.waitForLoadState('domcontentloaded');
    assert.match(await page.title(), /KDDV/, 'окно открылось не на вьюере');

    // Оболочка должна отдавать вьюер с изоляцией: без неё нет SharedArrayBuffer,
    // а Cornerstone без него не поднимает wasm-воркеры.
    const isolation = await page.evaluate(() => ({
      crossOriginIsolated,
      sharedArrayBuffer: typeof SharedArrayBuffer,
      webgl2: !!document.createElement('canvas').getContext('webgl2'),
    }));
    assert.equal(isolation.crossOriginIsolated, true, 'страница не cross-origin isolated');
    assert.equal(isolation.sharedArrayBuffer, 'function', 'нет SharedArrayBuffer');
    assert.equal(isolation.webgl2, true, 'нет WebGL2');

    await page.locator('input[webkitdirectory]').setInputFiles(fixture);
    await page.waitForSelector('[data-cy="kddv-ruler"]', {timeout: 120000, state: 'attached'});
    assert.match(await page.evaluate(() => location.pathname), /\/viewer\/dicomlocal/,
      'после импорта не открылся вьюер локальных файлов');
    // Линейка появляется вместе с тулбаром, канвас — когда вьюпорт соберётся:
    // на быстром сервере порядок обратный, поэтому ждём канвас, а не считаем
    // его в этот же кадр.
    await page.locator('canvas').first().waitFor({timeout: 60000, state: 'attached'});

    // D включает режим измерения, B возвращает прокрутку: если клавиши до страницы
    // не доходят, атрибут на <html> не появится.
    await page.locator('canvas').first().click();
    await page.keyboard.press('d');
    await page.waitForFunction(() => document.documentElement.hasAttribute('data-kddv-measure'),
      null, {timeout: 10000});
    await page.keyboard.press('b');
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-kddv-measure'),
      null, {timeout: 10000});

    // Акселераторы браузера: документ и окно должны остаться на месте.
    const url = page.url();
    await page.keyboard.press('Control+r');
    await page.keyboard.press('Control+w');
    await new Promise(resolve => setTimeout(resolve, 1500));
    assert.equal((await app.windows()).length, 1, 'окно закрылось по Ctrl+R/Ctrl+W');
    assert.equal(page.url(), url, 'документ перезагрузился или ушёл с вьюера');
    assert.ok(await page.evaluate(() => !!document.querySelector('[data-cy="kddv-ruler"]')),
      'после акселераторов вьюер потерял состояние');

    assert.deepEqual(errors, [], 'ошибки страницы');
    console.log('PASS: оболочка поднимает сервер, вьюер открывается, клавиши KDDV работают');
  } finally {
    await app.close();
  }
})().catch(error => {
  console.error('FAIL: ' + error.message);
  process.exit(1);
});
