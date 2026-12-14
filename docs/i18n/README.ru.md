<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <strong>Русский</strong> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**Поговорите с локальным ИИ в голосовом канале Discord.** Kiku Discord Studio распознаёт речь, формирует и озвучивает ответ на вашем компьютере с Windows. Для первого звонка аватар и камера не нужны.

**[Начало работы](#начало-работы)** · [Установка и обновление](../../docs/STUDIO.md#getting-started) · [Модели и голоса](../../VOICE-MODELS.md) · [Обзор приложения](../../docs/STUDIO.md#desktop-tour) · [Версия](https://github.com/levox00/Kiku/releases/latest)

> **Первый звонок**
>
> После настройки войдите в голосовой канал и введите `/join`. Спросите по-английски «What is two plus two?». Вы должны услышать ответ Kiku в канале. Для отключения введите `/leave`.

[![Обзор с тестовыми данными, управлением звонком, тремя этапами обработки речи и памятью видеокарты.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*Обзор с тестовыми данными, управлением звонком, тремя этапами обработки речи и памятью видеокарты.*

## Начало работы

Нужны 64-разрядная Windows 10 или 11, дискретная видеокарта NVIDIA с актуальным драйвером Vulkan, Git, Rust и средства сборки MSVC для C++. Оставьте **9,9 ГБ для моделей** и дополнительное место для двух окружений Python и библиотек CUDA. VoxCPM2 требует CUDA с поддержкой BF16.

Установщик может добавить Node.js 22.13 или новее, FFmpeg и Python 3.12 x64 через WinGet. Чтобы пропустить загрузку стандартных моделей, перед установкой выполните в PowerShell `$env:KIKU_INSTALL_NERVE='0'`. [Существующие установки и другие варианты](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. Создайте бота на [портале разработчиков Discord](https://discord.com/developers/applications) и пригласите его с областями доступа `bot` и `applications.commands`. Дайте ему права **View Channel**, **Connect** и **Speak** в голосовом канале.
2. Запустите `KIKU-CONTROL.cmd`, вставьте токен в **Connect Discord** и нажмите **Save and connect**. Если бот состоит на нескольких серверах, заполните **Server ID**. Не передавайте никому файл `.env`, в нём токен хранится открытым текстом.
3. Новая установка использует [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve). Проверьте, что в **Models** выбраны Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B и VoxCPM2. Первый ответ может занять больше времени из-за загрузки моделей.
4. Зайдите в голосовой канал, введите `/join` и произнесите короткую фразу. После ответа Kiku введите `/leave`.

<details>
<summary>Kiku входит в канал, но молчит</summary>

Проверьте право **Speak** в канале и дождитесь загрузки моделей. В **Test Center → Voice speed test** выберите короткую запись, например в формате MP3 или FLAC. [Автономный тест](../../control/docs/TEST_STUDIO.md) показывает время обработки без воспроизведения звука.

</details>

## Kiku Nerve

Нативный Nemotron распознаёт речь одного человека на английском или немецком языке. Для нескольких микрофонов выберите **Parakeet v3**. В **Voices** опишите голос или укажите в **Reference audio** запись длиной от 1 до 30 секунд, которую вам разрешено использовать. [Настройка и обновление моделей](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## Как формируется ответ

**Cascade** распознаёт речь, составляет ответ и озвучивает его. **Duplex** обрабатывает звук напрямую с помощью такой модели, как Haru-4B Q6_K (5,61 ГБ). [Сравнить варианты](../../VOICE-MODELS.md).

В [Brain](../../control/docs/LIVE_BRAIN.md) наведите указатель на человека, чтобы увидеть связанные воспоминания. Нажмите на линию, чтобы увидеть оба конца связи. Kiku извлекает только те воспоминания, которыми разрешено делиться с присутствующими.

<details>
<summary>Граф воспоминаний</summary>

[![Граф Brain на примере тестовых данных. Нажмите на линию, чтобы открыть карточку человека или связанное воспоминание.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## Обзор приложения

Для аватара подключите [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.ru.md) в **Companion → Kiku Waifu**. Во время звонка предпросмотр остаётся в этой вкладке. Камера по умолчанию выключена. [Попробуйте движение](https://levox00.github.io/Kiku-Waifu/) или [спланируйте своё в Kiku Waifu](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.ru.md).

<details>
<summary>Настройка аватара</summary>

[![Kiku Waifu · Обзор приложения](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Интеграция с Discord

Начните с [чата и упоминаний](../../control/docs/DISCORD.md#chat-and-recaps). При настройке [голосовой модерации](../../control/docs/UI.md#voice-moderation) оставьте **Preview only** включённым, пока проверяете права и ошибки распознавания. [Обзор Studio](../../docs/STUDIO.md#desktop-tour).

Выберите сервер в **Discord → Moderation → Rules**, чтобы проверить права бота. Кнопка **Check permissions** снова откроет [отчёт](../../control/docs/UI.md#actions-and-permissions).

## Замеры скорости

Голосовой тест измеряет время каждого этапа. Локальное воспроизведение Opus измеряет задержку от конца реплики до первого слышимого аудиокадра. [Сравнить на своём компьютере](../../docs/BENCHMARKS.md#compare-on-your-system).

## Сообщество

[Задать вопрос](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Поделиться примером](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Идеи](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Ошибки и предложения](https://github.com/levox00/Kiku/issues/new/choose)

Опишите свои действия. Перед публикацией удалите учётные данные, личную информацию и приватные файлы.

[Поддержка](../../SUPPORT.md) · [Участие в проекте](../../CONTRIBUTING.md) · [Правила поведения](../../CODE_OF_CONDUCT.md) · [Сообщить об уязвимости приватно](../../SECURITY.md)

Проект использует лицензию [PolyForm Noncommercial 1.0.0](../../LICENSE). Для моделей и внешних сред выполнения действуют [отдельные лицензии](../../LICENSING.md).

*Подробные руководства доступны на английском или немецком языке. Названия элементов интерфейса приведены как в приложении.*
