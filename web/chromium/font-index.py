#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
"""Index the font bundle by family at image build: <root>/index.json maps
every family name a face answers to (fontconfig's, all of them) to the
bundle-relative paths of its files. launch.py turns a drawn list of families
into the files to link from it."""

import json
import subprocess
import sys
from pathlib import Path

root = Path(sys.argv[1])
fonts = root / 'fonts'
out = subprocess.run(
    ['fc-scan', '--format', '%{family}\\t%{file}\\n', str(fonts)], capture_output=True, text=True, check=True
).stdout
index: dict[str, set[str]] = {}
for line in out.splitlines():
    families, _, file = line.partition('\t')
    if not file:
        continue
    rel = str(Path(file).relative_to(fonts))
    for fam in families.split(','):
        fam = fam.strip()
        if fam:
            index.setdefault(fam, set()).add(rel)
(root / 'index.json').write_text(json.dumps({k: sorted(v) for k, v in sorted(index.items())}, ensure_ascii=False))
print(f'{len(index)} families, {len({f for v in index.values() for f in v})} files')
if len(index) < 500:
    sys.exit('the font bundle looks incomplete')
