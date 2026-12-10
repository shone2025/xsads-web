#!/opt/camoufox/bin/python
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
"""Let background tabs be background tabs (web/README.md).

Camoufox's page agent runs in every page, also when nothing drives the
browser, and forces every tab's docShell active: a tab behind another reports
itself visible and keeps drawing at full rate. On a desktop without a GPU,
where WebGL is drawn in software, one animated page in a background tab took
1.6 cores. Stock Firefox, which is what an environment claims to be, hides
and throttles background tabs; with the line taken out this one does too.

    patch-omni.py <omni.ja>...
"""

import sys
import zipfile
from pathlib import Path

ENTRY = 'modules/juggler/content/main.js'
LINE = '  docShell.forceActiveState = true;\n'
NOTE = '  // Fury: background tabs stay background tabs (web/camoufox/patch-omni.py).\n'


def patch(path: Path) -> None:
    src = zipfile.ZipFile(path)
    text = src.read(ENTRY).decode()
    if text.count(LINE) != 1:
        raise SystemExit(f'{path}: {ENTRY} does not have the line to take out exactly once')
    tmp = path.with_suffix('.tmp')
    with zipfile.ZipFile(tmp, 'w') as out:
        for info in src.infolist():
            data = src.read(info)
            if info.filename == ENTRY:
                data = text.replace(LINE, NOTE).encode()
            out.writestr(info, data, compress_type=info.compress_type)
    src.close()
    tmp.replace(path)
    print(f'{path}: patched')


if __name__ == '__main__':
    files = [Path(p) for p in sys.argv[1:]]
    if not files:
        raise SystemExit('no omni.ja given')
    for f in files:
        patch(f)
