// zip.js is vendored locally; archives and extracted files never leave the browser.
import {metadataPrefix, PREFIX_LIMIT_BYTES} from '/dicom-prefix.js';

let library;
async function getLibrary() {
  library ||= import('/vendor/zip-native-2.23.0.min.js').then(() => {
    globalThis.zip.configure({useWebWorkers: false, useCompressionStream: true});
    return globalThis.zip;
  });
  return library;
}

// Inflate only the head of an entry. zip.js accepts an AbortSignal, so the
// stream stops as soon as PREFIX_LIMIT_BYTES arrived instead of decompressing
// the pixels the importer is about to drop anyway.
async function readEntryHead(zip, entry) {
  const controller = new AbortController();
  const chunks = [];
  let size = 0;
  class HeadWriter extends zip.Writer {
    init() {
      // The base class allocates nothing; entry size is irrelevant here.
      super.init();
    }
    writeUint8Array(chunk) {
      const room = PREFIX_LIMIT_BYTES - size;
      if (room > 0) {
        const part = chunk.length <= room ? chunk : chunk.subarray(0, room);
        chunks.push(part);
        size += part.length;
      }
      if (size >= PREFIX_LIMIT_BYTES) controller.abort();
    }
    getData() {
      return chunks;
    }
  }
  try {
    await entry.getData(new HeadWriter(), {checkSignature: true, signal: controller.signal});
  } catch (error) {
    // The abort is ours: what is left in the entry is pixel data.
    if (!controller.signal.aborted) throw error;
  }
  const head = new Uint8Array(size);
  let at = 0;
  for (const chunk of chunks) {
    head.set(chunk, at);
    at += chunk.length;
  }
  return head;
}

export async function openLocalZip(file) {
  const zip = await getLibrary();
  const reader = new zip.ZipReader(new zip.BlobReader(file));
  try {
    const entries = await reader.getEntries();
    const candidates = entries.filter(entry => !entry.directory &&
      !/(^|\/)__MACOSX\/|(^|\/)\.DS_Store$|(^|\/)\._/.test(entry.filename) &&
      !/(^|[\\/])info\.famed$/i.test(entry.filename) &&
      !/\.(txt|md|pdf|xml|json|html?|exe|dll|bat|cmd|sh|ini|inf|jpg|jpeg|png|gif|bmp|zip)$/i.test(entry.filename));
    if (candidates.some(entry => entry.encrypted)) {
      throw new Error('ZIP защищён паролем. Для открытия такого архива сначала распакуй его вручную.');
    }
    if (candidates.length > 100000 || candidates.some(entry => entry.uncompressedSize > 512 * 1024 * 1024) ||
        candidates.reduce((sum, entry) => sum + entry.uncompressedSize, 0) > 8 * 1024 * 1024 * 1024) {
      throw new Error('Этот ZIP слишком большой для распаковки в браузере. Распакуй его вручную и выбери папку.');
    }
    // BlobReader owns the file handle; entries remain readable after close(),
    // which is what keeps the pixel data out of memory until it is displayed.
    return {
      ignored: entries.length - candidates.length,
      entries: candidates.map(entry => ({
        read: async () => {
          const name = entry.filename.split(/[\\/]/).pop();
          const prefix = metadataPrefix(await readEntryHead(zip, entry), entry.uncompressedSize);
          if (prefix) {
            return {prefix, file: {
              name,
              type: 'application/dicom',
              size: entry.uncompressedSize,
              // loadFileRequest in the patched bundle asks the entry for the
              // bytes here instead of a FileReader: the archive is inflated
              // again only when a slice of it is actually displayed.
              localReadArrayBuffer: async () => (await entry.getData(
                new zip.BlobWriter('application/dicom'), {checkSignature: true})).arrayBuffer(),
            }};
          }
          // Not provably metadata-only (encapsulated pixels, tags after
          // PixelData): read the whole entry as before.
          const blob = await entry.getData(new zip.BlobWriter('application/dicom'), {checkSignature: true});
          return {prefix: null, file: new File([blob], name, {type: 'application/dicom'})};
        },
      })),
    };
  } catch (error) {
    if (/^ZIP |^Этот ZIP /.test(error.message)) throw error;
    throw new Error('Не удалось открыть ZIP. Возможно, архив повреждён или имеет неподдерживаемый формат.');
  } finally {
    await reader.close();
  }
}
