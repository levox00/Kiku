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
- For a requested or otherwise authorized release, use a meaningful version consistent with the project, verify the release commit and applicable tests, and write concise notes covering changes, setup/migration implications and known limitations. Publish only artifacts that were actually built and checked; do not attach model weights or personal data. Update the README and any version badge to match. Verify the release and tag after publishing. Do not create a release for every minor edit merely to increase the count.
- Keep pushes, releases and other external changes within the user's instructions and any applicable approval or automation review requirements. Report blocked work and do not claim a push, release, visual check or test succeeded without evidence.
