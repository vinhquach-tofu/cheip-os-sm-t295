# Check an SM-T295 installation

Use `verify-install.py` from a computer with an existing SSH connection to the tablet. Both ends need Python 3.9 or newer. The tablet needs no downloads, new packages, root privileges or temporary files. The checker reads the installed files and selected entries in `/proc`. It does not change the radio state, start Android, open cameras, or collect Wi-Fi names, phone numbers or SIM identifiers.

## Compare with a release

Download `verify-install.py` and `gtolte-install.json` from the **same** `gtolte-dev` release or extract the `verification` folder of either full ZIP. Run from their directory, using your normal SSH destination. On Windows replace `python3` with `python` if needed.

```sh
python3 -B verify-install.py --ssh cheip@172.16.42.1 --reference gtolte-install.json
```

For a quick local check before a reference is available:

```sh
python3 -B verify-install.py --ssh cheip@172.16.42.1 --json
```

Alternatively, on the tablet with both files already available:

```sh
python3 -B verify-install.py --reference gtolte-install.json
```

On a fresh full installation the matching pair is already available:

```sh
python3 -B /usr/libexec/cheip/verify-install.py --reference /usr/share/cheip/gtolte-install.json
```

Use the downloaded reference after applying a later OTA. The embedded reference describes the original full image. The reference covers the release shell, kernel and all packaged system files, including the Android installer, GLES policy, source revision marker, font, license, camera profiles, companion files and this checker. Android guest files are created separately on first setup and can change during use.

Add `--json` for structured output. A plain run without a reference reports file presence and checks the binary against the local shell stamp. It cannot establish that all installed files belong to a particular release.

## Rebuild a reference on the computer

Put these six files from one release into a directory called `release-files`:

- `cheip-shell-aarch64-skia.sha256`
- `gtolte-system-scripts.tar.gz` and `gtolte-system-scripts.tar.gz.sha256`
- `gtolte-kernel-7.2.8.tar.gz` and `gtolte-kernel-7.2.8.tar.gz.sha256`
- `gtolte-media.json` (generated from the mounted ARM64 root, including Pipeline, desktop file, icon, GSettings schema, Clapper yt-dlp enhancer, Python loader, GStreamer libav, mpv, yt-dlp, CUPS/IPP printing tools and filters, avahi and the Noto Color Emoji font). Check this against `SHA256SUMS-cheip.txt` before use. A shell-only OTA does not install the native media packages.

```sh
python3 -B verify-install.py --make-reference release-files > gtolte-install.json
```

Generation checks both archives against their SHA-256 files, then reads selected members in memory. It rejects older bundles without the current SM-T295 components. A release digest checks consistency with the supplied files; it does not establish hardware-backed boot integrity.

## Reading results

- **Exit 0**: all applicable checks completed. `checked` uses a release reference; `local-only` does not. Review `WARN` for pending reboot or verbose boot and `INFO` for files whose contents were not checked.
- **Exit 1**: at least one mismatch. A new kernel on disk with an old running version, or a replaced shell binary still in use, can occur before restart. Recheck after the normal restart. A missing helper or changed profile can indicate an incomplete update or a local customization.
- **Exit 2**: wrong target, invalid reference or incomplete evidence. For example, a restricted `/proc` can prevent an ordinary user from checking the shell's executable identity. The remaining checks still run when a process is inaccessible.

The boot check compares `/boot/vmlinuz` and the running kernel release string. It does not inspect raw partitions, assert which copy the bootloader selected, or prove the running kernel's binary identity. `quiet splash` in the command line indicates a request to show the theme; actual display, audio, cellular service, camera output and Android boot still need hands-on checks.
