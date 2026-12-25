#!/usr/bin/env python3
"""Read-only SM-T295 installation checks. See VERIFY.md for USB examples."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tarfile


SHELL = 'cheip-shell-aarch64-skia'
SCRIPTS = 'gtolte-system-scripts.tar.gz'
KERNEL = 'gtolte-kernel-7.2.8.tar.gz'
SHELL_PATH = 'usr/bin/cheip-shell'
KERNEL_PATH = 'boot/vmlinuz'
PROGRAMS = {
    'etc/init.d/cheip-shell', 'etc/init.d/gtolte-firmware',
    *('usr/libexec/cheip/' + name for name in (
        'cheip-helper', 'cheip-session', 'cheip-usb', 'cheip-webdrop', 'cheip-sleep',
        'verify-install.py',
        'gtolte-firmware', 'gtolte-tune', 'gtolte-waydroid', 'gtolte-mirror',
        'gtolte-pc-display')),
    'usr/share/cheip/pc-companion/Install-Linux-60fps.sh',
}
PROFILES = {directory + name + '.yaml'
            for directory in ('usr/share/libcamera/ipa/softisp/', 'usr/share/cheip/softisp/')
            for name in ('hi846', 'gc8034', 'gc2375h')}
PAYLOAD = PROGRAMS | PROFILES | {
    'var/lib/cheip/shell.env', 'var/lib/cheip/shell-skia', 'var/lib/cheip/gtolte-source',
    'etc/pam.d/sshd',
    'usr/share/fonts/cheip/NotoSansCJK-Regular.ttc', 'usr/share/licenses/cheip-noto-cjk/OFL.txt',
    'usr/share/cheip/pc-companion/Install-Windows-60fps.bat', 'usr/share/doc/cheip/VERIFY.md',
    'usr/share/alsa/ucm2/Samsung/gtowifi/HiFi.conf', 'usr/share/alsa/ucm2/Samsung/gtowifi/gtowifi.conf',
}
TARGET = 'samsung,gtolte'
MEDIA_BINS = {
    'usr/bin/tubefeeder', 'usr/bin/mpv', 'usr/bin/yt-dlp',
    'usr/sbin/cupsd', 'usr/bin/lp', 'usr/bin/lpstat', 'usr/bin/cancel', 'usr/bin/ippfind',
    'usr/sbin/lpadmin', 'usr/sbin/lpinfo', 'usr/lib/cups/backend/ipp',
    'usr/lib/cups/filter/texttopdf', 'usr/lib/cups/filter/imagetopdf',
    'usr/lib/cups/filter/pdftopdf', 'usr/lib/cups/filter/pdftoraster',
    'usr/sbin/avahi-daemon', 'usr/bin/avahi-browse',
}
MEDIA = MEDIA_BINS | {
    'usr/share/fonts/noto/NotoColorEmoji.ttf',
    'usr/share/applications/de.schmidhuberj.tubefeeder.desktop',
    'usr/share/icons/hicolor/scalable/apps/de.schmidhuberj.tubefeeder.svg',
    'usr/share/glib-2.0/schemas/de.schmidhuberj.tubefeeder.gschema.xml',
    'usr/lib/libpeas-2/loaders/libpythonloader.so',
    'usr/lib/clapper-0.0/gst/plugin/importers/libgstclapperglimporter.so',
    'usr/lib/clapper-0.0/gst/plugin/importers/libgstclappergluploader.so',
    'usr/lib/clapper-0.0/enhancers/yt-dlp/clapper_yt_dlp.plugin',
    'usr/lib/clapper-0.0/enhancers/yt-dlp/clapper_yt_dlp.py',
    'usr/lib/gstreamer-1.0/libgstclapper.so',
    'usr/lib/gstreamer-1.0/libgstlibav.so',
}
ALL_FILES = PAYLOAD | MEDIA | {SHELL_PATH, KERNEL_PATH}
SHA = re.compile(r'[0-9a-f]{64}')
KREL = re.compile(r'7\.2\.8-gtolte[-+.a-zA-Z0-9_]*')


def digest(stream):
    h = hashlib.sha256()
    while chunk := stream.read(1024 * 1024):
        h.update(chunk)
    return h.hexdigest()


def archive(directory, name, selected):
    # Never extract an archive to disk or accept paths supplied by a manifest.
    with (directory / name).open('rb') as src:
        if digest(src) != expected(directory, name):
            raise ValueError('Archive checksum mismatch: ' + name)
        src.seek(0)
        hashes, releases = {}, set()
        with tarfile.open(fileobj=src, mode='r|gz') as tar:
            for entry in tar:
                key = entry.name.removeprefix('./')
                if key.startswith('lib/modules/'):
                    releases.add(key.split('/')[2])
                if key not in selected:
                    continue
                if key in hashes or not entry.isfile() or entry.size > 128 * 1024**2:
                    raise ValueError('Invalid archive member: ' + key)
                with tar.extractfile(entry) as member:
                    hashes[key] = digest(member)
        missing = selected - hashes.keys()
        if missing:
            raise ValueError('Incomplete archive; missing: ' + ', '.join(sorted(missing)))
        return hashes, releases


def expected(directory, name):
    fields = (directory / (name + '.sha256')).read_text('ascii').split()
    if len(fields) != 2 or fields[1] != name or not SHA.fullmatch(fields[0]):
        raise ValueError('Invalid checksum file for ' + name)
    return fields[0]


def media_hashes(root):
    hashes = {}
    for key in sorted(MEDIA):
        path = root / key
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError('Missing native media file: ' + key)
        if key in MEDIA_BINS and not os.access(path, os.X_OK):
            raise ValueError('Not executable: ' + key)
        with path.open('rb') as src:
            hashes[key] = digest(src)
    return hashes


def make_reference(directory):
    files, _ = archive(directory, SCRIPTS, PAYLOAD)
    kernel, versions = archive(directory, KERNEL, {KERNEL_PATH})
    if len(versions) != 1:
        raise ValueError('Expected a single kernel module version')
    files.update(kernel)
    files[SHELL_PATH] = expected(directory, SHELL)
    media = json.loads((directory/'gtolte-media.json').read_text('utf8'))
    if not isinstance(media, dict) or set(media) != MEDIA:
        raise ValueError('Invalid native media manifest')
    files.update(media)
    return validate({'device': TARGET, 'schema': 2, 'kernel': versions.pop(), 'files': files})


def validate(ref):
    if not isinstance(ref, dict) or ref.get('schema') != 2 or ref.get('device') != TARGET:
        raise ValueError('Expected a version 2 SM-T295 reference')
    if not isinstance(ref.get('kernel'), str) or not KREL.fullmatch(ref['kernel']):
        raise ValueError('Unexpected kernel version')
    files = ref.get('files')
    if not isinstance(files, dict) or set(files) != ALL_FILES:
        raise ValueError('Unexpected or missing reference paths')
    if not all(isinstance(h, str) and SHA.fullmatch(h) for h in files.values()):
        raise ValueError('Malformed SHA-256 in reference')
    return ref


def read(path):
    try:
        with path.open('rb') as src:
            return src.read(16384).decode('utf-8', 'replace').strip()
    except OSError:
        return ''


def running_shell(root, rows):
    # Compare inodes: an atomic OTA rename can leave the old shell running.
    try:
        installed = (root / SHELL_PATH).stat()
        pids = list((root / 'proc').glob('[0-9]*'))
    except OSError:
        rows.append(('UNKNOWN', 'running shell', 'process information unavailable'))
        return
    found = denied = False
    for proc in pids:
        if read(proc / 'comm') != 'cheip-shell':
            continue
        try:
            active = (proc / 'exe').stat()
        except PermissionError:
            denied = True
            continue
        except OSError:
            continue
        if not os.path.samestat(active, installed):
            rows.append(('FAIL', 'running shell', 'another executable is running; check after restart'))
            return
        found = True
    if denied:
        rows.append(('UNKNOWN', 'running shell', 'process present; executable identity restricted'))
    elif found:
        rows.append(('PASS', 'running shell', 'using installed executable'))
    else:
        rows.append(('UNKNOWN', 'running shell', 'stopped or process information unavailable'))


def check(root, ref=None):
    if TARGET not in read(root / 'proc/device-tree/compatible').split('\0'):
        raise ValueError('Expected SM-T295 device tree; target absent or unreadable')
    if ref is not None:
        validate(ref)
    rows = [('PASS', 'device', TARGET)]
    running = read(root / 'proc/sys/kernel/osrelease')
    if not KREL.fullmatch(running):
        rows.append(('UNKNOWN' if not running else 'FAIL', 'running kernel', 'expected 7.2.8-gtolte'))
    elif ref is not None and running != ref['kernel']:
        rows.append(('FAIL', 'running kernel', 'version differs from release'))
    else:
        rows.append(('PASS', 'running kernel', running))
        if not (root / 'lib/modules' / running).is_dir():
            rows.append(('UNKNOWN', 'modules', 'no visible directory for running kernel'))
    if (root / 'run/cheip-need-reboot').exists():
        rows.append(('WARN', 'OTA', 'reboot pending'))
    cmdline = read(root / 'proc/cmdline').split()
    ok = {'quiet', 'splash'} <= set(cmdline) and not ({'nosplash', 'console=tty0'} & set(cmdline))
    rows.append(('PASS' if ok else 'WARN', 'boot arguments',
                 'quiet splash requested' if ok else 'quiet splash not active or verbose console requested'))
    stamp = read(root / 'var/lib/cheip/gtolte-shell.sha256').split()
    local = stamp[0] if stamp and SHA.fullmatch(stamp[0]) else None
    for key in sorted(ALL_FILES):
        path = root / key
        try:
            try:
                stat = path.lstat()
            except FileNotFoundError:
                rows.append(('UNKNOWN' if key == KERNEL_PATH else 'FAIL', key, 'missing'))
                continue
            if not path.is_file() or path.is_symlink():
                rows.append(('FAIL', key, 'expected a regular file'))
                continue
            if (key in PROGRAMS or key in MEDIA_BINS or key == SHELL_PATH) and not os.access(path, os.X_OK):
                rows.append(('FAIL', key, 'not executable'))
                continue
            if not stat.st_size and key != 'var/lib/cheip/shell-skia':
                rows.append(('FAIL', key, 'empty file'))
                continue
            wanted = ref['files'][key] if ref else None
            if not wanted and not (key == SHELL_PATH and local):
                rows.append(('INFO', key, 'present; contents unchecked'))
                continue
            with path.open('rb') as src:
                actual = digest(src)
        except OSError:
            rows.append(('UNKNOWN', key, 'read failed'))
            continue
        if wanted:
            rows.append(('PASS', key, 'matches release') if actual == wanted else
                        ('FAIL', key, 'differs from release'))
        if key == SHELL_PATH and local:
            rows.append(('PASS', 'shell OTA stamp', 'matches installed file') if actual == local else
                        ('WARN' if wanted else 'FAIL', 'shell OTA stamp', 'differs from installed file'))
    if not local:
        rows.append(('WARN', 'shell OTA stamp', 'missing or invalid'))
    running_shell(root, rows)
    return rows


def report(rows, reference):
    counts = {level: sum(r[0] == level for r in rows) for level in ('PASS', 'FAIL', 'WARN', 'UNKNOWN', 'INFO')}
    status = 'mismatch' if counts['FAIL'] else 'incomplete' if counts['UNKNOWN'] else 'checked' if reference else 'local-only'
    return {'status': status, 'release_reference': reference, 'counts': counts,
            'checks': [dict(level=l, check=k, detail=d) for l, k, d in rows]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--make-reference', type=Path, metavar='RELEASE_DIR')
    mode.add_argument('--media-root', type=Path, metavar='MOUNTED_ROOT', help='generate media manifest on build host')
    mode.add_argument('--reference', type=Path, metavar='JSON_FILE')
    mode.add_argument('--reference-json', metavar='JSON', help='inline reference for USB use')
    parser.add_argument('--ssh', metavar='USER@HOST', help='run the checker over an existing SSH connection')
    parser.add_argument('--json', action='store_true', help='emit a machine-readable report')
    args = parser.parse_args()
    try:
        if args.media_root:
            if args.ssh:
                parser.error('--media-root runs on the computer')
            print(json.dumps(media_hashes(args.media_root), sort_keys=True, separators=(',', ':')))
            return 0
        if args.make_reference:
            if args.ssh:
                parser.error('--make-reference runs on the computer')
            print(json.dumps(make_reference(args.make_reference), sort_keys=True, separators=(',', ':')))
            return 0
        ref = None
        if args.reference is not None or args.reference_json is not None:
            text = args.reference.read_text('utf-8-sig') if args.reference else args.reference_json
            ref = validate(json.loads(text))
        if args.ssh:
            if not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_@.:\-]*', args.ssh):
                parser.error('invalid SSH destination')
            command = ['python3', '-B', '-']
            if ref is not None:
                command.extend(['--reference-json', json.dumps(ref, separators=(',', ':'))])
            if args.json:
                command.append('--json')
            return subprocess.run(['ssh', '-T', args.ssh, shlex.join(command)], input=Path(__file__).read_bytes()).returncode
        result = report(check(Path('/'), ref), ref is not None)
    except (OSError, ValueError, tarfile.TarError, EOFError) as error:
        print('Verification unavailable:', error, file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(result, sort_keys=True))
    else:
        for item in result['checks']:
            print('{level:7} {check}: {detail}'.format(**item))
        print('Status:', result['status'], '|', ' '.join(f'{k}={v}' for k, v in result['counts'].items()))
    if result['counts']['FAIL']:
        return 1
    return 2 if result['counts']['UNKNOWN'] else 0


if __name__ == '__main__':
    sys.exit(main())
