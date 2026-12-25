# Samsung Galaxy Tab A 8.0 (2019) LTE (`samsung-gtolte` / SM-T295)

Cheip OS port for the **Samsung Galaxy Tab A 8.0 (2019) LTE** (`SM-T295`, Wingtech `P81081`, Qualcomm Snapdragon 429 / `SDM429`, Adreno 504 GPU, 2 GB RAM, 32 GB eMMC).

Downloads: **[`gtolte-dev` GitHub Release](https://github.com/vinhquach-tofu/cheip-os-sm-t295/releases/tag/gtolte-dev)**

## Credits & Upstream Base

- Upstream Cheip OS shell & postmarketOS integration: [`cheipstudio-cmyk/cheip-os`](https://github.com/cheipstudio-cmyk/cheip-os)
- Mainline Linux 7.2.8 kernel: `yarons/linux_msm89x7` (`gtowifi/android-7.2.8-r21`)
- Display panel (`jd9367_wxga_video_txd`), `ramoops`, `venus`, `s2idle` QoS, ALSA UCM2 & firstboot firmware extraction: adapted from `Kerem4838/debian-on-gtowifi`
- Secondary bootloader: `msm8916-mainline/lk2nd` patched for SM-T295 Binary 6 (`lk2nd,match-bootloader = "T295*"`)

## Kernel & Hardware Highlights

- **2 Display Panel Revisions (`ILI9881C` & `JD9367`)**: Samsung shipped SM-T295 units with either `ili9881c-ld` (most common, default DTB) or `jd9367-txd` (using the wrong DTB yields a black screen). Both DTBs are included in `/boot/dtbs/qcom/` and `extlinux.conf`; the TWRP ZIP auto-detects the panel from `/proc/cmdline`, and the PC 1-Click script checks `fastboot getvar lk2nd:panel`.
- **2 Rear Camera Sensor Revisions (`HI-846` & `GC8034`)**: Most SM-T295 units use SK Hynix `HI-846` + `DW9714` VCM autofocus (enabled by default). Units with GalaxyCore `GC8034` can switch to `/boot/dtbs/qcom/sdm429-samsung-gtolte-ili9881c-gc8034.dtb`. Front camera: `GC2375H`.
- Bluetooth (`BT_BREDR`, `RFCOMM`, `HIDP`), Qualcomm Venus H.264 (`/dev/video7`), `pmi632-charger` 80%/85% charge protection, `qcom-smgr-prox` proximity sensor.
- USB ConfigFS gadgets: USB NCM SSH (`172.16.42.1`), single-drive MTP File Transfer, USB HID Keyboard/Mouse/Macro Deck (`CONFIG_USB_CONFIGFS_F_HID=y`), USB Wi-Fi Tethering, and `CONFIG_USB_CONFIGFS_F_UVC=m` ready.

## Wake, battery and biometrics

The SM-T295 has no physical fingerprint reader. The SDM429 Samsung board tree used by this port has no fingerprint sensor node. Use PIN or pattern for screen authentication.

The FocalTech touchscreen has no configured wake IRQ in this port. Double-tap works while the display is blank and touch input is still running. After Linux enters s2idle, use the power key. Compare the power-key counters in `/var/log/cheip-sleep.log` before and after a short press; an RTC wake alone should leave the display dark.

On the tested SM-T295 (`7.2.8-gtolte`, ILI9881C, FT8201), `pm8941_pwrkey` has wakeup enabled, the touch input has no `power/wakeup` control, and `pm8941_resin` is a separate IRQ. With double-tap wake enabled the shell waits 120 seconds of inactivity before normal suspend. While charging, the sleep helper normally skips suspend.

The `qcom-smgr-accel` and `qcom-smgr-prox` devices expose buffered IIO channels. On this build SensorProxy reports `HasAccelerometer=true`, `HasProximity=false` and `HasAmbientLight=false`. No direct proximity sample is exposed either. Smart pocket mode requires a readable sample source. The accelerometer buffer was disabled while the screen was off, with the proxy still running.

Settings → Device Info reads the active device tree and kernel interfaces. A configured camera is not proof of a working stream. PMI632 `health` describes the battery's operating state, not wear. Compare `charge_full` with `charge_full_design` under `/sys/class/power_supply/pmi632-battery/`; the initial design copy cannot establish wear. This driver does not expose `cycle_count`.

## Android apps: Android 10 Super Lite default and newer Lite images

Start from **Settings → Android apps** with Wi-Fi and several GB of free space. On fresh SM-T295 installations the **Android 10 Super Lite (legacy)** switch is on by default: the installer downloads the matched ARM64 LineageOS 17.1 Vanilla and Mainline pair from the Waydroid OTA catalog, pinned to 23 July 2022, and verifies both SHA-256 hashes before unpacking. Turn the switch off to choose the newest common build date for LineageOS 20 or later instead. Android 10 lacks current security patches and some modern apps require newer Android versions. The installer rejects an existing installation rather than overwriting apps or downgrading data.

The installer checks the OTA SHA-256 before unpacking each image and uses Waydroid's preinstalled path to keep the pair together. Switching releases requires a separately backed-up clean installation. Automatic image upgrades are not available on the preinstalled path. No Android disk image is included in the Cheip release. Settings apply a 192 MB heap limit, 96 MB growth limit, two compiler threads and reduced effects. Android 10 ignores heap properties supplied only through `waydroid.prop`, so the installer writes the two heap lines to Waydroid's persistent `/system/build.prop` overlay without modifying the downloaded images. The software renderer fallback remains available.

Waydroid runs in a Linux container. It cannot provide Samsung's hardware root of trust, lock the host bootloader, or guarantee Play Integrity, wallet or banking-app compatibility. No attestation status is synthesized. A successful download does not establish compatibility with the current Waydroid runtime: verify container boot, input, audio and app launches on the tablet before relying on the legacy image.

On the tested SM-T295, the Android 10 pair booted to `sys.boot_completed=1` with the Lite profile, reporting `ro.config.low_ram=true`, a 96 MB heap growth limit and a 192 MB heap limit from the persistent overlay. Optional wallpaper, print, dream and media apps are disabled once through the guest package manager and can be restored; re-enabling a package is preserved across later boots. The desktop user's `waydroid_tmp` directory is prepared so APK installs do not fail with a permission error. Android guest files are created separately on first setup and are not part of the Cheip release reference.

## Pipeline: native video search and playback

The full SM-T295 image includes Pipeline 4.1.0-r0, the Clapper GStreamer player and its yt-dlp enhancer, Python loader, yt-dlp and mpv. Open **Pipeline** in the launcher or find it under **Video** in the Linux Store. The desktop ID and icon are `de.schmidhuberj.tubefeeder`; the executable is `tubefeeder`. Internet access and a working upstream video service are required for YouTube. Pipeline is independent of Android.

On the test tablet the GTK Wayland window appeared with Cairo at about 172 MiB PSS after eight seconds. This was a launch measurement, not playback memory. The hardware GStreamer H.264 decoder returned `EIO`; `avdec_h264` and mpv decoded the 480×270 H.264 sample to the end. The mpv OpenGL Wayland test reported llvmpipe and timed out with the display off. The launcher selects Cairo and libav H.264 for Pipeline only. These results do not demonstrate accelerated video decoding or online playback.

## Boot and performance

The full image sets `quiet splash loglevel=3` and hides the framebuffer cursor in both normal extlinux panel entries. The SM-T295 initramfs inspected on 7.2.8 contains the Cheip Plymouth theme, but its init scripts skip Plymouth without `splash`. The `Cheip-Diagnostic` entry retains the standard DTB with verbose console output. It can be selected in a boot menu where available or set as the extlinux default from recovery. Updating only the shell does not rewrite boot partitions.

The Samsung unlock screen is consistent with an earlier, vendor-signed boot stage. The tablet identifies its secondary loader as `lk2nd-msm8952 next-b1a546b-20261215-dirty`. The generic Qualcomm warning in `app/aboot/aboot.c` is guarded by `VERIFIED_BOOT`; [lk2nd's project configuration](https://github.com/msm8916-mainline/lk2nd/blob/b1a546b/lk2nd/project/base.mk) rejects that setting. The exact vendor stage cannot be proven from Linux alone. This port does not modify Samsung's signed bootloader or claim to hide its warning.

The tablet uses schedutil, simple_ondemand and mq-deadline when available, with stock frequency tables and the user's thermal profile. The shell sets an LZ4 zram default of 2 GiB at priority 100 on fresh setup, retaining existing active swap. The tested tablet also had a 1 GiB swapfile at priority 10. The tuned eMMC expiration targets are 100 ms for reads and 1000 ms for writes. These are queue targets, not measured latency. The boot worker skips Lumia-specific device retries and favors the shell's main thread over background jobs.

### Renderer on the tested LTE tablet

The SDM429 GPU is commonly listed as Adreno 504. The running device tree reports `qcom,adreno-505.0` and Mesa identifies the GPU as `FD505`. On kernel `7.2.8-gtolte`, Mesa 26.3.2 exposed Freedreno OpenGL ES 3.1 on GBM and surfaceless EGL. Four offscreen clears and pixel readbacks passed. The pre-update shell used `linuxkms-femtovg` on the GPU. The separate Wayland EGL probe reported llvmpipe, so a GPU-accelerated shell does not establish acceleration for every client.

The signed Alpine `mesa-vulkan-freedreno` 26.3.2-r0 package was tested in isolation with `vulkan-tools` 1.4.372-r0 and loader 1.4.360. `vulkaninfo --summary` returned `VK_ERROR_INITIALIZATION_FAILED`: Turnip reported Adreno 505 as unsupported. `vkcube` found no accessible devices. [Mesa's Turnip documentation](https://docs.mesa3d.org/drivers/freedreno.html#turnip) excludes A5xx. The `mesa-vulkan-swrast` control enumerated only a CPU device (llvmpipe); the three-frame cube run timed out with the screen off. Neither driver is selected by the ROM. The release shell uses Skia OpenGL with a bounded shader cache and a FemtoVG fallback. Software rendering is reserved for recovery.

The full image and script update also deliver a shared Noto Sans CJK Regular collection and its SIL Open Font License. This covers Chinese, Japanese and Korean without installing separate sets of font weights. The verifier checks the installed collection against the release.

## Mobile and Wi-Fi networks

Mobile data controls NetworkManager GSM connections. Turning it off disables automatic GSM bearer activation and disconnects existing GSM connections, while keeping the modem available for registration. Data on uses a matching saved profile by UUID or creates an automatic one for the SIM's home operator. NetworkManager uses `mobile-broadband-provider-info` for carrier configuration. The installed database is international, not a guarantee of service on every tariff, MVNO or roaming network. Existing manual APNs take precedence. Carrier support for calling, SMS, USSD and LTE voice varies.

Airplane mode turns off Wi-Fi and WWAN in NetworkManager, requests modem disable and low power, powers down Bluetooth and blocks the corresponding rfkill switches. Leaving it restores Wi-Fi, Bluetooth and data preferences independently. The mobile network page distinguishes a data request from an actual connection. A USSD code such as `*101#` requires registration; a timeout is not retried automatically because a carrier may already have processed the request.

In **Settings → Internet**, tap a saved network to join it, or its gear to change auto-connect, DHCP/static IPv4, DNS, MAC policy, band and the automatic proxy URL. NetworkManager's PAC setting only applies to applications that honor it. Changes apply on the next join. QR sharing is for the active open or personal network when the shell has permission to access the information. A replacement passphrase is tested in a new profile before the previous one is made manual. Forgetting a profile requires confirmation.

The tested `wcn36xx` driver advertises managed and AP modes, but `iw phy` reports `interface combinations are not supported`. There is no dual-station mode on this build. Selecting 2.4 or 5 GHz restricts a profile to one band and does not add a second link.

## Camera and recording

The camera uses SoftISP automatic white balance and exposure, with separate profiles for HI846, GC8034 and GC2375H. The old fixed 4500 K matrix was shared across sensors without matching calibration data. The new profiles omit it. The GC8034 profile uses automatic black level pending physical measurements. Full-size still capture is separate from the preview and recording limits.

The SM-T295 outputs 480×360, 640×480 (default) or 800×600 video at up to 15 fps, targeting 0.8, 1.2 or 1.8 Mbps. The sensor may still deliver larger native frames. The DW9714 focus sweep runs during preview; movie capture reuses the last completed focus position.

On the tested `7.2.8-gtolte` build, GStreamer found `qcom-venus-encoder` on `/dev/video7` but buffer allocation failed (`VIDIOC_REQBUFS`, `EINVAL`). OpenH264 passed synthetic tests at all three output sizes. Hardware encoding remains opt-in. Screen recording uses a separate software path, up to 640 pixels on the long edge, at 10 fps for KMS or 8 fps for snapshot fallback. Stop one recording before starting the other. Live colour, autofocus and sustained frame rates still need scene testing.

## Step-by-Step Installation

> **Warning**: Unlocking the bootloader and flashing `cache` / `userdata` wipes all data. Back up `efs`, `modemst1`, and `modemst2` (IMEI/NV data) before starting.

1. **Unlock Bootloader**: Enable **OEM Unlocking** in Android Developer Options, boot into Download Mode (**Vol+ + Vol−** while plugging USB), and long-press **Vol+** to unlock.
2. **Flash `vbmeta` + Binary 6 Patched `lk2nd`**: In Download Mode, flash `lk2nd-gtolte-vbmeta-odin.tar` (or disabled `vbmeta` + `lk2nd-gtolte-odin.tar`) via Odin3.
3. **Enter `lk2nd` Fastboot** (**Power + Vol−**) and check your panel variant:
   ```sh
   fastboot getvar lk2nd:panel
   ```
   Look for `ili9881c-ld` or `jd9367-txd`.
4. **(Optional) Temp Boot in RAM over USB** (non-destructive):
   ```sh
   fastboot boot cheip-gtolte-temp-debug-<ili9881c|jd9367>.img
   ```
   Verify display, USB network (`172.16.42.1`), and `telnet 172.16.42.1`.
5. **Permanent Install to eMMC**:
   ```sh
   xz -dk cheip-gtolte-cache.simg.xz cheip-gtolte-userdata.simg.xz
   fastboot flash cache cheip-gtolte-cache.simg
   fastboot flash userdata cheip-gtolte-userdata.simg
   fastboot reboot
   ```
6. **First Boot & SSH**:
   - Default PIN & SSH password: **`147147`** (`ssh cheip@172.16.42.1`).
   - **Windows USB NCM tip**: In Device Manager, assign **Microsoft -> UsbNcm Host Device** to the unknown USB Ethernet adapter.
7. **Wi-Fi OTA Updates**:
   - Open **Settings -> System -> Updates** to pull the latest 60 FPS Skia shell and system scripts straight from `gtolte-dev` with SHA-256 verification.
   - To install an updated `gtolte-kernel-7.2.8.tar.gz` over SSH:
     ```sh
     scp gtolte-kernel-7.2.8.tar.gz cheip@172.16.42.1:/tmp/
     ssh cheip@172.16.42.1 "doas tar -xzf /tmp/gtolte-kernel-7.2.8.tar.gz -C / && doas sync && doas reboot"
     ```
