// The metadata prefix must produce exactly the dataset the full parse does.
// Node side only: no browser, no server.
//
// Run: node verification/test-metadata-prefix.cjs <folder-of-dcm>
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {dcmjs_es} = require('./bundled-pixel-loader.cjs');

// dicom-prefix.js is an ES module for the browser; the same source is loaded
// here without the export keywords.
const prefixModule = new Function('return (function () {' + fs.readFileSync(
  path.join(__dirname, '../compatibility/dicom-prefix.js'), 'utf8')
  .replace(/^export /gm, '') + '; return {metadataPrefix, PREFIX_LIMIT_BYTES};})();')();
const {metadataPrefix, PREFIX_LIMIT_BYTES} = prefixModule;
const PIXEL_TAGS = ['PixelData', 'FloatPixelData', 'DoubleFloatPixelData'];

const naturalize = buffer => dcmjs_es.Ay.data.DicomMetaDictionary.naturalizeDataset(
  dcmjs_es.Ay.data.DicomMessage.readFile(buffer).dict);

const withoutPixels = dataset => {
  const copy = {...dataset};
  for (const tag of PIXEL_TAGS) {
    delete copy[tag];
    if (copy._vrMap) delete copy._vrMap[tag];
  }
  return copy;
};

const folder = process.argv[2];
const files = fs.readdirSync(folder).filter(name => /\.dcm$/i.test(name)).sort();
assert.ok(files.length, 'no .dcm files in ' + folder);

let prefixed = 0;
for (const name of files) {
  const original = fs.readFileSync(path.join(folder, name));
  const buffer = original.buffer.slice(original.byteOffset, original.byteOffset + original.byteLength);
  const prefix = metadataPrefix(new Uint8Array(original), original.byteLength);
  if (!prefix) {
    // Falling back to the full read is a supported outcome; count it.
    continue;
  }
  prefixed++;
  assert.ok(prefix.length < original.byteLength, name + ': prefix is the whole file');
  assert.ok(prefix.length <= PREFIX_LIMIT_BYTES, name + ': prefix above the limit');
  assert.deepEqual(withoutPixels(naturalize(prefix.buffer)), withoutPixels(naturalize(buffer)),
    name + ': prefix metadata differs from the full parse');
}

assert.ok(prefixed > 0, 'no file took the prefix path — the test proves nothing');
console.log(JSON.stringify({result: 'PASS', files: files.length, prefixed}));
