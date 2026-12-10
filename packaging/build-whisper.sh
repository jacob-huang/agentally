#!/bin/sh
# Build the speech-to-text server that ships in the packages:
#   packaging/build-whisper.sh      -> prints the directory holding it
# Linux: shared libraries with one CPU backend per instruction set; the
# server picks the best one when it starts. macOS: one binary using Metal.
# The result is cached under build/ per version.
set -eu
cd "$(dirname "$0")/.."
version=v1.9.6
os=$(uname -s)
out="$PWD/build/whisper-$version-$os-$(uname -m)"
[ -x "$out/whisper-server" ] && { echo "$out"; exit 0; }

# cmake from PATH, else a private copy.
cmake=$(command -v cmake || true)
if [ -z "$cmake" ]; then
    python3 -m venv build/cmake >&2 && build/cmake/bin/pip install -q cmake >&2
    cmake="$PWD/build/cmake/bin/cmake"
fi
src="$PWD/build/whisper-src-$version"
[ -d "$src" ] || git -c advice.detachedHead=false clone -q --depth 1 --branch "$version" https://github.com/ggml-org/whisper.cpp "$src" >&2
set -- -S "$src" -B "$out.build" -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DWHISPER_BUILD_TESTS=OFF -DWHISPER_SDL2=OFF
if [ "$os" = Darwin ]; then
    set -- "$@" -DBUILD_SHARED_LIBS=OFF -DGGML_METAL_EMBED_LIBRARY=ON -DCMAKE_OSX_DEPLOYMENT_TARGET=13.3
    jobs=$(sysctl -n hw.ncpu)
else
    set -- "$@" -DBUILD_SHARED_LIBS=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON \
        '-DCMAKE_INSTALL_RPATH=$ORIGIN' -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON
    jobs=$(nproc)
fi
"$cmake" "$@" >&2
"$cmake" --build "$out.build" -j "$jobs" --config Release >&2

rm -rf "$out.part" && mkdir -p "$out.part"
cp "$out.build/bin/whisper-server" "$out.part/"
if [ "$os" != Darwin ]; then
    cp "$out.build"/bin/libggml-cpu-*.so "$out.part/"
    for l in libwhisper.so.1 libggml.so.1 libggml-base.so.1; do cp -L "$out.build/bin/$l" "$out.part/"; done
    strip --strip-unneeded "$out.part"/*
fi
cp "$src/LICENSE" "$out.part/LICENSE.whisper.cpp"
rm -rf "$out" "$out.build" && mv "$out.part" "$out"
echo "$out"
