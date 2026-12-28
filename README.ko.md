# Kikoeru

[English](README.md)

컴퓨터에서 나는 소리에 실시간으로 한국어 자막을 붙인다. 영상, 방송, 통화의 소리를 듣고 영어·일본어 음성을
인식한 뒤, 내 컴퓨터에서 도는 언어 모델로 번역해 화면 위에 자막으로 띄운다. Linux 와 Windows 용.
Rust, whisper.cpp, llama.cpp, egui로 만들었다.

<img src="docs/images/overlay.png" width="900" alt="원문 아래에 한국어 번역이 나온 자막">

인식과 번역은 모두 내 컴퓨터에서 한다. 소리와 글은 밖으로 나가지 않고, 네트워크는 처음에 모델을 받을 때만
쓴다. 이름은 일본어 聞こえる(들린다)에서 왔다.

## 빠른 시작

Kikoeru 는 PipeWire 를 쓰는 64비트 Linux(Ubuntu 24.04 이상. 개발과 확인은 Ubuntu 26.04 의 GNOME 에서
한다)와 64비트 Windows 10·11 에서 돈다. 어느 쪽이든 필요한 것:

- Vulkan 을 지원하는 그래픽 카드와, 기본 프로필 기준 약 6GB 의 빈 그래픽 메모리. 없어도 프로세서로 돌지만
  말을 따라가지 못한다.
- 번역을 맡는 [llama.cpp](https://github.com/ggml-org/llama.cpp) 의 `llama-server`. 받는 방법은 아래에
  시스템별로 적었다.
- 기본 프로필의 모델이 차지하는 약 4GB 의 디스크. 처음 시작을 누를 때 받는다.
- 릴리스 빌드는 AVX2 를 지원하는 프로세서(대개 2013년 이후의 PC).

직접 빌드하려면 [소스에서 빌드](#소스에서-빌드)를 본다.

### Linux

- `llama-server`: Ubuntu 26.04 에서는 `sudo apt install llama.cpp-tools libggml0-backend-vulkan`.
  다른 배포판에서는 llama.cpp 릴리스의 빌드를 받아 `llama-server` 를 `PATH` 에 두거나, 설정 파일에 경로를
  적는다([설정](#설정)).
- 한글 글꼴. Ubuntu 에는 이미 있다. 없으면 `sudo apt install fonts-noto-cjk`.

[Releases](https://github.com/desafin/Kikoeru/releases)에서 `kikoeru-<버전>-x86_64-linux.tar.gz` 를
받은 뒤:

```sh
tar xzf kikoeru-<버전>-x86_64-linux.tar.gz
cd kikoeru-<버전>
./kikoeru
```

릴리스 빌드는 glibc 2.39 이상(Ubuntu 24.04 이상)과 시스템의 PipeWire·Vulkan 라이브러리
(`libpipewire-0.3`, `libvulkan1`)가 필요하다. 라이브러리는 데스크톱으로 설치한 시스템에 이미 있다.

### Windows

- `llama-server`: 터미널에서 `winget install llama.cpp`. 또는 llama.cpp 릴리스의 빌드를 받아 Kikoeru 의
  폴더(`kikoeru.exe` 옆)나 `PATH` 에 있는 폴더에 푼다.
- Vulkan 을 지원하는 그래픽 드라이버. NVIDIA, AMD, Intel 의 드라이버가 그렇다. `vulkan-1.dll` 을 까는 것이
  드라이버이고, 이 파일이 없으면 Kikoeru 는 뜨지 않는다.
- Microsoft Visual C++ 재배포 가능 패키지(x64). 대부분의 PC 에 이미 있다. `VCRUNTIME140.dll` 이나
  `MSVCP140.dll` 이 없다고 나오면 <https://aka.ms/vs/17/release/vc_redist.x64.exe> 를 설치한다.

[Releases](https://github.com/desafin/Kikoeru/releases)에서 `kikoeru-<버전>-x86_64-windows.zip` 을 받아
압축을 풀고, `kikoeru-<버전>` 폴더의 `kikoeru.exe` 를 실행한다. `DirectML.dll` 은 그 옆에 그대로 둔다.
프로그램에 서명이 없어서, 내려받은 파일을 처음 실행할 때 Windows 가 물어볼 수 있다("Windows의 PC 보호":
**추가 정보** → **실행**).

릴리스 빌드는 Windows 10 버전 2004 이상 또는 Windows 11 이 필요하다.

## 첫 5분

창이 둘 열린다. 제어 창과, 화면 아래쪽에 자막이 나오는 투명한 창이다. 인터페이스는 시스템 언어가 한국어면
한국어로, 아니면 영어로 나오고, 제어 창의 **메뉴 언어** (**Menu language**) 에서 바꿀 수 있다. 아래의
이름은 한국어 화면의 것이다.

<img src="docs/images/controls.png" width="380" alt="듣는 중인 제어 창">

1. **시작하기**: **시작** 을 누른다. 처음에는 모델을 받는다. 버튼 옆에 진행 상황이 나온다. **듣는 중** 이
   되면 영상을 튼다.
2. **읽기**: 한 문장이 끝나면 곧 한국어 자막이 화면 아래쪽에, 무엇이 떠 있든 그 위에 나온다. **기록**
   아래에는 지금까지 나온 말이 모두 남는다.
3. **아무것도 안 나오면**: 버튼 옆의 막대가 들어오는 소리의 크기다. 영상이 나오는데도 비어 있으면
   **들을 소리** 에서 다른 장치를 고른다. 컴퓨터에서 나는 소리는 출력 장치, 그 밖에는 마이크다.
4. **속도와 품질 고르기**: **프로필** 은 `fast`, `quality`, `max` 가운데 고른다([프로필](#프로필)).
   언어를 잘못 알아들으면 **음성 언어** 에서 정해 준다.
5. **자막 다듬기**: **자막 위치 옮기기** 를 켜고 상자를 원하는 곳으로 끈 뒤 다시 끈다. 슬라이더로 글자 크기,
   폭, 글자 뒤의 배경, 줄 수, 한 줄이 남아 있는 시간을 정한다. **원문도 표시** 를 켜면 번역 위에 원문이
   나온다.

세션마다 글 파일도 남는다. `문서/Kikoeru` 의 `kikoeru_<날짜>_<시각>.txt` 다(**로그 폴더** 가 그 폴더를
연다).

## 주요 기능

- **컴퓨터에서 나는 모든 소리**: 출력 장치의 소리를 직접 받으므로 어떤 플레이어와 브라우저에서도 되고,
  마이크도 된다. 브라우저에 설치하는 것은 없다.
- **화면 위의 자막**: 다른 창 위에 머무는 투명한 창. 클릭은 그 아래로 지나간다.
- **남는 기록**: 문장마다 시각과 번역을 글 파일로 남긴다.
- **속도 또는 품질**: 프로필이 모델과, 문장이 끝나기를 얼마나 기다릴지를 정한다. 번역할 때 앞 문장들을 함께
  넘기므로 대명사와 용어가 흔들리지 않는다.
- **내 용어**: 늘 같은 말로 옮겨야 하는 낱말의 용어집.
- **모델은 설정이다**: 다른 Whisper 모델, 다른 번역 모델, 이미 돌리고 있는 서버(Ollama, LM Studio)는
  설정 파일 몇 줄이면 붙는다([설정](#설정)).
- **스크립트로 다루기**: 같은 자막을 터미널로 보고(`kikoeru run`), 떠 있는 창을 명령으로 시작·정지하고
  화면을 찍는다([명령줄](#명령줄)).

## 프로필

| 프로필 | 인식 | 번역 | 동작 | 그래픽 메모리 |
|---|---|---|---|---|
| `fast` | Whisper large-v3-turbo(압축판) | Gemma 3 4B | 짧은 쉼에서 끊고, 말하는 동안 원문을 먼저 보인다. 가장 빠르다 | 약 5GB |
| `quality`(기본) | Whisper large-v3-turbo | Gemma 3 4B | 문장이 끝나기를 기다리고, 앞의 네 문장과 함께 번역한다 | 약 6GB |
| `max` | Whisper large-v3-turbo | Gemma 3 12B | `quality` 에 더 큰 번역 모델 | 12GB 이상의 카드 |

GeForce RTX 3080 에서 한 문장에 드는 시간은 `fast` 가 인식 약 0.3초·번역 0.1~0.4초, `quality` 가 각각
약 0.6초다. 말이 멈춘 때부터 잰 값이다. 그래픽 메모리가 프로필이 요구하는 것보다 모자라면 번역 모델의 일부가
프로세서에서 돌아 자막이 밀린다.

## 설정

창에서 고른 것은 저절로 저장된다. 나머지는 모두 `~/.config/kikoeru/config.toml`, Windows 에서는
`%APPDATA%\kikoeru\config.toml` 에 있다(**설정 파일** 이 연다). 이 파일은 내장 설정 위에 덮이므로 바꾸는
것만 적으면 된다. 내장 설정 전체는 `kikoeru default-config` 가 주석과 함께 보여 준다.

```toml
profile = "fast"            # 처음에 고르는 프로필
target_language = "ko"      # 번역할 언어

# 늘 같은 말로 옮길 용어
[glossary]
"fine-tuning" = "파인튜닝"

# 다른 번역 모델: Hugging Face 의 GGUF 모델이면 무엇이든
[translator.my-model]
engine = "llama-server"
model = "hf:<소유자>/<저장소>/<파일>.gguf"
# binary = "/opt/llama.cpp/llama-server"   # llama-server 가 PATH 에 없을 때

# 또는 직접 돌리는 서버(Ollama, LM Studio, vLLM)
[translator.ollama]
engine = "openai-compat"
base_url = "http://127.0.0.1:11434/v1"
model = "gemma3:12b"

# 그것을 쓰는 내 프로필
[profiles.mine]
description = "Turbo with my model"
stt = "whisper-turbo"
translator = "my-model"
```

`hf:<소유자>/<저장소>/<파일>` 이나 `https://` 주소로 적은 모델은 처음 쓸 때
`~/.local/share/kikoeru/models`, Windows 에서는 `%LOCALAPPDATA%\kikoeru\models` 에 받는다. 경로로 적으면
그 파일을 그대로 쓴다. Windows 의 경로는 작은따옴표로 적는다. 그 안에서는 역슬래시가 그대로 역슬래시다:
`binary = 'C:\llama.cpp\llama-server.exe'`.

## 명령줄

| 명령 | |
|---|---|
| `kikoeru` | 창을 연다. `--start` 를 붙이면 곧바로 듣기 시작한다 |
| `kikoeru run` | 창 없이 터미널에 자막을 낸다. `-p <프로필>`, `-l <언어>`, `--no-translate`, `--no-log` |
| `kikoeru run -i talk.wav` | 소리 대신 WAV 파일을 읽는다. `--realtime` 은 제 속도로 튼다 |
| `kikoeru profiles` | 설정에 있는 프로필과 모델 목록 |
| `kikoeru devices` | 들을 수 있는 장치와, 각 장치를 고르는 설정 |
| `kikoeru default-config` | 내장 설정을 출력한다 |
| `kikoeru remote status` | 떠 있는 창이 무엇을 하는 중인지 알려 준다 |
| `kikoeru remote start` / `stop` / `quit` | 듣기를 시작·정지하거나 창을 닫는다 |
| `kikoeru remote screenshot [폴더]` | 두 창의 모습을 그림으로 저장하고 파일 경로를 출력한다 |

어느 명령에나 `--config <파일>` 로 다른 설정 파일을 쓸 수 있다. Windows 에서는 Kikoeru 의 폴더에서 연
터미널에 `.\kikoeru devices` 처럼 친다.

## 구조

소리는 네 단계를 거친다. 오디오 소스, 흐름을 문장으로 끊는 음성 감지기, 음성 인식기, 번역기다. 단계마다
`crates/core` 에 트레이트가 있다. 그 결과는 이벤트의 흐름이고, 창과 터미널과 로그가 각자 그것을 읽는다.

| 크레이트 | |
|---|---|
| `crates/core` | 단계 트레이트, 문장 끊기, 파이프라인, 설정. 모델에 대해서는 모른다 |
| `crates/engines` | 실제 단계들: PipeWire(Linux)·WASAPI(Windows)·WAV 입력, Silero VAD, whisper.cpp, `llama-server` 와 OpenAI 호환 번역기, 모델 내려받기 |
| `crates/app` | 창과 명령줄 |

새 백엔드는 트레이트 하나를 구현하고 `crates/engines/src/lib.rs` 에 이름을 등록한다. 그러면 설정 파일에서
`engine = "..."` 로 쓸 수 있다. 그 밖에 바꿀 곳은 없다.

## 소스에서 빌드

Ubuntu 24.04 이상에서, [rustup](https://rustup.rs) 이 깔려 있으면(Rust 버전은 `rust-toolchain.toml` 을
따른다):

```sh
sudo apt install build-essential cmake pkg-config libclang-dev libpipewire-0.3-dev libvulkan-dev glslc
cargo build --release
./target/release/kikoeru
```

Windows 에서는 Visual Studio 2022 나 그 Build Tools("C++를 사용한 데스크톱 개발"), CMake,
[rustup](https://rustup.rs), [Vulkan SDK](https://vulkan.lunarg.com/sdk/home) 1.4.313.2 가 깔려 있으면,
PowerShell 에서:

```powershell
$env:CARGO_TARGET_DIR = "C:\kt"
cargo build --release
C:\kt\release\kikoeru.exe
```

빌드 폴더를 짧게 잡는 것은 whisper.cpp 의 빌드가 Windows 의 경로 길이 제한(260자)에 걸리지 않게 하기
위해서다. Vulkan SDK 는 당분간 저 옛 버전이어야 한다. 최신 버전(1.4.370.0)의 셰이더 컴파일러는
whisper.cpp 의 셰이더 하나를 받아들이지 않는다. 그 까닭과 도구마다 무엇에 쓰이는지는
[`packaging/build-deps-windows.txt`](packaging/build-deps-windows.txt) 에 있고,
`packaging/setup-build-env.sh` 는 CI 가 쓰는 Vulkan SDK 를 깐다. 스크립트는 Git for Windows 에 딸린
Git Bash 에서 돌린다.

기본 빌드는 Vulkan 으로 그래픽 카드를 쓴다. NVIDIA, AMD, Intel 드라이버에서 된다.
`cargo build --release --no-default-features` 는 프로세서만 쓰는 빌드, `--no-default-features --features cuda`
는 NVIDIA CUDA 빌드다(CUDA 툴킷이 필요하고, CI 에서는 빌드하지 않는다). `scripts/check.sh` 는 CI 와 같은
것(형식, 린트, 테스트)을 돌린다. 릴리스를 내는 방법은 [`docs/RELEASING.md`](docs/RELEASING.md) 에 있다.

## 알려진 한계

- x64 의 Linux 와 Windows 만 지원한다. Ubuntu 26.04 의 GNOME Wayland 에서 개발했고, 다른 데스크톱은
  확인하지 않았다. Windows 판은 새로 생긴 것이라 써 본 정도가 훨씬 적다.
- Linux 에서 창은 XWayland(X11)로 뜬다. Wayland 는 프로그램이 다른 창 위에 머물거나 뜰 자리를 정할 방법을
  주지 않기 때문이다. 전체 화면 영상 위에도 자막이 남는지는 데스크톱에 달려 있다.
- Windows 에서 탐색기로 실행하면 콘솔 창이 잠깐 떴다 사라진다.
- 인터페이스는 한국어와 영어다. 모델을 불러오는 동안의 진행 문구와 오류 문구는 어느 쪽에서나 영어로 나온다.
- 자막은 말보다 1초 넘게 늦다. 말이 멈춘 뒤에 그 문장을 번역한다.
- 기본 번역 모델은 작다. 큰 모델보다 이름과 끊긴 문장을 자주 틀린다.
- `llama-server` 는 따로 설치해야 한다.
- 스크린샷에는 Kikoeru 의 창만 찍힌다. 자막 뒤의 영상은 찍히지 않는다.

## 라이선스와 참고 자료

AGPL-3.0-or-later. 실행 파일에 들어 있는 것은 [`LICENSE`](LICENSE)와
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md)를 참고한다. 모델은 Kikoeru 에 들어 있지 않다. 각
배포처에서 받으며 저마다의 조건을 따른다(Whisper: MIT, Gemma: Google 의 Gemma Terms of Use).

스크린샷의 음성은 존 F. 케네디의 취임 연설로, 저작권이 없는 자료다.
