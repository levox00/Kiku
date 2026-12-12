# Kiku desktop interface

The native Rust app uses Rune and wgpu, a native implementation of WebGPU. WGSL shaders draw the background, navigation highlight, graph markers and color picker. Open it with `KIKU-CONTROL.cmd` after building the controller.

## Appearance

Open **Settings → Appearance**. Drag across the hue strip, then use the large field to change saturation horizontally and brightness vertically. The interface previews changes while dragging and saves them on release. The seven swatches apply immediately. For an exact color, enter six hexadecimal digits with or without a leading `#` and press **Enter** or **Apply**.

Kiku stores the chosen color in `%LOCALAPPDATA%\Kiku\tint.txt` for the current Windows user. **Reset** restores the white accent (`#FFFFFF`) on black. A missing or invalid preference uses that default. An existing custom color stays selected across updates. The swatch and hex field retain the exact selection. Kiku lightens very dark accents for contrast.

The tint affects the logo, navigation, switches, VRAM meter, background, AI node and graph links. White and gray tints keep the graph markers monochrome. Pictures retain their own colors. A colored tint gives each person and their linked memories a shared hue. Items in review use hollow markers, white in monochrome and amber in color.

Sidebars, cards and toolbars share a fine-grained WGSL texture. The navigation and inspector reflect light along opposite edges. The picker swatches still show the exact colors.

**Idle animations** controls the flowing lines, pointer response, sidebar reflections, navigation highlight and rotating AI ring. Turning it off leaves the surface texture in place. The setting is saved in `%LOCALAPPDATA%\Kiku\motion.txt`. Windows reduced motion also stops these effects. In Brain, **Reduced motion** and pause stop the decorative movement independently. The ring is decorative and does not indicate new activity.

## Settings

| Section | Controls |
| --- | --- |
| Appearance | Idle animations and interface tint |
| Connection | Bridge information, refresh, target user and listening permissions |
| Voice | Active voice, full-duplex memory transcription and voice presets |
| Runtime | Dialog runtime, GPU headroom, idle limits and reported settings |

## Layout

- The status strip keeps the stack estimate and Unload action visible. Call status, model and Refresh appear as space permits.
- The sidebar groups Overview, Call, Voices and Test Center under System, Models, Brain and Personality under Mind, and Settings and Logs under App. Its pinned shortcut opens **Test Center → Loaded models**. Below 670 px it becomes an icon rail. Short windows use tighter rows.
- Overview shows system, voice and model summaries. Models contains the model library and recommendations. Running downloads appear on the model card and in a strip across pages. Test Center switches between the voice speed test and loaded models.
- Voices manages reference recordings and voice descriptions for compatible TTS models. The speed test uses a separate WAV.

## Brain

The graph uses the authorized snapshot and event stream. The overview includes linked memory points and labels the AI and people. Select a person or the AI to browse linked memories. Choose a category to narrow the view. Select a memory to read it, then use the breadcrumb or **Full brain** to return.

Drag the background to pan, drag a node to move it, and scroll to zoom around the pointer. The lower-right controls zoom, frame the graph and center the AI. Right-click a node to inspect, focus or pin it. The toolbar opens filters, graph controls and the inspector. On smaller windows the inspector overlays the canvas. The **Activity** drawer shows recent events. Pausing the visualization leaves data ingestion running.

### People and pictures

Open **Inspector** from the full graph to browse up to 40 people by name. Select a row to zoom to the person's memories. The bot requests each member's server avatar, falling back to their global picture or Discord's default image. Kiku uses IDs to keep people with identical display names separate. Initials appear while loading or when a picture is unavailable. The desktop keeps up to 128 profiles in memory and prioritizes the selected person.

Right-click a Discord person and select **Open inspector → Overview → Choose picture**. Choose a PNG, JPEG or WebP up to 8 MB and 4096 pixels per side. The app center-crops a 128 × 128 copy into `%LOCALAPPDATA%\Kiku\portraits\<user-id>.png`. This replaces the picture locally for that Discord account across servers. **Use Discord** deletes the local copy. The original file stays in place. Kiku never uploads your replacement. **Graph controls → Display → Profile pictures and AI mark** hides the pictures and stops new requests.

### Motion

Reflections follow curved links and rotate around portraits. Hovered connections take priority over idle links. These highlights are decorative. **Graph controls → Animation** includes **Connection glints**, speed, intensity and reduced motion. Pause, reduced motion and disabling **Settings → Appearance → Idle animations** stop the idle effects.

## Preview checks

The current screenshots come from the Windows debug build with synthetic in-memory data and six fictional illustrated portraits. The inspector preview uses the fourth swatch, lavender. Run these commands from the project root to capture the default tint.

The portrait tests used the installed Discord library with synthetic members and simulated downloads. An isolated bridge and desktop run showed a picture and an initial for two members with the same name. Rust tests exercised thumbnail creation, invalid input and local reset in a temporary directory. No live Discord account or private memories were used.

```powershell
cargo build --locked --manifest-path control/Cargo.toml
$env:HARU_WINDOW = "1320x840"
.\control\target\debug\haru-control.exe --scene brain-rich --scale 1 --snap control/target/brain.png
$env:HARU_WINDOW = "1280x800"
.\control\target\debug\haru-control.exe --scene studio --scale 1 --snap control/target/overview.png
$env:HARU_WINDOW = "1280x720"
.\control\target\debug\haru-control.exe --scene appearance --scale 1 --snap control/target/appearance.png
```

These preview scenes skip live initialization and preference writes. Isolated checks covered all four settings sections, the inspector and graph layout at seven sizes from 420×400 to 1400×900. The Appearance captures at two and four seconds matched with idle motion off and differed with it on. An offline restart in a separate local profile restored the tint and motion setting. No live Discord call or production memory session was used. The debug renderer exceeded the 16.7 ms frame budget during some transitions.
