# Releasing Khapun

A release is a set of installers on GitHub Releases, built by `.github/workflows/release.yml`
when a `v*` tag is pushed, plus the cask in the
[`turman17/tap`](https://github.com/turman17/homebrew-tap) Homebrew tap.

| Platform | Assets |
|---|---|
| macOS | `Khapun_<v>_aarch64.dmg`, `Khapun_<v>_x64.dmg`, `Khapun_<v>_universal.dmg` (+ `.app.tar.gz` of each) |
| Windows x64 | `Khapun_<v>_x64-setup.exe` (NSIS, per-user), `Khapun_<v>_x64_en-US.msi` |
| Linux x64 | `Khapun_<v>_amd64.AppImage`, `Khapun_<v>_amd64.deb` |

macOS builds are signed with a stable "Apple Development" identity when the signing secrets are
set (see Signing below), otherwise **ad-hoc signed, not notarized**. Either way users clear the
quarantine flag once (`xattr -dr com.apple.quarantine /Applications/Khapun.app`); the README and
the cask caveats say so. Windows installers are unsigned: SmartScreen shows "More info → Run
anyway".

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

## Signing

Why: an "Apple Development" certificate is free (no paid Developer account) but still gives every
build the same code signature, so the Accessibility grant survives updates instead of resetting
each time (it cannot notarize — that needs a paid "Developer ID Application" certificate, see
below).

One-time setup:

1. Create an "Apple Development" certificate if you don't have one: Xcode > Settings > Accounts >
   Manage Certificates > "+" > Apple Development.
2. Export it and set the repository secrets:
   ```sh
   scripts/export-signing-cert.sh --confirm
   ```
   This lists your Apple Development identities, exports the one you pick to a password-protected
   `.p12`, and sets the `APPLE_CERTIFICATE_P12` (base64 of the `.p12`) and
   `APPLE_CERTIFICATE_PASSWORD` repository secrets with `gh secret set`. Run it without
   `--confirm` first to review the commands before they run.

With both secrets set, `release.yml` imports the certificate into a temporary keychain on the
macOS runners, signs with it, and deletes the keychain afterwards. Without them it falls back to
the ad-hoc path unchanged.

To tell a signed build from an ad-hoc one:
```sh
codesign -dv /Applications/Khapun.app
```
Ad-hoc shows `Signature=adhoc`; a real identity shows `Authority=Apple Development: ...`.

The Accessibility grant is lost once when switching from ad-hoc to signed (or between different
signing identities) — users re-grant it after that one update. Later updates with the same
identity keep the grant.

## Enabling real signing later

### macOS (Developer ID, notarized)

Needs a paid Apple Developer account. Add these repository secrets (Settings > Secrets and
variables > Actions):

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE_P12` | `base64 -i DeveloperID.p12` of the *Developer ID Application* certificate + key |
| `APPLE_CERTIFICATE_PASSWORD` | the `.p12` export password |
| `APPLE_ID` | Apple ID email used for notarization |
| `APPLE_PASSWORD` | an app-specific password for that Apple ID |
| `APPLE_TEAM_ID` | the 10-character team ID |

This reuses the `APPLE_CERTIFICATE_P12` / `APPLE_CERTIFICATE_PASSWORD` secrets and the "Import the
Apple Development signing certificate" step from above (it imports whatever `.p12` it is given);
change that step's `awk` filter from `Apple Development` to `Developer ID Application`, uncomment
the `APPLE_ID`/`APPLE_PASSWORD`/`APPLE_TEAM_ID` env lines on the tauri-action step, and
`scripts/export-signing-cert.sh` to export the Developer ID identity instead. tauri-action then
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
