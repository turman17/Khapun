# Releasing Khapun

A release is a set of installers on GitHub Releases, built by `.github/workflows/release.yml`
when a `v*` tag is pushed, plus the cask in the
[`turman17/tap`](https://github.com/turman17/homebrew-tap) Homebrew tap.

| Platform | Assets |
|---|---|
| macOS | `Khapun_<v>_aarch64.dmg`, `Khapun_<v>_x64.dmg`, `Khapun_<v>_universal.dmg` (+ `.app.tar.gz` of each) |
| Windows x64 | `Khapun_<v>_x64-setup.exe` (NSIS, per-user), `Khapun_<v>_x64_en-US.msi` |
| Linux x64 | `Khapun_<v>_amd64.AppImage`, `Khapun_<v>_amd64.deb` |

macOS builds are **ad-hoc signed, not notarized** (no secrets in CI). Users clear the quarantine
flag once (`xattr -dr com.apple.quarantine /Applications/Khapun.app`); the README and the cask
caveats say so. Windows installers are unsigned: SmartScreen shows "More info → Run anyway".

## Each release

1. Make sure `CHANGELOG.md` `## [Unreleased]` lists the changes; it becomes the release notes.
2. On a clean, up-to-date `main`, check the plan without changing anything:
   ```sh
   scripts/release.sh 0.2.0 --dry-run
   ```
3. Cut it:
   ```sh
   scripts/release.sh 0.2.0
   ```
   It stamps the version into `package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`
   and `src-tauri/tauri.conf.json`, renames `[Unreleased]` to `[0.2.0] - <today>` (leaving a
   fresh empty `[Unreleased]`), commits `chore(release): v0.2.0` and tags `v0.2.0`. It never
   pushes.
4. Push what it prints: `git push origin main v0.2.0`. The Release workflow checks the tag
   matches `tauri.conf.json`, creates a **draft** release with the CHANGELOG section as notes,
   and attaches the installers from five jobs (macOS arm64, Intel, universal; Windows; Ubuntu).
   To rebuild an existing tag, run the workflow by hand (Actions > Release > Run workflow) with
   the tag; it reuses the draft.
5. Smoke-test the assets on each OS (install, Welcome window, hotkey, paste), then publish the
   draft on GitHub.
6. Update the Homebrew cask:
   ```sh
   gh release download v0.2.0 -p 'Khapun_0.2.0_aarch64.dmg' -p 'Khapun_0.2.0_x64.dmg' -D /tmp/khapun
   shasum -a 256 /tmp/khapun/*.dmg
   ```
   Put the version and the two sha256 values (arm = aarch64, intel = x64) into
   `packaging/homebrew/khapun.rb`, commit it here, copy it to `Casks/khapun.rb` in
   `turman17/homebrew-tap`, push the tap, then:
   ```sh
   brew audit --cask turman17/tap/khapun
   brew install --cask turman17/tap/khapun
   ```

The repository must be public before users (and Homebrew) can download the assets.

## Accessibility and ad-hoc signing

macOS ties the Accessibility grant to the app's code signature. An ad-hoc signature changes with
every build, so after an update macOS may stop honoring the old grant: users remove Khapun from
System Settings > Privacy & Security > Accessibility and add it again (the README says so). A
stable certificate (below) fixes this.

## Enabling real signing later

### macOS (Developer ID, notarized)

Needs a paid Apple Developer account. Add these repository secrets (Settings > Secrets and
variables > Actions):

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | `base64 -i DeveloperID.p12` of the *Developer ID Application* certificate + key |
| `APPLE_CERTIFICATE_PASSWORD` | the `.p12` export password |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID` | Apple ID email used for notarization |
| `APPLE_PASSWORD` | an app-specific password for that Apple ID |
| `APPLE_TEAM_ID` | the 10-character team ID |
| `KEYCHAIN_PASSWORD` | any random string (temporary CI keychain) |

Then in `release.yml` uncomment the "Import the Apple signing certificate" step and the
`APPLE_*` env lines, and delete the ad-hoc `APPLE_SIGNING_IDENTITY` line above them. tauri-action
signs, notarizes and staples. Afterwards drop the `xattr` lines from the README and the cask.
Changing the identity makes macOS treat the app as new once; users grant Accessibility again.

### Windows (Authenticode)

With a code-signing certificate, set `bundle.windows.certificateThumbprint`, `digestAlgorithm`
and `timestampUrl` in `tauri.conf.json` and import the `.pfx` in a workflow step before
tauri-action (see the Tauri "Windows Code Signing" guide), or use `bundle.windows.signCommand`
for a cloud signer (e.g. Azure Trusted Signing). Then drop the SmartScreen note from the README.

## Notes

- `scripts/release.sh --dry-run` reports problems (not on `main`, dirty tree, tag exists, empty
  `[Unreleased]`) but exits 0; without `--dry-run` they abort.
- The cask's `zap` removes the history database and app state. Secret favorites stay in the
  login keychain under the service `khapun` until removed in Keychain Access.
