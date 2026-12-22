#!/usr/bin/env python3
"""Set the splash policy in a mounted SM-T295 image, retaining both panels."""
from pathlib import Path
import re
import sys

NORMAL = 'quiet splash loglevel=3 logo.nologo vt.global_cursor_default=0 plymouth.ignore-serial-consoles'
DIAGNOSTIC = 'console=tty0 loglevel=7 nosplash'
JD = '/dtbs/qcom/sdm429-samsung-gtolte-jd9367.dtb'


def append_line(line, verbose=False):
    prefix, args = re.match(r'^(\s*append\s+)(.*)', line, re.I).groups()
    # Preserve root identifiers, serial consoles, quoted values and any
    # device-specific arguments. Never copy one entry's root into another.
    tokens = re.findall(r'(?:[^\s"\']+|"[^"]*"|\'[^\']*\')+', args)
    if not tokens or tokens == ['-']:
        raise ValueError('missing boot parameters')
    keep = [t for t in tokens if t not in ('quiet', 'splash', 'nosplash', 'console=tty0',
            'logo.nologo', 'plymouth.ignore-serial-consoles') and
            not t.startswith(('loglevel=', 'vt.global_cursor_default='))]
    return prefix + ' '.join([DIAGNOSTIC if verbose else NORMAL] + keep)


def prepare(text):
    lines = text.splitlines()
    normal, jd, diagnostic = None, False, False
    sections = [i for i, s in enumerate(lines) if re.match(r'^\s*label\s+', s, re.I)]
    for start, end in zip(sections, sections[1:] + [len(lines)]):
        section = lines[start:end]
        if re.search(r'\b(debug|verbose|diagnostic|recovery|rescue)\b', section[0], re.I):
            diagnostic |= section[0].strip() == 'label Cheip-Diagnostic'
            continue
        kernel = next((x for x in section if re.fullmatch(
            r'\s*(kernel|linux)\s+/(vmlinuz|Image)\s*', x, re.I)), None)
        if not kernel:
            continue
        is_jd = any(x.strip().endswith(JD) for x in section)
        jd |= is_jd
        for i in range(start + 1, end):
            if re.match(r'^\s*append\s+', lines[i], re.I):
                lines[i] = append_line(lines[i])
                if normal is None and not is_jd:
                    normal = (kernel, lines[i].strip())
    if not normal:
        raise ValueError('no standard /Image or /vmlinuz entry with append arguments')
    kernel, args = normal
    if not jd:
        lines.extend(['', 'label Cheip OS (JD9367 Panel)', kernel,
                      '\tfdt ' + JD, '\tinitrd /initramfs', '\t' + args])
    if not diagnostic:
        lines.extend(['', 'label Cheip-Diagnostic', kernel,
                      '\tfdt /sdm429-samsung-gtolte.dtb', '\tinitrd /initramfs',
                      '\t' + append_line(args, True)])
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    path = Path(sys.argv[1]) / 'extlinux/extlinux.conf'
    if path.is_symlink() or not path.is_file():
        raise SystemExit('Missing regular extlinux.conf in staged image')
    original = path.read_text(encoding='utf-8')
    result = prepare(original)
    if prepare(result) != result:
        raise SystemExit('Boot entry rewrite is not idempotent')
    if original != result:
        path.write_text(result, encoding='utf-8')
    print(f'{path}: normal, JD9367 and diagnostic boot entries verified')
