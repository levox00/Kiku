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
  <strong>繁體中文</strong> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**在 Discord 語音頻道裡與本機 AI 對話。** Kiku Discord Studio 在你的 Windows 電腦上辨識語音、產生並朗讀回覆。首次通話不需要虛擬角色或攝影機。

**[快速入門](#快速入門)** · [安裝與升級](../../docs/STUDIO.md#getting-started) · [模型與語音](../../VOICE-MODELS.md) · [桌面版導覽](../../docs/STUDIO.md#desktop-tour) · [版本](https://github.com/levox00/Kiku/releases/latest)

> **首次通話**
>
> 設定完成後，加入語音頻道並輸入 `/join`。用英語問一句「What is two plus two?」，應該就能在頻道裡聽到 Kiku 的回答。輸入 `/leave` 結束通話。

[![使用範例資料的總覽畫面，顯示通話控制項、語音處理的三個階段和顯示記憶體用量。](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*使用範例資料的總覽畫面，顯示通話控制項、語音處理的三個階段和顯示記憶體用量。*

## 快速入門

需要 64 位元的 Windows 10 或 11、安裝新版 Vulkan 驅動程式的 NVIDIA 獨立顯示卡、Git、Rust 和 MSVC C++ 建置工具。請為模型預留 **9.9 GB**，並為兩個 Python 環境和 CUDA 函式庫預留額外空間。VoxCPM2 需要 CUDA 支援 BF16。

安裝程式可透過 WinGet 安裝 Node.js 22.13 以上版本、FFmpeg 和 Python 3.12 x64。若要略過預設模型下載，請在安裝前先在 PowerShell 執行 `$env:KIKU_INSTALL_NERVE='0'`。[既有安裝與其他方案](../../docs/STUDIO.md#getting-started)。

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. 在 [Discord 開發者入口網站](https://discord.com/developers/applications)建立機器人，邀請時勾選 `bot` 和 `applications.commands`。在語音頻道中授予 **View Channel**、**Connect** 和 **Speak** 權限。
2. 執行 `KIKU-CONTROL.cmd`，在 **Connect Discord** 貼上權杖，選擇 **Save and connect**。若機器人加入了多個伺服器，請填寫 **Server ID**。權杖以明文儲存在 `.env`，請勿分享該檔案。
3. 全新安裝預設採用 [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve)。在 **Models** 確認三個階段分別選用 Nemotron 3.5 ASR Streaming 0.6B、Qwen3 0.6B 和 VoxCPM2。第一次回覆需要等待模型載入。
4. 加入語音頻道，輸入 `/join` 並說一句簡短的話。等 Kiku 回覆後輸入 `/leave`。

<details>
<summary>機器人已進入頻道卻沒有聲音</summary>

確認頻道的 **Speak** 權限並等候模型載入。在 **Test Center → Voice speed test** 開啟一段簡短的錄音，例如 MP3 或 FLAC 檔案。[離線測試](../../control/docs/TEST_STUDIO.md)只顯示各階段耗時，不會播放聲音。

</details>

## Kiku Nerve

原生 Nemotron 能辨識一位說話者的英語或德語。使用多支麥克風時，請選擇 **Parakeet v3**。在 **Voices** 描述想要的聲音，或在 **Reference audio** 使用一段長度為 1 至 30 秒且已取得使用授權的錄音。[模型設定與升級](../../control/docs/MODELS.md#kiku-nerve-and-upgrades)。

## 回覆的產生過程

**Cascade** 先將語音轉成文字，再產生回覆並朗讀。**Duplex** 使用 Haru-4B Q6_K（5.61 GB）等模型直接處理音訊。[比較語音選項](../../VOICE-MODELS.md)。

在 [Brain](../../control/docs/LIVE_BRAIN.md) 中將滑鼠游標移到人物上即可查看相關記憶。按一下連線就能查看兩端。Kiku 只會擷取在場聽眾有權得知的記憶。

<details>
<summary>記憶圖譜</summary>

[![Brain 中的範例資料。按一下連線即可查看人物或相關記憶。](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## 桌面版導覽

若要加入虛擬角色，請在 **Companion → Kiku Waifu** 連結 [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.zh-TW.md)。通話預覽只會顯示在該分頁，攝影機預設關閉。[體驗動作範例](https://levox00.github.io/Kiku-Waifu/)或[用 Kiku Waifu 規劃動作](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.zh-TW.md)。

<details>
<summary>設定虛擬角色</summary>

[![Kiku Waifu · 桌面版導覽](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Discord 整合

先試試[聊天和提及](../../control/docs/DISCORD.md#chat-and-recaps)。設定[語音管理規則](../../control/docs/UI.md#voice-moderation)時，請先保持 **Preview only** 開啟，檢查辨識錯誤和權限。[探索 Studio](../../docs/STUDIO.md#desktop-tour)。

在 **Discord → Moderation → Rules** 選擇伺服器，查看機器人的權限。按 **Check permissions** 即可重新開啟[權限報告](../../control/docs/UI.md#actions-and-permissions)。

## 效能測試

語音測速會記錄各階段耗時。本機 Opus 重播測量從說話結束到聽見第一個音訊影格的延遲。[在自己的電腦上比較結果](../../docs/BENCHMARKS.md#compare-on-your-system)。

## 社群

[提問](https://github.com/levox00/Kiku/discussions/categories/q-a) · [分享範例](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [討論想法](https://github.com/levox00/Kiku/discussions/categories/ideas) · [回報問題或建議功能](https://github.com/levox00/Kiku/issues/new/choose)

請說明你試過的步驟。發佈前請移除登入憑證、私人檔案及個人資料。

[取得協助](../../SUPPORT.md) · [參與貢獻](../../CONTRIBUTING.md) · [行為準則](../../CODE_OF_CONDUCT.md) · [私下回報資安問題](../../SECURITY.md)

本專案採用 [PolyForm Noncommercial 1.0.0](../../LICENSE) 授權。模型和外部執行環境適用[各自的授權條款](../../LICENSING.md)。

*詳細指南為英文或德文，介面名稱與應用程式中的文字一致。*
