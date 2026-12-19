# Scripts

| Script | Purpose |
| --- | --- |
| `package-msix.ps1` | Stages the release with logos and packs an unsigned MSIX with the Windows SDK MakeAppx under `artifacts/v<version>/`. |
| `package.ps1` | Builds the release host and taskbar hook, stages the portable folder under `artifacts/v<version>/`, writes `version.json`, zips it and writes a SHA-256 file. |

```powershell
./scripts/package.ps1                 # build and package
./scripts/package.ps1 -SkipBuild      # package an existing release build
./scripts/package.ps1 -Version 1.0.0  # override the version from Cargo metadata
```

The script only writes under `artifacts/`; it never touches `%APPDATA%` data or
the source tree. The release workflow runs the same script and attaches the
archive and checksum to the GitHub release.
