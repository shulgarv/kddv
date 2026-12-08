"""Version-checked Measurements panel fix plus KDDV theme links for the pinned OHIF 3.13.12."""
import gzip
import hashlib
import json
from pathlib import Path
from viewer_ui import apply_default_extension

ROOT = Path(__file__).resolve().parent
BUNDLE = ROOT / 'www/3760.bundle.bc58ee8705a94523.js'
PRISTINE_SHA256 = 'af0b258d8a220383b7e55d62a3d4a96777a127935e3c5a71134f8f3d2c0877f8'


THEME_LINK = '<link href="/kddv-theme.css" rel="stylesheet">'
# CPU-реслайс MPR (mpr-reslice.js) грузится до app-config.js: это обычный
# скрипт с геометрией плоскостей, без сборки и без зависимостей.
RESLICE_SCRIPT = '<script src="/mpr-reslice.js"></script>'
CONFIG_SCRIPT = '<script rel="preload" as="script" src="/app-config.js"></script>'
RESLICE_SOURCE = ROOT / 'mpr-reslice.js'
RESLICE_SERVED = ROOT / 'www/mpr-reslice.js'
ICON_LINK = '<link href="/assets/kddv-icon.svg" rel="icon" type="image/svg+xml" sizes="any">'
STYLESHEET_MARKER = '<link href="/app.bundle.css" rel="stylesheet">'


def apply_theme_links():
    """Link the KDDV style sheet and app icon from the viewer's index.html.

    index.html is extracted from the OHIF image on every reinstall, so the same
    repair runs each time. Both links go right after app.bundle.css: the theme
    restates the colour tokens the bundle declares on `:root`, and at equal
    specificity the later rule wins. Doing this here rather than from
    app-config.js keeps a stylesheet in <head> where the browser can apply it
    before the first paint instead of after the bundle is parsed.
    """
    index = ROOT / 'www/index.html'
    html = index.read_text()
    if THEME_LINK in html and ICON_LINK in html:
        print('KDDV theme links already applied')
        return
    if html.count(STYLESHEET_MARKER) != 1:
        raise RuntimeError('Unexpected index.html: no single app.bundle.css link')
    html = html.replace(STYLESHEET_MARKER, STYLESHEET_MARKER + THEME_LINK + ICON_LINK)
    index.write_text(html)
    print('Linked KDDV theme and icon from index.html')


def apply_script_links():
    """Copy the CPU MPR reslicer next to the viewer and load it from index.html.

    index.html распаковывается из образа OHIF при каждой переустановке, поэтому
    ссылка чинится тем же прогоном, что и тема. Скрипт стоит перед
    app-config.js: app-config.js исполняется, пока <head> разбирается, и
    window.kddvReslice должен существовать к моменту, когда его спросят.
    """
    RESLICE_SERVED.write_bytes(RESLICE_SOURCE.read_bytes())
    index = ROOT / 'www/index.html'
    html = index.read_text()
    if RESLICE_SCRIPT in html:
        print('CPU reslice script already linked')
        return
    if html.count(CONFIG_SCRIPT) != 1:
        raise RuntimeError('Unexpected index.html: no single app-config.js script')
    index.write_text(html.replace(CONFIG_SCRIPT, RESLICE_SCRIPT + CONFIG_SCRIPT))
    print('Copied mpr-reslice.js and linked it from index.html')


def apply():
    patch = ROOT / 'compatibility/delete-measurements.js'
    command_patch = ROOT / 'compatibility/clear-measurements-command.js'
    record = ROOT / 'compatibility/installed-viewer-fixes.json'
    backup = ROOT / 'compatibility/measurement-tracking.original.js.gz'
    installed = BUNDLE.read_bytes()
    installed_hash = hashlib.sha256(installed).hexdigest()
    source_hash = hashlib.sha256(
        Path(__file__).read_bytes() + patch.read_bytes() + command_patch.read_bytes()
    ).hexdigest()
    previous = json.loads(record.read_text()) if record.exists() else {}
    if previous.get('patched_sha256') == installed_hash:
        if previous.get('source_sha256') == source_hash:
            print('Measurements panel fix already applied')
            return
        original = gzip.decompress(backup.read_bytes())
    else:
        original = installed
    if hashlib.sha256(original).hexdigest() != PRISTINE_SHA256:
        raise RuntimeError('Unexpected measurement-tracking bundle; refusing unknown build')
    source = original.decode()
    panel = source.index('function PanelMeasurementTableTracking(props)')
    start = source.index('  const onUntrackConfirm = () => {', panel)
    end = source.index('  const EmptyComponent =', start)
    source = source[:start] + patch.read_text() + source[end:]
    marker = '  return /*#__PURE__*/react.createElement(TrackedMeasurementsContext.Provider'
    if source.count(marker) != 1:
        raise RuntimeError('Unexpected tracking command registration')
    patched = source.replace(marker, command_patch.read_text() + marker).encode()
    if not backup.exists():
        backup.write_bytes(gzip.compress(original, mtime=0))
    temporary = BUNDLE.with_suffix('.js.tmp')
    temporary.write_bytes(patched)
    temporary.replace(BUNDLE)
    record.write_text(json.dumps({
        'version': '3.13.12', 'source_sha256': source_hash,
        'original_sha256': PRISTINE_SHA256,
        'patched_sha256': hashlib.sha256(patched).hexdigest(),
    }, indent=2) + '\n')
    print('Applied Measurements panel fix; original bundle backed up')


if __name__ == '__main__':
    apply()
    apply_default_extension()
    apply_theme_links()
    apply_script_links()
