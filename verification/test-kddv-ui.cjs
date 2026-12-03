// Run: OHIF_PLAYWRIGHT_PATH=/path/to/playwright node verification/test-kddv-ui.cjs <two-series-folder>
// Guards the KDDV shell: no header buttons, no toolbar, no corner menus,
// settings on the right rail, and the keyboard-only paths (Alt+1/2/3, Shift+< >, W/B).
const {chromium} = require(process.env.OHIF_PLAYWRIGHT_PATH || 'playwright');
const assert = require('node:assert/strict');
const fixture = process.argv[2] || '/tmp/kddv-fixtures/two-series';

(async () => {
  const browser = await chromium.launch({executablePath: process.env.OHIF_CHROMIUM_PATH || '/usr/bin/chromium', args: [
    '--disable-dev-shm-usage', '--use-angle=swiftshader', '--enable-unsafe-swiftshader',
  ]});
  try {
    const page = await browser.newPage({viewport: {width: 1400, height: 1000}});
    page.setDefaultTimeout(20000);
    const errors = [];
    const external = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => {
      if (message.type() === 'error') errors.push(message.text());
    });
    page.on('request', request => {
      if (/^https?:/.test(request.url()) && !request.url().startsWith('http://127.0.0.1:3000/')) {
        external.push(request.url());
      }
    });
    // Expose the live services without touching the shipped config.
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
            const service = context.servicesManager.services.cornerstoneViewportService;
            return configured.call(this, context, service);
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
      return viewport?.getImageIds?.().length === 64;
    });

    const count = selector => page.locator(selector).count();
    const panes = () => count('[data-cy="viewport-pane"]');
    const series = () => page.evaluate(() => {
      const {viewportGridService} = window.__ohifTestContext.servicesManager.services;
      const state = viewportGridService.getState();
      return state.viewports.get(state.activeViewportId).displaySetInstanceUIDs.join(',');
    });

    // The stock header chrome is gone; settings moved to the right rail.
    assert.equal(await count('[data-cy="undo-btn"]'), 0, 'undo button still present');
    assert.equal(await count('[data-cy="redo-btn"]'), 0, 'redo button still present');
    // The header bar is gone entirely: its content is disabled, so the strip
    // would only waste 48px above the viewport.
    assert.equal(await page.locator('div.bg-popover.z-20').count(), 0, 'empty header bar is still there');
    assert.equal(await count('[data-cy="Layout"]'), 0, 'toolbar Layout button still present');
    assert.equal(await count('[data-cy="MoreTools"]'), 0, 'MoreTools still present');
    assert.equal(await count('[data-cy="orientationMenu"]'), 0, 'orientation menu still present');
    assert.equal(await count('[data-cy="windowLevelMenu"]'), 0, 'window level menu still present');
    assert.equal(await count('[data-cy="local-settings-btn"]'), 1, 'settings button missing');
    assert.equal(await count('[data-cy="local-clear-measurements-btn"]'), 1, 'clear button missing');

    // Settings menu keeps the three stock entries reachable.
    await page.click('[data-cy="local-settings-btn"]');
    const items = await page.locator('[data-cy="local-settings-menu"] button').allTextContents();
    assert.deepEqual(items, ['Хоткеи (F1)', 'Тема', 'О программе']);
    await page.keyboard.press('Escape');

    // Keyboard paths that replaced toolbar controls.
    await page.keyboard.press('Alt+2');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 2);
    await page.keyboard.press('Alt+3');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 4);
    await page.keyboard.press('Alt+1');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 1);
    assert.equal(await panes(), 1, 'Alt+1 did not restore a single pane');

    // Scrolling: j/k (both layouts) and the arrows. A tap moves one image, a
    // held key repeats from the timer instead of the ~500ms OS key repeat.
    const imageIndex = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCurrentImageIdIndex();
    });
    const waitForIndex = expected => page.waitForFunction(expected => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCurrentImageIdIndex() === expected;
    }, expected);
    const startIndex = await imageIndex();
    await page.keyboard.press('j');
    await waitForIndex(startIndex + 1);
    // Cyrillic layout: the same physical key arrives as 'л'.
    await page.evaluate(() => {
      document.dispatchEvent(new KeyboardEvent('keydown', {key: 'л', code: 'KeyK', bubbles: true}));
      document.dispatchEvent(new KeyboardEvent('keyup', {key: 'л', code: 'KeyK', bubbles: true}));
    });
    await waitForIndex(startIndex);
    const hold = async (milliseconds, keys = ['ArrowDown']) => {
      await page.keyboard.press('Home');
      await waitForIndex(0);
      for (const key of keys) await page.keyboard.down(key);
      await page.waitForTimeout(milliseconds);
      for (const key of [...keys].reverse()) await page.keyboard.up(key);
      return imageIndex();
    };
    const heldAdvanced = await hold(500);
    assert.ok(heldAdvanced >= 3, `holding ArrowDown advanced only ${heldAdvanced} images`);
    await page.keyboard.press('ArrowUp');
    assert.equal(await imageIndex(), heldAdvanced - 1, 'ArrowUp must step back one image');
    // Shift scans faster: same hold time, clearly more slices.
    const plain = await hold(400);
    const fast = await hold(400, ['Shift', 'ArrowDown']);
    assert.ok(fast > plain, `Shift must accelerate scrolling: ${fast} vs ${plain}`);
    // The 40ms "debounceLoading" hold inside StackViewport.scroll is what made
    // the first press feel dead on an uncached slice; the scroll command must
    // reach the viewport with the debounce switched off.
    await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      window.__scrollArgs = [];
      const original = viewport.scroll.bind(viewport);
      viewport.scroll = (delta, debounce, loop) => {
        window.__scrollArgs.push(debounce);
        return original(delta, debounce, loop);
      };
    });
    await page.keyboard.press('j');
    assert.deepEqual(await page.evaluate(() => window.__scrollArgs), [false],
      'slice scrolling still debounces the image load');

    const firstSeries = await series();
    // The viewer opens the last series of the study, so "previous" is the
    // direction that is guaranteed to move; "next" then returns.
    await page.keyboard.press('Shift+Comma');
    await page.waitForFunction(previous => {
      const {viewportGridService} = window.__ohifTestContext.servicesManager.services;
      const state = viewportGridService.getState();
      return state.viewports.get(state.activeViewportId).displaySetInstanceUIDs.join(',') !== previous;
    }, firstSeries);
    const secondSeries = await series();
    assert.notEqual(secondSeries, firstSeries, 'Shift+< did not switch series');
    await page.keyboard.press('Shift+Period');
    await page.waitForFunction(previous => {
      const {viewportGridService} = window.__ohifTestContext.servicesManager.services;
      const state = viewportGridService.getState();
      return state.viewports.get(state.activeViewportId).displaySetInstanceUIDs.join(',') !== previous;
    }, secondSeries);
    assert.equal(await series(), firstSeries, 'Shift+> did not switch back');

    const activeTool = () => page.evaluate(() => {
      const {viewportGridService, toolGroupService} = window.__ohifTestContext.servicesManager.services;
      const group = toolGroupService.getToolGroupForViewport(viewportGridService.getState().activeViewportId);
      return group?.getActivePrimaryMouseButtonTool();
    });
    await page.keyboard.press('w');
    await page.waitForFunction(() => {
      const {viewportGridService, toolGroupService} = window.__ohifTestContext.servicesManager.services;
      const group = toolGroupService.getToolGroupForViewport(viewportGridService.getState().activeViewportId);
      return group?.getActivePrimaryMouseButtonTool() === 'WindowLevel';
    });
    assert.equal(await activeTool(), 'WindowLevel', 'W did not activate Window Level');
    await page.keyboard.press('b');
    await page.waitForFunction(() => {
      const {viewportGridService, toolGroupService} = window.__ohifTestContext.servicesManager.services;
      const group = toolGroupService.getToolGroupForViewport(viewportGridService.getState().activeViewportId);
      return group?.getActivePrimaryMouseButtonTool() === 'StackScroll';
    });

    // KDDV palette: both side rails are emerald (#287233) instead of navy.
    const railColours = await page.evaluate(() => ['left', 'right'].map(side =>
      getComputedStyle(document.querySelector(
        `[data-panel-id="viewerLayoutResizable${side === 'left' ? 'Left' : 'Right'}Panel"] > div`))
        .backgroundColor));
    assert.deepEqual(railColours, ['rgb(40, 113, 51)', 'rgb(40, 113, 51)'], 'side rails are not emerald');
    // Rail icons (gear, trash, "Studies →") follow --primary: dark green.
    assert.equal(await page.evaluate(() => getComputedStyle(
      document.querySelector('[data-cy="local-settings-btn"]')).color), 'rgb(15, 61, 23)',
      'rail icons are not dark green');
    // Metadata rows sit in the corners: 8px in, not the stock 34px.
    const overlayOffsets = await page.evaluate(() => {
      const pane = document.querySelector('[data-cy="viewport-pane"]').getBoundingClientRect();
      return [...document.querySelectorAll('[data-cy^="viewport-overlay-"]')]
        .filter(overlay => overlay.innerText.trim())
        .map(overlay => {
          const rect = overlay.getBoundingClientRect();
          return overlay.dataset.cy.includes('top') ? Math.round(rect.top - pane.top) :
            Math.round(pane.bottom - rect.bottom);
        });
    });
    assert.ok(overlayOffsets.length > 0 && overlayOffsets.every(offset => offset <= 10),
      `overlay rows are not in the corners: ${overlayOffsets}`);

    // Zoom mode: Z repaints the active frame yellow and turns j/k into zoom, B
    // (the scroll tool) leaves it again.
    const frameColour = () => page.evaluate(() => getComputedStyle(
      document.querySelector('[data-cy="viewport-pane"][data-is-active="true"]')
        .parentElement.parentElement.lastElementChild).borderColor);
    const parallelScale = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale;
    });
    assert.equal(await frameColour(), 'rgb(91, 205, 230)', 'idle frame is not the cyan accent');
    await page.keyboard.press('z');
    await page.waitForFunction(() => document.documentElement.hasAttribute('data-kddv-zoom'));
    assert.equal(await frameColour(), 'rgb(255, 255, 0)', 'zoom mode did not repaint the frame');
    const scaleBefore = await parallelScale();
    const indexBeforeZoom = await imageIndex();
    await page.keyboard.press('j');
    await page.waitForFunction(scale => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale < scale;
    }, scaleBefore);
    assert.equal(await imageIndex(), indexBeforeZoom, 'j must zoom, not scroll, in zoom mode');
    const zoomedIn = await parallelScale();
    await page.keyboard.press('k');
    await page.waitForFunction(scale => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale > scale;
    }, zoomedIn);
    await page.keyboard.press('b');
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-kddv-zoom'));
    assert.equal(await frameColour(), 'rgb(91, 205, 230)', 'B did not leave zoom mode');

    // Ctrl+h/j/k/l pans the image in both modes, like dragging with the wheel
    // held. One key per axis, and opposite keys must move opposite ways (the
    // direction itself is a user preference, see HANDOFF).
    const focalPoint = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().focalPoint;
    });
    const pannedBy = async keys => {
      const before = await focalPoint();
      for (const key of keys) await page.keyboard.press(key);
      await page.waitForTimeout(120);
      const after = await focalPoint();
      return after.map((value, index) => value - before[index]);
    };
    const panDown = await pannedBy(['Control+j']);
    assert.ok(Math.abs(panDown[1]) > 0.01 && Math.abs(panDown[0]) < 1e-6,
      `Ctrl+J must pan along one axis only: ${panDown}`);
    const panUp = await pannedBy(['Control+k']);
    assert.ok(Math.sign(panUp[1]) === -Math.sign(panDown[1]), `Ctrl+K must pan against Ctrl+J: ${panUp}`);
    const panRight = await pannedBy(['Control+l']);
    assert.ok(Math.abs(panRight[0]) > 0.01 && Math.abs(panRight[1]) < 1e-6,
      `Ctrl+L must pan along one axis only: ${panRight}`);
    const panLeft = await pannedBy(['Control+h']);
    assert.ok(Math.sign(panLeft[0]) === -Math.sign(panRight[0]),
      `Ctrl+H must pan against Ctrl+L: ${panLeft}`);
    await page.keyboard.press('z');
    const zoomPan = await pannedBy(['Control+j']);
    assert.ok(Math.abs(zoomPan[1]) > 0.01, 'Ctrl+J must pan while zoom mode is on');
    await page.keyboard.press('z');
    await page.evaluate(() => window.__ohifTestContext.commandsManager.runCommand('resetViewport'));

    // F1 opens the searchable hotkey window.
    await page.keyboard.press('F1');
    const hotkeys = page.locator('[data-cy="kddv-hotkeys"]');
    await hotkeys.waitFor();
    const allRows = await hotkeys.locator('kbd').count();
    assert.ok(allRows > 20, `hotkey window lists only ${allRows} bindings`);
    assert.match(await hotkeys.innerText(), /Open MPR \(F2\)/);
    assert.match(await hotkeys.innerText(), /Pan image \(both modes\)/);
    const search = hotkeys.locator('input');
    await search.fill('mpr');
    const filteredRows = await hotkeys.locator('kbd').count();
    assert.ok(filteredRows > 0 && filteredRows < allRows, 'search did not filter the list');
    assert.match(await hotkeys.innerText(), /F2/);
    await search.fill('shift+.');
    assert.match(await hotkeys.innerText(), /Next Series/);
    await search.fill('zzz');
    assert.match(await hotkeys.innerText(), /Ничего не найдено/);
    await page.keyboard.press('Escape');
    await hotkeys.waitFor({state: 'detached'});

    await page.screenshot({path: 'verification/kddv-ui.png'});
    assert.deepEqual(errors, [], 'page errors');
    assert.deepEqual(external, [], 'external requests');
    console.log(JSON.stringify({result: 'PASS', panes: await panes(), series: await series()}));
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error(error);
  process.exit(1);
});
