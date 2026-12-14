# Homebrew cask for Khapun.
#
# This file lives in the app repo as the template of record. To publish, fill in `version` and
# both `sha256` values from the release's dmgs (see RELEASING.md) and copy it into the tap
# repository turman17/homebrew-tap at Casks/khapun.rb. Users then install with:
#
#   brew install --cask turman17/tap/khapun
cask "khapun" do
  arch arm: "aarch64", intel: "x64"

  version "0.1.0"
  sha256 arm:   "0000000000000000000000000000000000000000000000000000000000000000",
         intel: "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/turman17/Khapun/releases/download/v#{version}/Khapun_#{version}_#{arch}.dmg"
  name "Khapun"
  desc "Clipboard manager that pastes several snippets at once"
  homepage "https://github.com/turman17/Khapun"

  depends_on macos: ">= :ventura"

  app "Khapun.app"

  caveats <<~EOS
    Khapun is not notarized (no paid Apple Developer account).
    After installing, clear the quarantine flag once:

      xattr -dr com.apple.quarantine /Applications/Khapun.app

    To paste for you, Khapun needs Accessibility permission. The Welcome
    window asks on first launch (System Settings > Privacy & Security >
    Accessibility). Without it, Khapun copies and you press Cmd+V yourself.
  EOS

  # History (SQLite) and window state. Secrets live in the login keychain under the service
  # "khapun"; remove them with Keychain Access if you want them gone too.
  zap trash: [
    "~/Library/Application Support/dev.turman17.khapun",
    "~/Library/Caches/dev.turman17.khapun",
    "~/Library/Preferences/dev.turman17.khapun.plist",
    "~/Library/Saved Application State/dev.turman17.khapun.savedState",
    "~/Library/WebKit/dev.turman17.khapun",
  ]
end
