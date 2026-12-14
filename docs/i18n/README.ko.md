<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <strong>한국어</strong>
</p>

**Discord 음성 채널에서 로컬 AI와 대화하세요.** Kiku Discord Studio가 Windows PC에서 음성을 인식하고 답변을 만들어 읽어 줍니다. 첫 통화에 아바타나 카메라는 필요 없습니다.

**[시작하기](#시작하기)** · [설치 및 업데이트](../../docs/STUDIO.md#getting-started) · [모델과 음성](../../VOICE-MODELS.md) · [화면 둘러보기](../../docs/STUDIO.md#desktop-tour) · [릴리스](https://github.com/levox00/Kiku/releases/latest)

> **첫 통화**
>
> 설정을 마치고 음성 채널에 들어가 `/join`을 입력하세요. 영어로 “What is two plus two?”라고 물으면 채널에서 Kiku의 답변이 들립니다. `/leave`로 종료하세요.

[![예시 데이터로 통화 제어, 음성 처리 세 단계와 GPU 메모리를 보여 주는 개요 화면.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*예시 데이터로 통화 제어, 음성 처리 세 단계와 GPU 메모리를 보여 주는 개요 화면.*

## 시작하기

64비트 Windows 10 또는 11, 최신 Vulkan 드라이버를 설치한 NVIDIA 외장 GPU, Git, Rust, MSVC C++ 빌드 도구가 필요합니다. 모델용 **9.9 GB**와 Python 환경 두 개 및 CUDA 라이브러리를 위한 추가 공간을 확보하세요. VoxCPM2는 BF16을 지원하는 CUDA가 필요합니다.

설치 프로그램은 WinGet으로 Node.js 22.13 이상, FFmpeg, Python 3.12 x64를 설치할 수 있습니다. 기본 모델 다운로드를 건너뛰려면 설치 전에 PowerShell에서 `$env:KIKU_INSTALL_NERVE='0'`을 실행하세요. [기존 설치와 다른 구성](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. [Discord 개발자 포털](https://discord.com/developers/applications)에서 봇을 만들고 `bot`과 `applications.commands`를 선택해 초대하세요. 음성 채널에서 **View Channel**, **Connect**, **Speak** 권한을 주세요.
2. `KIKU-CONTROL.cmd`를 실행하고 **Connect Discord**에 토큰을 붙여 넣은 뒤 **Save and connect**를 선택하세요. 봇이 여러 서버에 있다면 **Server ID**도 입력하세요. `.env`에는 토큰이 평문으로 저장되므로 공유하지 마세요.
3. 새로 설치하면 [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve)가 기본값입니다. **Models**에서 Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B, VoxCPM2가 선택됐는지 확인하세요. 처음에는 모델을 불러오느라 답변이 늦어질 수 있습니다.
4. 음성 채널에 들어가 `/join`을 입력하고 짧게 말하세요. Kiku가 답하면 `/leave`로 종료하세요.

<details>
<summary>채널에 들어온 Kiku가 말하지 않을 때</summary>

채널의 **Speak** 권한을 확인하고 모델이 모두 로드될 때까지 기다리세요. **Test Center → Voice speed test**에서 MP3나 FLAC 같은 짧은 녹음 파일을 사용해 보세요. [오프라인 테스트](../../control/docs/TEST_STUDIO.md)는 소리를 재생하지 않고 처리 시간만 표시합니다.

</details>

## Kiku Nerve

기본 Nemotron은 한 사람의 영어 또는 독일어 음성을 인식합니다. 마이크가 여러 개면 **Parakeet v3**를 선택하세요. **Voices**에 원하는 목소리를 설명하거나 **Reference audio**에 사용 허가를 받은 1~30초 길이의 녹음을 지정하세요. [모델 설정과 업데이트](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## 답변이 만들어지는 과정

**Cascade**는 음성을 글로 옮긴 뒤 답변을 생성해 읽어 줍니다. **Duplex**는 Haru-4B Q6_K(5.61 GB) 등의 모델로 오디오를 직접 처리합니다. [음성 옵션 비교](../../VOICE-MODELS.md).

[Brain](../../control/docs/LIVE_BRAIN.md)에서 인물에 마우스를 올리면 연결된 기억이 보입니다. 선을 누르면 양쪽 항목이 표시됩니다. Kiku는 현재 참여자에게 공유가 허용된 기억만 불러옵니다.

<details>
<summary>기억 그래프</summary>

[![예시 데이터가 표시된 Brain 화면. 연결선을 누르면 인물이나 관련 기억을 볼 수 있습니다.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## 화면 둘러보기

**Companion → Kiku Waifu**에서 [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.ko.md)를 연결해 아바타를 추가하세요. 통화 미리보기는 이 탭 안에만 표시되며 카메라는 처음에 꺼져 있습니다. [동작 체험](https://levox00.github.io/Kiku-Waifu/) 또는 [Kiku Waifu로 동작 설계](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.ko.md).

<details>
<summary>아바타 설정</summary>

[![Kiku Waifu · 화면 둘러보기](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Discord 연동

먼저 [채팅과 멘션](../../control/docs/DISCORD.md#chat-and-recaps)을 사용해 보세요. [음성 관리 규칙](../../control/docs/UI.md#voice-moderation)의 인식 오류와 권한을 확인하는 동안 **Preview only**를 켜 두세요. [Studio 살펴보기](../../docs/STUDIO.md#desktop-tour).

**Discord → Moderation → Rules**에서 서버를 선택하면 봇의 권한을 확인할 수 있습니다. **Check permissions**를 누르면 [권한 보고서](../../control/docs/UI.md#actions-and-permissions)가 다시 열립니다.

## 성능 측정

음성 테스트는 단계별 소요 시간을 측정합니다. 로컬 Opus 재생은 발화가 끝난 시점부터 첫 오디오 프레임이 들릴 때까지의 지연을 측정합니다. [내 PC에서 비교](../../docs/BENCHMARKS.md#compare-on-your-system).

## 커뮤니티

[질문하기](https://github.com/levox00/Kiku/discussions/categories/q-a) · [예제 공유](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [아이디어](https://github.com/levox00/Kiku/discussions/categories/ideas) · [버그 신고 및 기능 제안](https://github.com/levox00/Kiku/issues/new/choose)

시도한 단계를 적어 주세요. 게시 전에 인증 정보, 비공개 파일, 개인 정보를 삭제하세요.

[도움말](../../SUPPORT.md) · [기여하기](../../CONTRIBUTING.md) · [행동 강령](../../CODE_OF_CONDUCT.md) · [보안 문제 비공개 신고](../../SECURITY.md)

프로젝트에는 [PolyForm Noncommercial 1.0.0](../../LICENSE)이 적용됩니다. 모델과 외부 런타임에는 [별도 라이선스](../../LICENSING.md)가 있습니다.

*상세 안내서는 영어 또는 독일어로 제공됩니다. 메뉴와 버튼 이름은 앱의 표기를 따릅니다.*
