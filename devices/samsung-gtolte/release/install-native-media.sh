#!/bin/sh
# Run in a native Alpine build container with the mounted ARM64 root at
# /target. Verify the requested signed package without changing device mirrors.
set -eu
test -s /target/usr/lib/apk/db/installed
test -s /target/etc/apk/world
apk add --no-cache glib glib-dev curl
cd /tmp
pkg=pipeline-4.1.0-r0.apk
curl -fsSL --retry 4 "https://dl-cdn.alpinelinux.org/alpine/v3.25/community/aarch64/$pkg" -o "$pkg"
echo "bc05429419850b3f8e5dcf8fd1599921638b2a606877ae8bf583e9f011ef60fc  $pkg" | sha256sum -c -
# The x86_64 build container only trusts x86_64 keys by default, while the
# aarch64 package is signed with Alpine's aarch64 key. Verify it against
# the target keyring, with the container's aarch64 key directory as a
# fallback.
mkdir -p /tmp/apk-keys
cp -L /target/etc/apk/keys/*.pub /tmp/apk-keys/ 2>/dev/null || true
cp -L /target/usr/share/apk/keys/aarch64/*.pub /tmp/apk-keys/ 2>/dev/null || true
cp -L /usr/share/apk/keys/aarch64/*.pub /tmp/apk-keys/ 2>/dev/null || true
test -s /tmp/apk-keys/alpine-devel@lists.alpinelinux.org-616ae350.rsa.pub
apk --keys-dir /tmp/apk-keys verify "$pkg"

# Only add packages. Do not execute ARM scripts on the x86 host or upgrade
# the base distribution while assembling a release. Rebuild GSettings below.
add_media() {
    apk --root /target --arch aarch64 --no-scripts --no-cache --no-progress \
        --repositories-file /dev/null \
        -X https://dl-cdn.alpinelinux.org/alpine/edge/main \
        -X https://dl-cdn.alpinelinux.org/alpine/edge/community \
        add "$@" "./$pkg" yt-dlp mpv clapper clapper-enhancers libpeas2-python3 gst-libav py3-pillow
}
add_media --simulate > plan.txt
cat plan.txt
if grep -Eq '(Upgrading|Downgrading|Purging) ' plan.txt; then
    echo 'Unexpected base system changes in media package transaction' >&2
    exit 1
fi
add_media
glib-compile-schemas /target/usr/share/glib-2.0/schemas
cd /target
id=de.schmidhuberj.tubefeeder
grep -qx "Icon=$id" "usr/share/applications/$id.desktop"
grep -qx 'Exec=/usr/bin/tubefeeder' "usr/share/applications/$id.desktop"
test -s "usr/share/icons/hicolor/scalable/apps/$id.svg"
echo '9676f7ff66772461aacb43f526469553e040adc8b1095f1da59fe168cb9b7bb3  usr/bin/tubefeeder' | sha256sum -c -
for bin in tubefeeder yt-dlp mpv; do test -x "usr/bin/$bin"; done
apk --root /target --arch aarch64 --no-network info -e pipeline yt-dlp mpv gst-libav libpeas2-python3 clapper clapper-enhancers py3-pillow
