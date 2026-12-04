# -*- mode: python ; coding: utf-8 -*-
# Сборка сервера KDDV в один исполняемый файл для Windows-оболочки.
#
# Electron запускает сервер дочерним процессом (см. desktop/main.js), поэтому
# нужен ровно один .exe без установленного Python: pydicom читает множественные
# кодировки DICOM (ISO 2022 IR 6 + IR 87), которые синхронный dcmjs не понимает.
#
#   pyinstaller --clean --noconfirm --distpath server-dist desktop/build/kddv-server.spec
#
# Результат: server-dist/kddv-server.exe (его забирает extraResources в
# desktop/package.json).
from pathlib import Path

# SPECPATH задаёт сам pyinstaller: каталог этого файла.
ROOT = Path(SPECPATH).parent.parent  # noqa: F821

a = Analysis(  # noqa: F821
    [str(ROOT / 'server.py')],
    pathex=[str(ROOT)],
    # pydicom подгружает таблицы кодировок по именам, статический анализ их
    # не видит, поэтому модуль перечислен целиком.
    hiddenimports=['pydicom', 'local_metadata'],
    datas=[],
    runtime_hooks=[],
    excludes=['tkinter', 'unittest', 'pytest'],
)
pyz = PYZ(a.pure)  # noqa: F821

# Один файл: a.binaries и a.datas попадают внутрь EXE, без COLLECT-каталога.
exe = EXE(  # noqa: F821
    pyz,
    a.scripts,
    a.binaries,
    a.datas,
    [],
    name='kddv-server',
    console=True,
    upx=False,
)
