# Kikoeru

[한국어](README.ko.md)

Live Korean subtitles for whatever your computer is playing. Kikoeru listens to the sound of a
video, a stream or a call, recognizes the English or Japanese speech, translates it with a language
model running on your own machine, and shows the result as subtitles over the screen. For Linux
and Windows. Built with Rust, whisper.cpp, llama.cpp and egui.

<img src="docs/images/overlay.png" width="900" alt="A subtitle with the original sentence above its Korean translation">

Recognition and translation run locally: the sound and the text stay on your computer. The network
is used only to download the models the first time. The name is Japanese: 聞こえる, "it can be
heard".

## Quick start

Kikoeru runs on 64-bit Linux with PipeWire (Ubuntu 24.04 or newer; Ubuntu 26.04 with GNOME is what
it is developed and tested on) and on 64-bit Windows 10 and 11. On either it wants:

- A graphics card with Vulkan and about 6 GB of free memory for the default profile. Without one it
  still runs, on the processor, but falls behind the speech.
- `llama-server` from [llama.cpp](https://github.com/ggml-org/llama.cpp), which does the
  translating. How to get it is below, for each system.
- About 4 GB of disk for the models of the default profile. They are downloaded the first time you
  press Start.
- A processor with AVX2 (most PCs from 2013 on), for the release builds.

To build it yourself, see [Building from source](#building-from-source).

### Linux

- `llama-server`: on Ubuntu 26.04, `sudo apt install llama.cpp-tools libggml0-backend-vulkan`.
  Elsewhere, take a build from llama.cpp's releases and put `llama-server` on your `PATH`
  (or name it in the settings, see [Settings](#settings)).
- A Korean font. Ubuntu has one; otherwise `sudo apt install fonts-noto-cjk`.

Download `kikoeru-<version>-x86_64-linux.tar.gz` from
[Releases](https://github.com/desafin/Kikoeru/releases), then:

```sh
tar xzf kikoeru-<version>-x86_64-linux.tar.gz
cd kikoeru-<version>
./kikoeru
```

Release builds need glibc 2.39 or newer (Ubuntu 24.04 or newer) and the system's PipeWire and
Vulkan libraries (`libpipewire-0.3`, `libvulkan1`), which a desktop installation already has.

### Windows

- `llama-server`: `winget install llama.cpp` in a terminal. Or take a build from llama.cpp's
  releases and unpack it into Kikoeru's folder, beside `kikoeru.exe`, or anywhere on your `PATH`.
- A graphics driver with Vulkan, which those of NVIDIA, AMD and Intel are. It is what installs
  `vulkan-1.dll`; Kikoeru does not start without that file.
- The Microsoft Visual C++ Redistributable (x64), which most PCs have. If Windows says that
  `VCRUNTIME140.dll` or `MSVCP140.dll` is missing, install it from
  <https://aka.ms/vs/17/release/vc_redist.x64.exe>.

Download `kikoeru-<version>-x86_64-windows.zip` from
[Releases](https://github.com/desafin/Kikoeru/releases), unpack it, and start `kikoeru.exe` in the
`kikoeru-<version>` folder. `DirectML.dll` has to stay beside it. The program is not signed, so
Windows may ask before it runs something downloaded ("Windows protected your PC": **More info**,
then **Run anyway**).

Release builds need Windows 10 version 2004 or newer, or Windows 11.

## The first five minutes

Two windows open: the controls, and a transparent one at the bottom of the screen where the
subtitles appear. The interface is in Korean where the system's language is Korean and in English
anywhere else, and **Menu language** (**메뉴 언어**) in the control window changes it. The names
below are the English ones; the picture shows the Korean interface.

<img src="docs/images/controls.png" width="380" alt="The control window while listening, in Korean">

1. **Start**: press the **Start** button. The first time, the models are downloaded; the line
   beside the button says how far along it is. When it reads **Listening**, play your video.
2. **Read**: each sentence appears in Korean shortly after it has been spoken, at the bottom of the
   screen, over whatever is there. The list under **History** keeps everything that was said.
3. **Nothing appears?** The bar beside the button shows how loud the incoming sound is. If it
   stays empty while the video plays, choose another device under **Listen to**: an output device
   for the computer's own sound, or a microphone.
4. **Choose speed or wording**: **Profile** is `fast`, `quality` or `max`, see
   [Profiles](#profiles). **Spoken language** fixes the spoken language if detecting it goes wrong.
5. **Arrange the subtitles**: turn on **Move subtitles**, drag the box where you want it, and turn
   it off again. The sliders set the size of the letters, the width, a background behind the text,
   the number of lines and how long a line stays. **Show original too** shows the original above
   each translation.

Every session is also written to a text file, `kikoeru_<date>_<time>.txt` in `Documents/Kikoeru`
(**Log folder** opens the folder).

## Features

- **Any sound the computer plays**: Kikoeru records the output device itself, so it works with every
  player and browser, and with a microphone too. Nothing is installed into the browser.
- **Subtitles over the screen**: a transparent window that stays above the others and lets clicks
  through to what is under it.
- **A log you can keep**: each sentence with its time and its translation, in plain text.
- **Speed or quality**: profiles choose the models and how long Kikoeru waits for a sentence to
  end. The translator is given the sentences before, so pronouns and terms stay consistent.
- **Your own terms**: a glossary of words that must always be translated one way.
- **Models are settings**: another Whisper model, another translator, or a server you already run
  (Ollama, LM Studio) is a few lines in the settings file, see [Settings](#settings).
- **Scriptable**: the same subtitles in a terminal (`kikoeru run`), and commands that start, stop
  and take pictures of the running window, see [Command line](#command-line).

## Profiles

| Profile | Recognition | Translation | Behaviour | Graphics memory |
|---|---|---|---|---|
| `fast` | Whisper large-v3-turbo (compressed) | Gemma 3 4B | Cuts at short pauses and shows the original while it is being spoken; least delay | about 5 GB |
| `quality` (default) | Whisper large-v3-turbo | Gemma 3 4B | Waits for whole sentences and translates with the four sentences before | about 6 GB |
| `max` | Whisper large-v3-turbo | Gemma 3 12B | As `quality`, with a larger translator | 12 GB card or larger |

On a GeForce RTX 3080, a sentence takes about 0.3 s to recognize and 0.1 to 0.4 s to translate with
`fast`, and about 0.6 s each with `quality`, counted from the moment the speaker pauses. With less
graphics memory than a profile needs, part of the translator runs on the processor and the
subtitles fall behind.

## Settings

What the window offers is saved by itself. Everything else is in
`~/.config/kikoeru/config.toml`, on Windows `%APPDATA%\kikoeru\config.toml` (**Configuration
file** opens it). The file is laid over the built-in settings, so it needs only what you change;
`kikoeru default-config` prints the built-in ones with their comments.

```toml
profile = "fast"            # the profile selected at first
target_language = "ko"      # the language to translate into

# Terms that must be translated one way.
[glossary]
"fine-tuning" = "파인튜닝"

# Another translator: any GGUF model on Hugging Face ...
[translator.my-model]
engine = "llama-server"
model = "hf:<owner>/<repository>/<file>.gguf"
# binary = "/opt/llama.cpp/llama-server"   # if llama-server is not on PATH

# ... or a server you run yourself (Ollama, LM Studio, vLLM).
[translator.ollama]
engine = "openai-compat"
base_url = "http://127.0.0.1:11434/v1"
model = "gemma3:12b"

# A profile of your own that uses it.
[profiles.mine]
description = "Turbo with my model"
stt = "whisper-turbo"
translator = "my-model"
```

Models named as `hf:<owner>/<repository>/<file>` or as an `https://` address are downloaded on first
use into `~/.local/share/kikoeru/models`, on Windows `%LOCALAPPDATA%\kikoeru\models`; a path is
used as it is. Write Windows paths in single quotes, where a backslash is just a backslash:
`binary = 'C:\llama.cpp\llama-server.exe'`.

## Command line

| Command | |
|---|---|
| `kikoeru` | Opens the windows. `--start` begins listening at once |
| `kikoeru run` | Subtitles in the terminal, without windows. `-p <profile>`, `-l <language>`, `--no-translate`, `--no-log` |
| `kikoeru run -i talk.wav` | Reads a WAV file instead of live sound; `--realtime` plays it at its own speed |
| `kikoeru profiles` | Lists the profiles and models in the settings |
| `kikoeru devices` | Lists the devices that can be listened to, with the settings that select each |
| `kikoeru default-config` | Prints the built-in settings |
| `kikoeru remote status` | Says what the running window is doing |
| `kikoeru remote start` / `stop` / `quit` | Starts or stops listening, or closes the window |
| `kikoeru remote screenshot [dir]` | Saves a picture of both windows and prints the files' paths |

`--config <file>` uses another settings file with any of them. On Windows, type them in a terminal
opened in Kikoeru's folder, as `.\kikoeru devices`.

## How it is put together

Sound goes through four stages, each behind a trait in `crates/core`: an audio source, a voice
detector that cuts the stream into sentences, a speech recognizer and a translator. What comes out
is a stream of events that the window, the terminal and the log each read.

| Crate | |
|---|---|
| `crates/core` | The stage traits, the sentence cutter, the pipeline, the settings. Knows no model |
| `crates/engines` | The stages themselves: PipeWire (Linux), WASAPI (Windows) and WAV input, Silero VAD, whisper.cpp, `llama-server` and OpenAI-compatible translators, model downloads |
| `crates/app` | The windows and the command line |

A new backend implements one trait and registers under a name in `crates/engines/src/lib.rs`; the
settings file can then name it as `engine = "..."`. Nothing else changes.

## Building from source

On Ubuntu 24.04 or newer, with [rustup](https://rustup.rs) installed (it takes the Rust version
from `rust-toolchain.toml`):

```sh
sudo apt install build-essential cmake pkg-config libclang-dev libpipewire-0.3-dev libvulkan-dev glslc
cargo build --release
./target/release/kikoeru
```

On Windows, with Visual Studio 2022 or its Build Tools ("Desktop development with C++"), CMake,
[rustup](https://rustup.rs) and the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home) 1.4.313.2, in
PowerShell:

```powershell
$env:CARGO_TARGET_DIR = "C:\kt"
cargo build --release
C:\kt\release\kikoeru.exe
```

The short build folder keeps the build of whisper.cpp under Windows' limit of 260 characters for a
path. The Vulkan SDK has to be that older version for now: the shader compiler of the newest one
(1.4.370.0) refuses one of whisper.cpp's shaders.
[`packaging/build-deps-windows.txt`](packaging/build-deps-windows.txt) says why, and what each tool
is for, and `packaging/setup-build-env.sh` installs the Vulkan SDK that CI builds with. The scripts
run in Git Bash, which comes with Git for Windows.

The default build uses the graphics card through Vulkan, which works with NVIDIA, AMD and Intel
drivers. `cargo build --release --no-default-features` builds for the processor only, and
`--no-default-features --features cuda` for NVIDIA's CUDA (needs the CUDA toolkit; not built by CI).
`scripts/check.sh` runs what CI runs: formatting, lints and tests.
[`docs/RELEASING.md`](docs/RELEASING.md) describes how releases are made.

## Limitations

- Linux and Windows on x64 only. Developed on Ubuntu 26.04 with GNOME on Wayland; other desktops
  are untested. The Windows version is new and has been tried far less.
- On Linux the windows run through XWayland (X11), because Wayland gives a program no way to stay
  above other windows or to choose where it appears. Whether the subtitles stay above a full-screen
  video is up to the desktop.
- On Windows a console window flashes up when Kikoeru is started from Explorer.
- The interface is in Korean or English. What Kikoeru says while it loads the models, and when
  something goes wrong, is in English in both.
- Subtitles follow the speech by a second or more: a sentence is translated when the speaker
  pauses.
- The default translator is small. It gets names and broken-off sentences wrong more often than a
  large one would.
- `llama-server` has to be installed separately.
- Screenshots show Kikoeru's own windows, not the video behind the subtitles.

## License and acknowledgements

AGPL-3.0-or-later. See [`LICENSE`](LICENSE) and [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md)
for what the executable contains. The models are not part of Kikoeru: they are downloaded from
their publishers and come under their own terms (Whisper: MIT; Gemma: Google's Gemma Terms of Use).

The speech in the screenshots is from John F. Kennedy's inaugural address, which is in the public
domain.
