#!/usr/bin/env bash
# Builds the release executable and the downloadable bundle in dist/:
#
#   kikoeru-<version>-x86_64-linux.tar.gz   on Linux
#   kikoeru-<version>-x86_64-windows.zip    on Windows (run it in Git Bash)
#   SHA256SUMS
#
# The bundle holds kikoeru-<version>/ with the executable, LICENSE, README.md, README.ko.md,
# CHANGELOG.md and THIRD-PARTY-NOTICES.md, and on Windows the DLL that the build puts beside the
# executable (DirectML.dll). Links in the Markdown files to what is not bundled are pointed at
# GitHub.
#
#   scripts/package.sh
#
# The version comes from Cargo.toml. File times are set to SOURCE_DATE_EPOCH (default: the time of
# the last commit) and, on Linux, archive members are sorted, so the same executable gives the
# same bundle. Used as is by the release workflow.
#
# The executable is built in target/package, apart from everyday builds, because it is compiled
# for any processor with AVX2 rather than for the one in this machine (see below). On Linux it
# still needs this machine's glibc or newer, so bundles for others are made by the release
# workflow, on Ubuntu 24.04. On Windows, set CARGO_TARGET_DIR to a short folder (C:\kt) if the
# build of whisper.cpp stops at a path that is too long.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

while [ "$#" -gt 0 ]; do
    case "$1" in
        -h | --help)
            sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "package.sh: unknown option: $1" >&2
            exit 2
            ;;
    esac
    shift
done

case "$(uname -s)" in
    Linux)
        os=linux
        exe=kikoeru
        tools=(strip sha256sum tar gzip readelf perl)
        ;;
    MINGW* | MSYS*)
        os=windows
        exe=kikoeru.exe
        tools=(sha256sum perl cygpath)
        ;;
    *)
        echo "package.sh: only Linux and Windows are packaged (this is $(uname -s))" >&2
        exit 1
        ;;
esac
if [ "$(uname -m)" != x86_64 ]; then
    echo "package.sh: only x86_64 is packaged (this is $(uname -m))" >&2
    exit 1
fi
for tool in "${tools[@]}"; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "package.sh: $tool is missing (see packaging/build-deps.txt)" >&2
        exit 1
    fi
done
if [ "$os" = windows ]; then
    # Windows' own tar (bsdtar) writes zip files; the one of Git Bash does not.
    zipper="$(cygpath -u "${SYSTEMROOT:-C:\\Windows}")/System32/tar.exe"
    if [ ! -x "$zipper" ]; then
        echo "package.sh: $zipper is missing (it comes with Windows 10 and later)" >&2
        exit 1
    fi
fi

version="$(packaging/version.sh)"
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
    SOURCE_DATE_EPOCH="$(git -C "$root" log -1 --format=%ct 2>/dev/null || echo 0)"
fi
export SOURCE_DATE_EPOCH
echo "package.sh: kikoeru $version for $os, SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH"

# --- The processor the executable is for -----------------------------------------------------
# Left alone, whisper.cpp is compiled for the processor of the machine that builds it
# (-march=native; with Visual C++, whatever a test program finds, AVX-512 included), and its code
# may then not run on another. whisper-rs-sys hands GGML_* variables to whisper.cpp's CMake:
# switch that off and name the instruction sets instead. AVX2 and its companions are in
# processors from 2013 on (Intel Haswell, AMD Excavator and Zen). Cargo does not rebuild when
# these variables change, hence the build folder of its own.
export GGML_NATIVE=OFF
cpu_features=(GGML_SSE42 GGML_AVX GGML_AVX2 GGML_BMI2 GGML_FMA GGML_F16C)
for feature in "${cpu_features[@]}"; do
    export "$feature=ON"
done
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/package}"
if [ "$os" = windows ]; then
    # D:/x/y: a form that both this shell and cargo understand.
    CARGO_TARGET_DIR="$(cygpath -m "$CARGO_TARGET_DIR")"
fi
export CARGO_TARGET_DIR

cargo build --release --locked -p kikoeru
built="$CARGO_TARGET_DIR/release/$exe"
if [ ! -x "$built" ]; then
    echo "package.sh: $built is missing" >&2
    exit 1
fi

# What whisper.cpp was configured with, from the newest CMake cache of this build folder.
cmake_cache="$(ls -t "$CARGO_TARGET_DIR"/release/build/whisper-rs-sys-*/out/build/CMakeCache.txt 2>/dev/null | head -n 1)"
if [ -z "$cmake_cache" ]; then
    echo "package.sh: whisper.cpp's CMakeCache.txt was not found under $CARGO_TARGET_DIR" >&2
    exit 1
fi
for setting in GGML_NATIVE=OFF "${cpu_features[@]/%/=ON}"; do
    # On Windows the lines end in a carriage return as well.
    if ! grep -q "^${setting%%=*}:[A-Z]*=${setting#*=}"$'\r\\?$' "$cmake_cache"; then
        echo "package.sh: whisper.cpp was not built with $setting ($cmake_cache)" >&2
        exit 1
    fi
done
echo "package.sh: whisper.cpp built for: ${cpu_features[*]}"

dist="$root/dist"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
rm -rf "$dist"
mkdir -p "$dist"

name="kikoeru-$version"
stage="$work/stage/$name"
install -d "$stage"

# --- What the executable needs at run time -----------------------------------------------------
# README.md tells users what to have. Stop if the executable starts to need something else, so
# that the list there is changed with it.
case "$os" in
    linux)
        strip --strip-all -o "$stage/$exe" "$built"
        chmod 755 "$stage/$exe"

        mapfile -t needed < <(readelf -d "$stage/$exe" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
        echo "package.sh: linked libraries: ${needed[*]}"
        for lib in "${needed[@]}"; do
            case "$lib" in
                libc.so.6 | libm.so.6 | libgcc_s.so.1 | libstdc++.so.6 | ld-linux-x86-64.so.2) ;;
                libpipewire-0.3.so.0 | libvulkan.so.1) ;;
                *)
                    echo "package.sh: the executable now links $lib; add it to README.md and to this list" >&2
                    exit 1
                    ;;
            esac
        done
        glibc="$(readelf --dyn-syms -W "$stage/$exe" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' \
            | sort -t. -k1,1n -k2,2n -k3,3n -u | tail -n 1)"
        echo "package.sh: needs glibc >= $glibc"
        ;;
    windows)
        install -m 755 "$built" "$stage/$exe"

        # ort-sys puts the DLLs that its ONNX Runtime is linked against beside the executable.
        # They belong in the bundle: the executable does not start without them.
        mapfile -t dlls < <(cd "$CARGO_TARGET_DIR/release" && { ls -- *.dll 2>/dev/null || true; } | LC_ALL=C sort)
        echo "package.sh: DLLs beside the executable: ${dlls[*]:-none}"
        if [ "${dlls[*]:-}" != DirectML.dll ]; then
            echo "package.sh: expected DirectML.dll and nothing else there; change README.md," \
                "scripts/third-party-notices.sh and this check with it" >&2
            exit 1
        fi
        for dll in "${dlls[@]}"; do
            install -m 644 "$CARGO_TARGET_DIR/release/$dll" "$stage/$dll"
        done

        # For the record, when Visual Studio's dumpbin can be found: what Windows loads with the
        # executable. Apart from the bundled DLL, README.md expects a Vulkan loader (vulkan-1.dll,
        # from the GPU driver) and the Visual C++ runtime (vcruntime140*.dll, msvcp140*.dll); the
        # rest should be part of Windows.
        vswhere="/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe"
        dumpbin=""
        if [ -x "$vswhere" ]; then
            dumpbin="$("$vswhere" -latest -products '*' \
                -find 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe' 2>/dev/null | tr -d '\r' | tail -n 1 || true)"
        fi
        if [ -n "$dumpbin" ]; then
            imports="$("$(cygpath -u "$dumpbin")" -nologo -dependents "$(cygpath -w "$stage/$exe")" 2>/dev/null \
                | tr -d '\r' | sed -n 's/^ *\([^ ]*\.[Dd][Ll][Ll]\)$/\1/p' | paste -sd' ' || true)"
            echo "package.sh: loaded with the executable: ${imports:-unknown}"
        else
            echo "package.sh: dumpbin was not found; what the executable loads is not listed"
        fi
        ;;
esac

# Run from the bundle's folder, where on Windows only the bundled DLLs are beside it.
reported="$(cd "$stage" && "./$exe" --version | tr -d '\r')"
if [ "$reported" != "kikoeru $version" ]; then
    echo "package.sh: the executable reports '$reported', not 'kikoeru $version'" >&2
    exit 1
fi

# --- The bundle ----------------------------------------------------------------------------------
install -m 644 LICENSE README.md README.ko.md CHANGELOG.md THIRD-PARTY-NOTICES.md "$stage/"

# Links in the bundled Markdown files that lead outside the bundle go to the repository at the tag
# of this version: pictures to the file itself, everything else to its page.
page_url="https://github.com/desafin/Kikoeru/blob/v$version"
file_url="https://raw.githubusercontent.com/desafin/Kikoeru/v$version"

# Prints the link targets of Markdown file $1 (`](x)`, `src="x"`, `href="x"`), one per line.
links_of() {
    { grep -oE '\]\([^)[:space:]]+|(src|href)="[^"]+' "$1" || true; } \
        | sed -E 's/^\]\(//; s/^(src|href)="//' | sort -u
}

for file in "$stage"/*.md; do
    while IFS= read -r link; do
        case "$link" in '' | '#'* | *://* | mailto:*) continue ;; esac
        target="${link%%#*}"
        if [ -e "$stage/$target" ]; then
            continue
        fi
        if [ ! -e "$root/$target" ]; then
            echo "package.sh: $(basename "$file") links to $link, which does not exist" >&2
            exit 1
        fi
        case "$target" in
            *.png | *.jpg | *.svg) new="$file_url/$link" ;;
            *) new="$page_url/$link" ;;
        esac
        LINK="$link" NEW="$new" perl -pi -e \
            's/(\]\(|src="|href=")\Q$ENV{LINK}\E(?=[)"\s])/$1$ENV{NEW}/g' "$file"
    done < <(links_of "$file")
done

find "$work/stage" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +

case "$os" in
    linux)
        archive="$name-x86_64-linux.tar.gz"
        tar -C "$work/stage" --sort=name --format=gnu --owner=0 --group=0 --numeric-owner \
            --mtime="@$SOURCE_DATE_EPOCH" -cf - "$name" | gzip -n -9 >"$dist/$archive"
        ;;
    windows)
        archive="$name-x86_64-windows.zip"
        "$zipper" -a -cf "$(cygpath -w "$dist/$archive")" -C "$(cygpath -w "$work/stage")" "$name"
        ;;
esac

# "<sum>  <file>" on either system: Git Bash marks the file as binary with an asterisk.
(cd "$dist" && sha256sum -- "$archive" | sed 's/^\([0-9a-f]*\) \*/\1  /' >SHA256SUMS)
echo "package.sh: made"
ls -l "$dist"
cat "$dist/SHA256SUMS"
