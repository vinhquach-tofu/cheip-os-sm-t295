"""Offline installation checks using synthetic releases and an isolated root."""
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import tarfile
import tempfile
import unittest


V = runpy.run_path(str(Path(__file__).with_name('verify-install.py')))
VERSION = '7.2.8-gtolte-test'


class VerifyTests(unittest.TestCase):
    def write(self, path, data):
        p = self.root / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        if path in V['PROGRAMS'] or path in V['MEDIA_BINS'] or path == V['SHELL_PATH']:
            p.chmod(0o755)
        return p

    def stamp(self, name):
        digest = hashlib.sha256((self.download / name).read_bytes()).hexdigest()
        (self.download / (name + '.sha256')).write_text(f'{digest}  {name}\n', encoding='ascii')
        return digest

    def package(self, name, paths):
        with tarfile.open(self.download / name, 'w:gz') as tar:
            for p in paths:
                data = b'' if p.endswith('/shell-skia') else b'fixture payload'
                self.write(p, data)
                entry = tarfile.TarInfo('./' + p)
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
        self.stamp(name)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'tablet'
        self.download = Path(tmp.name) / 'release'
        self.download.mkdir()
        self.write('proc/device-tree/compatible', b'samsung,gtolte\0samsung,gtowifi\0')
        self.write('proc/sys/kernel/osrelease', VERSION.encode())
        self.write('proc/cmdline', b'quiet splash privatevalue=do-not-report')
        self.package(V['SCRIPTS'], V['PAYLOAD'])
        self.package(V['KERNEL'], {V['KERNEL_PATH'], f'lib/modules/{VERSION}/modules.dep'})
        binary = self.write(V['SHELL_PATH'], b'original shell')
        (self.download / V['SHELL']).write_bytes(binary.read_bytes())
        self.write('var/lib/cheip/gtolte-shell.sha256', self.stamp(V['SHELL']).encode())
        self.write('proc/42/comm', b'cheip-shell\n')
        os.link(binary, self.root / 'proc/42/exe')
        for name in V['MEDIA']:
            self.write(name, b'native files')
        (self.download / 'gtolte-media.json').write_text(json.dumps(V['media_hashes'](self.root)))
        self.ref = V['make_reference'](self.download)

    def test_native_playback_incomplete(self):
        (self.root/'usr/lib/libpeas-2/loaders/libpythonloader.so').unlink()
        self.write('usr/bin/tubefeeder', b'older client')
        self.assertEqual(self.result()['counts']['FAIL'], 2)
        with self.assertRaisesRegex(ValueError, 'Missing native media file'):
            V['media_hashes'](self.root)

    def result(self):
        return V['report'](V['check'](self.root, self.ref), True)

    def test_release_and_privacy(self):
        result = self.result()
        self.assertEqual(result['status'], 'checked')
        self.assertNotIn('do-not-report', str(result))
        self.assertEqual(V['report'](V['check'](self.root), False)['status'], 'local-only')

    def test_partial_update_despite_valid_shell_stamp(self):
        self.write('usr/libexec/cheip/cheip-helper', b'older version')
        (self.root / 'usr/libexec/cheip/gtolte-waydroid').unlink()
        self.assertEqual(self.result()['counts']['FAIL'], 2)

    def test_replaced_binary_requires_restart(self):
        p = self.root / V['SHELL_PATH']
        data = p.read_bytes()
        p.unlink()
        self.write(V['SHELL_PATH'], data)
        result = self.result()
        self.assertEqual([c['check'] for c in result['checks'] if c['level'] == 'FAIL'], ['running shell'])

    def test_kernel_version_and_missing_boot_mount(self):
        self.write('proc/sys/kernel/osrelease', b'7.2.8-gtolte-old')
        self.assertEqual(self.result()['status'], 'mismatch')
        self.write('proc/sys/kernel/osrelease', VERSION.encode())
        (self.root / V['KERNEL_PATH']).unlink()
        self.assertEqual(self.result()['status'], 'incomplete')

    def test_untrusted_reference_paths_and_wrong_device(self):
        self.ref['files']['../../unexpected'] = '0' * 64
        with self.assertRaises(ValueError):
            self.result()
        self.write('proc/device-tree/compatible', b'samsung,gtolte-extra\0samsung,gtowifi\0')
        with self.assertRaises(ValueError):
            V['check'](self.root)

    def test_corrupt_or_incomplete_download(self):
        with (self.download / V['SCRIPTS']).open('ab') as dst:
            dst.write(b'changed')
        with self.assertRaisesRegex(ValueError, 'checksum mismatch'):
            V['make_reference'](self.download)
        self.package(V['SCRIPTS'], V['PROFILES'])
        with self.assertRaisesRegex(ValueError, 'Incomplete archive'):
            V['make_reference'](self.download)


if __name__ == '__main__':
    unittest.main()
