# Packaging

Distribution files that live outside the app's own build.

- `homebrew/khapun.rb` — Homebrew cask, the template of record. Each release fills in `version`
  and the two dmg `sha256` values and copies it to `Casks/khapun.rb` in
  [`turman17/homebrew-tap`](https://github.com/turman17/homebrew-tap). Steps: [RELEASING.md](../RELEASING.md).

The installers themselves (dmg, msi, NSIS exe, deb, AppImage) are built by Tauri from the
`bundle` section of `src-tauri/tauri.conf.json`, locally with `bun tauri build` and in CI by
`.github/workflows/release.yml`.
