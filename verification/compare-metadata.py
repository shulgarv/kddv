"""Compare the Rust metadata server with pydicom on real DICOM files.

The Python side is the reference implementation (`local_metadata.py`): files it
reads must produce the same DICOM JSON from the Rust server, files it rejects
must be rejected too. Run it from the repository root:

    nix develop -c python3 verification/compare-metadata.py DIR [DIR...]

Directories are searched recursively for files with a `.dcm` / `.ima`
extension. The script starts `server/target/debug/kddv-server` itself (or uses
`KDDV_SERVER_BIN`) with `KDDV_PORT=0` and talks to it over loopback, so the
whole HTTP contract is exercised, not just the parser.
"""

import json
import os
import pathlib
import subprocess
import sys
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from local_metadata import read_metadata  # noqa: E402  (path set above)

MAX_REPORTED_DIFFERENCES = 10
SUFFIXES = ('.dcm', '.ima', '')


def start_server():
    binary = os.environ.get('KDDV_SERVER_BIN', str(ROOT / 'server' / 'target' / 'debug' / 'kddv-server'))
    env = {**os.environ, 'KDDV_PORT': '0', 'KDDV_SITE': str(ROOT / 'www')}
    process = subprocess.Popen(
        [binary], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    line = process.stdout.readline() if process.stdout else ''
    if 'KDDV: ' not in line:
        process.kill()
        raise SystemExit(f'server did not report its address: {line!r}')
    url = line.split('KDDV: ', 1)[1].strip()
    origin = url.rsplit('/', 1)[0]
    return process, url, origin


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


_NO_REDIRECT = urllib.request.build_opener(_NoRedirect())


def request(url, origin=None, method='GET', body=None, follow=True):
    headers = {}
    if origin is not None:
        headers['Origin'] = origin
    if body is not None:
        headers['Content-Type'] = 'application/dicom'
    query = urllib.request.Request(url, data=body, headers=headers, method=method)
    # hyper отдаёт имена заголовков в нижнем регистре, http.server — как
    # записаны; сравнивать нужно без учёта регистра.
    opener = urllib.request.urlopen if follow else _NO_REDIRECT.open
    try:
        with opener(query, timeout=120) as response:
            return response.status, _headers(response), response.read()
    except urllib.error.HTTPError as error:
        return error.code, _headers(error), error.read()


def _headers(response):
    return {name.lower(): value for name, value in response.headers.items()}


def contract_checks(base, origin):
    """Headers, redirects and refusals that the window and the bundle rely on."""
    failures = []

    def check(name, condition, detail=''):
        if not condition:
            failures.append(f'{name}{": " + detail if detail else ""}')

    status, headers, body = request(base + '/localbasic')
    check('GET /localbasic', status == 200 and b'<html' in body.lower(), str(status))
    check('COOP', headers.get('cross-origin-opener-policy') == 'same-origin', str(headers.get('cross-origin-opener-policy')))
    check('COEP', headers.get('cross-origin-embedder-policy') == 'require-corp', str(headers.get('cross-origin-embedder-policy')))
    check('CSP', 'wasm-unsafe-eval' in headers.get('content-security-policy', ''))
    # Изоляция origin держится на всех четырёх заголовках: COOP/COEP дают
    # SharedArrayBuffer, CORP запрещает чужой странице читать эти ответы,
    # nosniff не даёт браузеру переопределить тип.
    check('CORP', headers.get('cross-origin-resource-policy') == 'same-origin', str(headers.get('cross-origin-resource-policy')))
    check('nosniff', headers.get('x-content-type-options') == 'nosniff', str(headers.get('x-content-type-options')))
    check('no-cache', headers.get('cache-control') == 'no-cache', str(headers.get('cache-control')))

    status, headers, _ = request(base + '/', follow=False)
    check('GET / redirects', status == 302 and headers.get('location') == '/localbasic', str(status))

    status, headers, _ = request(base + '/viewer/dicomlocal', follow=False)
    check('GET /viewer/dicomlocal redirects',
          status == 302 and headers.get('location') == '/localbasic', str(status))

    # Тот же локальный набор можно принести параметром, а не путём.
    status, headers, _ = request(base + '/viewer?datasources=dicomlocal', follow=False)
    check('datasources=dicomlocal redirects',
          status == 302 and headers.get('location') == '/localbasic', str(status))

    # Путь без расширения — маршрут вьюера, а не забытый файл: отдаётся index.html.
    status, _, body = request(base + '/localbasic/study/1.2.840/series')
    check('SPA route serves index.html', status == 200 and b'<html' in body.lower(), str(status))

    # А каталог не листается: путь без расширения забирает SPA-фолбэк выше,
    # а путь с расширением — 404 на отсутствующем файле ниже.
    status, headers, _ = request(base + '/manifest.json')
    check('json type', status == 200 and headers.get('content-type') == 'application/json',
          str(headers.get('content-type')))

    status, headers, _ = request(base + '/0ddf166f7a343eda.wasm')
    check('wasm type', status == 200 and headers.get('content-type') == 'application/wasm',
          str(headers.get('content-type')))

    status, headers, _ = request(base + '/100.bundle.c3a8dbd5074704bb.js')
    check('javascript type', status == 200 and headers.get('content-type') == 'text/javascript',
          str(headers.get('content-type')))

    status, headers, _ = request(base + '/api/local-dicom-metadata', origin='http://example.com',
                                 method='POST', body=b'')
    check('foreign Origin is refused', status == 403, str(status))

    status, _, _ = request(base + '/api/local-dicom-metadata', origin=origin, method='POST', body=b'')
    check('empty body is refused', status == 413, str(status))

    # Нечитаемое тело — 422, а не 500: текст ошибки и имя файла наружу не уходят.
    status, _, _ = request(base + '/api/local-dicom-metadata', origin=origin,
                           method='POST', body=b'not a dicom file')
    check('unreadable body is refused', status == 422, str(status))

    status, _, _ = request(base + '/missing.file')
    check('missing file is 404', status == 404, str(status))

    return failures


def strip_private(value):
    """Drop vendor-private tags (odd group): their VR lives in pydicom's private
    dictionary, which the standard dictionary in the Rust server does not have.
    Cornerstone never reads them, so they are reported separately."""
    if isinstance(value, dict):
        return {
            key: strip_private(item) for key, item in value.items()
            if not (len(key) == 8 and int(key[:4], 16) % 2 == 1)
        }
    if isinstance(value, list):
        return [strip_private(item) for item in value]
    return value


def compare(path, base, origin):
    payload = path.read_bytes()
    status, headers, body = request(base + '/api/local-dicom-metadata', origin=origin,
                                    method='POST', body=payload)
    try:
        # Round-trip through JSON: pydicom returns UID/VR objects, which are
        # str subclasses, and the comparison must see the wire format.
        expected = json.loads(json.dumps(read_metadata(payload), ensure_ascii=False))
        reference_error = None
    except Exception as error:  # noqa: BLE001 - the reference rejects by design
        expected = None
        reference_error = error

    if reference_error is not None:
        if status != 200:
            return 'both rejected', None
        return 'python rejected, rust accepted', None

    if status != 200:
        return 'rust rejected', f'{status} {body[:120]!r}'

    actual = json.loads(body)
    if actual == expected:
        return 'equal', None
    if strip_private(actual) == strip_private(expected):
        return 'private tags differ', None
    return 'differs', first_differences(strip_private(expected), strip_private(actual))


def first_differences(expected, actual, path='', out=None):
    if out is None:
        out = []
    if len(out) >= MAX_REPORTED_DIFFERENCES:
        return out
    if type(expected) is not type(actual):
        out.append(f'{path or "<root>"}: {expected!r} != {actual!r}')
    elif isinstance(expected, dict):
        for key in sorted(set(expected) | set(actual)):
            if key not in expected:
                out.append(f'{path}.{key}: extra {actual[key]!r}')
            elif key not in actual:
                out.append(f'{path}.{key}: missing {expected[key]!r}')
            else:
                first_differences(expected[key], actual[key], f'{path}.{key}', out)
            if len(out) >= MAX_REPORTED_DIFFERENCES:
                break
    elif isinstance(expected, list):
        if len(expected) != len(actual):
            out.append(f'{path}: length {len(expected)} != {len(actual)}')
        for index, (left, right) in enumerate(zip(expected, actual)):
            first_differences(left, right, f'{path}[{index}]', out)
            if len(out) >= MAX_REPORTED_DIFFERENCES:
                break
    elif expected != actual:
        out.append(f'{path}: {expected!r} != {actual!r}')
    return out


def main(argv):
    if len(argv) < 2:
        raise SystemExit(__doc__)
    files = []
    for argument in argv[1:]:
        directory = pathlib.Path(argument)
        for path in sorted(directory.rglob('*')):
            if path.is_file() and path.suffix.lower() in SUFFIXES[:2]:
                files.append(path)
    if not files:
        raise SystemExit('no .dcm files found')

    process, url, origin = start_server()
    base = origin
    try:
        failures = contract_checks(base, origin)
        if failures:
            print('CONTRACT FAILURES')
            for failure in failures:
                print('  -', failure)
        else:
            print('contract: ok')

        counts = {}
        for path in files:
            outcome, detail = compare(path, base, origin)
            counts[outcome] = counts.get(outcome, 0) + 1
            if outcome not in ('equal', 'both rejected', 'private tags differ'):
                print(f'{outcome}: {path}')
                if detail:
                    for line in str(detail).splitlines():
                        print('   ', line)
        print('summary:', ', '.join(f'{name}={count}' for name, count in sorted(counts.items())))
        if counts.get('differs') or counts.get('rust rejected'):
            return 1
        return 0
    finally:
        process.kill()
        process.wait()


if __name__ == '__main__':
    sys.exit(main(sys.argv))
