#!/usr/bin/env bash
# Writes THIRD-PARTY-NOTICES.md: what the kikoeru executables for Linux and for Windows contain
# besides their own code, with versions and licenses. Rust crates come from `cargo tree` for each
# of the two (normal dependencies, without proc-macros and build scripts, which do not end up in
# the executable); whisper.cpp, ONNX Runtime and the fonts are read from the whisper-rs-sys,
# ort-sys and epaint_default_fonts sources that cargo downloaded. Run it on Linux; what it writes
# covers both.
#
#   scripts/third-party-notices.sh [--check]
#
# --check compares instead of writing and fails when the file is out of date.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

check=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --check) check=1 ;;
        -h | --help)
            sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "third-party-notices.sh: unknown option: $1" >&2
            exit 2
            ;;
    esac
    shift
done

out="$root/THIRD-PARTY-NOTICES.md"
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT

fail() {
    echo "third-party-notices.sh: $1" >&2
    exit 1
}

metadata="$(cargo metadata --format-version 1 --locked)"

# Source directory of a downloaded crate.
crate_dir() {
    local manifest
    manifest="$(printf '%s' "$metadata" \
        | grep -o "\"manifest_path\":\"[^\"]*/$1-[0-9][^\"/]*/Cargo.toml\"" | head -n 1 \
        | sed 's/^"manifest_path":"//; s/"$//')"
    [ -n "$manifest" ] || fail "crate $1 not found in cargo metadata"
    dirname "$manifest"
}

# tree_of TARGET: package name and version, license, repository and features of every crate in
# the build for TARGET.
tree_of() {
    cargo tree --color never --locked -p kikoeru -e normal,no-proc-macro --prefix none \
        --target "$1" --format '{p}|{l}|{r}|{f}' | sed 's/ (\*)$//; s/ (proc-macro)//'
}
linux_target=x86_64-unknown-linux-gnu
windows_target=x86_64-pc-windows-msvc
linux_tree="$(tree_of "$linux_target")"
windows_tree="$(tree_of "$windows_target")"
# features_of CRATE: the features of CRATE, which must be the same in both builds.
features_of() {
    local on_linux on_windows
    on_linux="$(printf '%s\n' "$linux_tree" | sed -n "s/^$1 v[^|]*|[^|]*|[^|]*|//p" | head -n 1)"
    on_windows="$(printf '%s\n' "$windows_tree" | sed -n "s/^$1 v[^|]*|[^|]*|[^|]*|//p" | head -n 1)"
    [ "$on_linux" = "$on_windows" ] \
        || fail "$1 has features '$on_linux' on Linux and '$on_windows' on Windows; update the text"
    printf '%s\n' "$on_linux"
}

# --- whisper.cpp, compiled from the copy inside whisper-rs-sys -------------------------------
whisper_sys="$(crate_dir whisper-rs-sys)"
whisper_sys_version="$(basename "$whisper_sys" | sed 's/^whisper-rs-sys-//')"
whisper_version="$(sed -n 's/^project("whisper.cpp" VERSION \([0-9.]*\)).*/\1/p' \
    "$whisper_sys/whisper.cpp/CMakeLists.txt")"
whisper_copyright="$(grep -m 1 '^Copyright' "$whisper_sys/whisper.cpp/LICENSE" || true)"
whisper_features="$(features_of whisper-rs-sys)"
[ -n "$whisper_version" ] || fail "could not read the whisper.cpp version"
[ -n "$whisper_copyright" ] || fail "no copyright line in whisper.cpp's LICENSE"
# The text below describes the Vulkan build, the one that is released. Stop if that changes.
[ "$whisper_features" = vulkan ] \
    || fail "whisper-rs-sys features are '${whisper_features:-none}', not 'vulkan'; update the whisper.cpp text"

# --- ONNX Runtime, a prebuilt static library that ort-sys downloads --------------------------
ort_sys="$(crate_dir ort-sys)"
ort_sys_version="$(basename "$ort_sys" | sed 's/^ort-sys-//')"
ort_version="$(grep -o 'ms@[0-9][0-9.]*' "$ort_sys/build/download/dist.tsv" | sort -u | sed 's/^ms@//')"
[ -n "$ort_version" ] && [ "$(printf '%s\n' "$ort_version" | wc -l)" -eq 1 ] \
    || fail "could not read one ONNX Runtime version from ort-sys (got '$ort_version')"
[[ ",$(features_of ort-sys)," == *,download-binaries,* ]] \
    || fail "ort-sys no longer downloads ONNX Runtime; update the ONNX Runtime text"

# --- egui's built-in fonts -------------------------------------------------------------------
default_fonts="$(crate_dir epaint_default_fonts)"
default_fonts_version="$(basename "$default_fonts" | sed 's/^epaint_default_fonts-//')"
fonts="$(cd "$default_fonts/fonts" && ls -- *.ttf | LC_ALL=C sort | paste -sd' ')"
expected_fonts="Hack-Regular.ttf NotoEmoji-Regular.ttf Ubuntu-Light.ttf egui-icons.ttf emoji-icon-font.ttf"
[ "$fonts" = "$expected_fonts" ] \
    || fail "epaint_default_fonts has other fonts than the table lists ($fonts); update the table"

# crates_of TREE: name and version, license and repository of the crates in TREE, without ours.
crates_of() {
    printf '%s\n' "$1" | cut -d'|' -f1-3 | grep -v '^kikoeru\(-core\|-engines\)\? v' | LC_ALL=C sort -u
}
# The crates of both builds, each with where it is used as a fourth field.
crates="$({
    crates_of "$linux_tree" | sed 's/$/|Linux/'
    crates_of "$windows_tree" | sed 's/$/|Windows/'
} | LC_ALL=C sort | awk -F'|' -v OFS='|' '
    { crate = $1 "|" $2 "|" $3 }
    crate == last { where = where ", " $4; next }
    last != "" { print last, where }
    { last = crate; where = $4 }
    END { if (last != "") print last, where }
')"
crate_count="$(printf '%s\n' "$crates" | grep -c .)"

{
    cat <<NOTICES
# Third-party notices

The kikoeru executables (x86_64 Linux and Windows, default features) contain the following
software besides Kikoeru itself. Kikoeru is licensed under the GNU Affero General Public License
v3.0 or later (\`LICENSE\`); the source code of everything listed here, except DirectML, is
available at the given locations or from crates.io.

This file is generated by \`scripts/third-party-notices.sh\`. Do not edit it by hand.

## Libraries compiled in

| Component | Version | License | Source |
|---|---|---|---|
| whisper.cpp with its ggml library | $whisper_version | MIT, $whisper_copyright | https://github.com/ggml-org/whisper.cpp |
| ONNX Runtime | $ort_version | MIT, Copyright (c) Microsoft Corporation | https://github.com/microsoft/onnxruntime |

whisper.cpp is compiled from source by the \`whisper-rs-sys\` crate $whisper_sys_version (features: $whisper_features).
Its Vulkan backend is compiled with the Vulkan-Hpp and Vulkan headers (Apache-2.0 OR MIT,
https://github.com/KhronosGroup/Vulkan-Hpp).

ONNX Runtime is a prebuilt static library that the \`ort-sys\` crate $ort_sys_version downloads when
Kikoeru is built. It contains further third-party software, listed in its own notices:
https://github.com/microsoft/onnxruntime/blob/v$ort_version/ThirdPartyNotices.txt

## Beside the Windows executable

The ONNX Runtime for Windows is built with DirectML and comes with \`DirectML.dll\`, which is in
the Windows bundle because the executable does not start without it. Kikoeru itself does not use
DirectML. It is Microsoft's, not open source, and may be passed on with applications for Windows
under the Microsoft Software License Terms of the \`Microsoft.AI.DirectML\` package:
https://www.nuget.org/packages/Microsoft.AI.DirectML

## Fonts

| Fonts | Where from | License |
|---|---|---|
| Ubuntu Light | \`epaint_default_fonts\` $default_fonts_version (egui's built-in fonts) | Ubuntu Font Licence 1.0 |
| Hack Regular | \`epaint_default_fonts\` $default_fonts_version | MIT (Hack), Bitstream Vera License (Bitstream Vera Sans Mono) |
| Noto Emoji Regular | \`epaint_default_fonts\` $default_fonts_version | OFL-1.1 |
| emoji-icon-font, egui-icons (a subset of it) | \`epaint_default_fonts\` $default_fonts_version | MIT (Copyright 2014 John Slegers) |

Other fonts (Korean and Japanese text) are not bundled; they are the system's own, found at run
time: through fontconfig on Linux, in the fonts folder of Windows (Malgun Gothic, Yu Gothic).

## Used, but not part of the executable

- On Linux, the PipeWire client library (\`libpipewire-0.3\`, MIT), the Vulkan loader
  (\`libvulkan\`) and the C and C++ runtime are the system's own, loaded when Kikoeru starts.
- On Windows, sound is captured through WASAPI, a part of Windows. The Vulkan loader
  (\`vulkan-1.dll\`, which graphics drivers install) and the Microsoft Visual C++ runtime are
  loaded when Kikoeru starts and are not in the bundle.
- \`llama-server\` of llama.cpp (MIT, https://github.com/ggml-org/llama.cpp) is a separate program
  that Kikoeru starts to translate. It is installed separately.
- Models are downloaded on first use and come under their own terms:

| Model | Used for | License |
|---|---|---|
| Whisper (OpenAI), in whisper.cpp's format | speech recognition | MIT |
| Kotoba-Whisper v2.0 (Kotoba Technologies) | Japanese speech recognition, optional | Apache-2.0 |
| Silero VAD | finding the speech in the audio | MIT |
| Gemma 3 (Google) | translation | Gemma Terms of Use (https://ai.google.dev/gemma/terms) |

## Rust crates

$crate_count crates, from \`cargo tree -p kikoeru -e normal,no-proc-macro\` for \`$linux_target\`
and for \`$windows_target\`; the last column says which of the two executables a crate is in.
License texts and copyright notices are in each crate's source package.

| Crate | Version | License | Repository | In |
|---|---|---|---|---|
NOTICES
    printf '%s\n' "$crates" | while IFS='|' read -r pkg license repo where; do
        # Crate names have no spaces: the first " v" separates the version.
        name="${pkg%% v*}"
        version="${pkg#* v}"
        printf '| %s | %s | %s | %s | %s |\n' "$name" "$version" "${license:-see the crate}" "${repo:-—}" "$where"
    done
} >"$tmp"

if [ "$check" -eq 1 ]; then
    if ! diff -u "$out" "$tmp"; then
        echo "third-party-notices.sh: THIRD-PARTY-NOTICES.md is out of date; run scripts/third-party-notices.sh" >&2
        exit 1
    fi
    echo "third-party-notices.sh: THIRD-PARTY-NOTICES.md is up to date ($crate_count crates)"
else
    cp "$tmp" "$out"
    echo "third-party-notices.sh: wrote THIRD-PARTY-NOTICES.md ($crate_count crates)"
fi
