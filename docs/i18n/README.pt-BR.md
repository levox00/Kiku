<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <strong>Português (BR)</strong> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**Converse com uma IA local em um canal de voz do Discord.** O Kiku Discord Studio reconhece sua fala, gera uma resposta e a lê em voz alta no seu PC Windows. Você pode fazer a primeira chamada sem avatar nem câmera.

**[Primeiros passos](#primeiros-passos)** · [Instalação e atualizações](../../docs/STUDIO.md#getting-started) · [Modelos e vozes](../../VOICE-MODELS.md) · [Conheça o aplicativo](../../docs/STUDIO.md#desktop-tour) · [Versão](https://github.com/levox00/Kiku/releases/latest)

> **Primeira chamada**
>
> Após a configuração, entre em um canal de voz e digite `/join`. Pergunte em inglês “What is two plus two?”. Você deve ouvir a resposta da Kiku no canal. Use `/leave` para desconectar.

[![Visão geral com dados de exemplo, controles da chamada, três etapas de voz e memória da GPU.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*Visão geral com dados de exemplo, controles da chamada, três etapas de voz e memória da GPU.*

## Primeiros passos

Use Windows 10 ou 11 de 64 bits, GPU NVIDIA dedicada com driver Vulkan atualizado, Git, Rust e as ferramentas de compilação C++ do MSVC. Reserve **9,9 GB para os modelos** e espaço extra para dois ambientes Python e as bibliotecas CUDA. O VoxCPM2 exige CUDA com suporte a BF16.

O instalador pode usar o WinGet para instalar Node.js 22.13 ou superior, FFmpeg e Python 3.12 x64. Para pular o download dos modelos padrão, execute `$env:KIKU_INSTALL_NERVE='0'` no PowerShell antes da instalação. [Instalações existentes e alternativas](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. Crie um bot no [portal de desenvolvedores do Discord](https://discord.com/developers/applications) e convide-o com os escopos `bot` e `applications.commands`. Conceda **View Channel**, **Connect** e **Speak** no canal de voz.
2. Execute `KIKU-CONTROL.cmd`, cole o token em **Connect Discord** e clique em **Save and connect**. Se o bot estiver em vários servidores, informe o **Server ID**. Não compartilhe o arquivo `.env`, pois ele guarda o token em texto simples.
3. Novas instalações usam o [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve). Confira em **Models** se Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B e VoxCPM2 estão selecionados. A primeira resposta pode demorar enquanto os modelos carregam.
4. Entre no canal de voz, digite `/join` e diga uma frase curta. Após a resposta da Kiku, use `/leave`.

<details>
<summary>A Kiku entra no canal, mas fica em silêncio</summary>

Confira a permissão **Speak** no canal e aguarde o carregamento dos modelos. Teste uma gravação curta, por exemplo em MP3 ou FLAC em **Test Center → Voice speed test**. O [teste offline](../../control/docs/TEST_STUDIO.md) mostra os tempos sem reproduzir o áudio.

</details>

## Kiku Nerve

O Nemotron nativo reconhece uma pessoa falando inglês ou alemão. Para vários microfones, escolha **Parakeet v3**. Em **Voices**, descreva uma voz ou use como **Reference audio** uma gravação autorizada de 1 a 30 segundos. [Configuração e atualização dos modelos](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## Como o bot responde

O modo **Cascade** transcreve a fala, gera uma resposta e a lê em voz alta. O **Duplex** processa áudio diretamente com modelos como Haru-4B Q6_K (5,61 GB). [Comparar opções de voz](../../VOICE-MODELS.md).

No [Brain](../../control/docs/LIVE_BRAIN.md), passe o mouse sobre uma pessoa para ver memórias relacionadas. Clique na linha para ver as duas pontas. A Kiku só recupera memórias que podem ser compartilhadas com quem está presente.

<details>
<summary>Grafo de memórias</summary>

[![Brain com dados de exemplo. Clique em uma linha para abrir a pessoa ou a memória associada.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## Conheça o aplicativo

Para adicionar um avatar, vincule o [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.pt-BR.md) em **Companion → Kiku Waifu**. A prévia da chamada fica nessa aba e a câmera começa desligada. [Teste um movimento](https://levox00.github.io/Kiku-Waifu/) ou [planeje o seu com o Kiku Waifu](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.pt-BR.md).

<details>
<summary>Configurar o avatar</summary>

[![Kiku Waifu · Conheça o aplicativo](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Integrações com o Discord

Comece pelo [chat e pelas menções](../../control/docs/DISCORD.md#chat-and-recaps). Na [moderação de voz](../../control/docs/UI.md#voice-moderation), mantenha **Preview only** ativado enquanto confere erros de reconhecimento e permissões. [Explorar o Studio](../../docs/STUDIO.md#desktop-tour).

Selecione um servidor em **Discord → Moderation → Rules** para conferir as permissões do bot. Clique em **Check permissions** para reabrir o [relatório](../../control/docs/UI.md#actions-and-permissions).

## Desempenho

O teste de voz mede o tempo de cada etapa. A reprodução local de Opus mede o intervalo entre o fim da fala e o primeiro quadro de áudio audível. [Compare no seu computador](../../docs/BENCHMARKS.md#compare-on-your-system).

## Comunidade

[Perguntas](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Compartilhe um exemplo](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Ideias](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Relatar erros e sugerir recursos](https://github.com/levox00/Kiku/issues/new/choose)

Descreva os passos que você testou. Remova credenciais, arquivos privados e dados pessoais antes de publicar.

[Suporte](../../SUPPORT.md) · [Como contribuir](../../CONTRIBUTING.md) · [Código de conduta](../../CODE_OF_CONDUCT.md) · [Relato privado de segurança](../../SECURITY.md)

O projeto usa a licença [PolyForm Noncommercial 1.0.0](../../LICENSE). Os modelos e ambientes de execução externos têm [licenças próprias](../../LICENSING.md).

*Os guias detalhados estão em inglês ou alemão. Os nomes dos controles seguem o que aparece no aplicativo.*
