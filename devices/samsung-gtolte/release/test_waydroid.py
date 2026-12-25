"""Offline tests for the SM-T295 Waydroid profile and OTA selection."""
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch


W = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'pkg/gtolte-waydroid'))
LEGACY = 'lineage-17.1-20220723-VANILLA-waydroid_arm64-system.zip'


class WaydroidTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.state = self.root / 'state'
        self.state.mkdir()
        self.release = self.state / 'android-release'
        self.release.write_text(LEGACY + '\n')
        (self.state / 'android-lite').touch()
        self.enabled = {'android', 'com.android.systemui', 'com.android.dreams.basic',
                        'com.android.phone', 'com.android.printspooler', 'com.android.settings'}
        self.disabled = {'com.android.egg'}
        self.settings = {'animator_duration_scale':'1.0'}
        self.sdk = '29'
        self.calls = []
        self.profile = W['guest_profile']
        config = patch.dict(self.profile.__globals__, STATE=self.state, ROOT=self.root,
                            IMAGES=self.root/'images', guest=self.guest)
        config.start()
        self.addCleanup(config.stop)

    def guest(self, *args):
        self.calls.append(args)
        if args[0] == 'getprop':
            return {'sys.boot_completed':'1', 'ro.build.version.sdk':self.sdk}[args[1]]
        if args[:3] == ('cmd','package','list'):
            pool = self.enabled if '-e' in args else self.disabled
            return '\n'.join('package:' + s for s in pool)
        if args[:2] == ('cmd','settings'):
            key = args[4]
            if args[2] == 'get':
                return self.settings.get(key, 'null')
            if args[2] == 'put':
                self.settings[key] = args[5]
            elif args[2] == 'delete':
                self.settings.pop(key, None)
            return ''
        self.assertEqual(args[:2], ('cmd', 'package'))
        self.assertEqual(args[3:5], ('--user','0'))
        off = args[2] == 'disable-user'
        src, dst = (self.enabled, self.disabled) if off else (self.disabled, self.enabled)
        src.remove(args[-1])
        dst.add(args[-1])
        return ''

    def test_reversible_and_only_once(self):
        old = self.enabled.copy()
        self.profile()
        self.assertEqual(old - self.enabled, {'com.android.dreams.basic', 'com.android.printspooler'})
        self.assertEqual(set(self.settings.values()), {'0.5'})
        self.calls.clear()
        self.profile()
        self.assertFalse(self.calls)
        self.profile(restore=True)
        self.assertEqual(self.disabled, {'com.android.egg'})
        self.assertEqual(self.settings, {'animator_duration_scale':'1.0'})
        self.profile()
        self.assertEqual(self.enabled, old)

    def test_wrong_guest_and_unmanaged_install(self):
        self.sdk = '33'
        with self.assertRaises(RuntimeError):
            self.profile()
        self.assertFalse(any(a[0]=='cmd' for a in self.calls))
        self.release.unlink()
        self.calls.clear()
        self.profile()
        self.assertFalse(self.calls)
        (self.root / 'waydroid.cfg').write_text('[waydroid]\n')
        with self.assertRaisesRegex(ValueError, 'Existing'):
            W['install'](True)

    def test_legacy_pair_requires_both_pinned_ids(self):
        data = {}
        for kind, suffix in W['FEEDS'].items():
            name = LEGACY.replace('system',kind).replace('VANILLA', suffix.split('/')[-1])
            data[kind] = [{'filename': name, 'id':W['LEGACY'][kind], 'size':12345,
                           'url':'https://sourceforge.net/projects/waydroid/files/images/'+name+'/download'}]
        self.assertEqual(W['select'](data, True)['system']['filename'],LEGACY)
        data['vendor'][0]['id'] = '0'*64
        with self.assertRaises(ValueError):
            W['select'](data, True)

    def test_waydroid_tmp_is_created_for_desktop_user(self):
        home = self.root / 'home'
        data = home / '.local/share/waydroid/data'
        data.mkdir(parents=True)
        data.chmod(0o771)
        tmp = W['ensure_tmp'](home)
        self.assertEqual(tmp, data / 'waydroid_tmp')
        self.assertTrue(tmp.is_dir())
        self.assertEqual(tmp.stat().st_mode & 0o777, 0o775)
        self.assertEqual(W['ensure_tmp'](home), tmp)
        tmp.rmdir()
        tmp.symlink_to(self.root)
        with self.assertRaisesRegex(ValueError, 'symlink'):
            W['ensure_tmp'](home)
        tmp.unlink()
        data.rmdir()
        data.symlink_to(self.root)
        with self.assertRaisesRegex(ValueError, 'symlink'):
            W['ensure_tmp'](home)


if __name__ == '__main__':
    unittest.main()
