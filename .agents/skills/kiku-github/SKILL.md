---
name: kiku-github
description: Maintain the Kiku GitHub repository, documentation, verified previews, and release notes when project changes or a release is requested.
---

# Kiku GitHub maintenance

The project is `levox00/Kiku`; verify `git remote -v` and the current branch before publishing. The root `AGENTS.md` points here for app changes and repository work.

## Documentation and previews

- Keep `README.md`, relevant `control/docs/` and `VOICE-MODELS.md` accurate for the shipped behavior, supported runtimes, setup, hardware estimates and known limitations. State whether a test was live, isolated, simulated or not run.
- When a user-visible change makes a preview outdated, capture a real build of the current UI with synthetic or authorized, anonymized data. Inspect the complete image for tokens, Discord IDs and names, transcripts, filesystem paths and other private information before committing. Store selected screenshots under `docs/media/`, use useful alt text, and show what the image actually depicts. Do not invent screenshots or imply an untested feature works.
- Keep badges truthful and linked to their actual source. Add CI, version, downloads or release badges only when the corresponding workflow or release exists; preserve the PolyForm Noncommercial license notice and third-party license boundaries.

## Commits, pushes and releases

- The user requested that finished, validated updates be committed and pushed as orderly logical commits. Follow current user instructions and existing authorization, inspect the staged diff and excluded private data, then verify the pushed branch matches its remote. Do not commit credentials, private audio, model weights, databases or local build artifacts.
- For future completed application updates, publish one GitHub Release per validated update as requested in `AGENTS.md`. Group related changes together. Skip intermediate commits, documentation-only edits and any publication the user asks to defer.
- Check existing tags and releases before choosing the next meaningful version. Verify the tested commit is on the remote `main` branch and target that exact commit. Preserve existing tags and releases. Keep the README and any version badge accurate.
- Write concise notes covering changes, setup or migration steps and known limitations. Attach only artifacts that were built and checked for that commit. Exclude credentials, personal data and model weights. Verify the published release, tag target and attached files, then provide the release URL. Report any blocked step explicitly.
- Keep pushes, releases and other external changes within the user's instructions and any applicable approval or automation review requirements. Report blocked work and do not claim a push, release, visual check or test succeeded without evidence.

## Installer required for Windows releases

- Build the Windows installer using `setup/windows/build.ps1` from the exact tested commit. Use the same version in package metadata, the tag and `Kiku-Studio-Setup-vX.Y.Z.exe`. Include the compiled Studio, Rust Discord gateway and Brain service. Never package personal settings, tokens, recordings, model weights, Git metadata or development checkouts.
- Validate a clean installation and an upgrade in an isolated folder. Confirm the local microphone mode works independently, the Discord path requires the Rust gateway and user data survives an upgrade.
- Create a draft release, upload the EXE, download it into a fresh directory, and compare its SHA-256 to the local build and GitHub asset digest. Lead the release notes with the direct Windows download and hash. Publish only after verification. GitHub generates source links automatically. A source-only release is incomplete.
