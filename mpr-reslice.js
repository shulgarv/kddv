// CPU-реслайс для MPR: плоскости строятся из массива вокселей, который и так
// лежит в памяти (cornerstone держит объём в RAM). GPU при этом не выделяет на
// весь объём ни одной текстуры — именно на такой большой аллокации драйвер
// Intel/D3D11 вешает рендерер на Windows. Так MPR делают нативные просмотрщики
// (RadiAnt, Weasis, OsiriX): axial — это исходный срез, coronal/sagittal —
// выборка с шагом, наклонная плоскость — трилинейная интерполяция по дробным
// индексам.
//
// Объём в терминах cornerstone: dimensions [x, y, z], spacing [sx, sy, sz],
// данные — плоский массив, где x меняется быстрее всего (index = z*x*y + y*x + x).
//
// Файл намеренно не трогает DOM и не зависит от сборки: проверяется в
// verification/test-mpr-reslice.cjs на синтетическом объёме, а в вьюере
// доступен как window.kddvReslice.
(function attachKddvReslice(root) {
  'use strict';

  // Собранный массив: getCompleteScalarDataArray() не кеширует результат и
  // каждый раз проходит все срезы (10-14 мс на 16 срезах, на большой серии —
  // сотни). Кеш по объекту объёма, поэтому он умирает вместе с ним; если объём
  // дочитался позже, вызови forget(volume).
  const completeArrays = new WeakMap();

  // Cornerstone собирает плотный массив в тип первого среза. Декодер может
  // выбрать разные типы для разных срезов одной серии: например Int8 для
  // [-100, 120] и Uint8 для [140, 220]. Не дать HU переполниться при копировании.
  function cacheMixedScalarSlices(volume, slices) {
    const types = new Set(slices.flatMap(slice => slice ? [slice.constructor.name] : []));
    if (types.size < 2) return; // однородный объём соберёт Cornerstone
    const smallTypes = ['Int8Array', 'Uint8Array', 'Int16Array', 'Uint16Array', 'Float32Array'];
    const signed = types.has('Int8Array') || types.has('Int16Array');
    const unsigned16 = types.has('Uint16Array');
    const Data = [...types].some(type => !smallTypes.includes(type)) ? Float64Array
      : types.has('Float32Array') || (signed && unsigned16) ? Float32Array
      : unsigned16 ? Uint16Array : Int16Array;
    const [columns, rows, depth] = volume.dimensions;
    const sliceSize = columns * rows;
    const data = new Data(sliceSize * depth);
    for (let z = 0; z < depth; z++) {
      const slice = slices[z];
      if (slice?.length === sliceSize) data.set(slice, z * sliceSize);
    }
    completeArrays.set(volume, data);
  }

  // Массив вокселей объёма. У стримингового объёма cornerstone нет одного
  // массива: данные лежат по срезам в кэше изображений, поэтому getScalarData()
  // бросает «No scalar data available». Собрать их целиком умеет
  // getCompleteScalarDataArray(); это единственный путь без собственной копии
  // объёма. Прямые поля оставлены для тестов.
  function scalarData(volume) {
    const cached = completeArrays.get(volume);
    if (cached) return cached;
    const manager = volume.voxelManager;
    // Собранный по срезам массив идёт первым: getScalarData() у стримингового
    // объёма может отдать уже выделенный, но ещё не заполненный буфер — тогда
    // все плоскости получаются одинаковыми.
    const complete = manager?.getCompleteScalarDataArray?.();
    if (complete) {
      completeArrays.set(volume, complete);
      return complete;
    }
    try {
      const fromManager = manager?.getScalarData?.();
      if (fromManager) return fromManager;
    } catch {
      // Динамический менеджер стримингового объёма — ниже прямые поля объёма.
    }
    const direct = volume.getScalarData?.();
    if (direct) return direct;
    const scalars = volume.imageData?.getPointData?.().getScalars?.();
    return scalars?.getData?.();
  }

  // Всё, что нужно реслайсу, в одном месте: у cornerstone-объёма эти поля
  // разложены по разным местам, и собирать их в каждом вызове — источник
  // расхождений.
  function geometry(volume) {
    const dimensions = volume.dimensions ?? volume.imageData.getDimensions();
    const spacing = volume.spacing ?? volume.imageData.getSpacing();
    const origin = volume.origin ?? volume.imageData.getOrigin();
    // Cornerstone/VTK хранит три оси вокселей подряд (column-major 3×3).
    const direction = volume.direction ?? volume.imageData.getDirection?.() ?? [1, 0, 0, 0, 1, 0, 0, 0, 1];
    const data = scalarData(volume);
    if (!data) throw new Error('kddvReslice: у объёма нет массива вокселей');
    return {dimensions, spacing, origin, direction, data};
  }

  const axisDirection = (view, axis) => Array.from(view.direction.slice(3 * axis, 3 * axis + 3));
  // В DICOM LPS положительный Z направлен к голове. Знак оси объёма
  // зависит от исходного IOP, а не от InstanceNumber или порядка файлов.
  const sliceIndexIncreasesSuperiorly = view => view.direction[8] > 0;

  // Мировые координаты → индексы вокселей (дробные).
  function worldToIndex(view, world) {
    const {spacing, origin, direction} = view;
    const d = [world[0] - origin[0], world[1] - origin[1], world[2] - origin[2]];
    // D^T * d — потому что D ортонормированная.
    const local = [
      direction[0] * d[0] + direction[1] * d[1] + direction[2] * d[2],
      direction[3] * d[0] + direction[4] * d[1] + direction[5] * d[2],
      direction[6] * d[0] + direction[7] * d[1] + direction[8] * d[2],
    ];
    return [local[0] / spacing[0], local[1] / spacing[1], local[2] / spacing[2]];
  }

  // Единичный мировой вектор → шаг в индексах вокселей. Шаг в плоскости
  // задаётся в миллиметрах, а индексы неоднородны: 1 мм по z и 1 мм по x —
  // это разное число вокселей.
  function worldStepToIndexStep(view, vector) {
    const {spacing, direction} = view;
    const local = [
      direction[0] * vector[0] + direction[1] * vector[1] + direction[2] * vector[2],
      direction[3] * vector[0] + direction[4] * vector[1] + direction[5] * vector[2],
      direction[6] * vector[0] + direction[7] * vector[1] + direction[8] * vector[2],
    ];
    return [local[0] / spacing[0], local[1] / spacing[1], local[2] / spacing[2]];
  }

  // Трилинейная выборка по дробным индексам. За пределами объёма — 0: в
  // наклонной плоскости выйдя за куб, показывать нечего, а обрезать размер
  // выхода по габаритам — забота вызывающего.
  function sampleTrilinear(view, x, y, z) {
    const [dimX, dimY, dimZ] = view.dimensions;
    if (!(x >= 0 && y >= 0 && z >= 0 && x <= dimX - 1 && y <= dimY - 1 && z <= dimZ - 1)) return 0;
    const data = view.data;
    const x0 = Math.floor(x), y0 = Math.floor(y), z0 = Math.floor(z);
    const x1 = Math.min(x0 + 1, dimX - 1), y1 = Math.min(y0 + 1, dimY - 1), z1 = Math.min(z0 + 1, dimZ - 1);
    const fx = x - x0, fy = y - y0, fz = z - z0;
    const rowStride = dimX;
    const sliceStride = dimX * dimY;
    const at = (ix, iy, iz) => data[iz * sliceStride + iy * rowStride + ix];
    const low = at(x0, y0, z0) * (1 - fx) + at(x1, y0, z0) * fx;
    const lowNextRow = at(x0, y1, z0) * (1 - fx) + at(x1, y1, z0) * fx;
    const high = at(x0, y0, z1) * (1 - fx) + at(x1, y0, z1) * fx;
    const highNextRow = at(x0, y1, z1) * (1 - fx) + at(x1, y1, z1) * fx;
    const lowLayer = low * (1 - fy) + lowNextRow * fy;
    const highLayer = high * (1 - fy) + highNextRow * fy;
    return lowLayer * (1 - fz) + highLayer * fz;
  }

  // Осевые проекции — частный случай, но самый частый: здесь выборка с шагом,
  // без интерполяции. Axial возвращается подмассивом исходных данных (только
  // чтение), coronal/sagittal собираются в новый массив.
  const axisIndex = {axial: 2, sagittal: 0, coronal: 1};
  function axisMaxIndex(volume, orientation) {
    const dimensions = volume.dimensions ?? volume.imageData.getDimensions();
    return dimensions[axisIndex[orientation]] - 1;
  }

  function axisAligned(volume, orientation, index) {
    const view = geometry(volume);
    const [dimX, dimY, dimZ] = view.dimensions;
    const [spacingX, spacingY, spacingZ] = view.spacing;
    const sliceStride = dimX * dimY;
    const k = Math.max(0, Math.min(Math.round(index), axisMaxIndex(volume, orientation)));
    const Data = view.data.constructor;

    if (orientation === 'axial') {
      return {
        orientation, index: k, columns: dimX, rows: dimY,
        columnPixelSpacing: spacingX, rowPixelSpacing: spacingY,
        pixelData: view.data.subarray(k * sliceStride, (k + 1) * sliceStride),
      };
    }
    // Первый ряд соответствует верхнему срезу независимо от направления Z объёма.
    const reverse = sliceIndexIncreasesSuperiorly(view);
    const firstRow = reverse ? (dimZ - 1) * sliceStride : 0;
    const rowStep = reverse ? -sliceStride : sliceStride;
    if (orientation === 'sagittal') {
      const pixelData = new Data(dimZ * dimY);
      for (let row = 0; row < dimZ; row++) {
        const sliceStart = firstRow + row * rowStep + k;
        for (let column = 0; column < dimY; column++) {
          pixelData[row * dimY + column] = view.data[sliceStart + column * dimX];
        }
      }
      return {
        orientation, index: k, columns: dimY, rows: dimZ,
        columnPixelSpacing: spacingY, rowPixelSpacing: spacingZ, pixelData,
      };
    }
    if (orientation === 'coronal') {
      // Горизонталь — вдоль x (лево-право), вертикаль — вдоль z, как у сагиттали.
      const pixelData = new Data(dimZ * dimX);
      for (let row = 0; row < dimZ; row++) {
        const sliceStart = firstRow + row * rowStep + k * dimX;
        for (let column = 0; column < dimX; column++) {
          pixelData[row * dimX + column] = view.data[sliceStart + column];
        }
      }
      return {
        orientation, index: k, columns: dimX, rows: dimZ,
        columnPixelSpacing: spacingX, rowPixelSpacing: spacingZ, pixelData,
      };
    }
    throw new Error('kddvReslice: неизвестная проекция ' + orientation);
  }

  // Произвольная плоскость: центр и две единичные мировые оси, размеры и шаг
  // выхода в миллиметрах. Вызывается для наклонных реформатов.
  function plane(volume, options) {
    const view = geometry(volume);
    const {center, axisU, axisV, columns, rows, columnSpacing, rowSpacing} = options;
    const Data = view.data.constructor;
    const pixelData = new Data(columns * rows);
    const centerIndex = worldToIndex(view, center);
    const stepU = worldStepToIndexStep(view, axisU);
    const stepV = worldStepToIndexStep(view, axisV);
    const halfU = ((columns - 1) / 2) * columnSpacing;
    const halfV = ((rows - 1) / 2) * rowSpacing;
    for (let row = 0; row < rows; row++) {
      const alongV = row * rowSpacing - halfV;
      for (let column = 0; column < columns; column++) {
        const alongU = column * columnSpacing - halfU;
        const x = centerIndex[0] + stepU[0] * alongU + stepV[0] * alongV;
        const y = centerIndex[1] + stepU[1] * alongU + stepV[1] * alongV;
        const z = centerIndex[2] + stepU[2] * alongU + stepV[2] * alongV;
        pixelData[row * columns + column] = sampleTrilinear(view, x, y, z);
      }
    }
    return {columns, rows, columnPixelSpacing: columnSpacing, rowPixelSpacing: rowSpacing, pixelData};
  }

  // Сколько срезов ещё не заполнено. Срезы доезжают по одному уже после того,
  // как load() вернул управление, поэтому «данные готовы» — это «пустых нет», а
  // не «есть хоть один ненулевой воксель». Незаполненный массив короче
  // заявленного размера — это тоже не готово, отсюда Infinity.
  function blankSlices(volume) {
    const view = geometry(volume);
    const data = view.data;
    const [dimX, dimY, dimZ] = view.dimensions;
    const sliceSize = dimX * dimY;
    if (data.length < sliceSize * dimZ) return Infinity;
    // Разреженная проверка: 1024x1024 срез даёт около 260 проб, на глаз хватает,
    // чтобы отличить заполненный срез от нулевого, и это в сотни раз дешевле
    // полного прохода по серии.
    const stride = Math.max(1, Math.floor(sliceSize / 263));
    let blank = 0;
    for (let k = 0; k < dimZ; k++) {
      const base = k * sliceSize;
      let filled = false;
      for (let i = 0; i < sliceSize; i += stride) {
        if (data[base + i] !== 0) { filled = true; break; }
      }
      if (!filled) blank += 1;
    }
    return blank;
  }

  // Минимум и максимум по плоскости: их просит cornerstone для рендера.
  function range(pixelData) {
    let min = Infinity;
    let max = -Infinity;
    for (let i = 0; i < pixelData.length; i++) {
      const value = pixelData[i];
      if (value < min) min = value;
      if (value > max) max = value;
    }
    if (!Number.isFinite(min)) return {min: 0, max: 1};
    return {min, max};
  }

  // Забыть собранный массив: объём дочитался после первого использования.
  function forget(volume) {
    completeArrays.delete(volume);
  }

  root.kddvReslice = {geometry, axisDirection, sliceIndexIncreasesSuperiorly, cacheMixedScalarSlices,
    worldToIndex, worldStepToIndexStep, sampleTrilinear,
    axisAligned, axisMaxIndex, plane, range, blankSlices, forget};
})(typeof globalThis !== 'undefined' ? globalThis : this);
