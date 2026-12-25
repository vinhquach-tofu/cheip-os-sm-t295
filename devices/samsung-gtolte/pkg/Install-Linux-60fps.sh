#!/bin/sh
# Cheip OS (SM-T295) - Linux desktop to tablet USB display sender.
# Captures an existing X11 display as JPEG frames and sends them over USB NCM
# (172.16.42.1:5600) to the receiver in Gadgets > PC > Start USB on the tablet.
# Selecting an existing display mirrors it. Extending the desktop needs a
# separately configured X11 virtual display; this script does not create one.
set -eu

TABLET_IP="${1:-172.16.42.1}"
PORT="${2:-5600}"
RES="${3:-1280x800}"
FPS="${4:-60}"

echo "========================================================================"
echo "  Cheip OS (SM-T295) - Linux USB Display Sender"
echo "  Target: ${TABLET_IP}:${PORT} (${RES} @ ${FPS} fps)"
echo "========================================================================"

if ! command -v ffmpeg >/dev/null 2>&1; then
	echo "[!] ffmpeg is required. Install with your package manager:"
	echo "    sudo apt install ffmpeg   # Debian/Ubuntu"
	echo "    sudo pacman -S ffmpeg     # Arch"
	echo "    sudo apk add ffmpeg       # Alpine"
	exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
	echo "[!] python3 is required for the matching USB display sender."
	exit 1
fi

if ! ping -c 1 -W 2 "$TABLET_IP" >/dev/null 2>&1; then
	echo "[!] Cannot reach tablet at $TABLET_IP. Connect USB cable first."
	exit 1
fi

DISP="${DISPLAY:-:0.0}"
OFFSET="${CHEIP_DISPLAY_OFFSET:-0,0}"
echo "[i] On the tablet, open Gadgets -> PC -> Start USB first."
echo "[i] Mirroring the existing display DISPLAY=${DISP}+${OFFSET}."
echo "[i] To extend the desktop, configure a separate X11 virtual display and point DISPLAY/CHEIP_DISPLAY_OFFSET at it."
echo "[i] Sending JPEG frames to ${TABLET_IP}:${PORT} ... (Ctrl+C to stop)"

SENDER=$(mktemp "${TMPDIR:-/tmp}/cheip-usb-display.XXXXXX.py")
trap 'rm -f "$SENDER"' EXIT INT TERM
cat > "$SENDER" <<'PY'
import socket
import struct
import sys

HELLO = b'CHEIP-JPEG-1\n'
MAX_SIZE = 1024 * 1024


def recv_exact(sock, count):
    data = b''
    while len(data) < count:
        chunk = sock.recv(count - len(data))
        if not chunk:
            return None
        data += chunk
    return data


host, port = sys.argv[1], int(sys.argv[2])
sock = socket.create_connection((host, port), timeout=8)
try:
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    sock.settimeout(10)
    if recv_exact(sock, len(HELLO)) != HELLO:
        raise SystemExit('Incompatible receiver; use the sender from the same Cheip release')
    source = sys.stdin.buffer
    pending = b''
    frames = 0
    while True:
        chunk = source.read1(65536)
        if not chunk:
            break
        pending += chunk
        while True:
            start = pending.find(b'\xff\xd8')
            if start < 0:
                pending = pending[-1:]
                break
            end = pending.find(b'\xff\xd9', start + 2)
            if end < 0:
                if start:
                    pending = pending[start:]
                break
            frame = pending[start:end + 2]
            pending = pending[end + 2:]
            if len(frame) > MAX_SIZE:
                raise SystemExit('Frame too large for USB display')
            sock.sendall(struct.pack('!I', len(frame)))
            sock.sendall(frame)
            if recv_exact(sock, 1) != b'K':
                raise SystemExit('Tablet stopped receiving')
            frames += 1
    if frames == 0:
        raise SystemExit('No video frames produced; check DISPLAY, CHEIP_DISPLAY_OFFSET and ffmpeg x11grab')
finally:
    sock.close()
PY

# shellcheck disable=SC2086
ffmpeg -hide_banner -loglevel warning \
	-f x11grab -framerate "$FPS" -video_size "$RES" -i "${DISP}+${OFFSET}" \
	-vf "scale=1280:800:force_original_aspect_ratio=decrease:force_divisible_by=2" \
	-c:v mjpeg -q:v 5 \
	-f image2pipe - | python3 -B "$SENDER" "$TABLET_IP" "$PORT"
