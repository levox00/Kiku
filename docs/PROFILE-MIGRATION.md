# Keep your Kiku Studio profile during updates

## Updating an installed Studio

Use **Studio updates** or close Studio and run the Windows installer again in the same folder. Setup checks the new payload for Studio, the Discord gateway, Brain, the updater and the profile utility. Before replacing program files it creates a verified snapshot under `data/studio-snapshots`. If verification fails, the old application files stay in place.

Your live Brain, voices, settings, model directories and existing directory junctions stay in place. Local user settings stored separately under `%LOCALAPPDATA%\Kiku` remain with the Windows account. The same applies to the shared Kiku Lab catalog. A Git checkout using the new updater also takes a snapshot before activation and replaces the Studio, gateway and Brain executables together.

## Moving from a checkout on the same PC

1. Close both copies of Studio and stop their voice hosts.
2. Run the new installer with an empty destination. Choose **Yes** when prompted to import a profile. Select your trusted Kiku project folder containing `data` and `setup`.
3. Keep the original folder in place. Setup copies the profile and creates Windows directory junctions to the existing model and runtime directories. This avoids downloading the weights again. Moving the original directories will break those links.

The command-line equivalent is `--migrate-from "C:\Kiku checkout" --dir "C:\Kiku Studio"`. The installer does not import old application binaries, the old updater or Git metadata. The linked `vendor` and `.venv*` directories can contain executable dependencies, so use only a trusted local installation.

### A previous migration left models missing

Close Studio. In PowerShell, run the following from the updated installation, replacing the example checkout path.

```powershell
node setup/studio-profile.mjs link-models "C:\Kiku checkout" .
```

This creates links for missing `models` and `Brain_Cascade_Starter/models` directories only. Both installations must already have a Studio database. Existing folders, credentials and Brain records remain unchanged. The separate Brain tree can include dialog weights, embeddings and speech models.

If the two installations contain different conversation histories, keep both profiles. Kiku does not automatically merge histories or promote memories awaiting review.

## Verify and recover a snapshot

**Snapshots are private and unencrypted.** They can contain credentials, transcripts, voice recordings and personal settings. Keep them out of source control, release assets and support tickets. Plan space for one copy of the profile per update. The utility does not prune older snapshots.

Run these commands from the installed Studio folder with Studio closed.

```powershell
node setup/studio-profile.mjs backup .
$snapshot = Get-ChildItem -LiteralPath 'data/studio-snapshots' -Directory |
  Where-Object Name -NotLike '.pending-*' |
  Sort-Object Name -Descending |
  Select-Object -First 1
node setup/studio-profile.mjs verify $snapshot.FullName
```

To recover, choose a verified snapshot and use a **separate, newly installed Studio folder** before its first launch. Substitute the actual destination path below.

```powershell
node setup/studio-profile.mjs restore $snapshot.FullName "C:\Kiku recovery"
```

Restore refuses populated profiles and configured credentials. Setup keeps the destination's discovered runtime paths. Use `link-models` afterwards if the original model directories are still available.

The snapshot includes `.env`, `setup/tools.json` for reference, `data/haru-meta.json`, `data/backups` and `data/companion-studio`. SQLite creates a consistent copy including committed write-ahead log entries. Runtime control tokens, SQLite sidecars and launcher locks are excluded. Verification checks the file inventory, SHA-256 digests and SQLite integrity. A local manifest can detect corruption but does not authenticate an untrusted source. Snapshots exclude model weights, executable runtimes, other snapshots and separate Windows account settings.
