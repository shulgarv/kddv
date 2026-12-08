"""Upload an oversized MPR volume as two 3D textures split along Z.

ANGLE rejects a single texture allocation larger than 1 GiB
(``maxTextureBytes``; GL_INVALID_OPERATION, "Texture total allocation size is
too large"), so a 1024x1024x629 16-bit CT volume (1.23 GiB) cannot be uploaded
as one texture. This patch keeps the vtkImageData, geometry, spacing and every
voxel unchanged and only splits the GPU upload into two textures. The volume
mapper samples the second texture above the split plane.

Patches applied to the installed OHIF app bundle:
  * vtkOpenGLTexture.create3DFromRaw: allocate two textures when needed;
  * vtkOpenGLTexture.activate/release: bind and release the second texture;
  * vtkStreamingOpenGLTexture slice uploads: route slices to the right texture;
  * vtkVolumeFS shader: sample either texture from normalized coordinates;
  * vtkOpenGLVolumeMapper uniforms: bind the second texture and split factors;
  * diagnostics: every volume allocation, its GL error, the geometry behind a
    non-finite sample count (see desktop/main.js: [kddv] lines go to the log).

A single 3D upload is one synchronous driver call over the whole volume. On
Windows that call has already stopped returning on a 512x512x341 CT (171 MiB):
the page froze between the allocation record and the next line, so the volume is
now uploaded in slices of at most UPLOAD_CHUNK_BYTES.
"""

LIMIT_BYTES = 900 * 1024 * 1024  # below ANGLE's hard 1 GiB per allocation
# One texSubImage3D call per volume was enough to freeze the GPU process on a
# 171 MiB CT. Chunks keep each call small and name the slice it stopped at.
UPLOAD_CHUNK_BYTES = 8 * 1024 * 1024

MARKER = '__ohifLocalVolumeTextureSplit'

HELPERS = '''	publicAPI.localHasSplitTexture = () => !!model.localSplitHandle;
	publicAPI.localGetSplitInfo = () => {
		if (!model.localSplitHandle) return null;
		// The second texture repeats the split slice, so both textures hold the
		// neighbours needed for linear interpolation across the seam.
		const split = model.localSplitDepth;
		const depth = model.depth;
		return {
			offsetZ: split / depth,
			scaleLow: depth / (split + 1),
			scaleHigh: depth / (depth - split),
			boundaryZ: (split + 0.5) / depth,
			unit: typeof model.localSplitUnit === "number" ? model.localSplitUnit : -1
		};
	};
	publicAPI.localUploadSlices = (x, y, z, width, height, depth, pixels) => {
		if (!depth) return;
		const context = model.context;
		const split = model.localSplitDepth;
		// Layers per call follow the slice size, not a fixed number: one call must
		// stay under UPLOAD_CHUNK_BYTES whatever the in-plane resolution is.
		const bytesPerLayer = Math.max(1, Math.ceil(pixels.byteLength / (width * height * depth)));
		const layersPerCall = Math.max(1, Math.floor(LOCAL_UPLOAD_CHUNK_BYTES / (width * height * bytesPerLayer)));
		const upload = (handle, targetZ, layers, offsetLayers) => {
			if (layers <= 0) return;
			context.bindTexture(model.target, handle);
			const sliceSize = width * height;
			const calls = Math.ceil(layers / layersPerCall);
			for (let call = 0; call < calls; call++) {
				const start = call * layersPerCall;
				const count = Math.min(layersPerCall, layers - start);
				const from = offsetLayers + start;
				const chunk = pixels.subarray(from * sliceSize, (from + count) * sliceSize);
				const active = globalThis.__kddvGpuMprTrace;
				const trace = active?.texture === publicAPI && active.context === context ? active : null;
				const first = trace?.begin("texSubImage3D", ` z=${targetZ + start} layers=${count} bytes=${chunk.byteLength}`);
				context.texSubImage3D(model.target, 0, x, y, targetZ + start, width, height, count,
					model.format, model.openGLDataType, chunk);
				if (first) trace.note("texSubImage3D returned");
				if (trace) trace.uploadReturned(count);
			}
		};
		if (split) {
			// Low texture keeps slices [0..split], high texture [split..depth-1];
			// the shared slice makes the seam interpolation exact.
			const lowLayers = Math.max(0, Math.min(z + depth, split + 1) - z);
			upload(model.handle, z, lowLayers, 0);
			const highStart = Math.max(z, split);
			const highLayers = z + depth - highStart;
			upload(model.localSplitHandle, highStart - split, highLayers, highStart - z);
		} else upload(model.handle, z, depth, 0);
	};
	const localCreateSplitTexture = () => {
		const handle = model.context.createTexture();
		model.context.bindTexture(model.target, handle);
		model.context.texParameteri(model.target, model.context.TEXTURE_MIN_FILTER, publicAPI.getOpenGLFilterMode(model.minificationFilter));
		model.context.texParameteri(model.target, model.context.TEXTURE_MAG_FILTER, publicAPI.getOpenGLFilterMode(model.magnificationFilter));
		model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_S, publicAPI.getOpenGLWrapMode(model.wrapS));
		model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_T, publicAPI.getOpenGLWrapMode(model.wrapT));
		if (model._openGLRenderWindow.getWebgl2()) model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_R, publicAPI.getOpenGLWrapMode(model.wrapR));
		return handle;
	};
	const localSplitFlags = () => {
		try {
			return window.__ohifLocalVolumeTextureSplit || {};
		} catch (error) {
			return {};
		}
	};
	const localSplitDepthFor = (dataType) => {
		// Keep vtk texture sizes untouched unless a single 3D allocation would
		// exceed the WebGL limit. Geometry and voxel values stay original.
		if (model.numberOfDimensions !== 3 || model.depth < 8) return 0;
		const flags = localSplitFlags();
		// Test-only switches used by verification/test-full-resolution-mpr.cjs.
		if (flags.forceSingle) return 0;
		if (flags.forceSplit) return Math.ceil(model.depth / 2);
		const bytes = model.width * model.height * model.depth * Math.max(1, model.components) *
			model._openGLRenderWindow.getDefaultTextureByteSize(dataType, getNorm16Ext(), publicAPI.useHalfFloat());
		if (bytes <= LOCAL_TEXTURE_LIMIT_BYTES) return 0;
		return Math.ceil(model.depth / 2);
	};
	const localStorageStartedAt = {at: 0, trace: null};
	const localReportVolumeAllocation = (dataType, texStorage, hasData) => {
		// The MPR freeze on Windows leaves no trace anywhere else, so the size of
		// the allocation is written before it happens: desktop/main.js copies page
		// lines prefixed with [kddv] into the log next to the window profile.
		// The timestamp also starts the clock localReportStorageReady reports.
		try {
			localStorageStartedAt.at = performance.now();
			const bytes = model.width * model.height * model.depth * Math.max(1, model.components) *
				model._openGLRenderWindow.getDefaultTextureByteSize(dataType, getNorm16Ext(), publicAPI.useHalfFloat());
			console.info("[kddv] volume texture " + model.width + "x" + model.height + "x" + model.depth +
				" MiB=" + Math.round(bytes / 1048576) + " internalFormat=" + model.internalFormat +
				" split=" + (model.localSplitDepth || 0) + " texStorage=" + texStorage +
				" data=" + (hasData ? "yes" : "no") +
				" uploadChunkMiB=" + Math.round(LOCAL_UPLOAD_CHUNK_BYTES / 1048576) +
				" limitMiB=" + Math.round(LOCAL_TEXTURE_LIMIT_BYTES / 1048576));
		} catch (error) {}
		const trace = globalThis.__kddvGpuMprTrace;
		localStorageStartedAt.trace = null;
		if (trace?.claim(model.context, publicAPI, model.volumeId)) {
			localStorageStartedAt.trace = trace;
			trace.note(`storage before ${model.width}x${model.height}x${model.depth} ` +
				`internalFormat=${model.internalFormat} texStorage=${texStorage} split=${model.localSplitDepth || 0}`);
		}
	};
	const localReportStorageReady = () => {
		// Separates "the allocation itself never returned" from "the upload did not".
		localStorageStartedAt.trace?.note("storage returned");
		localStorageStartedAt.trace = null;
		try {
			console.info("[kddv] volume storage ok " +
				Math.round(performance.now() - localStorageStartedAt.at) + " ms, contextLost=" +
				model.context.isContextLost());
		} catch (error) {}
	};
	const localReportAllocationError = () => {
		// A refused allocation comes back as a GL error, not as an exception. The
		// flag is consumed here on purpose: nothing else checks it for this texture.
		try {
			if (model.context.isContextLost()) {
				console.error("[kddv] volume texture upload lost the context");
				return;
			}
			const code = model.context.getError();
			if (code) console.error("[kddv] volume texture upload glError=0x" + code.toString(16));
		} catch (error) {}
	};
	const localReleaseSplit = () => {
		if (!model.localSplitHandle) return;
		if (model.context) model.context.deleteTexture(model.localSplitHandle);
		if (model._openGLRenderWindow && model.localSplitProxy) model._openGLRenderWindow.deactivateTexture(model.localSplitProxy);
		model.localSplitHandle = 0;
		model.localSplitProxy = null;
		model.localSplitUnit = -1;
		model.localSplitDepth = 0;
	};
	const LOCAL_TEXTURE_LIMIT_BYTES = %d;
	const LOCAL_UPLOAD_CHUNK_BYTES = %d;
	try {
		window.%s = Object.assign({enabled: true, limitBytes: LOCAL_TEXTURE_LIMIT_BYTES},
			window.%s || {});
	} catch (error) {}
''' % (LIMIT_BYTES, UPLOAD_CHUNK_BYTES, MARKER, MARKER)

CREATE_3D_ORIGINAL = '''		if (rebuildEntireTexture) {
			if (useTexStorage(dataTypeToUse)) {
				model.context.texStorage3D(model.target, 1, model.internalFormat, model.width, model.height, model.depth);
				if (scaledData[0] != null) model.context.texSubImage3D(model.target, 0, 0, 0, 0, model.width, model.height, model.depth, model.format, model.openGLDataType, scaledData[0]);
			} else model.context.texImage3D(model.target, 0, model.internalFormat, model.width, model.height, model.depth, 0, model.format, model.openGLDataType, scaledData[0]);
			model._prevTexParams = getTexParams();
		} else if (hasUpdatedExtents) {'''

CREATE_3D_PATCHED = '''		if (rebuildEntireTexture) {
			model.localSplitDepth = localSplitDepthFor(dataTypeToUse);
			// Before the allocation, not after: a driver stall inside texStorage3D
			// never returns, and the log has to hold the attempt itself.
			localReportVolumeAllocation(dataTypeToUse, useTexStorage(dataTypeToUse), scaledData[0] != null);
			if (model.localSplitDepth) {
				const lowDepth = model.localSplitDepth + 1;
				const highDepth = model.depth - model.localSplitDepth;
				if (useTexStorage(dataTypeToUse)) {
					model.context.texStorage3D(model.target, 1, model.internalFormat, model.width, model.height, lowDepth);
					model.localSplitHandle = localCreateSplitTexture();
					model.context.texStorage3D(model.target, 1, model.internalFormat, model.width, model.height, highDepth);
				} else {
					model.context.texImage3D(model.target, 0, model.internalFormat, model.width, model.height, lowDepth, 0, model.format, model.openGLDataType, null);
					model.localSplitHandle = localCreateSplitTexture();
					model.context.texImage3D(model.target, 0, model.internalFormat, model.width, model.height, highDepth, 0, model.format, model.openGLDataType, null);
				}
				localReportStorageReady();
				publicAPI.bind();
				try {
					const splitRecord = window.__ohifLocalVolumeTextureSplit || {};
					splitRecord.lastSplit = {
						handle: model.handle, handleHigh: model.localSplitHandle,
						split: model.localSplitDepth, depthLow: lowDepth, depthHigh: highDepth,
						width: model.width, height: model.height,
						internalFormat: model.internalFormat
					};
					window.__ohifLocalVolumeTextureSplit = splitRecord;
				} catch (error) {}
				if (scaledData[0] != null) publicAPI.localUploadSlices(0, 0, 0, model.width, model.height, model.depth, scaledData[0]);
			} else if (useTexStorage(dataTypeToUse)) {
				model.context.texStorage3D(model.target, 1, model.internalFormat, model.width, model.height, model.depth);
				localReportStorageReady();
				// Same chunked upload as the split path: a single texSubImage3D over the
				// whole volume is what stopped returning on Windows.
				if (scaledData[0] != null) publicAPI.localUploadSlices(0, 0, 0, model.width, model.height, model.depth, scaledData[0]);
			} else {
				model.context.texImage3D(model.target, 0, model.internalFormat, model.width, model.height, model.depth, 0, model.format, model.openGLDataType, scaledData[0]);
				localReportStorageReady();
			}
			localReportAllocationError();
			model._prevTexParams = getTexParams();
		} else if (hasUpdatedExtents) {'''

EXTENT_ORIGINAL = '''				model.context.texSubImage3D(model.target, 0, extent[0], extent[2], extent[4], extentSize[0], extentSize[1], extentSize[2], model.format, model.openGLDataType, textureData);'''
EXTENT_PATCHED = '''				publicAPI.localUploadSlices(extent[0], extent[2], extent[4], extentSize[0], extentSize[1], extentSize[2], textureData);'''

ACTIVATE_ORIGINAL = '''	publicAPI.activate = () => {
		model._openGLRenderWindow.activateTexture(publicAPI);
		publicAPI.bind();
	};'''
ACTIVATE_PATCHED = '''	publicAPI.activate = () => {
		model._openGLRenderWindow.activateTexture(publicAPI);
		publicAPI.bind();
		if (model.localSplitHandle) {
			// The second half of an oversized volume needs its own texture unit
			// and the same sampling parameters as the primary texture: vtk may
			// switch to linear interpolation after the texture was created.
			model.localSplitProxy = model.localSplitProxy || {};
			model._openGLRenderWindow.activateTexture(model.localSplitProxy);
			model.context.bindTexture(model.target, model.localSplitHandle);
			model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_S, publicAPI.getOpenGLWrapMode(model.wrapS));
			model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_T, publicAPI.getOpenGLWrapMode(model.wrapT));
			if (model._openGLRenderWindow.getWebgl2()) model.context.texParameteri(model.target, model.context.TEXTURE_WRAP_R, publicAPI.getOpenGLWrapMode(model.wrapR));
			model.context.texParameteri(model.target, model.context.TEXTURE_MIN_FILTER, publicAPI.getOpenGLFilterMode(model.minificationFilter));
			model.context.texParameteri(model.target, model.context.TEXTURE_MAG_FILTER, publicAPI.getOpenGLFilterMode(model.magnificationFilter));
			model.localSplitUnit = model._openGLRenderWindow.getTextureUnitForTexture(model.localSplitProxy);
		}
	};'''

RELEASE_ORIGINAL = '''	publicAPI.releaseGraphicsResources = (rwin) => {
		if (rwin && model.handle) {'''
RELEASE_PATCHED = '''	publicAPI.releaseGraphicsResources = (rwin) => {
		localReleaseSplit();
		if (rwin && model.handle) {'''

STREAMING_SLICES = [
    ('''                publicAPI.bind();
                const zOffset = i;
                gl.texSubImage3D(model.target, 0, 0, 0, zOffset, model.width, model.height, 1, model.format, model.openGLDataType, pixData);
                publicAPI.deactivate();
                model.updatedFrames[i] = null;''',
     '''                const zOffset = i;
                publicAPI.localUploadSlices(0, 0, zOffset, model.width, model.height, 1, pixData);
                publicAPI.deactivate();
                model.updatedFrames[i] = null;'''),
    ('''            publicAPI.bind();
            let zOffset = i;
            gl.texSubImage3D(model.target, 0, 0, 0, zOffset, model.width, model.height, 1, model.format, model.openGLDataType, pixData);
            publicAPI.deactivate();''',
     '''            let zOffset = i;
            publicAPI.localUploadSlices(0, 0, zOffset, model.width, model.height, 1, pixData);
            publicAPI.deactivate();'''),
]

SHADER_SAMPLER_ORIGINAL = 'uniform highp sampler3D volumeTexture[vtkNumberOfVolumeTextures];\\nuniform sampler2D colorTexture;'
SHADER_SAMPLER_PATCHED = (
    'uniform highp sampler3D volumeTexture[vtkNumberOfVolumeTextures];\\n'
    'uniform highp sampler3D volumeTextureHigh;\\n'
    'uniform vec4 volumeSplitFactors;\\n'
    'vec4 localSampleVolumeTexture(vec3 pos) {\\n'
    '  if (volumeSplitFactors.y <= 0.0) return texture(volumeTexture[0], pos);\\n'
    '  if (volumeSplitFactors.z < 0.0 || pos.z < volumeSplitFactors.w) return texture(volumeTexture[0], vec3(pos.xy, pos.z * volumeSplitFactors.y));\\n'
    '  return texture(volumeTextureHigh, vec3(pos.xy, (pos.z - volumeSplitFactors.x) * volumeSplitFactors.z));\\n'
    '}\\nuniform sampler2D colorTexture;'
)

SHADER_SAMPLE_ORIGINAL = '\\n    return texture(volumeTexture[0], pos);\\n'
SHADER_SAMPLE_PATCHED = '\\n    return localSampleVolumeTexture(pos);\\n'

UNIFORM_ORIGINAL = '''		const volumeShadowSampleDistance = sampleDistance * model.renderable.getVolumeShadowSamplingDistFactor();
		program.setUniformf("volumeShadowSampleDistance", volumeShadowSampleDistance);
		model.scalarTextures.forEach((scalarTexture, component) => {
			program.setUniformi(`volumeTexture[${component}]`, scalarTexture.getTextureUnit());
		});'''
UNIFORM_PATCHED = '''		const volumeShadowSampleDistance = sampleDistance * model.renderable.getVolumeShadowSamplingDistFactor();
		program.setUniformf("volumeShadowSampleDistance", volumeShadowSampleDistance);
		model.scalarTextures.forEach((scalarTexture, component) => {
			program.setUniformi(`volumeTexture[${component}]`, scalarTexture.getTextureUnit());
		});
		if (program.isUniformUsed("volumeSplitFactors")) {
			// Bind the second half of an oversized volume texture. When the
			// volume fits in one texture the low texture is used for everything.
			const splitTexture = model.scalarTextures[0];
			const splitInfo = typeof splitTexture?.localGetSplitInfo === "function" ? splitTexture.localGetSplitInfo() : null;
			if (splitInfo && splitInfo.unit < 0) splitTexture.activate();
			const bound = splitInfo && typeof splitTexture?.localGetSplitInfo === "function" ? splitTexture.localGetSplitInfo() : null;
			if (bound) program.setUniform4f("volumeSplitFactors", bound.offsetZ, bound.scaleLow, bound.scaleHigh, bound.boundaryZ);
			else program.setUniform4f("volumeSplitFactors", 0, 1, -1, 2);
			if (program.isUniformUsed("volumeTextureHigh")) program.setUniformi("volumeTextureHigh", bound && bound.unit >= 0 ? bound.unit : splitTexture.getTextureUnit());
		}'''


# A non-finite sample count is substituted into the fragment shader as
# `#define vtkMaximumNumberOfSamples NaN`, which is not valid GLSL: the program
# fails to compile and the mapper then dereferences a null program. The value is
# Math.ceil(maximumRayLength / sampleDistance), so the geometry it was computed
# from is the only thing that explains it.
NAN_SAMPLES_ORIGINAL = '\t\tFSSource = ShaderProgram/* ["default"].substitute */.A.substitute(FSSource, "//VTK::MaximumNumberOfSamples", `${model.previousState.maximumNumberOfSamples}`).result;'
NAN_SAMPLES_PATCHED = '''\t\tif (!Number.isFinite(model.previousState.maximumNumberOfSamples)) {
\t\t\ttry {
\t\t\t\tconst localVolumeInput = model.currentValidInputs && model.currentValidInputs[0];
\t\t\t\tconst localImageData = localVolumeInput && localVolumeInput.imageData;
\t\t\t\tconst localRead = (name) => {
\t\t\t\t\ttry {
\t\t\t\t\t\treturn "[" + localImageData[name]().join(",") + "]";
\t\t\t\t\t} catch (error) {
\t\t\t\t\t\treturn "?";
\t\t\t\t\t}
\t\t\t\t};
\t\t\t\tconsole.error("[kddv] volume mapper samples " + model.previousState.maximumNumberOfSamples +
\t\t\t\t\t" sampleDistance=" + publicAPI.getCurrentSampleDistance(ren) +
\t\t\t\t\t" dimensions=" + localRead("getDimensions") + " spacing=" + localRead("getSpacing") +
\t\t\t\t\t" origin=" + localRead("getOrigin") + " bounds=" + localRead("getBounds"));
\t\t\t} catch (error) {}
\t\t}
''' + NAN_SAMPLES_ORIGINAL

MODULE_FLAG_ORIGINAL = 'function vtkOpenGLTexture(publicAPI, model) {'
MODULE_FLAG_PATCHED = """// Local: advertise the split volume upload before any volume is created, so
// app-config.js can keep the full in-plane resolution instead of downsampling.
try {
	window.%s = Object.assign({enabled: true, limitBytes: %d},
		window.%s || {});
} catch (error) {}
function vtkOpenGLTexture(publicAPI, model) {""" % (MARKER, LIMIT_BYTES, MARKER)


# These are the existing VTK status queries: report the return from the GL
# call separately from the query, without adding GPU synchronization calls.
SHADER_TRACE_HOOKS = [
    ('''		model.context.compileShader(model.handle);
		if (!model.context.getShaderParameter(model.handle, model.context.COMPILE_STATUS)) {''',
     '''		const activeTrace = globalThis.__kddvGpuMprTrace;
		const stage = model.shaderType === "Fragment" ? "compileShader fragment" : "compileShader vertex";
		const firstCompile = activeTrace?.shaderContext === model.context && activeTrace.begin(stage);
		model.context.compileShader(model.handle);
		if (firstCompile) activeTrace.note(stage + " returned");
		const shaderCompiled = model.context.getShaderParameter(model.handle, model.context.COMPILE_STATUS);
		if (firstCompile) activeTrace.note(stage + " status ok=" + Boolean(shaderCompiled));
		if (!shaderCompiled) {''', 'vtkShader.compile'),
    ('''		model.context.linkProgram(model.handle);
		if (!model.context.getProgramParameter(model.handle, model.context.LINK_STATUS)) {''',
     '''		const activeTrace = globalThis.__kddvGpuMprTrace;
		const firstLink = activeTrace?.shaderContext === model.context && activeTrace.begin("linkProgram");
		model.context.linkProgram(model.handle);
		if (firstLink) activeTrace.note("linkProgram returned");
		const shaderLinked = model.context.getProgramParameter(model.handle, model.context.LINK_STATUS);
		if (firstLink) activeTrace.note("linkProgram status ok=" + Boolean(shaderLinked));
		if (!shaderLinked) {''', 'vtkShaderProgram.link'),
]

# Cornerstone's streaming mappers inherit these draw methods. F2 can run the
# volume mapper; a reslice mapper uses the same trace but a different anchor.
RESLICE_SHADER_UPDATE = '		publicAPI.updateShaders(model.tris, ren, actor);\n'
VOLUME_SHADER_UPDATE = '''		if (!publicAPI.updateShaders(model.tris, ren, actor)) {
			allTextures.forEach((texture) => texture.deactivate());
			return;
		}
'''
DRAW_ORIGINAL = '''		gl.drawArrays(gl.TRIANGLES, 0, model.tris.getCABO().getElementCount());
		model.tris.getVAO().release();
		allTextures.forEach((texture) => texture.deactivate());'''
SHADER_TRACE_SCOPE = '''		const activeTrace = globalThis.__kddvGpuMprTrace;
		const trace = activeTrace?.context === gl && !activeTrace.drawReturned &&
			model.scalarTextures.includes(activeTrace.texture) ? activeTrace : null;
		let localShadersReady;
		if (trace) {
			trace.shaderContext = gl;
			try {
				localShadersReady = publicAPI.updateShaders(model.tris, ren, actor);
			} finally {
				trace.shaderContext = null;
			}
		} else localShadersReady = publicAPI.updateShaders(model.tris, ren, actor);
'''
DRAW_PATCHED = '''		const elements = model.tris.getCABO().getElementCount();
		const firstDraw = trace?.begin("drawArrays", ` mapper=MAPPER elements=${elements} submittedLayers=${trace.layers}`);
		gl.drawArrays(gl.TRIANGLES, 0, elements);
		if (firstDraw) {
			trace.note("drawArrays returned");
			trace.drawReturned = true;
		}
		model.tris.getVAO().release();
		allTextures.forEach((texture) => texture.deactivate());'''


def _replace_once(source, old, new, description):
    if source.count(old) != 1:
        raise RuntimeError(f'Unexpected {description} implementation ({source.count(old)} matches)')
    return source.replace(old, new, 1)


def patch_bundle(source):
    """Return the bundle source with the split-volume texture patch applied."""
    if MARKER in source:
        raise RuntimeError('Volume texture split patch already applied to this source')
    anchor = '	publicAPI.create3DFromRaw = ({'
    if source.count(anchor) != 1:
        raise RuntimeError('Unexpected vtkOpenGLTexture.create3DFromRaw anchor')
    source = _replace_once(source, MODULE_FLAG_ORIGINAL, MODULE_FLAG_PATCHED,
                           'vtkOpenGLTexture module entry')
    source = _replace_once(source, anchor, HELPERS + anchor,
                           'vtkOpenGLTexture.create3DFromRaw anchor')
    source = _replace_once(source, CREATE_3D_ORIGINAL, CREATE_3D_PATCHED,
                           'vtkOpenGLTexture.create3DFromRaw')
    source = _replace_once(source, EXTENT_ORIGINAL, EXTENT_PATCHED,
                           'vtkOpenGLTexture partial 3D upload')
    source = _replace_once(source, ACTIVATE_ORIGINAL, ACTIVATE_PATCHED,
                           'vtkOpenGLTexture.activate')
    source = _replace_once(source, RELEASE_ORIGINAL, RELEASE_PATCHED,
                           'vtkOpenGLTexture.releaseGraphicsResources')
    for original, patched in STREAMING_SLICES:
        source = _replace_once(source, original, patched,
                               'vtkStreamingOpenGLTexture slice upload')
    for original, patched, description in SHADER_TRACE_HOOKS:
        source = _replace_once(source, original, patched, description)
    source = _replace_once(source, RESLICE_SHADER_UPDATE + DRAW_ORIGINAL,
                           SHADER_TRACE_SCOPE + DRAW_PATCHED.replace('MAPPER', 'reslice'),
                           'vtkOpenGLImageResliceMapper.renderPieceDraw')
    source = _replace_once(source, VOLUME_SHADER_UPDATE + DRAW_ORIGINAL,
                           SHADER_TRACE_SCOPE + VOLUME_SHADER_UPDATE.replace(
                               'publicAPI.updateShaders(model.tris, ren, actor)', 'localShadersReady') +
                           DRAW_PATCHED.replace('MAPPER', 'volume'),
                           'vtkOpenGLVolumeMapper.renderPieceDraw')
    source = _replace_once(source, SHADER_SAMPLER_ORIGINAL, SHADER_SAMPLER_PATCHED,
                           'vtkVolumeFS sampler declaration')
    source = _replace_once(source, SHADER_SAMPLE_ORIGINAL, SHADER_SAMPLE_PATCHED,
                           'vtkVolumeFS volume sampling')
    source = _replace_once(source, UNIFORM_ORIGINAL, UNIFORM_PATCHED,
                           'vtkOpenGLVolumeMapper volume texture uniforms')
    source = _replace_once(source, NAN_SAMPLES_ORIGINAL, NAN_SAMPLES_PATCHED,
                           'vtkOpenGLVolumeMapper sample count substitution')
    return source
