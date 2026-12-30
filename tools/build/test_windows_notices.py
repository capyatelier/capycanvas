import json
from pathlib import Path
import re
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[2]
PACKAGING = ROOT / 'apps/layer-windows-gpu/packaging'
OWN_NOTICE = re.compile('LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE|UNLICENSE', re.IGNORECASE)


def cargo(*arguments):
    return subprocess.check_output(['cargo', *arguments, '--locked'], cwd=ROOT, text=True)


class WindowsNoticesTest(unittest.TestCase):
    def test_every_packaged_crate_has_a_reviewed_license_text(self):
        collector = (PACKAGING / 'collect-package-notices.ps1').read_text()
        for target in ['x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc']:
            packages = json.loads(cargo('metadata', '--format-version', '1', '--filter-platform', target))['packages']
            tree = cargo('tree', '-p', 'layer-windows-gpu', '--target', target, '-e', 'normal,build', '--prefix', 'none', '--format', '{p}')
            linked = {tuple(line.split()[:2]) for line in tree.splitlines()}
            crates = [package for package in packages if package['source'] and (package['name'], f"v{package['version']}") in linked]
            self.assertTrue(crates)
            for crate in crates:
                key = f"{crate['name']}-{crate['version']}"
                with self.subTest(target=target, crate=key):
                    self.assertTrue(
                        any(OWN_NOTICE.match(path.name) for path in Path(crate['manifest_path']).parent.iterdir())
                        or (PACKAGING / f'notices/{key}-MIT.txt').is_file()
                        or f"'{key}'" in collector or key.startswith('accesskit'),
                        f"add the reviewed license text of {key} ({crate['license']}) to {PACKAGING / 'notices'}")


if __name__ == '__main__':
    unittest.main()
