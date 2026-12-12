# Kiku Waifu in Studio

[Kiku Discord Studio](../../README.md) · [Kiku Waifu Creator and Feature Studio](https://github.com/levox00/Kiku-Waifu) · [Kiku Model Viewer](https://github.com/levox00/Kiku-Model-Viewer)

**Companion → Kiku Waifu** runs a Live2D model inside Studio. You can try the viewer without starting the Discord bot. The avatar is optional and has no effect on a normal voice call when the service is off.

![First run of the Kiku Waifu page with the viewer unlinked and camera output off](../../docs/media/kiku-waifu.png)

## Connect a local viewer

1. Follow the [Rust viewer build instructions](https://github.com/levox00/Kiku-Model-Viewer) and run `cargo build --locked --release` in that checkout. Keep the executable in `target/release`. Studio uses the project's Python environment or `python` on PATH for its helper and the [viewer adapter](https://github.com/levox00/Kiku-Model-Viewer/blob/main/docs/api.md#studio-integration). The [older Kotlin viewer](https://github.com/levox00/Kiku-Model-Viewer/tree/legacy/kotlin) has separate JVM and rendering dependencies.
2. Launch `KIKU-CONTROL.cmd` from the Kiku installation. Select **Link viewer** and pick the installed `viewer.py`. This is executable Python code. Only link an installation you trust.
3. Click **Choose model** and select an authorized local `.model3.json` export. Keep the referenced MOC3, textures and other assets together. Click **Start service**.
4. Use **Test movement** to check speech movement, nodding and smiling. Visible results depend on the input mappings and the actual deformations in the model. A mapped parameter can still have no visible effect on an unfinished rig.

Studio remembers the two file locations and the AI control and Auto call view preferences in the ignored local file `data/companion-studio/waifu.json`. Opening Studio, visiting a page or joining a call does not start the service or the camera.

## Call view

With **Auto call view** on, the live preview replaces the controls inside **Kiku Waifu** once the call connects and the viewer supplies a visible frame. It also works if you start the viewer during the call. If you are in another tab, you stay there. Open **Kiku Waifu** when you want to see the large avatar. Loading a voice model or playing a voice sample alone does not trigger the preview.

Studio draws an opaque background behind the avatar. The default is monochrome. Choose **Settings → Appearance → Interface tint** to color the light and flowing lines. Turn off **Idle animations** to freeze the background and its mouse effects. The separate viewer window and virtual camera keep their own backgrounds.

- Use the sidebar to switch tabs at any time. The call and avatar keep running. Drag the title bar to move the window.
- The status shows when Kiku is speaking if AI control and tracking are available. An active camera adds a camera icon.
- **Full view** fits the model above the controls. **Close-up** brings the face forward. This framing is independent of the regular Studio preview and camera output.
- Press **Esc** or choose **Controls** to show the avatar controls again. The preview stays dismissed for this call. **Call view** on Overview, Call or Kiku Waifu opens it in the Kiku Waifu tab, even with automatic entry off.
- **Leave call** in the header asks the bot to disconnect. If the call ends or the viewer or bot disconnects, Kiku Waifu shows its regular controls again.

For manual entry only, switch off **Auto call view** on the Kiku Waifu page or under **Settings → Appearance**. The switch is on by default and is independent of **AI control**. It never turns on a camera, starts a service or opens another window.

## Use the avatar

| Control | Effect |
| --- | --- |
| **Close-up** / **Full view** | Changes the framing in Studio. The viewer window and camera keep their own framing. |
| **Open window** / **Hide window** | Shows or hides the same running model. The window's X also hides it. |
| **Overview** and **Call** | Show a smaller live preview. Click it to return to the avatar. The Overview shortcut appears after linking. |
| **AI control** | Lets Kiku move mapped inputs during calls. Switch it off for manual control. |
| **Virtual camera** | Explicitly sends the active avatar to OBS Virtual Camera when supported. Select that device yourself in the Discord client. Local output does not imply a Discord stream. |
| **Stop service** | Closes the owned viewer session and releases its camera. Then use **Change model** or **Change viewer**. Closing Studio also ends its service. |

## How Kiku moves the model

In both voice modes, Kiku measures its own outgoing audio at playout. A smoothed volume level drives the mapped mouth input. In Cascade mode the dialogue model can also choose a silent gesture at the start of a reply. The allowed gestures are nod, smile, head tilt, surprise, head shake and blink. Studio applies the gesture when speech begins. Valid gesture tags are removed before speech synthesis and conversation history. A model can skip a gesture. Duplex uses only the audio signal.

The authenticated local drive endpoint sends a call flag, mouth level, gesture and elapsed time. The viewer receives no conversation text, raw speech, Discord IDs or bot tokens. The short control lease expires if Studio stops polling. Silence releases tracking to the viewer's idle animation. Camera and window controls are separate from the AI signal.

Studio uses one uniquely named local session and verifies the model identifier on each request. It requests a transparent frame only on pages that show the avatar, with one request in flight. Motion can continue on other pages and in the optional window. The renderer runs in the current user's desktop session and stops with Studio. There is no system-wide Windows service to install.

## Troubleshooting and verification

- **Viewer unavailable** — Check the linked installation, release executable and model files. With the Kotlin viewer, also check the Java runtime.
- **Bot offline** — Start or update the bot to use voice control. The local preview and movement test work independently.
- **No mouth input** — Check the model's mouth mapping. A model without supported inputs can still be displayed.
- **Camera unavailable** — Check OBS Virtual Camera and close other senders before trying again.

Windows tests used a real renderer, authorized test exports and a local bridge with simulated calls, voice levels and gestures. Frame captures confirmed full opacity in **Close-up** and **Full view**. With **Idle animations** off, the sampled background region remained identical after moving the pointer. Checks also covered interface tint, narrow windows, tab changes and dismissal. No live Discord call or camera transmission was made. The screenshot above uses synthetic Studio data and contains no model artwork.
