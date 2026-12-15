# Kiku project guidance

For changes to the application or its public repository, read and apply the project-local [Kiku GitHub maintenance skill](.agents/skills/kiku-github/SKILL.md). Keep documentation, verified previews and release information in step with the actual change, and follow the user's instructions about publishing.

For desktop UI work, follow the [Kiku UI hierarchy and recognition guidelines](control/docs/UI_HIERARCHY.md). Keep recurring actions recognizable across views through consistent names, icons, relative placement and behavior. Apply the review checklist to the affected workflows, especially calls, avatar controls, models and Brain.

For future completed, validated application updates, create and publish a versioned GitHub Release for `levox00/Kiku` after verifying the push to `main`, unless the user asks to hold publication. Group related commits into one release. Follow the release steps in the maintenance skill and include the verified release link in the handoff.

The `Brain_Cascade_Starter/AGENTS.md` instructions also apply within that directory.

## Windows releases

Every application release must include a tested Windows x64 installer named `Kiku-Studio-Setup-vX.Y.Z.exe` built from the exact published commit. Put the installer link and SHA-256 first in the release notes. Do not publish a source-only application release, upload source archives as installers or present GitHub's automatic source links as the Windows download. Verify a fresh install and an upgrade preserving settings. Keep the release in draft until the uploaded installer is verified. Follow the project maintenance skill.
