// Metadata prefix of a DICOM file.
//
// The importer needs only the header: UIDs, geometry, windowing and rescale
// live in the first few kilobytes, while PixelData is the last element and
// holds more than 99% of the bytes. Reading that header instead of the whole
// file removes the decompression of every slice from the import barrier;
// Cornerstone reads the pixels later from the same entry, one slice at a time
// (see `loadFileRequest` in the patched bundle).
//
// A prefix is returned only when it is provably the complete metadata: the
// PixelData element must have a defined length that ends exactly at the end of
// the file. Encapsulated (undefined-length) pixel data, trailing padding and
// exporters that write elements after PixelData all take the full read, so the
// importer never sees a dataset with missing tags.

export const PREFIX_LIMIT_BYTES = 256 * 1024;

const PIXEL_DATA_TAG = [0xe0, 0x7f, 0x10, 0x00];
// PixelData is written with a reserved pair and a 4-byte length in explicit VR
// (OB/OW/OF/OD/OL/OV/UN); implicit VR datasets carry the length right after the
// tag. Both forms are common, so the header size is not assumed.
const LONG_FORM_VRS = ['OB', 'OW', 'OF', 'OD', 'OL', 'OV', 'UN', 'SQ', 'UT', 'UC', 'UR'];
const EXPLICIT_HEADER_BYTES = 12;
const IMPLICIT_HEADER_BYTES = 8;
const UNDEFINED_LENGTH = 0xffffffff;

function findPixelDataTag(bytes, end) {
  for (let at = bytes.indexOf(PIXEL_DATA_TAG[0]); at >= 0 && at + 4 <= end;
    at = bytes.indexOf(PIXEL_DATA_TAG[0], at + 1)) {
    if (bytes[at + 1] === PIXEL_DATA_TAG[1] && bytes[at + 2] === PIXEL_DATA_TAG[2] &&
      bytes[at + 3] === PIXEL_DATA_TAG[3]) {
      return at;
    }
  }
  return -1;
}

/**
 * Bytes of the dataset without the pixel data element, or null when the prefix
 * cannot be proven complete and the caller has to read the whole file.
 *
 * `bytes` may be only the head of the file; `totalSize` is the real file or
 * entry size, which is what makes the "PixelData is last" check meaningful.
 */
export function metadataPrefix(bytes, totalSize) {
  if (!bytes?.length || !totalSize) return null;
  const end = Math.min(bytes.length, PREFIX_LIMIT_BYTES);
  const offset = findPixelDataTag(bytes, end);
  if (offset < 0 || offset + IMPLICIT_HEADER_BYTES > bytes.length) return null;
  const vr = String.fromCharCode(bytes[offset + 4], bytes[offset + 5]);
  // The element is accepted only if one of the header forms ends exactly at
  // the end of the file: that is what proves the pixels are the last element.
  for (const headerBytes of LONG_FORM_VRS.includes(vr)
    ? [EXPLICIT_HEADER_BYTES, IMPLICIT_HEADER_BYTES] : [IMPLICIT_HEADER_BYTES]) {
    if (offset + headerBytes > bytes.length) continue;
    const at = offset + headerBytes - 4;
    const length = (bytes[at] | bytes[at + 1] << 8 | bytes[at + 2] << 16 | bytes[at + 3] << 24) >>> 0;
    if (length === UNDEFINED_LENGTH) continue;
    if (offset + headerBytes + length !== totalSize) continue;
    // dcmjs treats trailing bytes as another element and fails on them, so the
    // prefix must end exactly at the tag.
    return bytes.slice(0, offset);
  }
  return null;
}
