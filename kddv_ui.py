"""KDDV patches for the pinned 3.13.12 bundle: minimal header, no unused modes.

Applied after the compatibility patches in apply-local-compatibility.py, so the
result stays reproducible from a pristine bundle. Every anchor is an exact
string from the installed build; a mismatch refuses the patch instead of
producing a half-modified viewer.
"""

MARKER = 'KDDV-UI-PATCH'

# Modes are loaded eagerly at startup (appInit imports every default mode
# regardless of the route), so dropping the registration is what removes their
# chunks and customizations from the boot path. The loader branches stay: they
# are unreachable once nothing registers the module id.
REMOVED_REGISTRATIONS = (
    'pluginImports_modes.push("@ohif/mode-segmentation");\n',
    'pluginImports_modes.push("@ohif/mode-tmtv");\n',
    'pluginImports_modes.push("@ohif/mode-microscopy");\n',
    'pluginImports_modes.push("@ohif/mode-preclinical-4d");\n',
    'pluginImports_modes.push("@ohif/mode-ultrasound-pleura-bline");\n',
    # The ultrasound extension is only a dependency of the removed mode.
    'pluginImports_extensions.push("@ohif/extension-ultrasound-pleura-bline");\n',
)

# The stock header renders undo/redo, two dividers, patient info and a settings
# dropdown; KDDV hides all of them (settings open from the right rail, see
# app-config.js). Without them the bar is an empty 48px strip, so the component
# renders nothing at all.
HEADER = '''function Header_Header() {
  // KDDV-UI-PATCH: the bar carried the logo, undo/redo, patient info and the
  // settings menu. All of them are gone, so the 48px strip is just empty space;
  // the viewport grid starts at the top of the window instead.
  return null;
}
'''


# The About dialog hardcodes the upstream product name.
ABOUT_PRODUCT_OLD = '.VTU.ProductName, null, "OHIF Viewer")'
ABOUT_PRODUCT_NEW = '.VTU.ProductName, null, "KDDV (OHIF 3.13.12)")'


def patch_default_bundle(source):
    """Rename the product in the About dialog (89.bundle, the default extension)."""
    if ABOUT_PRODUCT_NEW in source:
        return source
    if source.count(ABOUT_PRODUCT_OLD) != 1:
        raise RuntimeError('Unexpected About dialog product name')
    return source.replace(ABOUT_PRODUCT_OLD, ABOUT_PRODUCT_NEW)


def patch(source):
    """Return the source with the KDDV header and mode registrations."""
    if MARKER in source:
        return source
    for registration in REMOVED_REGISTRATIONS:
        if source.count(registration) != 1:
            raise RuntimeError(f'Unexpected KDDV mode registration: {registration.strip()}')
        source = source.replace(registration, '')
    start = source.index('function Header_Header({')
    end = source.index('\n/* export default */ const components_Header_Header = (Header_Header);', start)
    return source[:start] + HEADER + source[end:]
