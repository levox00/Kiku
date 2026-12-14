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
  <strong>日本語</strong> ·
  <a href="README.ko.md">한국어</a>
</p>

**Discord のボイスチャンネルでローカル AI と会話できます。** Kiku Discord Studio は Windows PC 上で音声を認識し、返答を作って読み上げます。最初の通話にアバターやカメラは不要です。

**[はじめに](#はじめに)** · [セットアップと更新](../../docs/STUDIO.md#getting-started) · [モデルと音声](../../VOICE-MODELS.md) · [画面ガイド](../../docs/STUDIO.md#desktop-tour) · [リリース](https://github.com/levox00/Kiku/releases/latest)

> **初めての通話**
>
> 設定後にボイスチャンネルに入り、`/join` を入力します。英語で「What is two plus two?」と聞くと、チャンネルに Kiku の返答が流れます。`/leave` で切断します。

[![サンプルデータで通話操作、音声処理の 3 段階、GPU メモリを示す概要画面。](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*サンプルデータで通話操作、音声処理の 3 段階、GPU メモリを示す概要画面。*

## はじめに

64 ビット版 Windows 10 または 11、最新の Vulkan ドライバーを備えた NVIDIA 製単体 GPU、Git、Rust、MSVC C++ ビルドツールが必要です。モデル用に **9.9 GB**、さらに 2 つの Python 環境と CUDA ライブラリ用の空き容量を確保してください。VoxCPM2 には BF16 対応の CUDA が必要です。

WinGet で Node.js 22.13 以降、FFmpeg、Python 3.12 x64 を導入できます。標準モデルのダウンロードを省くには、インストール前に PowerShell で `$env:KIKU_INSTALL_NERVE='0'` を実行します。[既存環境と他の選択肢](../../docs/STUDIO.md#getting-started)。

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. [Discord 開発者ポータル](https://discord.com/developers/applications)でボットを作成し、`bot` と `applications.commands` を選んで招待します。ボイスチャンネルで **View Channel**、**Connect**、**Speak** を許可します。
2. `KIKU-CONTROL.cmd` を実行し、**Connect Discord** にトークンを貼り付けて **Save and connect** を選びます。複数のサーバーに参加している場合は **Server ID** も入力します。トークンが平文で保存されるため、`.env` は共有しないでください。
3. 新規インストールでは [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve) が選択されます。**Models** で Nemotron 3.5 ASR Streaming 0.6B、Qwen3 0.6B、VoxCPM2 を確認してください。初回はモデルの読み込みに時間がかかります。
4. ボイスチャンネルに入り、`/join` の後に短く話しかけます。Kiku が返答したら `/leave` で終了します。

<details>
<summary>参加した Kiku の声が聞こえないとき</summary>

チャンネルの **Speak** 権限を確認し、モデルの読み込みを待ちます。**Test Center → Voice speed test** でMP3 や FLAC などの短い録音を試してください。[オフラインテスト](../../control/docs/TEST_STUDIO.md)では処理時間が表示され、音声は再生されません。

</details>

## Kiku Nerve

ネイティブ版の Nemotron は 1 人の英語またはドイツ語の発話を認識します。マイクを複数使う場合は **Parakeet v3** を選びます。**Voices** で声の特徴を入力するか、使用許可を得た 1～30 秒の音声を **Reference audio** に指定します。[モデルの設定と更新](../../control/docs/MODELS.md#kiku-nerve-and-upgrades)。

## 応答のしくみ

**Cascade** は音声を文字に起こし、返答を生成して読み上げます。**Duplex** は Haru-4B Q6_K（5.61 GB）などで音声を直接処理します。[音声の選択肢を比較](../../VOICE-MODELS.md)。

[Brain](../../control/docs/LIVE_BRAIN.md) で人物にカーソルを合わせると関連する記憶が表示されます。線をクリックすると両端を確認できます。Kiku はその場の参加者に共有してよい記憶だけを取得します。

<details>
<summary>記憶のグラフ</summary>

[![サンプルデータを表示した Brain。線をクリックすると人物や関連する記憶を開けます。](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## 画面ガイド

アバターを追加するには **Companion → Kiku Waifu** で [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.ja.md) を連携します。通話プレビューはこのタブ内に表示され、カメラは初期状態でオフです。[動きを試す](https://levox00.github.io/Kiku-Waifu/)・[Kiku Waifu で動きを設計する](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.ja.md)。

<details>
<summary>アバターの設定</summary>

[![Kiku Waifu · 画面ガイド](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Discord 連携

まず[チャットとメンション](../../control/docs/DISCORD.md#chat-and-recaps)を試しましょう。[音声モデレーション](../../control/docs/UI.md#voice-moderation)では、認識ミスと権限を確認するまで **Preview only** を有効にしてください。[Studio の機能を見る](../../docs/STUDIO.md#desktop-tour)。

**Discord → Moderation → Rules** でサーバーを選ぶと、ボットの権限を確認できます。**Check permissions** で[権限レポート](../../control/docs/UI.md#actions-and-permissions)を再表示できます。

## ベンチマーク

音声テストは各処理の所要時間を測ります。ローカルの Opus 再生では発話終了から最初の音声フレームが聞こえるまでを測ります。[自分の環境で比較](../../docs/BENCHMARKS.md#compare-on-your-system)。

## コミュニティ

[質問する](https://github.com/levox00/Kiku/discussions/categories/q-a) · [作例を共有](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [アイデア](https://github.com/levox00/Kiku/discussions/categories/ideas) · [不具合報告と機能の提案](https://github.com/levox00/Kiku/issues/new/choose)

試した手順を記載してください。投稿前に認証情報、非公開のファイル、個人情報を取り除いてください。

[サポート](../../SUPPORT.md) · [開発に参加](../../CONTRIBUTING.md) · [行動規範](../../CODE_OF_CONDUCT.md) · [セキュリティ問題の非公開報告](../../SECURITY.md)

本プロジェクトには [PolyForm Noncommercial 1.0.0](../../LICENSE) が適用されます。モデルと外部ランタイムには[個別のライセンス](../../LICENSING.md)があります。

*詳細ガイドは英語またはドイツ語です。画面上の項目名はアプリの表記に合わせています。*
