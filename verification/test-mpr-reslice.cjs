// Numeric checks for the CPU MPR reslicer (mpr-reslice.js): index mapping,
// spacings, anisotropy and trilinear sampling on a synthetic volume whose every
// voxel value encodes its own coordinates.
// Run: node verification/test-mpr-reslice.cjs
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const root = path.resolve(__dirname, '..');
const sandbox = {};
vm.runInNewContext(fs.readFileSync(path.join(root, 'mpr-reslice.js'), 'utf8'), sandbox);
const reslice = sandbox.kddvReslice;

const checks = [];
const check = (name, condition) => {
  assert.ok(condition, name);
  checks.push(name);
};

// Value at a voxel encodes its index: 100*x + 10*y + z. Any wrong mapping shows
// up as a number, not as a picture.
const value = (x, y, z) => 100 * x + 10 * y + z;

function makeVolume({dimensions = [4, 3, 2], spacing = [2, 3, 4], origin = [10, 20, 30],
  direction = [1, 0, 0, 0, 1, 0, 0, 0, 1], Data = Int16Array} = {}) {
  const [dimX, dimY, dimZ] = dimensions;
  const data = new Data(dimX * dimY * dimZ);
  for (let z = 0; z < dimZ; z++) {
    for (let y = 0; y < dimY; y++) {
      for (let x = 0; x < dimX; x++) data[z * dimX * dimY + y * dimX + x] = value(x, y, z);
    }
  }
  return {dimensions, spacing, origin, direction, voxelManager: {getScalarData: () => data}, data};
}

const volume = makeVolume();
const [dimX, dimY, dimZ] = volume.dimensions;
const sliceStride = dimX * dimY;

// --- geometry --------------------------------------------------------------
const view = reslice.geometry(volume);
check('geometry reads dimensions, spacing and direction from the volume',
  view.dimensions.join() === '4,3,2' && view.spacing.join() === '2,3,4' && view.data === volume.data);

check('world of voxel 0,0,0 is the origin',
  reslice.worldToIndex(view, volume.origin).join() === '0,0,0');
check('world coordinates are divided by spacing in index space',
  reslice.worldToIndex(view, [12, 23, 34]).join() === '1,1,1');
check('a millimetre along x is half a voxel, along z is a quarter',
  reslice.worldStepToIndexStep(view, [1, 0, 0])[0] === 0.5 &&
  reslice.worldStepToIndexStep(view, [0, 0, 1])[2] === 0.25);

// --- axis aligned planes ---------------------------------------------------
const axial = reslice.axisAligned(volume, 'axial', 1);
check('axial keeps the source slice, its size and both spacings',
  axial.columns === dimX && axial.rows === dimY &&
  axial.columnPixelSpacing === 2 && axial.rowPixelSpacing === 3 &&
  [...axial.pixelData].join() === [...volume.data.slice(sliceStride, 2 * sliceStride)].join());

// Sagittal: columns run along y (front-back), rows along z from the top slice
// down, so the image is upright with the head at the top.
const sagittal = reslice.axisAligned(volume, 'sagittal', 2);
let sagittalMatches = true;
for (let row = 0; row < dimZ; row++) {
  for (let column = 0; column < dimY; column++) {
    if (sagittal.pixelData[row * dimY + column] !== value(2, column, dimZ - 1 - row)) {
      sagittalMatches = false;
    }
  }
}
check('sagittal maps y to columns and z (top first) to rows',
  sagittalMatches && sagittal.columns === dimY && sagittal.rows === dimZ &&
  sagittal.columnPixelSpacing === 3 && sagittal.rowPixelSpacing === 4);

// Coronal: columns along x, rows along z the same way.
const coronal = reslice.axisAligned(volume, 'coronal', 1);
let coronalMatches = true;
for (let row = 0; row < dimZ; row++) {
  for (let column = 0; column < dimX; column++) {
    if (coronal.pixelData[row * dimX + column] !== value(column, 1, dimZ - 1 - row)) {
      coronalMatches = false;
    }
  }
}
check('coronal maps x to columns and z (top first) to rows',
  coronalMatches && coronal.columns === dimX && coronal.rows === dimZ &&
  coronal.columnPixelSpacing === 2 && coronal.rowPixelSpacing === 4);

check('slice index is clamped to the last slice',
  reslice.axisAligned(volume, 'axial', 99).index === dimZ - 1 &&
  reslice.axisAligned(volume, 'axial', -5).index === 0);
check('max index follows the projection axis',
  reslice.axisMaxIndex(volume, 'axial') === 1 && reslice.axisMaxIndex(volume, 'sagittal') === 3 &&
  reslice.axisMaxIndex(volume, 'coronal') === 2);

// --- arbitrary planes ------------------------------------------------------
// An axial plane addressed as an arbitrary plane must reproduce the axial slice
// exactly: the sampling grid falls on the voxel grid, so no interpolation runs.
const axialPlane = reslice.plane(volume, {
  center: [10 + 1.5 * 2, 20 + 1 * 3, 30 + 1 * 4],
  axisU: [1, 0, 0], axisV: [0, 1, 0],
  columns: dimX, rows: dimY, columnSpacing: 2, rowSpacing: 3,
});
check('an arbitrary plane on the axial grid equals the axial slice',
  [...axialPlane.pixelData].join() === [...axial.pixelData].join());

// 90 degrees from axial: the sagittal slice, with the same axes the viewer uses
// (columns along +y, rows along -z).
const sagittalPlane = reslice.plane(volume, {
  center: [10 + 2 * 2, 20 + 3, 30 + 4 - 2],
  axisU: [0, 1, 0], axisV: [0, 0, -1],
  columns: dimY, rows: dimZ, columnSpacing: 3, rowSpacing: 4,
});
check('a plane built through the volume axis equals the sagittal slice',
  [...sagittalPlane.pixelData].join() === [...sagittal.pixelData].join());

const coronalPlane = reslice.plane(volume, {
  center: [10 + 3, 20 + 1 * 3, 30 + 4 - 2],
  axisU: [1, 0, 0], axisV: [0, 0, -1],
  columns: dimX, rows: dimZ, columnSpacing: 2, rowSpacing: 4,
});
check('a plane built through the volume axis equals the coronal slice',
  [...coronalPlane.pixelData].join() === [...coronal.pixelData].join());

// A half-voxel diagonal plane runs between voxels: every sample is an average,
// so the values must stay between the neighbouring voxels and never on grid.
const oblique = reslice.plane(volume, {
  center: [10 + 1.5 * 2, 20 + 1 * 3, 30 + 0.5 * 4],
  axisU: [Math.SQRT1_2, 0, Math.SQRT1_2], axisV: [0, 1, 0],
  columns: 2, rows: 3, columnSpacing: 4, rowSpacing: 3,
});
// Column 0, row 1 of the oblique plane samples index (0.7929, 1, 0.1464): x sits
// between voxels 0 and 1 (fx = 0.7929), y = 1 exactly, z between slices
// (fz = 0.1464). With value = 100x + 10y + z the corners are 10/110 and 11/111,
// so the interpolated sample is 89.44 and Int16 storage truncates it to 89.
// Snapping to the nearest voxel would give 10 or 110 instead.
check('an oblique plane interpolates instead of snapping to voxels',
  oblique.pixelData[1 * oblique.columns] === 89);

check('samples outside the volume are zero',
  reslice.sampleTrilinear(view, -0.5, 0, 0) === 0 &&
  reslice.sampleTrilinear(view, 0, 0, dimZ) === 0);

// --- direction -------------------------------------------------------------
// VTK stores direction column-major; each consecutive triple is a voxel axis.
const worldOfIndex = (index, {spacing, origin, direction}) => [0, 1, 2].map(row =>
  origin[row] +
  direction[row] * index[0] * spacing[0] +
  direction[3 + row] * index[1] * spacing[1] +
  direction[6 + row] * index[2] * spacing[2]);

// 90 degrees about z: the voxel x axis points along -y, y along +x.
const rotated = makeVolume({direction: [0, -1, 0, 1, 0, 0, 0, 0, 1]});
const rotatedView = reslice.geometry(rotated);
check('a rotated direction maps world back to the same index',
  reslice.worldToIndex(rotatedView, worldOfIndex([1, 2, 0], rotated))
    .map(v => Math.round(v)).join() === '1,2,0');
// One millimetre along world +y runs along voxel x in the negative direction
// (2 mm per voxel), one along +x runs along voxel y (3 mm per voxel).
check('a rotated direction keeps millimetre steps anisotropic in index space',
  Math.abs(reslice.worldStepToIndexStep(rotatedView, [0, 1, 0])[0] + 1 / 2) < 1e-9 &&
  Math.abs(reslice.worldStepToIndexStep(rotatedView, [1, 0, 0])[1] - 1 / 3) < 1e-9);

const inferior = makeVolume({direction: [1, 0, 0, 0, -1, 0, 0, 0, -1]});
check('reformats of an inferior-pointing acquisition start at source slice zero',
  reslice.axisAligned(inferior, 'sagittal', 2).pixelData[0] === value(2, 0, 0) &&
  reslice.axisAligned(inferior, 'coronal', 1).pixelData[0] === value(0, 1, 0));

// --- voxel access ----------------------------------------------------------
// A streaming volume's manager throws from getScalarData (its data lives in the
// image cache) and only assembles the array on getCompleteScalarDataArray.
const streaming = makeVolume();
const data = streaming.voxelManager.getScalarData();
const streamingVolume = {dimensions: streaming.dimensions, spacing: streaming.spacing,
  origin: streaming.origin, direction: streaming.direction,
  voxelManager: {
    getScalarData() { throw new Error('No scalar data available'); },
    getCompleteScalarDataArray: () => data,
  }};
check('a streaming volume is read through getCompleteScalarDataArray',
  reslice.geometry(streamingVolume).data === data &&
  [...reslice.axisAligned(streamingVolume, 'axial', 0).pixelData].join() ===
    [...data.slice(0, dimX * dimY)].join());

// --- voxel readiness -------------------------------------------------------
const mixedTypes = {dimensions: [1, 1, 3], spacing: [1, 1, 1], origin: [0, 0, 0],
  direction: [1, 0, 0, 0, 1, 0, 0, 0, 1],
  voxelManager: {getCompleteScalarDataArray: () => { throw new Error('would truncate to Int8'); }}};
reslice.cacheMixedScalarSlices(mixedTypes, [Int8Array.of(-99), Uint8Array.of(216), Uint16Array.of(65535)]);
check('mixed decoded slices preserve signed and unsigned voxel values',
  reslice.geometry(mixedTypes).data.join() === '-99,216,65535');

check('a filled volume has no blank slices', reslice.blankSlices(volume) === 0);

// Срезы ложатся в массив по одному уже после load(): пока их нет, там нули, и
// плоскости вышли бы с серым прямоугольником на незаполненной части.
const emptyVolume = {...volume, voxelManager: {
  getCompleteScalarDataArray: () => new Int16Array(volume.data.length)}};
check('an unfilled volume reports all slices blank',
  reslice.blankSlices(emptyVolume) === volume.dimensions[2]);

// Массив короче заявленного размера — это тоже «не готово», а не «заполнено».
const shortVolume = {...volume, voxelManager: {
  getCompleteScalarDataArray: () => new Int16Array(volume.data.length - 1)}};
check('a short array counts as not ready', reslice.blankSlices(shortVolume) === Infinity);

// --- misc ------------------------------------------------------------------
const floatVolume = makeVolume({Data: Float32Array});
check('the pixel array keeps the volume data type',
  reslice.axisAligned(floatVolume, 'sagittal', 0).pixelData instanceof Float32Array);
check('range reports the plane minimum and maximum',
  reslice.range(new Int16Array([5, -3, 9])).min === -3 &&
  reslice.range(new Int16Array([5, -3, 9])).max === 9);

console.log(JSON.stringify({result: 'PASS', checks}));
