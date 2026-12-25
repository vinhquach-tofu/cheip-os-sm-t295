<p align="center">
  <img src="docs/banner.jpg" alt="Cheip OS for Samsung Galaxy Tab A 8.0 (2019) LTE (SM-T295 / samsung-gtolte)" width="100%">
</p>

<h1 align="center">Cheip OS for Samsung Galaxy Tab A 8.0 (2019) LTE (SM-T295)</h1>

<p align="center">
  <b>Mainline Linux 7.2.8 · Adreno 504 Skia 60 FPS · AOD Studio · Overclock · Full Vietnamese &amp; Multi-Lang Keyboard · PC 60 FPS Monitor</b><br>
  Dedicated <code>samsung-gtolte</code> (SM-T295 / Qualcomm SDM429) edition built on <a href="https://github.com/cheipstudio-cmyk/cheip-os">cheipstudio-cmyk/cheip-os</a>.
</p>

<p align="center">
  <a href="https://github.com/vinhquach-tofu/cheip-os-sm-t295/releases/tag/gtolte-dev"><img src="https://img.shields.io/badge/Download-All--in--One%20ROM%20ZIP-1f6feb?style=for-the-badge&logo=github" alt="Download SM-T295 All-in-One ZIP"></a>
  <a href="#installation-guide-sm-t295"><img src="https://img.shields.io/badge/Install-TWRP%20%26%201--Click%20PC-2ea043?style=for-the-badge" alt="Installation Guide"></a>
  <a href="devices/samsung-gtolte/README.md"><img src="https://img.shields.io/badge/Hardware-ILI9881C%20%7C%20JD9367-8957e5?style=for-the-badge" alt="Hardware Variants"></a>
</p>

---

## Overview / Giới thiệu

Turn your **Samsung Galaxy Tab A 8.0 (2019) LTE (`SM-T295`, Snapdragon 429, Adreno 504, 2 GB RAM)** into a genuinely fast, zero-bloat **60 FPS mainline Linux tablet & PC companion** — complete with **1-file All-in-One ZIP releases** (TWRP & 1-Click PC), **1-tap Wi-Fi OTA updates**, full **Vietnamese (`Tiếng Việt`) + 10 world languages**, **AOD Studio**, **Hardware CPU/GPU Overclock Lock**, and **60 FPS USB/LAN PC Secondary Display**.

Built on top of [Cheip OS](https://github.com/cheipstudio-cmyk/cheip-os) & postmarketOS, with custom SM-T295 Linux 7.2.8 kernel patches, SoftISP camera color calibration, cellular modem/voice support, and deep Adreno 504 60 FPS optimization.

---

## Hardware Status — SM-T295 (`samsung-gtolte`)

| Component | Status | Notes |
|---|---|---|
| **Kernel** | Working | Mainline **Linux 7.2.8** (`arm64`, Cortex-A53 tuned, `zram`, CPU/GPU overclock & thermal profiles) |
| **Display & GPU** | Working | Both **ILI9881C-LD** (default) and **JD9367-TXD** (`800×1280` @ **60 FPS** via Adreno 504 + Skia GLES) |
| **Touchscreen** | Working | Multi-touch, zero-black-flash double-tap wake/sleep, 3-finger screenshot, Touch Lock |
| **SIM / Cellular LTE** | Working | SIM detection, signal bars on status bar, voice calls (`VoiceMMode1`), SMS, USSD (`*101#`) |
| **Wi-Fi (2.4 / 5 GHz)** | Working | `wcn36xx` with auto firmware extraction + automatic NTP clock sync on connect |
| **Bluetooth** | Working | `BT_BREDR`, `RFCOMM`, `HIDP` enabled for audio & input devices |
| **Audio (Speakers & Jack)** | Working | ALSA UCM2 routing, cellular voice DAI (`VoiceMMode1`), Bluetooth auto-switch |
| **Cameras (Rear 8 MP + Front 2 MP)** | Working | Rear `HI-846` + `DW9714` autofocus (`GC8034` DTB included) & Front `GC2375H` (SoftISP color YAML + Venus H.264 video) |
| **Sensors** | Working | Accelerometer auto-rotate + smart corner rotate button, `qcom-smgr-prox` Pocket Mode |
| **Battery & Charging** | Working | Hardware `pmi632` fuel gauge + honest health readout + **80% / 85% Battery Charge Limit** |
| **USB Gadget (ConfigFS)** | Working | USB NCM SSH (`172.16.42.1`), single-drive MTP File Transfer, **USB HID Keyboard/Mouse/Macro Deck**, USB Tethering, UVC ready |
| **Video Codec** | Working | Qualcomm **Venus** hardware H.264 (`/dev/video7`) for 60 FPS PC Display & smooth Video/Screen Recording |
| **Web Browsers** | Working | **Firefox**, **Chromium**, and **GNOME Web (Epiphany)** supported directly from Store/Home |
| **Android Apps (Waydroid)** | Optional | On-demand container with **Auto-Hibernate** (can be removed completely for pure lightweight Linux) |

---

## What's New & Flagship Tablet Features (Zero-Bloat 60 FPS)

- **Deep 60 FPS Optimization**: Lazy-mounted Settings subpages, flat zero-FBO-blur mode on Adreno 504, zero-black-flash double-tap wake (~45 ms frame-synced backlight), async `Store::save()`, and throttled background polling.
- **Always-On Display Studio (Top-Level Settings Page)**:
  - Mathematically centered in both **Portrait & Landscape** with live preview.
  - **4 Clock Styles**: Classic Digital, **Stacked Bold (Pixel / One UI)**, **Minimal Analog**, and **Desk Stand Neon** with live battery bar.
  - **5 Accent Colors**, **3 Display Modes** (`Tap to show 10s` / `Always while charging` / `Always on`), **Interactive Now-Playing Media Controls directly on AOD**, weather & 3G/4G badge, Smart Pocket Mode, plus StandBy Desk Clock & Photo Frame.
- **Visual Photo Gallery Wallpaper Picker**: Pick custom **Home** and **Lock screen** wallpapers from a clean **Photo Thumbnail Grid** (`Pictures`, `Downloads`, `DCIM`) — no raw filename lists!
- **Full Vietnamese (`Tiếng Việt`, 900+ strings) + 10 World Languages**: Instant in-place language switching (`Settings → System → Languages`) with zero CJK tofu-box glitches.
- **Gboard-Style Multi-Language Keyboard (9 Language Packs)**: English, **Tiếng Việt (Telex)**, **Tiếng Việt (VNI)**, Français (AZERTY), Deutsch (QWERTZ), Español, Русский, Japanese (Romaji → Hiragana), Korean (2-Beolsik Hangul) — with Globe button, Spacebar swipe switching, and smart auto-sync with system language.
- **Samsung One UI-Style Edge Quick Panel & Live Performance HUD**:
  - Subtle side grab handle opening 6 quick apps (`Firefox`, `Chrome`, `Files`, `Camera`, `Terminal`, `Gadgets`) & 6 instant actions (`Screenshot`, `Record`, `Rotate`, `Torch`, `Perf HUD`, `RAM Boost`).
  - Optional click-through **Live Performance HUD (`60 FPS · °C · RAM · Battery`)** in the top corner.
- **Full Android-Style Developer Options + Hardware CPU/GPU Overclock Lock**:
  - **5 Real Hardware Overclock / Lock Modes (`cheip-helper oc`)**: `Balanced`, **`Smooth 60 FPS Lock`** (locks Adreno 504 min `216 MHz` to eliminate `19.2 MHz` wake stutter!), **`Turbo Overclock Lock`** (`CPU 2.02 GHz + GPU 320 MHz`), **`Extreme Gaming Max`** (all-core `2.02 GHz + GPU 320 MHz` + cache flush + 2 MB eMMC read-ahead), and `Cool Battery`.
  - Complete 8-section Android Developer suite: live RAM & **ZRAM Swap tuner (`512–2048 MB`)**, **Take Bug Report** (`~/Downloads`), USB & **Wireless Wi-Fi SSH IP**, Private DNS AdBlocker, **Show Layout Bounds**, Window/Transition Animation Scale (`0x–2x`), Smallest Width DPI, Simulate Color Space, Force Dark, Background Process Limit, Linux Terminal, and Reboot to Fastboot (`lk2nd`) / Recovery (`TWRP`).
- **Full Android-Style Accessibility (18 Real Controls)**: Font scale (`85%–130%`), Bold text, **Extra Dim** night veil, High-Contrast AMOLED Black, Monochrome color correction, Remove animations, 3-button nav, double-tap & 3-finger gestures, haptic toggles, volume-key track skip.
- **PC Secondary Monitor (`PC → Tab 60 FPS`) & Remote Tab (`Tab → PC` on `:8081`)**:
  - Hardware-decoded Venus H.264 60 FPS secondary display over USB/LAN + live browser screen mirror & touch/keyboard remote on `:8081` with 1-click Windows/Linux companion installer hub (`:8081/pc`).
  - Plus **USB HID Macro Deck / Touchpad**, **Wi-Fi Web File Drop (`:8080`)**, **Built-in Linux Terminal**, Wi-Fi Analyzer, LAN Scanner, and Wake-on-LAN.
- **Printing, Mobile Network, Emoji & Custom Sounds (latest update)**:
  - Driverless IPP/AirPrint printing via CUPS (kept off at boot, started on demand) with Settings > Connected devices > Printing and a Print action in Files for PDFs, images and plain text. Legacy non-IPP and USB printers need proprietary drivers that are not shipped.
  - Emoji picker only in messaging apps (Messages, Novagram) with the open-source Noto Color Emoji font, plus custom ringtone and notification sounds picked from Files or the Sound page.
  - SIM & mobile network page (network mode, carrier scan, APN editor, SIM details and PIN, data usage, USSD), lock screen notification cards and styles, interactive USSD, network speed indicator, Show taps overlay, running processes viewer, renderer toggle and cache cleanup.

---

## Downloads — 100% Self-Contained All-in-One Builds

Every release in **[`gtolte-dev`](https://github.com/vinhquach-tofu/cheip-os-sm-t295/releases/tag/gtolte-dev)** is **automatically rebuilt with the latest Kernel 7.2.8 + 60 FPS Skia Shell + System Scripts + Camera Calibration baked inside** — you can skip all older releases and download **ONE single ZIP**:

| File in `gtolte-dev` | Recommended For |
|---|---|
| **`Cheip-OS-SM-T295-Full-PC-1Click-Latest.zip`** | **Easiest PC Install (Windows & Linux)** — includes pre-extracted `.simg` images, Odin `lk2nd-gtolte-vbmeta-odin.tar`, and **`1-Click-Install-Windows.bat`** (auto-downloads `fastboot`) & `1-Click-Install-Linux.sh` |
| **`Cheip-OS-SM-T295-TWRP-Flashable-Latest.zip`** | **1-File TWRP Flash (No PC Needed)** — flash straight from MicroSD / USB-OTG / `adb sideload`; auto-flashes `cache` + `userdata` + `lk2nd` and **auto-detects `ILI9881C` vs `JD9367` panel**! |
| `cheip-gtolte-cache.simg.xz` / `cheip-gtolte-userdata.simg.xz` | Standalone refreshed sparse images for manual `fastboot flash` |
| `cheip-shell-aarch64-skia` & `gtolte-system-scripts.tar.gz` | Used automatically by **1-Tap Wi-Fi OTA** (`Settings → System → Updates`) |
| `gtolte-kernel-7.2.8.tar.gz` | Standalone Linux 7.2.8 kernel + all 4 DTBs + modules |

---

## Hardware Variants Note (SM-T295) / Lưu ý 2 lô phần cứng

Samsung shipped `SM-T295` units with **2 display panel revisions** and **2 rear camera revisions**:
- **Display LCD (`ILI9881C` vs `JD9367`)**: `ILI9881C` (`ili9881c-ld`) is the most common and is enabled by default. Units with `JD9367` (`jd9367-txd`) get a black screen if booted with the `ILI9881C` DTB:
  - **TWRP ZIP**: Automatically detects your panel from `/proc/cmdline` and selects the right DTB!
  - **PC 1-Click**: Displays `fastboot getvar lk2nd:panel` — if it prints `jd9367`, simply pick **`Cheip OS (JD9367 Panel)`** in the `lk2nd` boot menu (or run `doas cp /boot/dtbs/qcom/sdm429-samsung-gtolte-jd9367.dtb /boot/sdm429-samsung-gtolte.dtb`).
- **Rear Camera (`HI-846` vs `GC8034`)**: `HI-846` is enabled by default. If your unit has `GC8034`, switch with:
  `doas cp /boot/dtbs/qcom/sdm429-samsung-gtolte-ili9881c-gc8034.dtb /boot/sdm429-samsung-gtolte.dtb && doas reboot`

---

## Installation Guide (SM-T295)

> **Warning**: Unlocking the bootloader and flashing `cache` + `userdata` wipes internal storage. Back up your data and `efs` / `modemst1` / `modemst2` (IMEI) before starting!

### Option A: 1-Click PC Install (Easiest for Everyone)
1. Download **[`Cheip-OS-SM-T295-Full-PC-1Click-Latest.zip`](https://github.com/vinhquach-tofu/cheip-os-sm-t295/releases/tag/gtolte-dev)** and unzip it.
2. *(First time from Android only)* Unlock Bootloader (OEM Unlock → Download Mode `Vol+ + Vol−` → hold `Vol+`), then flash `odin\lk2nd-gtolte-vbmeta-odin.tar` in Odin3 (**AP** slot).
3. Boot into **`lk2nd` Fastboot** (hold **Power + Vol−**) and connect USB.
4. Double-click **`1-Click-Install-Windows.bat`** (or run `./1-Click-Install-Linux.sh` on Linux/macOS), press `Y`, and wait ~1–2 minutes!

### Option B: 1-File TWRP Flashable ZIP (No PC Required)
1. Download **`Cheip-OS-SM-T295-TWRP-Flashable-Latest.zip`** onto a **MicroSD card or USB-OTG** *(do NOT put it on internal `/sdcard`, because flashing `userdata` wipes internal storage!)* — or use `adb sideload`.
2. In TWRP: **Install → select ZIP → Swipe to Flash → Reboot System**.
   *(Hold **Power + Vol+** anytime to return to TWRP; TWRP stays intact on `recovery`!)*

### First Boot & 1-Tap Wi-Fi Updates
- **Default Lock PIN & SSH password**: **`147147`** (`ssh cheip@172.16.42.1`).
- **Windows USB NCM Driver**: In Device Manager, assign **Network adapters → Microsoft → UsbNcm Host Device** to the unknown USB Ethernet adapter.
- **Switch to Vietnamese**: `Settings → System → Languages → Tiếng Việt` (auto-enables Vietnamese Telex keyboard!).
- **Future Updates (1-Tap OTA)**: Connect to Wi-Fi → **Settings → System → System update → Check → Install** — verifies SHA-256 against `vinhquach-tofu/cheip-os-sm-t295` (`gtolte-dev`) and restarts automatically!

---

## Automated GitHub Actions CI

- `build-shell-gtolte.yml`: Cross-compiles `cheip-shell` (`aarch64-unknown-linux-musl`, Skia OpenGL, Cortex-A53 tuned) + packs `gtolte-system-scripts.tar.gz` (including camera SoftISP YAML calibration) → publishes to `gtolte-dev`.
- `build-kernel-gtolte.yml`: Compiles mainline Linux 7.2.8 kernel, all 4 SM-T295 DTBs, and kernel modules → publishes `gtolte-kernel-7.2.8.tar.gz` to `gtolte-dev`.
- `package-full-rom-gtolte.yml`: Runs automatically after every Shell or Kernel build — injects the latest binaries into `cache`/`userdata`/`boot` and publishes fresh self-contained **`Cheip-OS-SM-T295-TWRP-Flashable-Latest.zip`** & **`Cheip-OS-SM-T295-Full-PC-1Click-Latest.zip`** to `gtolte-dev`.

---

## Credits

- Upstream Cheip OS: [cheipstudio-cmyk/cheip-os](https://github.com/cheipstudio-cmyk/cheip-os)
- Mainline SDM429 / Linux 7.2.8 kernel: `yarons/linux_msm89x7`
- Panel, audio UCM2 & firmware references: `Kerem4838/debian-on-gtowifi`
- Secondary bootloader: `msm8916-mainline/lk2nd`
