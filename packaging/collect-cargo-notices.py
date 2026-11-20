#!/usr/bin/env python3
"""Refresh the locked Cargo notice inventory after `cargo fetch --locked`.

No downloads are performed. Existing attribution bytes are retained; newly locked
registry packages must have upstream notice files before they can be packaged.
"""
import csv
import hashlib
import io
import json
from pathlib import Path
import subprocess
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]
PACKAGING = ROOT / 'packaging' / 'notices'
INVENTORY = PACKAGING / 'preview-notice-inventory.tsv'
ARCHIVE = PACKAGING / 'preview-dependency-notices.zip'
RELEASE_TARGETS = ('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc',
                   'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
                   'x86_64-apple-darwin', 'aarch64-apple-darwin')


def refresh():
    selected = {}
    for component in ('apps/server', 'apps/desktop/src-tauri'):
        for target in RELEASE_TARGETS:
            result = subprocess.run(['cargo', 'metadata', '--manifest-path', str(ROOT / component / 'Cargo.toml'),
                                     '--format-version', '1', '--offline', '--locked', '--filter-platform', target],
                                    cwd=ROOT / component, capture_output=True, encoding='utf-8')
            if result.returncode:
                raise RuntimeError(f'Cargo metadata failed for {component} ({target}): {result.stderr.strip()}')
            metadata = json.loads(result.stdout)
            nodes = {node['id']: node for node in metadata['resolve']['nodes']}
            seen, pending = set(), [metadata['resolve']['root']]
            while pending:
                item = pending.pop()
                if item in seen:
                    continue
                seen.add(item)
                pending.extend(nodes[item]['dependencies'])
            for package in metadata['packages']:
                if package['id'] in seen and (package.get('source') or '').startswith('registry+'):
                    selected[package['id']] = package
    packages = list(selected.values())
    with INVENTORY.open(encoding='utf8', newline='') as stream:
        rows = list(csv.DictReader(stream, delimiter='\t'))
    with ZipFile(ARCHIVE) as archive:
        content = {name: archive.read(name) for name in archive.namelist()}
    known = {row['package'] for row in rows}
    added = []
    for package in packages:
        identity = f"{package['name']}-{package['version']}"
        if identity in known:
            continue
        directory = Path(package['manifest_path']).parent
        notices = []
        for path in directory.rglob('*'):
            name = path.name.upper()
            if path.is_file() and not path.is_symlink() and name.startswith(('LICENSE', 'LICENCE', 'NOTICE', 'COPYING', 'COPYRIGHT', 'AUTHORS')):
                notices.append(path)
        if not notices:
            raise RuntimeError(f'No upstream notice files found for {identity}; review its attribution before distributing')
        for path in sorted(notices):
            filename = path.relative_to(directory).as_posix()
            raw = path.read_bytes()
            rows.append({'package': identity, 'declared_license': package.get('license') or 'SEE UPSTREAM',
                         'upstream_filename': filename, 'sha256': hashlib.sha256(raw).hexdigest().upper()})
            content[f'{identity}/{filename}'] = raw
        added.append(identity)
    rows.sort(key=lambda row: (row['package'], row['upstream_filename']))
    stream = io.StringIO(newline='')
    writer = csv.DictWriter(stream, fieldnames=['package', 'declared_license', 'upstream_filename', 'sha256'], delimiter='\t', lineterminator='\n')
    writer.writeheader(); writer.writerows(rows)
    # Build the full archive before replacing either artifact. No machine paths are recorded.
    buffer = io.BytesIO()
    with ZipFile(buffer, 'w', compression=ZIP_DEFLATED) as archive:
        for name, raw in sorted(content.items()):
            info = ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = ZIP_DEFLATED
            info.external_attr = 0o100644 << 16
            archive.writestr(info, raw)
    ARCHIVE.write_bytes(buffer.getvalue())
    INVENTORY.write_text(stream.getvalue(), encoding='utf8', newline='')
    return {'added_packages': added, 'archive_entries': len(content),
            'locked_registry_packages': len(packages), 'dependency_targets': RELEASE_TARGETS}


if __name__ == '__main__':
    print(json.dumps(refresh(), indent=2))
