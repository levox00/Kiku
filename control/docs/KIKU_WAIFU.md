# Kiku Waifu in Studio

**Design proposal.** Kiku Waifu is a separate local avatar viewer. This page describes how Studio could connect to it. The screenshot comes from an isolated Windows prototype based on Studio v0.6.0. All model, session and camera data are simulated. The prototype controls at the bottom are for testing only.

![Studio design preview with Kiku Waifu under Companion, the sample avatar Aster running and virtual camera output simulated](../../docs/media/kiku-waifu-plan.png)

## Where to find it

Place **Kiku Waifu** after **Personality** in **Companion**. Use the same tilted ∞ icon in the sidebar, page title and Overview shortcut. Show the shortcut once the viewer is linked. Opening the page, navigating back or joining a call should never start a viewer or a camera.

Keep the primary action in one place. A **Viewer** panel shows the window, model and playback state. A separate **Virtual camera** panel shows local output and video format. Stack these panels on narrow windows. Use the Studio tint and motion preferences for the animated mark. Status labels must also work in monochrome with motion off.

| State | Primary action | Expected result |
| --- | --- | --- |
| First run | Link viewer | Choose and verify a local viewer installation. Keep the rest of Studio usable if the viewer is absent. |
| Linked | Choose model | Select a local `.model3.json` file. Cancel keeps the previous selection. |
| Ready | Open viewer | Start the selected model only after an explicit click. |
| Running | Refresh status | Show the active model and playback. Use Alt+Tab to switch windows until the viewer provides a focus command. |
| Hidden | Refresh status | Keep the session and direct the user to the taskbar. |
| Unavailable | Retry status | Show unknown values until a fresh response arrives. Never treat a timeout as permission to relaunch. |

## Integration plan

- Reserve the viewer session `companion` for Studio. Leave independently opened sessions alone. Use the viewer's session helper to check status before starting. If another model occupies the session, show its name and let the user resolve the conflict.
- Use `app` for the viewer name and `name` for the avatar. Verify the session and protocol version, then read `modelId`, `visible` and `playback.playing` independently. A minimized window can still be playing.
- Keep viewer authentication and local transport inside the viewer helper. Perform requests off the UI thread, time out stale requests and discard replies for a previous session or model. Keep private paths, credentials, model files and raw status payloads out of logs and screenshots.
- Treat camera output as opt-in per model. Read `active`, `device`, `width`, `height`, `fps` and any `error` from the nested `camera` object. The top-level dimensions describe the viewer window. If camera control is unavailable, direct users to the viewer. Enable a Studio switch only after checking control support and the current model ID. Confirm output changes with fresh status. Do not carry output over to another model.
- Show a camera indicator outside the page while output is confirmed active. Selecting **OBS Virtual Camera** in the Discord client is a separate user action. Studio cannot infer that anyone is watching from local output alone.

## Verification

The native Rune and wgpu prototype was tested with scripted clicks for setup, selection, cancellation, launch, hidden and unavailable windows, camera state, Overview navigation and tint changes. The layout was checked at widths from 420 to 1320 pixels. Two settled frames with idle animations disabled were identical.

Before shipping, test a real local viewer with an authorized model, a model conflict, a minimized window, a missing camera device, a model change during camera output and a lost connection. No live viewer, camera or Discord connection was exercised by this prototype.
