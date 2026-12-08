// Run: node verification/test-config-sync.cjs
// Правки вьюера идут в файлы репозитория, а сервер отдаёт их копии из www/.
// Копирование ручное, и забытая копия видна только в браузере — поэтому
// расхождение здесь ошибка, а не предупреждение.
const fs = require('node:fs');
const path = require('node:path');

// source → куда копировать. Новый файл вида «правится в корне, отдаётся из www»
// добавляется сюда же, иначе про забытую копию узнаешь из окна.
const PAIRS = [
  ['app-config.js', 'www/app-config.js'],
  ['kddv-theme.css', 'www/kddv-theme.css'],
  ['mpr-reslice.js', 'www/mpr-reslice.js'],
];

const root = path.join(__dirname, '..');
const result = {};
let failed = false;

for (const [sourcePath, servedPath] of PAIRS) {
  const source = fs.readFileSync(path.join(root, sourcePath));
  const served = fs.readFileSync(path.join(root, servedPath));
  const limit = Math.min(source.length, served.length);
  let first = 0;
  while (first < limit && source[first] === served[first]) first++;
  if (first < limit || source.length !== served.length) {
    failed = true;
    console.error(`FAIL: ${servedPath} отличается с байта ${first} ` +
      `(${source.length} против ${served.length}). ` +
      `Скопируй рабочую копию: cp ${sourcePath} ${servedPath}`);
    continue;
  }
  result[servedPath] = source.length;
}

if (failed) process.exit(1);

console.log(JSON.stringify({result: 'PASS', bytes: result}));
