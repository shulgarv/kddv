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

    // Settings menu keeps the stock entries reachable, plus the local dialog.
    await page.click('[data-cy="local-settings-btn"]');
    const items = await page.locator('[data-cy="local-settings-menu"] button').allTextContents();
    assert.deepEqual(items, ['Настройки (F12)', 'Хоткеи (F1)', 'Тема', 'О программе']);
    await page.keyboard.press('Escape');

    // Keyboard paths that replaced toolbar controls.
    await page.keyboard.press('Alt+2');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 2);
    await page.keyboard.press('Alt+3');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 4);
    await page.keyboard.press('Alt+1');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 1);
    assert.equal(await panes(), 1, 'Alt+1 did not restore a single pane');

    // Plain h/l move the active pane through the layout order and wrap at the
    // ends. Four panes keep the direction unambiguous.
    const activeViewportId = () => page.evaluate(() => window.__ohifTestContext
      .servicesManager.services.viewportGridService.getState().activeViewportId);
    await page.keyboard.press('Alt+3');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 4);
    const gridIds = await page.evaluate(() => [...window.__ohifTestContext.servicesManager
      .services.viewportGridService.getState().viewports.keys()]);
    assert.equal(gridIds.length, 4, '2x2 layout did not mount four panes');
    const startActive = await activeViewportId();
    const startPaneIndex = gridIds.indexOf(startActive);
    await page.keyboard.press('l');
    await page.waitForFunction(next => window.__ohifTestContext.servicesManager.services
      .viewportGridService.getState().activeViewportId === next,
      gridIds[(startPaneIndex + 1) % 4]);
    await page.keyboard.press('h');
    await page.waitForFunction(previous => window.__ohifTestContext.servicesManager.services
      .viewportGridService.getState().activeViewportId === previous, startActive);
    // Wrapping: H from the first pane lands on the last one.
    await page.evaluate(id => window.__ohifTestContext.servicesManager.services
      .viewportGridService.setActiveViewportId(id), gridIds[0]);
    await page.keyboard.press('h');
    await page.waitForFunction(last => window.__ohifTestContext.servicesManager.services
      .viewportGridService.getState().activeViewportId === last, gridIds[3]);
    // Enter expands the active pane to one-up and brings the same grid back.
    await page.keyboard.press('l');
    const expandedId = await activeViewportId();
    const gridSeries = await page.evaluate(() => [...window.__ohifTestContext.servicesManager
      .services.viewportGridService.getState().viewports.values()]
      .map(viewport => viewport.displaySetInstanceUIDs.join(',')));
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 1);
    assert.equal(await activeViewportId(), expandedId, 'Enter must expand the active pane');
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 4);
    assert.equal(await activeViewportId(), expandedId, 'Enter must restore the same active pane');
    assert.deepEqual(await page.evaluate(() => [...window.__ohifTestContext.servicesManager
      .services.viewportGridService.getState().viewports.values()]
      .map(viewport => viewport.displaySetInstanceUIDs.join(','))), gridSeries,
      'Enter must restore the previous series assignment');
    // A single pane has nowhere to go: h/l must be inert, not an error.
    await page.keyboard.press('Alt+1');
    await page.waitForFunction(() => document.querySelectorAll('[data-cy="viewport-pane"]').length === 1);
    const singleActive = await activeViewportId();
    await page.keyboard.press('l');
    await page.waitForTimeout(80);
    assert.equal(await activeViewportId(), singleActive, 'h/l must not change the pane in a 1x1 layout');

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

    // KDDV palette: the theme sheet has to beat the bundle's own tokens, and the
    // rails are panel surfaces now — the stock build paints them navy, the old
    // KDDV build painted them a saturated emerald; both competed with the accent.
    const palette = await page.evaluate(() => {
      const style = getComputedStyle(document.documentElement);
      return {
        background: style.getPropertyValue('--background').trim(),
        primary: style.getPropertyValue('--primary').trim(),
        railColours: ['left', 'right'].map(side => getComputedStyle(document.querySelector(
          `[data-panel-id="viewerLayoutResizable${side === 'left' ? 'Left' : 'Right'}Panel"] > div`))
          .backgroundColor),
        gearColour: getComputedStyle(document.querySelector('[data-cy="local-settings-btn"]')).color,
      };
    });
    assert.equal(palette.background, '160 25% 6%', 'KDDV theme did not replace --background');
    assert.equal(palette.primary, '150 52% 67%', 'KDDV theme did not replace --primary');
    // Left rail is the muted surface, right rail the page colour; neither is navy.
    assert.deepEqual(palette.railColours, ['rgb(25, 36, 32)', 'rgb(11, 19, 17)'],
      'side rails are not the panel colours');
    // Rail icons (gear, trash, "Studies →") follow --primary: mint.
    assert.equal(palette.gearColour, 'rgb(127, 215, 171)', 'rail icons are not the mint accent');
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

    // Zoom is a held modifier: while Z is down j/k zoom and the frame is
    // amber; releasing Z hands j/k back to slice scrolling.
    const frameColour = () => page.evaluate(() => getComputedStyle(
      document.querySelector('[data-cy="viewport-pane"][data-is-active="true"]')
        .parentElement.parentElement.lastElementChild).borderColor);
    const parallelScale = () => page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale;
    });
    assert.equal(await frameColour(), 'rgb(127, 215, 171)', 'idle frame is not the mint accent');
    await page.keyboard.down('z');
    await page.waitForFunction(() => document.documentElement.hasAttribute('data-kddv-zoom'));
    assert.equal(await frameColour(), 'rgb(250, 192, 56)', 'held Z did not repaint the frame');
    const scaleBefore = await parallelScale();
    const indexBeforeZoom = await imageIndex();
    await page.keyboard.press('j');
    await page.waitForFunction(scale => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale < scale;
    }, scaleBefore);
    assert.equal(await imageIndex(), indexBeforeZoom, 'j must zoom, not scroll, while Z is held');
    const zoomedIn = await parallelScale();
    await page.keyboard.press('k');
    await page.waitForFunction(scale => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale > scale;
    }, zoomedIn);
    await page.keyboard.up('z');
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-kddv-zoom'));
    assert.equal(await frameColour(), 'rgb(127, 215, 171)', 'releasing Z did not restore the frame');
    // The key is a modifier again, not a disabled tool: j scrolls once more.
    const indexAfterZoom = await imageIndex();
    await page.keyboard.press('j');
    await waitForIndex(indexAfterZoom + 1);

    // D: keyboard ruler. The millimetre values must follow the viewport's own
    // world scale (what the Length tool reports for that span), the ruler moves
    // and turns by keys, and Shift+J/K still pages slices.
    const rulerCircle = () => page.evaluate(() => {
      const circle = document.querySelector('[data-cy="kddv-ruler"] circle');
      return circle ? [Math.round(Number(circle.getAttribute('cx'))),
        Math.round(Number(circle.getAttribute('cy')))] : null;
    });
    const waitForCircle = (x, y) => page.waitForFunction(([cx, cy]) => {
      const circle = document.querySelector('[data-cy="kddv-ruler"] circle');
      return circle && Math.round(Number(circle.getAttribute('cx'))) === cx &&
        Math.round(Number(circle.getAttribute('cy'))) === cy;
    }, [x, y]);
    await page.keyboard.press('d');
    await page.waitForFunction(() => document.documentElement.hasAttribute('data-kddv-measure'));
    await page.locator('[data-cy="kddv-ruler"]').waitFor();
    const purple = await page.evaluate(() => {
      const probe = document.createElement('div');
      probe.style.color = 'hsl(280 70% 55%)';
      document.body.append(probe);
      const colour = getComputedStyle(probe).color;
      probe.remove();
      return colour;
    });
    assert.equal(await frameColour(), purple, 'measure mode did not repaint the frame purple');
    // The overlay must cover exactly the active canvas and swallow no input.
    const overlayFit = await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const canvas = viewport.canvas.getBoundingClientRect();
      const ruler = document.querySelector('[data-cy="kddv-ruler"]');
      const svg = ruler.getBoundingClientRect();
      return {pointer: getComputedStyle(ruler).pointerEvents,
        offsets: [Math.abs(svg.left - canvas.left), Math.abs(svg.top - canvas.top),
          Math.abs(svg.width - canvas.width), Math.abs(svg.height - canvas.height)]};
    });
    assert.equal(overlayFit.pointer, 'none', 'ruler overlay must not take mouse input');
    assert.ok(overlayFit.offsets.every(offset => offset < 2),
      `ruler overlay misses the canvas: ${overlayFit.offsets}`);
    // Accuracy: every labelled tick must sit at the millimetre distance its
    // text claims. Labels of one axis differ only along that axis, so the pixel
    // gap between neighbours can be converted with the viewport's own scale.
    const mmPerPixel = await page.evaluate(() => {
      const services = window.__ohifTestContext.servicesManager.services;
      const viewport = services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId);
      const rect = viewport.canvas.getBoundingClientRect();
      const centre = [rect.width / 2, rect.height / 2];
      const from = viewport.canvasToWorld(centre);
      const to = viewport.canvasToWorld([centre[0] + 100, centre[1]]);
      return Math.hypot(...to.map((value, index) => value - from[index])) / 100;
    });
    const rulerLabels = await page.evaluate(() => [...document
      .querySelectorAll('[data-cy="kddv-ruler"] text')]
      .filter(node => node.dataset.cy !== 'kddv-ruler-caption')
      .map(node => ({value: Number(node.textContent), x: Number(node.getAttribute('x')),
        y: Number(node.getAttribute('y'))}))
      .filter(label => Number.isFinite(label.value) && label.value > 0));
    // Labels of one axis share a row (horizontal) or a column (vertical), and
    // the axis line itself is the row/column holding the most of them.
    const biggestGroup = keyOf => {
      const groups = new Map();
      for (const label of rulerLabels) {
        const key = keyOf(label);
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(label);
      }
      return [...groups.values()].sort((left, right) => right.length - left.length)[0] || [];
    };
    const labelledAxes = [
      {group: biggestGroup(label => label.y.toFixed(1)), along: 'x'},
      {group: biggestGroup(label => label.x.toFixed(1)), along: 'y'},
    ];
    assert.ok(labelledAxes.every(axis => axis.group.length >= 3),
      `ruler did not label ticks on both axes: ${labelledAxes.map(axis => axis.group.length)}`);
    for (const {group, along} of labelledAxes) {
      const sorted = [...group].sort((left, right) => left[along] - right[along]);
      for (let index = 1; index < sorted.length; index++) {
        if (sorted[index].value === sorted[index - 1].value) continue;
        const pixels = Math.abs(sorted[index][along] - sorted[index - 1][along]);
        const claimed = Math.abs(sorted[index].value - sorted[index - 1].value);
        const measured = pixels * mmPerPixel;
        assert.ok(Math.abs(measured - claimed) <= Math.max(0.3, claimed * 0.02),
          `tick gap ${claimed} mm spans ${measured.toFixed(2)} mm in world space`);
      }
    }
    // Labels are evenly spaced and the step comes from the 1/2/5 series: the
    // older rule labelled every N-th minor tick, which produced values like 12
    // and 24 that are slow to count.
    const roundSteps = [0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500];
    for (const {group} of labelledAxes) {
      const values = [...new Set(group.map(label => label.value))]
        .sort((left, right) => left - right);
      const gaps = values.slice(1).map((value, index) => value - values[index]);
      assert.ok(gaps.length >= 1, 'the ruler must label at least two ticks');
      assert.ok(gaps.every(gap => Math.abs(gap - gaps[0]) < 1e-6),
        `ruler labels must be evenly spaced, got steps ${gaps}`);
      assert.ok(roundSteps.some(step => Math.abs(step - gaps[0]) < 1e-6),
        `ruler label step ${gaps[0]} must be a round 1/2/5 value`);
    }
    // Movement: one 8px step per press, one key per direction.
    const [startX, startY] = await rulerCircle();
    await page.keyboard.press('l');
    await waitForCircle(startX + 8, startY);
    await page.keyboard.press('h');
    await waitForCircle(startX, startY);
    await page.keyboard.press('j');
    await waitForCircle(startX, startY + 8);
    await page.keyboard.press('k');
    await waitForCircle(startX, startY);
    // Rotation: Shift+L clockwise, Shift+H counter-clockwise, 5° per press.
    const caption = () => page.evaluate(() =>
      document.querySelector('[data-cy="kddv-ruler-caption"]')?.textContent || '');
    await page.keyboard.press('Shift+L');
    await page.waitForFunction(() => /·\s*5°/.test(
      document.querySelector('[data-cy="kddv-ruler-caption"]')?.textContent || ''));
    assert.match(await caption(), /5°/);
    await page.keyboard.press('Shift+H');
    await page.keyboard.press('Shift+H');
    await page.waitForFunction(() => /·\s*-5°/.test(
      document.querySelector('[data-cy="kddv-ruler-caption"]')?.textContent || ''));
    assert.deepEqual(await rulerCircle(), [startX, startY], 'rotation must not move the ruler');
    // Slices: j/k belong to the ruler here, Shift+J/K still page.
    const indexInMeasure = await imageIndex();
    await page.keyboard.press('j');
    await page.waitForTimeout(80);
    assert.equal(await imageIndex(), indexInMeasure, 'j must move the ruler, not the slice');
    assert.deepEqual(await rulerCircle(), [startX, startY + 8], 'j did not move the ruler down');
    await page.keyboard.press('Shift+J');
    await waitForIndex(indexInMeasure + 1);
    assert.deepEqual(await rulerCircle(), [startX, startY + 8], 'Shift+J must not move the ruler');
    // B leaves measure mode and the ruler goes away until the next entry.
    await page.keyboard.press('b');
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-kddv-measure'));
    assert.equal(await page.locator('[data-cy="kddv-ruler"]').count(), 1,
      'ruler element must stay for the next mode entry');
    assert.equal(await page.evaluate(() => getComputedStyle(
      document.querySelector('[data-cy="kddv-ruler"]')).display), 'none', 'ruler is still visible');
    assert.equal(await frameColour(), 'rgb(127, 215, 171)', 'B did not restore the frame colour');
    // Held Z zooms inside measure mode without moving the ruler or leaving the
    // mode: the two gestures share j/k, the modifier decides.
    await page.keyboard.press('d');
    await page.waitForFunction(() => document.documentElement.hasAttribute('data-kddv-measure') &&
      document.querySelector('[data-cy="kddv-ruler"] circle'));
    const rulerBeforeZoom = await rulerCircle();
    const measureScale = await parallelScale();
    await page.keyboard.down('z');
    await page.keyboard.press('j');
    await page.waitForFunction(scale => {
      const services = window.__ohifTestContext.servicesManager.services;
      return services.cornerstoneViewportService.getCornerstoneViewport(
        services.viewportGridService.getState().activeViewportId).getCamera().parallelScale < scale;
    }, measureScale);
    assert.equal(await page.evaluate(() =>
      document.documentElement.hasAttribute('data-kddv-measure')), true,
      'Z must not leave measure mode');
    assert.deepEqual(await rulerCircle(), rulerBeforeZoom, 'Z+J must zoom, not move the ruler');
    await page.keyboard.up('z');
    await page.keyboard.press('b');


    // Ctrl+h/j/k/l pans the image in both modes, like dragging with the wheel
    // held. One key per axis, and opposite keys must move opposite ways (the
    // direction itself is a user preference, see README.md).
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
    await page.keyboard.down('z');
    const zoomPan = await pannedBy(['Control+j']);
    assert.ok(Math.abs(zoomPan[1]) > 0.01, 'Ctrl+J must pan while Z is held');
    await page.keyboard.up('z');
    await page.evaluate(() => window.__ohifTestContext.commandsManager.runCommand('resetViewport'));

    // F1 opens the searchable hotkey window.
    await page.keyboard.press('F1');
    const hotkeys = page.locator('[data-cy="kddv-hotkeys"]');
    await hotkeys.waitFor();
    const allRows = await hotkeys.locator('kbd').count();
    assert.ok(allRows > 20, `hotkey window lists only ${allRows} bindings`);
    assert.match(await hotkeys.innerText(), /Open MPR \(F2\)/);
    assert.match(await hotkeys.innerText(), /Pan image \(both modes\)/);
    assert.match(await hotkeys.innerText(), /Measure mode \(toggle, purple frame\)/);
    assert.match(await hotkeys.innerText(), /Zoom: hold Z with J\/K/);
    assert.match(await hotkeys.innerText(), /Length \(Shift\+D\)/);
    assert.match(await hotkeys.innerText(), /Expand pane/);
    assert.match(await hotkeys.innerText(), /Next \/ previous pane/);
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
