# SPDX-License-Identifier: GPL-3.0-or-later
#
# Sourced by run.sh and regen.sh on the host. tool_image NAME IMAGE prints
# the tag of the tool image for one versions.env line, and builds it first
# when missing. The tag carries the base digest and a hash of the
# Containerfile, so editing the Containerfile rebuilds the images. Needs
# HERE (tests/consumer) and harness_error. POSIX sh.

tool_image() {
    _ti_digest="${2##*@sha256:}"
    _ti_cf="$(sha256sum "$HERE/tools/Containerfile" | cut -c1-8)"
    _ti_tag="bear-consumer-$1:$(printf '%s' "$_ti_digest" | cut -c1-12)-$_ti_cf"
    if ! podman image exists "$_ti_tag"; then
        printf '[consumer] building tool image %s\n' "$_ti_tag" >&2
        podman build --build-arg "BASE_IMAGE=$2" \
            -f "$HERE/tools/Containerfile" -t "$_ti_tag" "$HERE/tools" </dev/null >&2 \
            || harness_error "tool image build failed: $1"
    fi
    printf '%s\n' "$_ti_tag"
}
