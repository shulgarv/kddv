// Run: node verification/test-config-sync.cjs
// Конфигурация вьюера живёт в двух файлах: правки идут в app-config.js, а
// сервер отдаёт www/app-config.js. Копирование ручное, и забытая копия видна
// только в браузере — поэтому расхождение здесь ошибка, а не предупреждение.
const fs = require('node:fs');
const path = require('node:path');

const root = path.join(__dirname, '..');
const source = fs.readFileSync(path.join(root, 'app-config.js'));
const served = fs.readFileSync(path.join(root, 'www', 'app-config.js'));

const limit = Math.min(source.length, served.length);
let first = 0;
while (first < limit && source[first] === served[first]) first++;

if (first < limit || source.length !== served.length) {
  console.error(`FAIL: www/app-config.js отличается с байта ${first} ` +
    `(${source.length} против ${served.length}). ` +
    'Скопируй рабочую копию: cp app-config.js www/app-config.js');
  process.exit(1);
}

console.log(JSON.stringify({result: 'PASS', bytes: source.length}));
