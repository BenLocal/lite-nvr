#!/usr/bin/env bash
# Update GNU Linux release directories with cross; optionally create archives.
# Usage: [APT_MIRROR=https://mirrors.example/ubuntu] bash scripts/package-linux.sh [amd64|arm64|rockchip ...]
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/cross-deps dist
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CROSS_CONTAINER_OPTS="${CROSS_CONTAINER_OPTS:---cpus=2 --memory=4g} --volume \"$PWD/target/cross-deps:/project/target/cross-deps:ro\" --volume \"$PWD/third_party:/project/third_party:ro\""
command -v cross >/dev/null
# An optional mirror layer derives from the official cross image.
if [[ -n "${APT_MIRROR:-}" ]]; then
    case "$APT_MIRROR" in
        http://*|https://*) ;;
        *) echo 'APT_MIRROR must be an http(s) Ubuntu archive URL' >&2; exit 1 ;;
    esac
fi
docker info >/dev/null
make plugin-example
plugins=(target/plugin-example/signal-level.wasm target/plugin-example/inference.wasm)
for component in plugins/*.wasm; do
    [[ -f "$component" && ! -L "$component" ]] || continue
    case "${component##*/}" in
        signal-level.wasm|inference.wasm) echo "Reserved plugin name: $component" >&2; exit 1 ;;
    esac
    wasm-tools validate "$component"
    wasm-tools component targets -w plugin plugins/wit "$component"
    plugins+=("$component")
done
case "$(uname -m)" in
    arm64|aarch64) build_arch=arm64; build_toolchain=aarch64-unknown-linux-gnu ;;
    x86_64|amd64) build_arch=amd64; build_toolchain=x86_64-unknown-linux-gnu ;;
    *) echo "Unsupported build host: $(uname -m)" >&2; exit 1 ;;
esac
build_platform="linux/$build_arch"
native_image="lite-nvr-cross:host-native-$build_arch"
# Loopback proxies on macOS are reachable through Docker's host alias.
build_http_proxy="${HTTP_PROXY:-}"
build_https_proxy="${HTTPS_PROXY:-}"
if [[ "$(uname -s)" == Darwin ]]; then
    build_http_proxy="${build_http_proxy//127.0.0.1/host.docker.internal}"
    build_http_proxy="${build_http_proxy//localhost/host.docker.internal}"
    build_https_proxy="${build_https_proxy//127.0.0.1/host.docker.internal}"
    build_https_proxy="${build_https_proxy//localhost/host.docker.internal}"
fi
native_image_stamp="target/cross-deps/.native-image-$build_arch.sha256"
native_image_key=$( {
    printf 'arch=%s\napt_mirror=%s\n' "$build_arch" "${APT_MIRROR:-}"
    for f in scripts/Dockerfile.cross-native scripts/cross-pre-build.sh; do
        [[ -f "$f" ]] && cat "$f"
    done
} | shasum -a 256 | awk '{print $1}')
if [[ "${FORCE_REBUILD_IMAGE:-0}" != 1 ]] && docker image inspect "$native_image" >/dev/null 2>&1 &&
   [[ ! -f "$native_image_stamp" || "$(cat "$native_image_stamp")" == "$native_image_key" ]]; then
    printf '%s\n' "$native_image_key" > "$native_image_stamp"
    echo "Reusing build image: $native_image"
else
    docker build --platform "$build_platform" \
        --build-arg "HTTP_PROXY=$build_http_proxy" --build-arg "HTTPS_PROXY=$build_https_proxy" \
        --build-arg "APT_MIRROR=${APT_MIRROR:-}" \
        -t "$native_image" -t lite-nvr-cross:host-native -f scripts/Dockerfile.cross-native scripts
    printf '%s\n' "$native_image_key" > "$native_image_stamp"
fi
echo "Build container platform: $build_platform"
python3 scripts/package-cache.py frontend
version=$(awk '/^version = / {gsub(/"/, "", $3); print $3; exit}' nvr/Cargo.toml)
sherpa_version=$(awk '/^name = "sherpa-onnx-sys"/ {found=1; next} found && /^version = / {gsub(/"/, "", $3); print $3; exit}' Cargo.lock)
architectures=("$@")
if [[ ${#architectures[@]} -eq 0 ]]; then architectures=(amd64 arm64 rockchip); fi
for arch in "${architectures[@]}"; do
    case "$arch" in amd64|arm64|rockchip) ;; *) echo "Unsupported architecture: $arch" >&2; exit 1 ;; esac
    cargo_features=()
    dependency_arch="$arch"
    if [[ "$arch" == rockchip ]]; then
        dependency_arch=arm64
        cargo_features=(--features rockchip)
    fi
    if [[ "$arch" == amd64 ]]; then
        rust_arch=x86_64
        ffmpeg_arch=64
        image_var=CROSS_TARGET_X86_64_UNKNOWN_LINUX_GNU_IMAGE
    else
        rust_arch=aarch64
        ffmpeg_arch=arm64
        image_var=CROSS_TARGET_AARCH64_UNKNOWN_LINUX_GNU_IMAGE
    fi
    target="${rust_arch}-unknown-linux-gnu"
    base_image="${!image_var:-$native_image}"
    export "$image_var=$base_image"
    export "${image_var}_TOOLCHAIN=$build_toolchain"
    deps="target/cross-deps/$arch"
    mkdir -p "$deps/ffmpeg" "$deps/zlm"
    if [[ "$arch" == rockchip ]]; then
        bash scripts/download-rockchip-ffmpeg.sh >/dev/null
    fi
    if [[ ! -f "$deps/ffmpeg/include/libavcodec/avcodec.h" ]]; then
        curl -fL --retry 3 -o "$deps/ffmpeg.archive" "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n8.1-latest-linux${ffmpeg_arch}-gpl-shared-8.1.tar.xz"
        tar -xJf "$deps/ffmpeg.archive" -C "$deps/ffmpeg" --strip-components=1
    fi
    # Keep in sync with ZLM_VERSION in scripts/pre_install_deps.sh; `.release` invalidates older caches.
    zlm_release=autobuild-2026-11-23
    if [[ ! -f "$deps/zlm/lib/libmk_api.so" || "$(cat "$deps/zlm/.release" 2>/dev/null)" != "$zlm_release" ]]; then
        rm -rf "$deps/zlm" && mkdir -p "$deps/zlm"
        curl -fL --retry 3 -o "$deps/zlm.archive" "https://github.com/BenLocal/ZLMediaKit-Build/releases/download/$zlm_release/zlmediakit_master_linux_${dependency_arch}_noffmpeg_latest.tar.gz"
        tar -xzf "$deps/zlm.archive" -C "$deps/zlm" --strip-components=1
        echo "$zlm_release" > "$deps/zlm/.release"
    fi
    if [[ ! -f "$deps/onnxruntime/lib/libonnxruntime.so" ]]; then
        ort_arch=$([[ "$arch" == amd64 ]] && echo x64 || echo aarch64)
        mkdir -p "$deps/onnxruntime"
        curl -fL --retry 3 -o "$deps/onnxruntime.archive" "https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/onnxruntime-linux-${ort_arch}-1.22.0.tgz"
        tar -xzf "$deps/onnxruntime.archive" -C "$deps/onnxruntime" --strip-components=1
    fi
    bash scripts/download_sherpa_onnx_libs.sh --os linux --arch "$rust_arch"
    export FFMPEG_DIR="/project/$deps/ffmpeg" ZLM_DIR="/project/$deps/zlm"
    SHERPA_ONNX_LIB_DIR="/project/third_party/sherpa-onnx/sherpa-onnx-v${sherpa_version}-linux-$([[ "$arch" == amd64 ]] && echo x64 || echo aarch64)-static-lib/lib"
    export SHERPA_ONNX_LIB_DIR
    export PKG_CONFIG_ALLOW_CROSS=1
    export CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc
    export CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
    export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
    export CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
    export BINDGEN_EXTRA_CLANG_ARGS="--target=$target"
    sysroot=/
    if [[ "$dependency_arch" != "$build_arch" ]]; then sysroot="/usr/${rust_arch}-linux-gnu"; fi
    export BINDGEN_EXTRA_CLANG_ARGS="--target=$target --sysroot=$sysroot"
    flags="-C link-arg=-Wl,-rpath-link,/project/target/cross-deps/$dependency_arch/ffmpeg/lib -C link-arg=-Wl,-rpath,\$ORIGIN/../ffmpeg/lib -C link-arg=-Wl,-rpath,\$ORIGIN/../lib"
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$flags"
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$flags"
    if [[ -n "${APT_MIRROR:-}" ]]; then
        docker build --platform "$build_platform" \
            --build-arg "HTTP_PROXY=$build_http_proxy" --build-arg "HTTPS_PROXY=$build_https_proxy" \
            --build-arg "CROSS_BASE_IMAGE=$base_image" \
            --build-arg "APT_MIRROR=$APT_MIRROR" \
            -t "lite-nvr-cross:$arch-$build_arch" -f scripts/Dockerfile.cross scripts
        if [[ "$arch" == amd64 ]]; then
            export CROSS_TARGET_X86_64_UNKNOWN_LINUX_GNU_IMAGE="lite-nvr-cross:amd64-$build_arch"
        else
            export CROSS_TARGET_AARCH64_UNKNOWN_LINUX_GNU_IMAGE="lite-nvr-cross:$arch-$build_arch"
        fi
    fi
    # Native SDK paths differ even when the Rust target triple is identical.
    build_target_dir="target/package/$arch"
    if [[ "$arch" == rockchip ]]; then
        bash scripts/with-rockchip-patch.sh cross build --release --locked -p nvr --target "$target" --target-dir "$build_target_dir" "${cargo_features[@]}"
    else
        cross build --release --locked -p nvr --target "$target" --target-dir "$build_target_dir"
    fi
    package="lite-nvr-${version}-linux-${arch}-gnu"
    if [[ "$arch" == rockchip ]]; then package="lite-nvr-${version}-linux-arm64-rockchip"; fi
    staging="dist/$package"
    metadata="target/cross-deps/package-metadata/$arch"
    mkdir -p "$metadata"
    archive="dist/$package.tar.gz"
    stamp="target/cross-deps/$package.sha256"
    binary="$build_target_dir/$target/release/nvr"
    extras="target/cross-deps/offline/$arch"
    if [[ "${PACKAGE_OFFLINE:-0}" == 1 ]]; then
        python3 scripts/download-package-extras.py "$arch"
    fi
    # Include the image ID: its C++ runtimes are part of the shipped package.
    image_id=$(docker image inspect --format '{{.Id}}' "$base_image")
    signature=""
    if [[ "${PACKAGE_ARCHIVE:-0}" == 1 ]]; then
        signature=$( {
            printf '%s\n' "$image_id"
            python3 scripts/package-cache.py "$binary" "$deps" "${plugins[@]}" LICENSE \
                scripts/package-linux.sh scripts/package-cache.py packaging \
                scripts/bundle-linux-runtime.sh scripts/download-package-extras.py
            if [[ "${PACKAGE_OFFLINE:-0}" == 1 ]]; then
                python3 scripts/package-cache.py "$extras"
            fi
        } | shasum -a 256 | awk '{print $1}')
    fi
    # Keep image-provided runtimes separately; a Rust-only update need not start Docker.
    runtime="target/cross-deps/runtime-$arch"
    if [[ ! -f "$runtime/.image-id" || "$(cat "$runtime/.image-id")" != "$image_id" ||
          ! -f "$runtime/libstdc++.so.6" || ! -f "$runtime/libgcc_s.so.1" || ! -f "$runtime/libgomp.so.1" ]]; then
        mkdir -p "$runtime"
        docker run --rm --platform "$build_platform" --cpus=1 --memory=256m \
            -v "$PWD/$runtime:/package" "$base_image" \
            bash -ec 'for lib in libstdc++.so.6 libgcc_s.so.1 libgomp.so.1; do
                path=$("$1" -print-file-name="$lib")
                cp -L "$path" "/package/$lib"
            done' _ "${rust_arch}-linux-gnu-g++"
        printf '%s\n' "$image_id" > "$runtime/.image-id"
    fi
    # Synchronize contents, retaining unchanged files and removing obsolete SDK files.
    mkdir -p "$staging/bin" "$staging/lib"
    python3 scripts/package-cache.py copy "$binary" "$staging/bin/nvr"
    python3 scripts/package-cache.py sync-files "$staging/plugins" "${plugins[@]}"
    python3 scripts/package-cache.py sync "$deps/ffmpeg" "$staging/ffmpeg"
    python3 scripts/package-cache.py sync-files "$staging/lib" \
        "$deps/zlm/lib/"*.so* "$deps/onnxruntime/lib/"*.so* "$runtime/"*.so*
    if [[ "${PACKAGE_OFFLINE:-0}" == 1 ]]; then
        for library in "$extras/lib/"*.so*; do
            [[ -f "$library" ]] || continue
            python3 scripts/package-cache.py copy "$library" "$staging/lib/${library##*/}"
        done
        python3 scripts/package-cache.py sync "$extras/licenses" "$staging/licenses"
        python3 scripts/package-cache.py copy "$extras/DEPENDENCIES.json" "$staging/DEPENDENCIES.json"
        docker run --rm --platform "$build_platform" -v "$PWD:/project" "$base_image" \
            bash /project/scripts/bundle-linux-runtime.sh "/project/$staging" "$target"
    fi
    python3 scripts/package-cache.py copy "$deps/onnxruntime/LICENSE" "$staging/ONNXRUNTIME-LICENSE"
    if [[ -f LICENSE ]]; then python3 scripts/package-cache.py copy LICENSE "$staging/LICENSE"; fi
    cat > "$metadata/README.txt" <<'README'
Run ./start.sh on GNU Linux with a glibc at least as new as the build image's
(check what the binary needs: strings bin/nvr | grep -o 'GLIBC_2\.[0-9]*' | sort -V | tail -1).
Dashboard: http://localhost:18080/nvr/
Select a bundled component from plugins/ in Settings > Plugin management.
Bind it to a device and enable it explicitly. Inference requires separate models.
FFmpeg, ZLMediaKit and ONNX Runtime CPU libraries are included.
ASR/detection model files are configured separately and are not included.
TTS/LLM models and yt-dlp are not included.
SMB transport is disabled (the default Cargo feature set).
README
    if [[ "${PACKAGE_OFFLINE:-0}" == 1 ]]; then
        printf '\nOffline package: unpack and run ./start.sh; no package manager or Internet access is required.\nRequires GNU Linux with glibc 2.35 or newer. The system supplies glibc, the ELF loader and kernel drivers.\n' >> "$metadata/README.txt"
    fi
    # Package files: packaging/common (incl. start.sh), then packaging/$arch (wins on the same path).
    # README.txt is appended to the package README; other files are copied to the package root.
    overlay_entries=()
    for layer in packaging/common "packaging/$arch"; do
        [[ -d "$layer" ]] || continue
        if [[ -f "$layer/README.txt" ]]; then
            { printf '\n'; cat "$layer/README.txt"; } >> "$metadata/README.txt"
        fi
        while IFS= read -r -d '' file; do
            relative="${file#"$layer"/}"
            [[ "$relative" == README.txt ]] && continue
            if [[ "$layer" == packaging/common && -f "packaging/$arch/$relative" ]]; then continue; fi
            mkdir -p "$(dirname "$staging/$relative")"
            python3 scripts/package-cache.py copy "$file" "$staging/$relative"
            overlay_entries+=("${relative%%/*}")
        done < <(find "$layer" -type f ! -name .DS_Store -print0)
    done
    python3 scripts/package-cache.py copy "$metadata/README.txt" "$staging/README.txt"
    chmod +x "$staging/start.sh"
    echo "Package directory updated: $staging"
    if [[ "${PACKAGE_ARCHIVE:-0}" == 1 ]]; then
        if [[ ! -f "$archive" || ! -f "$stamp" || "$(cat "$stamp")" != "$signature" ]]; then
            entries=(bin/nvr plugins lib ffmpeg start.sh README.txt ONNXRUNTIME-LICENSE)
            for entry in LICENSE licenses DEPENDENCIES.json share/alsa; do
                if [[ -e "$staging/$entry" ]]; then entries+=("$entry"); fi
            done
            for entry in ${overlay_entries[@]+"${overlay_entries[@]}"}; do
                if [[ " ${entries[*]} " != *" $entry "* ]]; then entries+=("$entry"); fi
            done
            paths=()
            for entry in "${entries[@]}"; do paths+=("$package/$entry"); done
            COPYFILE_DISABLE=1 tar -czf "$archive.tmp" -C dist "${paths[@]}"
            mv "$archive.tmp" "$archive"
            printf '%s\n' "$signature" > "$stamp"
        else
            echo "Archive unchanged: $archive"
        fi
    fi
done
if [[ "${PACKAGE_ARCHIVE:-0}" == 1 ]]; then
    (cd dist && shasum -a 256 lite-nvr-*-linux-*.tar.gz > SHA256SUMS)
fi
