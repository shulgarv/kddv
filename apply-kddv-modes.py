"""Remove SEG, PMAP, RT and video support from the pinned 3.13.12 basic mode.

The mode declares those extensions in `extensionDependencies`, and the app shell
imports every declared extension at startup, so the viewer paid for segmentation,
parametric maps, RT and video chunks even though KDDV has no UI for them. SR and
PDF stay: archives from PACS may contain reports, and they open without any UI.

Handlers and hanging-protocol viewport entries are dropped together with the
dependencies. Their identifiers are plain strings defined in this bundle, so no
code from the removed extensions is imported here — but leaving a handler whose
extension never loads would make the mode advertise display sets nobody owns.
"""
import gzip
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BUNDLE = ROOT / 'www/6749.bundle.b7c9a48118998723.js'
PRISTINE_SHA256 = '56a452c98e585d5617473a6a2b264a4d7c84b6d2cc326377de3d4cdf3a882360'
BACKUP = ROOT / 'compatibility/6749.bundle.original.js.gz'
RECORD = ROOT / 'compatibility/installed-kddv-modes.json'

REMOVED_DEPENDENCIES = (
    "  '@ohif/extension-cornerstone-dicom-seg': '^3.0.0',\n",
    "  '@ohif/extension-cornerstone-dicom-pmap': '^3.0.0',\n",
    "  '@ohif/extension-cornerstone-dicom-rt': '^3.0.0',\n",
    "  '@ohif/extension-dicom-video': '^3.0.1'\n",
)

HANDLERS_BEFORE = ('const sopClassHandlers = [dicomvideo.sopClassHandler, dicomecg.sopClassHandler, '
                   'dicomSeg.sopClassHandler, dicomPmap.sopClassHandler, ohif.sopClassHandler, '
                   'ohif.wsiSopClassHandler, dicompdf.sopClassHandler, '
                   'dicomsr.sopClassHandler3D, dicomsr.sopClassHandler, dicomRT.sopClassHandler];')
HANDLERS_AFTER = ('const sopClassHandlers = [dicomecg.sopClassHandler, ohif.sopClassHandler, '
                  'ohif.wsiSopClassHandler, dicompdf.sopClassHandler, '
                  'dicomsr.sopClassHandler3D, dicomsr.sopClassHandler];')

VIEWPORTS_BEFORE = (
    '\n    }, {\n      namespace: dicomSeg.viewport,\n'
    '      displaySetsToDisplay: [dicomSeg.sopClassHandler]\n    }, {\n'
    '      namespace: dicomPmap.viewport,\n'
    '      displaySetsToDisplay: [dicomPmap.sopClassHandler]\n    }, {\n'
    '      namespace: dicomRT.viewport,\n'
    '      displaySetsToDisplay: [dicomRT.sopClassHandler]\n    }'
)
VIEWPORTS_AFTER = '\n    }'

# The cornerstone toolbar module still ships SEG buttons whose `evaluate`
# functions live in the removed segmentation extension; the toolbar evaluates
# every registered button even though KDDV renders no toolbar, and a missing
# predicate throws. Empty the mode's button list instead of the sections.
TOOLBAR_BEFORE = "toolbarButtons: [{\n    $reference: 'cornerstone.toolbarButtons'\n  }],"
TOOLBAR_AFTER = 'toolbarButtons: [],'


def patch(source):
    """Return the mode bundle without SEG/PMAP/RT/video."""
    for dependency in REMOVED_DEPENDENCIES:
        if source.count(dependency) != 1:
            raise RuntimeError(f'Unexpected mode dependency: {dependency.strip()}')
        source = source.replace(dependency, '')
    if source.count(HANDLERS_BEFORE) != 1:
        raise RuntimeError('Unexpected sop class handler list')
    source = source.replace(HANDLERS_BEFORE, HANDLERS_AFTER)
    if source.count(VIEWPORTS_BEFORE) != 1:
        raise RuntimeError('Unexpected hanging protocol viewport list')
    source = source.replace(VIEWPORTS_BEFORE, VIEWPORTS_AFTER)
    if source.count(TOOLBAR_BEFORE) != 1:
        raise RuntimeError('Unexpected mode toolbar buttons')
    source = source.replace(TOOLBAR_BEFORE, TOOLBAR_AFTER)
    return source


def apply():
    installed = BUNDLE.read_bytes()
    installed_hash = hashlib.sha256(installed).hexdigest()
    source_hash = hashlib.sha256(
        Path(__file__).read_bytes()).hexdigest()
    previous = json.loads(RECORD.read_text()) if RECORD.exists() else {}
    if previous.get('patched_sha256') == installed_hash:
        if previous.get('source_sha256') == source_hash:
            print('KDDV mode trimming already applied')
            return
        original = gzip.decompress(BACKUP.read_bytes())
    else:
        original = installed
    if hashlib.sha256(original).hexdigest() != PRISTINE_SHA256:
        raise RuntimeError('Unexpected basic mode bundle; refusing to modify an unknown build')
    if not BACKUP.exists():
        BACKUP.write_bytes(gzip.compress(original, mtime=0))
    patched = patch(original.decode('utf-8')).encode('utf-8')
    temporary = BUNDLE.with_suffix('.js.tmp')
    temporary.write_bytes(patched)
    temporary.replace(BUNDLE)
    RECORD.write_text(json.dumps({
        'version': '3.13.12',
        'source_sha256': source_hash,
        'original_sha256': PRISTINE_SHA256,
        'patched_sha256': hashlib.sha256(patched).hexdigest(),
    }, indent=2) + '\n')
    print('Removed SEG, PMAP, RT and video from the basic mode; original bundle backed up')


if __name__ == '__main__':
    apply()
