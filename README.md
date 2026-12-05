# fren — instant French ↔ English translation on Linux

Select text anywhere, press **Shift+Ctrl+C**, and get the translation in a
window — computed **entirely on your machine** by [PLaMo 3 Translate](https://huggingface.co/pfnet)
through [llama.cpp](https://github.com/ggml-org/llama.cpp).

- **Automatic direction** — French → English, English → French, detected locally.
- **Dictionary mode** — selecting a single word shows its English definitions
  from an offline [WordNet](https://wordnet.princeton.edu/) database.
- **Read aloud** — the English side is spoken with [Piper](https://github.com/rhasspy/piper)
  neural TTS (offline).
- **No cloud** — text, audio and definitions stay on the device.

## Screenshot

![fren translating a single word with its English definition](docs/screenshot.png)

*Selecting a single word shows its translation, its English WordNet definition
and the three actions (listen, copy, close).*

## How it works

1. A KDE global shortcut (`Shift+Ctrl+C`) launches the `fren` binary.
2. `fren` reads the Wayland primary selection (`wl-paste --primary`), falling
   back to the clipboard through Klipper.
3. The language is detected with a stop-word/accents heuristic; a single
   ambiguous word is tried in French first to pick the direction.
4. The text is sent to a local `llama-server` (PLaMo 3 Translate) and the
   translation replaces the clipboard.
5. A GTK3 window shows the translation, the source, an optional WordNet
   definition, and three buttons: **Listen (English)**, **Copy**, **Close**.

## Requirements

- Linux with GTK3 (tested on KDE Plasma 6 / Wayland; works on X11 too).
- `wl-clipboard`, `qdbus` (Klipper), `pw-play` (PipeWire) or `paplay`.
- For local translation: `llama-server` (llama.cpp) + a PLaMo 3 Translate GGUF
  model, started by `scripts/plamo-server`.
- For the voice: `piper` + an English voice (e.g. `en_US-lessac-medium`).
- For definitions: the WordNet 3.1 `dict/` directory.

## Build

```bash
cargo build --release
# binary: target/release/fren
```

Install the binary and helper:

```bash
install -m755 target/release/fren ~/.local/bin/fren
install -m755 scripts/plamo-server ~/.local/bin/plamo-server
```

## Setup

### 1. PLaMo model and server

Download the GGUF model and its chat template, then place them where
`scripts/plamo-server` expects them:

```
~/.local/share/plamo-translate/models/plamo-3-translate-0.8b-Q4_K_M.gguf
~/.local/share/plamo-translate/models/chat_template.jinja
~/.local/opt/plamo/llama/llama-server
```

Start the server with `plamo-server start` (port 18130). Running it at login is
recommended; `fren` also starts it on demand if it is not running.

### 2. WordNet (offline definitions)

Download [WordNet 3.1](https://wordnet.princeton.edu/download/current-version)
and extract `dict/` to `~/.local/share/wordnet/dict/`. Without it, `fren`
falls back to the online dictionary API.

### 3. Piper voice

Place `piper` in `~/.local/opt/piper/` and the voice files in
`~/.local/share/piper-voices/` (`en_US-lessac-medium.onnx` and `.onnx.json`).
Without Piper, `espeak-ng` is used.

### 4. KDE shortcut

Create `~/.local/share/applications/fren.desktop`:

```ini
[Desktop Entry]
Type=Application
Name=fren
Comment=Instant FR↔EN translation with local model, dictionary and voice
Exec=/home/YOU/.local/bin/fren
Icon=accessories-dictionary
Terminal=false
Categories=Utility;
```

Then bind `Shift+Ctrl+C` in *System Settings → Shortcuts* to this launcher.

## Configuration

`~/.config/translate-popup/config.json` (compatible with earlier versions):

```json
{
  "engine": "plamo",
  "plamo_url": "http://127.0.0.1:18130",
  "direction": "auto",
  "target": "fr",
  "fallback_ollama": false,
  "fallback_google": false,
  "ollama_model": "qwen3.5:4b"
}
```

- `direction`: `auto`, `to-fr` or `to-en`.
- `fallback_google` / `fallback_ollama`: optional online/other local fallbacks.
- `target`: destination used when the source language is unknown.

## CLI

```bash
fren --text "Hello world"          # translate without touching the selection
fren --text "house" --debug        # JSON diagnostics (translation + definition)
fren --to en --text "Bonjour"      # force a direction
fren --no-window --text "Hello"    # print instead of showing the window
```

## License

The application code is not yet licensed — choose MIT or GPL before publishing.
Bundled/used components keep their own licenses:

- PLaMo 3 Translate — PLaMo Community License (attribution required when
  publishing translations).
- llama.cpp — MIT.
- Piper — MIT; voices have their own licenses.
- WordNet 3.1 — Princeton WordNet License.
