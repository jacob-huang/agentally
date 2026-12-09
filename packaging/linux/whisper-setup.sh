#!/bin/sh
# Build whisper.cpp, download a model and run it as the local speech-to-text
# server vibekey's voice input uses by default (docs/VOICE.md).
#
#   packaging/linux/whisper-setup.sh [model]     # default small.en
#
# Needs git, cmake and a C++ compiler (Ubuntu: sudo apt install git cmake g++).
# Everything goes under your home directory:
#   ~/.local/src/whisper.cpp                 source and build
#   ~/.local/share/vibekey/models            ggml-<model>.bin (from Hugging Face)
#   ~/.config/systemd/user/vibekey-whisper.service
set -eu
MODEL=${1:-small.en}
here=$(cd "$(dirname "$0")" && pwd)
src="$HOME/.local/src/whisper.cpp"
models="$HOME/.local/share/vibekey/models"

for tool in git cmake c++ curl; do
    command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 1; }
done

if [ -d "$src/.git" ]; then
    git -C "$src" pull --ff-only
else
    install -d "$(dirname "$src")"
    git clone --depth 1 https://github.com/ggml-org/whisper.cpp "$src"
fi
cmake -S "$src" -B "$src/build" -DCMAKE_BUILD_TYPE=Release -DWHISPER_BUILD_TESTS=OFF -DWHISPER_SDL2=OFF
cmake --build "$src/build" -j "$(nproc)" --config Release --target whisper-server whisper-cli

install -d "$models"
if [ ! -s "$models/ggml-$MODEL.bin" ]; then
    curl -fL --progress-bar -o "$models/ggml-$MODEL.bin.part" \
        "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-$MODEL.bin"
    mv "$models/ggml-$MODEL.bin.part" "$models/ggml-$MODEL.bin"
fi

install -d "$HOME/.config/systemd/user"
sed "s/^Environment=MODEL=.*/Environment=MODEL=$MODEL/" "$here/vibekey-whisper.service" \
    > "$HOME/.config/systemd/user/vibekey-whisper.service"
systemctl --user daemon-reload
systemctl --user enable vibekey-whisper.service
systemctl --user restart vibekey-whisper.service
sleep 2
systemctl --user --no-pager status vibekey-whisper.service | head -5
