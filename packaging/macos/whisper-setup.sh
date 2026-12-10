#!/bin/sh
# Build whisper.cpp (Metal), download a model and run it as the local
# speech-to-text server vibekey's voice input uses by default (docs/VOICE.md).
#
#   packaging/macos/whisper-setup.sh [model]     # default small.en (~490 MB)
#
# Needs the Xcode command line tools. cmake is taken from PATH, or installed
# with pip into a private directory. Everything goes under your home directory:
#   ~/.local/src/whisper.cpp                 source and build
#   ~/.local/share/vibekey                   models, cmake if needed
#   ~/Library/LaunchAgents/io.github.jacob-huang.vibekey-whisper.plist
set -eu
MODEL=${1:-small.en}
src="$HOME/.local/src/whisper.cpp"
share="$HOME/.local/share/vibekey"
label=io.github.jacob-huang.vibekey-whisper
agent="$HOME/Library/LaunchAgents/$label.plist"
log="$HOME/Library/Logs/vibekey/whisper.log"
domain="gui/$(id -u)"

mkdir -p "$share/models" "$(dirname "$src")" "$(dirname "$log")" "$HOME/Library/LaunchAgents"
cmake=$(command -v cmake || true)
if [ -z "$cmake" ]; then
    [ -x "$share/cmake/bin/cmake" ] || { /usr/bin/python3 -m venv "$share/cmake" && "$share/cmake/bin/pip" install -q cmake; }
    cmake="$share/cmake/bin/cmake"
fi
if [ -d "$src/.git" ]; then git -C "$src" pull -q --ff-only; else git clone -q --depth 1 https://github.com/ggml-org/whisper.cpp "$src"; fi
"$cmake" -S "$src" -B "$src/build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
    -DGGML_METAL_EMBED_LIBRARY=ON -DWHISPER_BUILD_TESTS=OFF -DWHISPER_SDL2=OFF >/dev/null
"$cmake" --build "$src/build" -j "$(sysctl -n hw.ncpu)" --config Release --target whisper-server whisper-cli >/dev/null

model="$share/models/ggml-$MODEL.bin"
if [ ! -s "$model" ]; then
    curl -fL -sS -o "$model.part" "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-$MODEL.bin"
    mv "$model.part" "$model"
fi

cat > "$agent" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array>
        <string>$src/build/bin/whisper-server</string>
        <string>-m</string><string>$model</string>
        <string>--host</string><string>127.0.0.1</string>
        <string>--port</string><string>8178</string>
        <string>--inference-path</string><string>/v1/audio/transcriptions</string>
    </array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
    <key>StandardOutPath</key><string>$log</string>
    <key>StandardErrorPath</key><string>$log</string>
</dict>
</plist>
PLIST
launchctl bootout "$domain/$label" 2>/dev/null && sleep 2 || true
launchctl bootstrap "$domain" "$agent"
for _ in $(seq 30); do
    curl -s -o /dev/null -m 2 http://127.0.0.1:8178/ && { echo "speech-to-text ready ($MODEL); log: $log"; exit 0; }
    sleep 1
done
echo "the server did not answer within 30 s; see $log" >&2
exit 1
