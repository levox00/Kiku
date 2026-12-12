<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <strong>العربية</strong> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

<div dir="rtl">

**شغّل روبوتًا صوتيًا على حاسوبك بنظام Windows مع Kiku Discord Studio.** تحدّث إليه في قناة على Discord، واختر النماذج التي تولّد صوته، واطّلع على الذكريات التي يحق له استخدامها. يمكنك إضافة شخصية Live2D لاحقًا.

<p align="right" dir="ltr">
  <a href="https://github.com/levox00/Kiku/releases/latest"><img alt="الإصدار" src="https://img.shields.io/github/v/release/levox00/Kiku?label=release&amp;color=387661"></a>
  <a href="#البدء"><img alt="Windows" src="https://img.shields.io/badge/platform-Windows-555555"></a>
  <a href="#البدء"><img alt="Node.js ≥ 22.13" src="https://img.shields.io/badge/Node.js-%E2%89%A5%2022.13-555555"></a>
  <a href="../../LICENSE"><img alt="الترخيص" src="https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-555555"></a>
</p>

**[البدء](#البدء)** · [الإعداد والتحديث](../../docs/STUDIO.md#getting-started) · [النماذج والأصوات](../../VOICE-MODELS.md) · [جولة في التطبيق](../../docs/STUDIO.md#desktop-tour) · [أسئلة](https://github.com/levox00/Kiku/discussions/categories/q-a)

</div>

<div dir="ltr">

[![رسم الذكريات في Brain ببيانات تجريبية. اضغط على خط لعرض الشخص أو الذكرى المرتبطة به.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</div>

<div dir="rtl">

## البدء

تحتاج إلى Windows 10 أو 11 بمعمارية 64 بت وبطاقة NVIDIA منفصلة مع تعريف Vulkan حديث وGit وRust وأدوات بناء C++ من MSVC. خصّص **9.9 غيغابايت للنماذج** ومساحة إضافية لبيئتي Python ومكتبات CUDA. يتطلب VoxCPM2 دعم BF16 في CUDA.

يستطيع المثبّت توفير Node.js 22.13 أو أحدث وFFmpeg وPython 3.12 x64 عبر WinGet. لتخطّي تنزيل النماذج الافتراضية، نفّذ `$env:KIKU_INSTALL_NERVE='0'` في PowerShell قبل التثبيت. [التثبيتات السابقة والبدائل](../../docs/STUDIO.md#getting-started).

</div>

<div dir="ltr">

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

</div>

<div dir="rtl">

1. أنشئ روبوتًا في [بوابة مطوّري Discord](https://discord.com/developers/applications) وأضفه إلى الخادم بالنطاقين `bot` و`applications.commands`. امنحه صلاحيات **View Channel** و**Connect** و**Speak** في القناة الصوتية.
2. شغّل `KIKU-CONTROL.cmd`. الصق رمز الروبوت في **Connect Discord** واختر **Save and connect**. إذا كان الروبوت في أكثر من خادم، فأدخل **Server ID**. لا تشارك ملف `.env` لأنه يحفظ الرمز كنص صريح.
3. يستخدم التثبيت الجديد [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve). تأكّد في **Models** من اختيار Nemotron 3.5 ASR Streaming 0.6B وQwen3 0.6B وVoxCPM2. قد يتأخر الردّ الأول ريثما تُحمّل النماذج.
4. ادخل القناة الصوتية، واكتب `/join` ثم قل جملة قصيرة. بعد أن يردّ Kiku، اكتب `/leave`. للاختبار دون اتصال، افتح **Test Center → Voice speed test** واختر ملف WAV غير مضغوط.

## إعداد Kiku Nerve

يتعرّف Nemotron الأصلي على كلام شخص واحد بالألمانية أو الإنجليزية. عند استخدام عدة ميكروفونات اختر **Parakeet v3**. في **Voices** صِف الصوت المطلوب أو استخدم تسجيلًا مدته من ثانية إلى 30 ثانية في **Reference WAV** بعد الحصول على إذن باستخدامه. [إعدادات النماذج وتحديثها](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## كيف يتكوّن الرد

يحوّل **Cascade** الكلام إلى نص ويولّد الرد ثم يقرؤه بصوت عالٍ. يعالج **Duplex** الصوت مباشرةً باستخدام نموذج مثل Haru-4B Q6_K بحجم 5.61 غيغابايت. [قارن خيارات الصوت](../../VOICE-MODELS.md).

في [Brain](../../control/docs/LIVE_BRAIN.md)، مرّر المؤشر فوق شخص لرؤية الذكريات المرتبطة به. اضغط على خط لعرض طرفيه. يسترجع Kiku الذكريات التي يُسمح بمشاركتها مع الحاضرين فقط.

## جولة في التطبيق

لإضافة شخصية، اربط [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.ar.md) من **Companion → Kiku Waifu**. تبقى معاينة المكالمة داخل علامة التبويب هذه وتكون الكاميرا متوقفة في البداية. [جرّب حركة](https://levox00.github.io/Kiku-Waifu/) أو [خطط لحركتك في Kiku Waifu](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.ar.md).

</div>

<div dir="ltr">

[![Kiku Waifu · جولة في التطبيق](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</div>

<div dir="rtl">

### التكامل مع Discord

ابدأ بخيارات [الدردشة والإشارات](../../control/docs/DISCORD.md#chat-and-recaps). عند تجربة [الإشراف الصوتي](../../control/docs/UI.md#voice-moderation) أبقِ **Preview only** مفعّلًا حتى تراجع أخطاء التعرّف على الكلام والصلاحيات. [استكشف Studio](../../docs/STUDIO.md#desktop-tour).

اختر خادمًا في **Discord → Moderation → Rules** لمراجعة صلاحيات الروبوت. اضغط **Check permissions** لفتح [تقرير الصلاحيات](../../control/docs/UI.md#actions-and-permissions) مجددًا.

## قياس الأداء

يقيس اختبار WAV مدة كل مرحلة. أما إعادة تشغيل Opus محليًا فتقيس الزمن بين انتهاء الكلام وأول إطار صوتي مسموع. [قارن النتائج على جهازك](../../docs/BENCHMARKS.md#compare-on-your-system).

## المجتمع

[أسئلة](https://github.com/levox00/Kiku/discussions/categories/q-a) · [شارك مثالًا](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [أفكار](https://github.com/levox00/Kiku/discussions/categories/ideas) · [الإبلاغ عن خلل أو طلب ميزة](https://github.com/levox00/Kiku/issues/new/choose)

اذكر الخطوات التي جرّبتها. احذف بيانات الدخول والملفات الخاصة والمعلومات الشخصية قبل النشر.

[الدعم](../../SUPPORT.md) · [المساهمة](../../CONTRIBUTING.md) · [قواعد السلوك](../../CODE_OF_CONDUCT.md) · [إبلاغ أمني خاص](../../SECURITY.md)

يخضع المشروع لترخيص [PolyForm Noncommercial 1.0.0](../../LICENSE). للنماذج وبيئات التشغيل الخارجية [تراخيص مستقلة](../../LICENSING.md).

*الأدلة التفصيلية باللغة الإنجليزية أو الألمانية. أبقينا أسماء الأزرار كما تظهر في التطبيق.*

</div>
