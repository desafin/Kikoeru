#!/usr/bin/env bash
# Prepares a fresh machine for scripts/check.sh and scripts/package.sh. Used as is by the GitHub
# workflows, so running it in a fresh machine or container gives what CI builds with.
#
#   packaging/setup-build-env.sh
#
# Ubuntu 24.04: installs the apt packages in packaging/build-deps.txt, through sudo unless it is
# already root, and rustup (no default toolchain) if it is missing.
#
# Windows, in Git Bash started as administrator: installs the Vulkan SDK named in
# packaging/build-deps-windows.txt into C:\VulkanSDK, unless VULKAN_SDK names one already, and
# fetches vulkan-1.dll if the machine has none. Installing the SDK accepts its license
# (https://vulkan.lunarg.com/license/). What has to be there before is listed in that file.
#
# Both: installs the Rust toolchain named in rust-toolchain.toml. On GitHub Actions the following
# steps get what was set up here (PATH, VULKAN_SDK).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"

fail() {
    echo "setup-build-env: $1" >&2
    exit 1
}

setup_ubuntu() {
    mapfile -t packages < <(sed -e 's/#.*//' -e 's/[[:space:]]//g' "$root/packaging/build-deps.txt" | grep -v '^$')
    echo "setup-build-env: apt packages: ${packages[*]}"

    sudo=()
    if [ "$(id -u)" -ne 0 ]; then
        sudo=(sudo)
    fi
    export DEBIAN_FRONTEND=noninteractive
    "${sudo[@]}" apt-get update -q
    "${sudo[@]}" apt-get install -y -q --no-install-recommends "${packages[@]}"

    if ! command -v rustup >/dev/null 2>&1; then
        if [ -x "$HOME/.cargo/bin/rustup" ]; then
            export PATH="$HOME/.cargo/bin:$PATH"
        else
            echo "setup-build-env: installing rustup"
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
                | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
            export PATH="$HOME/.cargo/bin:$PATH"
        fi
    fi
    if [ -n "${GITHUB_PATH:-}" ]; then
        echo "$HOME/.cargo/bin" >>"$GITHUB_PATH"
    fi
}

# download NAME FILE: fetches FILE of the version that packaging/build-deps-windows.txt gives for
# NAME into $work and checks it. Sets $version and $downloaded.
download() {
    local name="$1" file sha actual
    read -r version sha < <(sed -n "s/^$name  *//p" "$root/packaging/build-deps-windows.txt") || true
    [ -n "${sha:-}" ] || fail "no $name in packaging/build-deps-windows.txt"
    file="${2//VERSION/$version}"
    downloaded="$work/$file"
    echo "setup-build-env: downloading $file"
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$downloaded" \
        "https://sdk.lunarg.com/sdk/download/$version/windows/$file"
    actual="$(sha256sum "$downloaded" | cut -d' ' -f1)"
    [ "$actual" = "$sha" ] || fail "$file has SHA-256 $actual, not $sha"
}

setup_windows() {
    local tool pinned sdk system32 runtime
    for tool in cmake rustup curl sha256sum cygpath; do
        command -v "$tool" >/dev/null 2>&1 \
            || fail "$tool is missing (see packaging/build-deps-windows.txt)"
    done
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT

    # --- The Vulkan SDK ------------------------------------------------------------------------
    if [ -n "${VULKAN_SDK:-}" ] && [ -e "$(cygpath -u "$VULKAN_SDK")/Bin/glslc.exe" ]; then
        echo "setup-build-env: Vulkan SDK: $VULKAN_SDK"
        pinned="$(sed -n 's/^vulkan-sdk  *\([^ ]*\).*/\1/p' "$root/packaging/build-deps-windows.txt")"
        case "$VULKAN_SDK" in
            *"$pinned") ;;
            *) echo "setup-build-env: note: CI builds with Vulkan SDK $pinned. If whisper.cpp's shaders" \
                "do not compile with this one, see packaging/build-deps-windows.txt." ;;
        esac
    else
        download vulkan-sdk vulkansdk-windows-X64-VERSION.exe
        VULKAN_SDK="C:\\VulkanSDK\\$version"
        echo "setup-build-env: installing the Vulkan SDK into $VULKAN_SDK"
        # Without questions: only what is always installed, none of the optional parts.
        "$downloaded" --root "$VULKAN_SDK" --accept-licenses --default-answer --confirm-command install
        [ -e "$(cygpath -u "$VULKAN_SDK")/Bin/glslc.exe" ] \
            || fail "the Vulkan SDK installer left no Bin\\glslc.exe in $VULKAN_SDK"
    fi
    export VULKAN_SDK
    sdk="$(cygpath -u "$VULKAN_SDK")"
    [ -e "$sdk/Lib/vulkan-1.lib" ] || fail "$VULKAN_SDK has no Lib\\vulkan-1.lib"
    if [ -n "${GITHUB_ENV:-}" ]; then
        echo "VULKAN_SDK=$VULKAN_SDK" >>"$GITHUB_ENV"
    fi

    # --- vulkan-1.dll ----------------------------------------------------------------------------
    system32="$(cygpath -u "${SYSTEMROOT:-C:\\Windows}")/System32"
    if [ -e "$system32/vulkan-1.dll" ]; then
        echo "setup-build-env: vulkan-1.dll: in System32"
    else
        # Beside nothing else, so that the folder can go on PATH.
        runtime="$root/target/vulkan-runtime"
        if [ -n "${RUNNER_TEMP:-}" ]; then
            runtime="$(cygpath -u "$RUNNER_TEMP")/vulkan-runtime"
        fi
        download vulkan-runtime VulkanRT-X64-VERSION-Components.zip
        mkdir -p "$runtime"
        # With Windows' own tar, which reads zip files; Git Bash has no unzip.
        "$system32/tar.exe" -xf "$(cygpath -w "$downloaded")" -C "$(cygpath -w "$runtime")" \
            --strip-components 2 "VulkanRT-X64-$version-Components/x64/vulkan-1.dll"
        [ -e "$runtime/vulkan-1.dll" ] || fail "$(basename "$downloaded") has no x64/vulkan-1.dll"
        export PATH="$runtime:$PATH"
        if [ -n "${GITHUB_PATH:-}" ]; then
            cygpath -w "$runtime" >>"$GITHUB_PATH"
        else
            echo "setup-build-env: this machine has no vulkan-1.dll (no graphics driver with Vulkan)."
            echo "setup-build-env: one is in $(cygpath -w "$runtime"); put that folder on PATH to run what you build."
        fi
    fi
}

case "$(uname -s)" in
    Linux) setup_ubuntu ;;
    MINGW* | MSYS*) setup_windows ;;
    *) fail "only Ubuntu and Windows are set up by this script (this is $(uname -s))" ;;
esac

toolchain_file="$root/rust-toolchain.toml"
channel="$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' "$toolchain_file")"
components="$(sed -n 's/^components *= *\[\(.*\)\].*/\1/p' "$toolchain_file" | tr -d '" ')"
if [ -z "$channel" ]; then
    echo "setup-build-env: no channel in $toolchain_file" >&2
    exit 1
fi
echo "setup-build-env: Rust $channel with components: ${components:-none}"
rustup toolchain install "$channel" --profile minimal ${components:+--component "$components"}

(cd "$root" && rustc --version && cargo --version)
