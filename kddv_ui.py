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
# dropdown. KDDV keeps the patient info only; settings open from the right rail
# (see app-config.js). Replacing the whole component keeps the remainder of the
# header layout (centered toolbar slot, sticky nav) intact.
HEADER = '''function Header_Header({
  children,
  isReturnEnabled = true,
  onClickReturnButton,
  isSticky = false,
  WhiteLabeling,
  PatientInfo,
  ...props
}) {
  // KDDV-UI-PATCH: no undo/redo, no header menu, no dividers.
  const onClickReturn = () => {
    if (isReturnEnabled && onClickReturnButton) {
      onClickReturnButton();
    }
  };
  return /*#__PURE__*/react.createElement(IconPresentationProvider, {
    size: 'large',
    IconContainer: ToolButton_ToolButton
  }, /*#__PURE__*/react.createElement(components_NavBar, Header_extends({
    isSticky: isSticky
  }, props), /*#__PURE__*/react.createElement('div', {
    className: 'relative h-[48px] items-center'
  }, /*#__PURE__*/react.createElement('div', {
    className: 'absolute left-0 top-1/2 flex -translate-y-1/2 items-center'
  }, /*#__PURE__*/react.createElement('div', {
    className: classnames_default()('mr-3 inline-flex items-center', isReturnEnabled && 'cursor-pointer'),
    onClick: onClickReturn,
    'data-cy': 'return-to-work-list'
  }, isReturnEnabled && /*#__PURE__*/react.createElement(Icons.ArrowLeft, {
    className: 'text-primary ml-1 h-7 w-7'
  }), /*#__PURE__*/react.createElement('div', {
    className: 'ml-1'
  }, WhiteLabeling?.createLogoComponentFn?.(react, props) || /*#__PURE__*/react.createElement(Icons.OHIFLogo, null)))), /*#__PURE__*/react.createElement('div', {
    className: 'absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 transform'
  }, /*#__PURE__*/react.createElement('div', {
    className: 'flex items-center justify-center space-x-2'
  }, children)), /*#__PURE__*/react.createElement('div', {
    className: 'absolute right-0 top-1/2 flex -translate-y-1/2 select-none items-center'
  }, PatientInfo))));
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
