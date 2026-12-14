<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <strong>简体中文</strong> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**在 Discord 语音频道里与本地 AI 对话。** Kiku Discord Studio 在你的 Windows 电脑上识别语音、生成并朗读回复。第一次通话无需虚拟形象或摄像头。

**[快速开始](#快速开始)** · [安装与升级](../../docs/STUDIO.md#getting-started) · [模型与声音](../../VOICE-MODELS.md) · [桌面应用导览](../../docs/STUDIO.md#desktop-tour) · [版本](https://github.com/levox00/Kiku/releases/latest)

> **首次通话**
>
> 设置完成后，加入语音频道并输入 `/join`。用英语问一句“What is two plus two?”，你应该能在频道里听到 Kiku 的回答。输入 `/leave` 结束通话。

[![使用示例数据的概览页，显示通话控件、语音处理的三个阶段和显存用量。](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*使用示例数据的概览页，显示通话控件、语音处理的三个阶段和显存用量。*

## 快速开始

需要 64 位 Windows 10 或 11、安装新版 Vulkan 驱动的 NVIDIA 独立显卡、Git、Rust 和 MSVC C++ 生成工具。请为模型预留 **9.9 GB**，并为两个 Python 环境和 CUDA 库预留额外空间。VoxCPM2 要求 CUDA 支持 BF16。

安装程序可通过 WinGet 安装 Node.js 22.13 或更高版本、FFmpeg 和 Python 3.12 x64。如需跳过默认模型下载，请在安装前在 PowerShell 中执行 `$env:KIKU_INSTALL_NERVE='0'`。[已有安装和其他方案](../../docs/STUDIO.md#getting-started)。

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. 在 [Discord 开发者门户](https://discord.com/developers/applications)创建机器人，邀请时选择 `bot` 和 `applications.commands`。在语音频道中授予 **View Channel**、**Connect** 和 **Speak** 权限。
2. 运行 `KIKU-CONTROL.cmd`，在 **Connect Discord** 中粘贴令牌，选择 **Save and connect**。如果机器人加入了多个服务器，请填写 **Server ID**。令牌以明文保存在 `.env` 中，请勿分享该文件。
3. 全新安装默认使用 [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve)。在 **Models** 中确认三个阶段分别选用了 Nemotron 3.5 ASR Streaming 0.6B、Qwen3 0.6B 和 VoxCPM2。首次回复需要等待模型加载。
4. 加入语音频道，输入 `/join`，说一句简短的话。等 Kiku 回复后输入 `/leave`。

<details>
<summary>机器人已进入频道却没有声音</summary>

检查频道的 **Speak** 权限，等待模型加载完成。在 **Test Center → Voice speed test** 中打开一段简短的录音，例如 MP3 或 FLAC 文件。[离线测试](../../control/docs/TEST_STUDIO.md)只显示各阶段耗时，不会播放声音。

</details>

## Kiku Nerve

原生 Nemotron 可以识别一名说话者的英语或德语。使用多个麦克风时，请选择 **Parakeet v3**。在 **Voices** 中描述所需的声音，或在 **Reference audio** 中使用一段你有权使用的 1 至 30 秒录音。[模型设置与升级](../../control/docs/MODELS.md#kiku-nerve-and-upgrades)。

## 回复的生成过程

**Cascade** 先把语音转成文字，再生成并朗读回复。**Duplex** 使用 Haru-4B Q6_K（5.61 GB）等模型直接处理音频。[比较语音方案](../../VOICE-MODELS.md)。

在 [Brain](../../control/docs/LIVE_BRAIN.md) 中将鼠标悬停在人物上可查看关联记忆。点击连线可查看两端。Kiku 只会检索当前听众有权获知的记忆。

<details>
<summary>记忆图谱</summary>

[![Brain 中的示例数据。点击连线可以查看人物或关联的记忆。](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## 桌面应用导览

要添加虚拟形象，请在 **Companion → Kiku Waifu** 中关联 [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.zh-CN.md)。通话预览只在该标签页内显示，摄像头默认关闭。[体验动作示例](https://levox00.github.io/Kiku-Waifu/)或[用 Kiku Waifu 设计动作](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.zh-CN.md)。

<details>
<summary>设置虚拟形象</summary>

[![Kiku Waifu · 桌面应用导览](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Discord 集成

先试试[聊天和提及](../../control/docs/DISCORD.md#chat-and-recaps)。设置[语音管理规则](../../control/docs/UI.md#voice-moderation)时，请保持 **Preview only** 开启，先检查识别错误和权限。[了解 Studio](../../docs/STUDIO.md#desktop-tour)。

在 **Discord → Moderation → Rules** 中选择服务器，查看机器人的权限。点击 **Check permissions** 可以重新打开[权限报告](../../control/docs/UI.md#actions-and-permissions)。

## 性能测试

语音测速会记录每个阶段的耗时。本地 Opus 回放测量从说话结束到听见第一帧音频的延迟。[在自己的电脑上比较结果](../../docs/BENCHMARKS.md#compare-on-your-system)。

## 社区

[提问](https://github.com/levox00/Kiku/discussions/categories/q-a) · [分享示例](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [讨论想法](https://github.com/levox00/Kiku/discussions/categories/ideas) · [报告问题或建议功能](https://github.com/levox00/Kiku/issues/new/choose)

请写明你尝试过的步骤。发布前请删除凭据、私人文件和个人信息。

[获取帮助](../../SUPPORT.md) · [参与贡献](../../CONTRIBUTING.md) · [行为准则](../../CODE_OF_CONDUCT.md) · [私下报告安全问题](../../SECURITY.md)

本项目采用 [PolyForm Noncommercial 1.0.0](../../LICENSE) 许可证。模型和外部运行环境适用[各自的许可条款](../../LICENSING.md)。

*详细指南为英文或德文，界面名称与应用中的文字一致。*
