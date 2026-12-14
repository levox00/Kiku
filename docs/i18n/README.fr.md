<h1 align="center"><img src="../../docs/media/header.svg" width="100%" alt="Kiku Discord Studio"></h1>

<p align="center" dir="ltr">
  <a href="../../README.md">English</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <strong>Français</strong> ·
  <a href="README.pt-BR.md">Português (BR)</a> ·
  <a href="README.ru.md">Русский</a> ·
  <a href="README.ar.md">العربية</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a>
</p>

**Parlez à une IA locale dans un salon vocal Discord.** Kiku Discord Studio reconnaît votre voix, compose une réponse et la lit sur votre PC Windows. Vous pouvez passer votre premier appel sans avatar ni caméra.

**[Premiers pas](#premiers-pas)** · [Installation et mises à jour](../../docs/STUDIO.md#getting-started) · [Modèles et voix](../../VOICE-MODELS.md) · [Visite guidée](../../docs/STUDIO.md#desktop-tour) · [Version](https://github.com/levox00/Kiku/releases/latest)

> **Premier appel**
>
> Une fois la configuration terminée, rejoignez un salon vocal et tapez `/join`. Demandez en anglais « What is two plus two? ». Vous devriez entendre la réponse de Kiku dans le salon. Tapez `/leave` pour terminer.

[![Vue d’ensemble avec données fictives, commandes d’appel, trois étapes vocales et mémoire GPU.](../../docs/media/kiku-overview.png)](../../docs/STUDIO.md#desktop-tour)

*Vue d’ensemble avec données fictives, commandes d’appel, trois étapes vocales et mémoire GPU.*

## Premiers pas

Prévoyez Windows 10 ou 11 en 64 bits, une carte NVIDIA dédiée avec un pilote Vulkan récent, Git, Rust et les outils de compilation C++ de MSVC. Réservez **9,9 Go pour les modèles** et de la place pour deux environnements Python et les bibliothèques CUDA. VoxCPM2 requiert CUDA avec prise en charge de BF16.

L’installation peut utiliser WinGet pour Node.js 22.13 ou ultérieur, FFmpeg et Python 3.12 x64. Pour éviter le téléchargement des modèles par défaut, exécutez `$env:KIKU_INSTALL_NERVE='0'` dans PowerShell avant l’installation. [Installations existantes et autres options](../../docs/STUDIO.md#getting-started).

~~~powershell
git clone https://github.com/levox00/Kiku.git
cd Kiku
.\INSTALL.cmd
cargo build --locked --manifest-path control/Cargo.toml
~~~

1. Créez un bot sur le [portail des développeurs Discord](https://discord.com/developers/applications) et invitez-le avec les portées `bot` et `applications.commands`. Accordez-lui **View Channel**, **Connect** et **Speak** dans le salon vocal.
2. Lancez `KIKU-CONTROL.cmd`. Collez le jeton dans **Connect Discord** puis cliquez sur **Save and connect**. Si le bot est présent sur plusieurs serveurs, renseignez **Server ID**. Gardez `.env` confidentiel, car il contient le jeton en clair.
3. Les nouvelles installations utilisent [Kiku Nerve](../../docs/STUDIO.md#kiku-nerve). Dans **Models**, vérifiez que Nemotron 3.5 ASR Streaming 0.6B, Qwen3 0.6B et VoxCPM2 sont sélectionnés. La première réponse peut prendre plus de temps pendant le chargement des modèles.
4. Rejoignez le salon vocal, tapez `/join` et dites une courte phrase. Après la réponse de Kiku, tapez `/leave`.

<details>
<summary>Kiku rejoint le salon mais reste muet</summary>

Vérifiez le droit **Speak** dans le salon et attendez la fin du chargement des modèles. Dans **Test Center → Voice speed test**, essayez un court enregistrement, par exemple en MP3 ou en FLAC. Le [test hors ligne](../../control/docs/TEST_STUDIO.md) affiche les durées sans jouer de son.

</details>

## Kiku Nerve

La version native de Nemotron reconnaît une seule personne en anglais ou en allemand. Pour plusieurs micros, choisissez **Parakeet v3**. Dans **Voices**, décrivez la voix souhaitée ou fournissez un enregistrement autorisé de 1 à 30 secondes sous **Reference audio**. [Réglages et mise à jour des modèles](../../control/docs/MODELS.md#kiku-nerve-and-upgrades).

## Comment Kiku répond

**Cascade** transcrit la parole, rédige une réponse et la lit à voix haute. **Duplex** traite directement le son avec un modèle comme Haru-4B Q6_K (5,61 Go). [Comparer les options vocales](../../VOICE-MODELS.md).

Dans [Brain](../../control/docs/LIVE_BRAIN.md), survolez une personne pour voir les souvenirs associés. Cliquez sur un trait pour voir ses deux extrémités. Kiku ne récupère que les souvenirs autorisés pour les personnes présentes.

<details>
<summary>Graphe des souvenirs</summary>

[![Brain avec des données fictives. Un clic sur un lien ouvre la fiche de la personne ou le souvenir associé.](../../docs/media/kiku-brain.png)](../../docs/media/kiku-brain.png)

</details>

## Visite guidée

Pour ajouter un avatar, associez [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/i18n/README.fr.md) dans **Companion → Kiku Waifu**. L’aperçu en appel reste dans cet onglet et la caméra est désactivée au départ. [Essayez un mouvement](https://levox00.github.io/Kiku-Waifu/) ou [concevez le vôtre avec Kiku Waifu](https://github.com/levox00/Kiku-Waifu/blob/main/docs/i18n/README.fr.md).

<details>
<summary>Configurer l’avatar</summary>

[![Kiku Waifu · Visite guidée](../../docs/media/kiku-waifu.png)](../../control/docs/KIKU_WAIFU.md#call-view)

</details>

### Intégrations Discord

Commencez par le [chat et les mentions](../../control/docs/DISCORD.md#chat-and-recaps). Pour la [modération vocale](../../control/docs/UI.md#voice-moderation), gardez **Preview only** activé le temps de vérifier les erreurs de reconnaissance et les autorisations. [Découvrir Studio](../../docs/STUDIO.md#desktop-tour).

Choisissez un serveur dans **Discord → Moderation → Rules** pour vérifier les droits du bot. Cliquez sur **Check permissions** pour rouvrir le [rapport](../../control/docs/UI.md#actions-and-permissions).

## Mesures de performance

Le test vocal mesure la durée de chaque étape. La relecture locale en Opus mesure le délai entre la fin de la parole et la première trame audible. [Comparer sur votre matériel](../../docs/BENCHMARKS.md#compare-on-your-system).

## Communauté

[Questions](https://github.com/levox00/Kiku/discussions/categories/q-a) · [Partager un exemple](https://github.com/levox00/Kiku/discussions/categories/show-and-tell) · [Idées](https://github.com/levox00/Kiku/discussions/categories/ideas) · [Signaler un bug ou proposer une fonction](https://github.com/levox00/Kiku/issues/new/choose)

Indiquez les étapes suivies. Retirez les identifiants, fichiers privés et données personnelles avant de publier.

[Aide](../../SUPPORT.md) · [Contribuer](../../CONTRIBUTING.md) · [Code de conduite](../../CODE_OF_CONDUCT.md) · [Signalement privé de sécurité](../../SECURITY.md)

Le projet est sous licence [PolyForm Noncommercial 1.0.0](../../LICENSE). Les modèles et environnements d’exécution externes ont [leurs propres licences](../../LICENSING.md).

*Les guides détaillés sont en anglais ou en allemand. Les commandes reprennent les libellés de l’application.*
