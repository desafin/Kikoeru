# 릴리스 내기

Kikoeru 의 릴리스는 GitHub Actions 가 만든다. 태그 `v<버전>` 을 올리면 `.github/workflows/release.yml` 이
빌드하고, 묶음을 GitHub Releases 에 올린다. 워크플로는 아래의 스크립트를 부르기만 하므로, 로컬에서 같은
스크립트를 돌려 보는 것이 곧 워크플로의 확인이다.

릴리스 워크플로는 게이트(fmt, clippy, 테스트)를 다시 돌리지 않는다. 그것은 main 에 들어간 커밋마다
CI(`ci.yml`)가 돌리고, 릴리스의 `ci-passed` 작업(`scripts/wait-for-ci.sh`)이 태그된 커밋의 main CI 실행을
기다려 통과했을 때만 `publish` 가 돈다. 그래서 태그는 **main 에 있는 커밋**에 붙인다.

## 1. 받는 파일과 지원 범위

| 파일 | 내용 |
|---|---|
| `kikoeru-<버전>-x86_64-linux.tar.gz` | `kikoeru-<버전>/` 아래 `kikoeru`(strip 한 실행 파일), `LICENSE`, `README.md`, `README.ko.md`, `CHANGELOG.md`, `THIRD-PARTY-NOTICES.md` |
| `kikoeru-<버전>-x86_64-windows.zip` | `kikoeru-<버전>/` 아래 `kikoeru.exe`, `DirectML.dll`, 그리고 위와 같은 문서들 |
| `SHA256SUMS` | 두 묶음의 SHA-256 |

- **x86_64 의 Linux 와 Windows.** Linux 묶음은 GitHub 의 `ubuntu-24.04` 러너에서 빌드하므로 glibc 2.39
  이상, 즉 **Ubuntu 24.04 이상**(그와 같거나 새 glibc 의 배포판)에서 돈다. 개발 머신(Ubuntu 26.04,
  glibc 2.43)에서 빌드한 실행 파일은 24.04 에서 돌지 않는다. 그래서 남에게 줄 묶음은 반드시 러너에서 만든다.
  Windows 묶음은 `windows-2025` 러너에서 Visual C++(MSVC)로 빌드하고, **Windows 10 버전 2004 이상과
  Windows 11** 에서 돈다.
- 기본 기능(Vulkan)으로 빌드한다. 모델과 `llama-server` 는 묶음에 넣지 않는다.
- **AVX2 를 지원하는 프로세서**(대개 2013년 이후)가 있어야 한다. whisper.cpp 는 그냥 두면 빌드하는 머신의
  프로세서에 맞춰(`-march=native`, Visual C++ 에서는 시험 프로그램이 찾아낸 대로 AVX-512 까지) 컴파일되어,
  다른 프로세서에서는 돌지 않을 수 있다. `scripts/package.sh` 는 이를 끄고(`GGML_NATIVE=OFF`) 명령어 집합을
  직접 정한 뒤(SSE4.2, AVX, AVX2, BMI2, FMA, F16C), whisper.cpp 가 실제로 그렇게 설정됐는지 CMake 캐시에서
  확인한다. cargo 는 이 변수가 바뀌어도 다시 빌드하지 않으므로 묶음용 빌드는 평소의 `target/release` 가 아닌
  `target/package` 에서 한다.

### 실행 파일이 쓰는 라이브러리

**Linux.** 실행 파일이 직접 링크하는 것은 `libc`, `libm`, `libgcc_s`, `libstdc++`, `libpipewire-0.3`,
`libvulkan` 이다. whisper.cpp 와 ONNX Runtime 은 실행 파일 안에 들어 있다. `scripts/package.sh` 는 링크된
라이브러리를 출력하고, 이 목록에 없는 것이 생기면 멈춘다. 그때는 `README.md` 의 요구 사항과 스크립트의 목록을
함께 고친다. 창을 띄울 때는 그 밖에 X11(XWayland), `libxkbcommon`, OpenGL 드라이버를 실행 중에 연다.

**Windows.** whisper.cpp 와 ONNX Runtime 은 역시 실행 파일 안에 들어 있다. `ort-sys` 가 받는 Windows 용
ONNX Runtime 은 DirectML 을 넣고 빌드된 것이라 실행 파일이 `DirectML.dll` 을 찾는다. 빌드가 실행 파일 옆에
놓는 그 DLL 을 묶음에 함께 넣는다. `scripts/package.sh` 는 실행 파일 옆의 DLL 이 `DirectML.dll` 하나가
아니면 멈추고, 묶음의 폴더에서 `kikoeru.exe --version` 을 돌려 본다. 묶음에 넣지 않고 사용자의 PC 에
있어야 하는 것은 `vulkan-1.dll`(그래픽 드라이버가 깐다)과 Visual C++ 런타임(`VCRUNTIME140.dll`,
`MSVCP140.dll` 등. Microsoft Visual C++ 재배포 가능 패키지)이다. Visual Studio 의 `dumpbin` 을 찾으면
스크립트가 실행 파일이 여는 DLL 을 모두 출력하니, `README.md` 의 요구 사항과 맞는지 본다.

## 2. 순서

1. **버전 올리기**: 작업 공간 `Cargo.toml` 의 `[workspace.package] version` 을 고친다(세 크레이트가 따른다).
   `cargo check` 로 `Cargo.lock` 을 갱신한다.
2. **CHANGELOG**: `CHANGELOG.md` 에 `## [<버전>] - YYYY-MM-DD` 절을 쓴다. 아직 날짜가 없는 동안은
   `Unreleased` 로 둔다. 태그로 돌린 워크플로는 날짜가 없으면 멈춘다. 절의 본문이 릴리스 본문이 된다.
   맨 아래의 링크(`[<버전>]: …/releases/tag/v<버전>`)도 더한다.
3. **고지 갱신**: 의존성이 바뀌었으면 `scripts/third-party-notices.sh` 로 `THIRD-PARTY-NOTICES.md` 를 다시
   만든다. CI 가 `--check` 로 확인한다.
4. **게이트**: `scripts/check.sh`.
5. **main 에 넣기**: 릴리스 커밋을 main 에 올린다. main 의 CI 가 그 커밋에서 돈다.
6. **태그**: main 의 그 커밋에 태그를 붙여 올린다. CI 가 끝나기를 기다리지 않아도 된다. 묶음은 CI 와 함께
   만들어지고, `publish` 는 `ci-passed` 가 CI 의 통과를 확인한 뒤에 돈다.

   ```sh
   git switch main && git pull
   git tag -a v0.1.0 -m "Kikoeru 0.1.0"
   git push origin v0.1.0
   ```

7. **워크플로 확인**: GitHub 의 Actions 탭에서 "Release" 가 `build-linux`·`build-windows`·`ci-passed` →
   `publish` 까지 통과했는지, Releases 에 세 파일이 붙었는지 본다. 버전에 `-` 가 들어 있으면(`0.2.0-rc.1`)
   시험판(prerelease)으로 올라간다.

태그와 `Cargo.toml` 의 버전이 다르거나, CHANGELOG 에 그 버전의 절이 없거나 날짜가 없으면 `build-linux` 가
처음에 멈춘다. 잘못 올린 태그는 지우고(`git push origin :refs/tags/v0.1.0`, 릴리스가 생겼으면 그것도) 고친
커밋에 다시 붙인다.

main CI 가 실패하면 `ci-passed` 가 실패하고 릴리스는 만들어지지 않는다. 코드와 상관없는 실패면 CI 실행에서
"Re-run failed jobs" 로 다시 돌리고, 통과하면 Release 실행에서도 "Re-run failed jobs" 를 누른다
(`ci-passed` 와 `publish` 만 다시 돈다). 코드를 고쳐야 하면 태그를 지우고 고친 main 커밋에 다시 붙인다.
태그된 커밋의 CI 통과 여부는 로컬에서도 볼 수 있다: `scripts/wait-for-ci.sh v0.1.0`.

### 손으로 돌리기

Actions 탭의 "Release" → "Run workflow"(`workflow_dispatch`)는 같은 빌드를 하되 릴리스를 만들지 않고, 묶음을
워크플로 산출물(`kikoeru-<버전>-linux` 의 `dist/` 와 `notes/`, `kikoeru-<버전>-windows`)로만 남긴다. 날짜 없는
CHANGELOG 도 받는다. `ci-passed` 는 돌지 않는다. 묶음 만들기(`scripts/package.sh`, `packaging/`,
`release.yml`)를 바꾼 뒤에는 태그 전에 이것으로 시험해 본다.

## 3. 로컬에서 묶음 만들기

```sh
scripts/package.sh
```

`target/package` 에서 릴리스 빌드를 한 뒤 `dist/` 에 그 시스템의 묶음과 `SHA256SUMS` 를 만든다(`dist/` 는
매번 지우고 새로 만든다. git 은 무시한다). 이 머신에서 만든 Linux 묶음은 glibc 2.43 을 요구하므로 남에게 줄 수
없다. 버전은 `packaging/version.sh` 가 `Cargo.toml` 에서 읽는다. 파일 시각은 `SOURCE_DATE_EPOCH`(기본: 마지막
커밋 시각)로 맞추고 Linux 에서는 묶음 안의 순서도 정렬하므로, 같은 실행 파일이면 같은 묶음이 나온다. 묶음에
넣는 Markdown 파일에서 묶음 밖을 가리키는 링크와 그림은 그 버전 태그의 GitHub 주소로 바꾼다.

Windows 에서는 Git Bash 에서 같은 스크립트를 돌린다. 빌드 환경은 `packaging/build-deps-windows.txt` 에
적혀 있고, Vulkan SDK 는 관리자 권한의 Git Bash 에서 `packaging/setup-build-env.sh` 로 깔 수 있다. Windows 는
경로가 260자를 넘으면 멈추는데, cargo 의 빌드 폴더 안에서 CMake 가 whisper.cpp 를 빌드하는 경로가 그만큼
길어진다. 그래서 빌드 폴더를 짧게 잡는다: `CARGO_TARGET_DIR=C:/kt scripts/package.sh`. 워크플로는 체크아웃의
두 단계 위(`D:\a\t`)에서 빌드한다. zip 은 Windows 에 딸린 `tar.exe`(bsdtar)로 만든다.

## 4. 워크플로

| 파일 | 언제 | 하는 일 |
|---|---|---|
| `.github/workflows/ci.yml` | `main` 에 push, PR | Linux 와 Windows 에서 각각 `setup-build-env.sh` → `check.sh`. Linux 에서는 `third-party-notices.sh --check` 도. cargo 캐시는 `Swatinem/rust-cache` |
| `.github/workflows/release.yml` | 태그 `v*`, 손으로 | Linux: 버전·태그·CHANGELOG 확인 → `package.sh` → 고지 확인 → 산출물. Windows: `package.sh` → 산출물. (태그일 때만) main CI 통과를 기다린 뒤 두 묶음의 체크섬을 확인해 `SHA256SUMS` 하나로 합치고 `gh release create` |

빌드에 필요한 것은 한 곳에 적는다. Linux 의 apt 패키지는 `packaging/build-deps.txt`, Windows 의 Vulkan SDK
(버전과 SHA-256)는 `packaging/build-deps-windows.txt` 다. Vulkan SDK 는 일부러 최신이 아니다. 최신 것의
glslc 는 whisper.cpp 1.8.3 의 셰이더를 컴파일하지 못한다(까닭은 그 파일에). `packaging/setup-build-env.sh` 가 그것과
`rust-toolchain.toml` 의 툴체인을 깔고, 두 워크플로가 이 스크립트를 부른다. Windows 러너에는 Visual Studio,
CMake, LLVM, rustup 이 이미 있다. Windows 작업의 단계는 Git Bash(`shell: bash`)로 돈다. 스크립트가 CRLF 로
체크아웃되면 돌지 않으므로 `.gitattributes` 가 줄 끝을 LF 로 고정한다.

`THIRD-PARTY-NOTICES.md` 는 Linux 에서 만들지만 두 실행 파일을 모두 다룬다(`cargo tree --target` 으로 두
시스템의 크레이트를 각각 읽는다).

권한은 최소다. 워크플로 기본은 `contents: read`, 릴리스를 만드는 `publish` 작업만 `contents: write`
(`GITHUB_TOKEN`)다. 릴리스 빌드는 캐시를 쓰지 않고 처음부터 빌드한다. 액션은 주 버전 태그로 고정한다
(`actions/checkout@v7`, `actions/upload-artifact@v7`, `actions/download-artifact@v8`,
`Swatinem/rust-cache@v2`).
