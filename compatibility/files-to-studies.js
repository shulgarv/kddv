async function filesToStudies(files) {
  const summary = { imported: 0, directories: 0, failed: 0 };
  const zipSummary = { archives: 0, ignored: 0 };
  const archiveErrors = [];
  const inputs = [];
  // Everything below runs before the viewer opens, so this breakdown is the
  // cost of the import barrier. Phase sums are sums over files, not wall
  // clock: file reads overlap across the eight workers, but the DICOM parse is
  // synchronous, so parseMs is also the time it holds the renderer thread.
  const timing = {
    startedAt: performance.now(), files: 0, bytes: 0, prefixFiles: 0,
    readMs: 0, loadMs: 0, parseMs: 0, storeMs: 0, archiveMs: 0,
  };
  const timed = async (phase, work) => {
    const started = performance.now();
    try {
      return await work();
    } finally {
      timing[phase] += performance.now() - started;
    }
  };
  const {metadataPrefix, PREFIX_LIMIT_BYTES} = await import('/dicom-prefix.js');
  for (const file of files) {
    // Known export sidecar, not an image. Keep unknown filenames on the parser path.
    if (/(^|[\\/])info\.famed$/i.test(file.name)) continue;
    if (/\.zip$/i.test(file.name) || /^(application\/zip|application\/x-zip-compressed)$/.test(file.type)) {
      zipSummary.archives++;
      try {
        const {openLocalZip} = await import('/local-zip.js');
        const archive = await timed('archiveMs', () => openLocalZip(file));
        inputs.push(...archive.entries);
        zipSummary.ignored += archive.ignored;
      } catch (error) {
        summary.failed++;
        archiveErrors.push(error.message);
      }
    } else {
      inputs.push({read: async () => {
        const head = new Uint8Array(await file.slice(0, PREFIX_LIMIT_BYTES).arrayBuffer());
        return {file, prefix: metadataPrefix(head, file.size)};
      }});
    }
  }
  let cursor = 0;
  let finished = 0;
  // Counted as each file is done, not as it is picked up: the last eight files
  // of a large archive are the slow ones, and the loader must not sit at 99%
  // while they are still parsing. The loader reads this object every frame.
  const progress = {done: 0, total: inputs.length, finishedAt: null};
  window.__ohifLocalImport = progress;
  const processNext = async () => {
    while (cursor < inputs.length) {
      const input = inputs[cursor++];
      try {
        const read = await timed('readMs', () => input.read());
        const file = read.file;
        const fileLoaderService = new Local_fileLoaderService(file);
        const imageId = fileLoaderService.addFile(file);
        // A proven prefix is the whole dataset minus the pixels; for anything
        // else the file is read as before.
        if (read.prefix) timing.prefixFiles++;
        let image = read.prefix ||
          await timed('loadMs', () => fileLoaderService.loadFile(file, imageId));
        let dataset;
        try {
          dataset = await timed('parseMs', () => fileLoaderService.getDataset(image, imageId));
        } catch (error) {
          // The prefix was not enough after all: read the file whole and let
          // the parser decide, exactly as before the prefix existed.
          if (!read.prefix) throw error;
          image = await timed('loadMs', () => fileLoaderService.loadFile(file, imageId));
          dataset = await timed('parseMs', () => fileLoaderService.getDataset(image, imageId));
        }
        const sopClass = dataset.SOPClassUID || dataset._meta?.MediaStorageSOPClassUID?.Value?.[0];
        if (sopClass === '1.2.840.10008.1.3.10') {
          summary.directories++;
          continue;
        }
        if (!dataset.StudyInstanceUID || !dataset.SeriesInstanceUID || !dataset.SOPInstanceUID) {
          throw new Error('Отсутствуют обязательные идентификаторы DICOM.');
        }
        const storeStarted = performance.now();
        core_src/* .DicomMetadataStore.addInstance */.H8.addInstance(dataset);
        timing.storeMs += performance.now() - storeStarted;
        // ZIP entries arrive with their uncompressed size, folders as they are.
        timing.bytes += file.size || 0;
        timing.files++;
        summary.imported++;
      } catch (error) {
        summary.failed++;
        console.warn('Local DICOM import: one file could not be read.');
      } finally {
        progress.done = ++finished;
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(8, inputs.length) }, processNext));
  progress.finishedAt = performance.now();
  timing.finishedAt = progress.finishedAt;
  timing.totalMs = timing.finishedAt - timing.startedAt;
  window.__ohifLocalImportTiming = timing;
  const studies = core_src/* .DicomMetadataStore.getStudyInstanceUIDs */.H8.getStudyInstanceUIDs().filter(id => typeof id === 'string' && id.length > 0);
  window.__ohifLocalImportSummary = summary;
  window.__ohifLocalZipSummary = zipSummary;
  if (summary.failed || !studies.length) {
    const details = archiveErrors.length ? '\n' + [...new Set(archiveErrors)].join('\n') : '';
    window.alert((studies.length
      ? `Загружено DICOM-файлов: ${summary.imported}. Не удалось прочитать файлов: ${summary.failed}. Исследование может быть неполным.`
      : 'В выбранных файлах нет доступных для просмотра исследований DICOM.') + details);
  }
  return studies;
}
