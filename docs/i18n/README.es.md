<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <strong>Español</strong> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**Habla con una IA local en un canal de voz de Discord.** Kiku Discord Studio reconoce tu voz, genera una respuesta y la lee en tu PC con Windows. Para la primera llamada puedes prescindir del avatar y la cámara.

**[Primeros pasos](#primeros-pasos)** · [Instalación y actualizaciones](../../docs/STUDIO.md#getting-started) · [Modelos y voces](../../VOICE-MODELS.md) · [Visita guiada](../../docs/STUDIO.md#desktop-tour) · [Versión](https://github.com/levox00/Kiku/releases/latest)

> **Primera llamada**
>
> Tras la configuración, entra en un canal de voz y escribe `/join`. Pregunta en inglés «What is two plus two?». Deberías oír la respuesta de Kiku en el canal. Usa `/leave` para desconectar.

[![Vista general con datos de ejemplo, controles de llamada, tres etapas de voz y memoria de la GPU.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*Vista general con datos de ejemplo, controles de llamada, tres etapas de voz y memoria de la GPU.*

## Primeros pasos

Necesitas Windows 10 u 11 de 64 bits, una GPU NVIDIA dedicada con un controlador Vulkan actual, Git, Rust y las herramientas de compilación de MSVC para C++. Reserva **9,9 GB para los modelos** y espacio adicional para dos entornos de Python y las bibliotecas CUDA. VoxCPM2 requiere CUDA con soporte BF16.

El instalador puede usar WinGet para instalar Node.js 22.13 o posterior, FFmpeg y Python 3.12 x64. Para omitir la descarga de modelos predeterminados, ejecuta `$env:KIKU_INSTALL_NERVE='0'` en PowerShell antes de instalar. [Instalaciones existentes y alternativas](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. Crea un bot en el [portal de desarrolladores de Discord](https://discord.com/developers/applications) e invítalo con los ámbitos `bot` y `applications.commands`. Concédele **View Channel**, **Connect** y **Speak** en el canal de voz.
2. Ejecuta `KIKU-CONTROL.cmd`. Pega el token en **Connect Discord** y pulsa **Save and connect**. Si el bot está en varios servidores, indica el **Server ID**. No compartas `.env`, ya que guarda el token en texto plano.
3. Las instalaciones nuevas usan [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve). Comprueba en **Models** que estén seleccionados Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B y VoxCPM2. La primera respuesta puede tardar mientras se cargan los modelos.
4. Entra al canal, escribe `/join` y di una frase corta. Cuando Kiku responda, usa `/leave`.

<details>
<summary>Kiku entra al canal pero no habla</summary>

Comprueba **Speak** en el canal y espera a que se carguen los modelos. Prueba una grabación corta, por ejemplo en MP3 o FLAC en **Test Center → Voice speed test**. La [prueba sin conexión](../../control/docs/TEST_STUDIO.md) muestra tiempos sin reproducir audio.

</details>

## Kiku Nerve

La versión nativa de Nemotron reconoce a una persona en inglés o alemán. Si usas varios micrófonos, elige **Parakeet v3**. En **Voices**, describe una voz o usa como **Reference audio** una grabación autorizada de 1 a 30 segundos. [Ajustes y actualización de modelos](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## Cómo se genera una respuesta

**Cascade** transcribe lo que dices, genera una respuesta y la lee en voz alta. **Duplex** procesa el audio directamente con modelos como Haru-4B Q6_K (5,61 GB). [Comparar opciones de voz](../../VOICE-MODELS.md).

En [Brain](../../control/docs/LIVE_BRAIN.md), pasa el cursor sobre una persona para ver recuerdos asociados. Haz clic en una línea para ver sus extremos. Kiku solo recupera recuerdos autorizados para los presentes.

<details>
<summary>Grafo de recuerdos</summary>

[![Brain con datos de ejemplo. Haz clic en una línea para abrir la persona o el recuerdo asociado.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## Visita guiada

Para añadir un avatar, vincula [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.es.md) en **Companion → Kiku Waifu**. La vista de llamada se limita a esa pestaña y la cámara empieza apagada. [Prueba un movimiento](https://levox00.github.io/Kiku-Waifu/) o [diseña uno con Kiku Waifu](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.es.md).

<details>
<summary>Configurar el avatar</summary>

[![Kiku Waifu · Visita guiada](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Integraciones de Discord

Empieza por el [chat y las menciones](../../control/docs/DISCORD.md#chat-and-recaps). En la [moderación de voz](../../control/docs/UI.md#voice-moderation), mantén **Preview only** activo mientras compruebas errores de reconocimiento y permisos. [Explorar Studio](../../docs/STUDIO.md#desktop-tour).

Selecciona un servidor en **Discord → Moderation → Rules** para revisar los permisos del bot. Pulsa **Check permissions** para volver a abrir el [informe](../../control/docs/UI.md#actions-and-permissions).

## Rendimiento

La prueba de voz mide el tiempo de cada etapa. La reproducción local de Opus mide desde el fin del habla hasta el primer fotograma de audio audible. [Comparar en tu equipo](../../docs/BENCHMARKS.md#compare-on-your-system).

## Comunidad

[Preguntas](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Comparte un ejemplo](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Ideas](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Errores y propuestas](https://github.com/levox00/Kiku/issues/new/choose)

Indica los pasos que probaste. Elimina las credenciales, los archivos privados y los datos personales antes de publicar.

[Ayuda](../../SUPPORT.md) · [Cómo contribuir](../../CONTRIBUTING.md) · [Código de conducta](../../CODE_OF_CONDUCT.md) · [Informes privados de seguridad](../../SECURITY.md)

El proyecto usa la licencia [PolyForm Noncommercial 1.0.0](../../LICENSE). Los modelos y los entornos externos tienen [licencias propias](../../LICENSING.md).

*Las guías detalladas están en inglés o alemán. Los nombres de los controles coinciden con los de la aplicación.*
