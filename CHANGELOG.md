# Changelog

All notable changes to Kikoeru are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-28

The first version.

### Linux and Windows

- Bundles for 64-bit Linux (`.tar.gz`) and for 64-bit Windows 10 and 11 (`.zip`). The sound comes
  from PipeWire on Linux and from WASAPI on Windows; `engine = "system"` in the settings is
  whichever of the two the system has.

### Subtitles

- Kikoeru listens to what the computer is playing (or to a microphone), recognizes English,
  Japanese and the other languages Whisper knows, and shows a Korean translation as subtitles in a
  transparent window that stays above the others.
- The control window starts and stops listening and sets the subtitles' size, width, background,
  number of lines and how long a line stays. The subtitle window can be dragged to another place.
  The original sentence can be shown above each translation.
- **Listen to** chooses the output or input device to listen to and names the one in use. A bar
  shows how loud the incoming sound is, and a note appears when nothing is arriving.
- The interface is in Korean or English: Korean where the system's language is Korean, English
  anywhere else, and **Menu language** in the control window changes it.
- Every session is written to a text file in `Documents/Kikoeru`.

### Models

- Three profiles: `fast` (least delay), `quality` (whole sentences, translated with the sentences
  before; the default) and `max` (a larger translator, for cards with 12 GB or more).
- Speech recognition by whisper.cpp on the graphics card through Vulkan; translation by a model
  that llama.cpp's `llama-server` runs, or by any OpenAI-compatible server.
- Models are entries in `~/.config/kikoeru/config.toml` (on Windows
  `%APPDATA%\kikoeru\config.toml`) and are downloaded on first use. A glossary fixes how chosen
  terms are translated.

### Command line

- `kikoeru run` shows the subtitles in a terminal, from live sound or a WAV file.
- `kikoeru devices` and `kikoeru profiles` list what can be listened to and what is configured.
- `kikoeru remote` starts and stops the running window, reports its state and saves pictures of
  its windows; the **Screenshot** button does the same from the window.

[0.1.0]: https://github.com/desafin/Kikoeru/releases/tag/v0.1.0
