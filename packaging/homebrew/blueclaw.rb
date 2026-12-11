cask "blueclaw" do
  version "@VERSION@"
  sha256 "@SHA256@"

  url "https://github.com/devgony/blueclaw/releases/download/v#{version}/blueclaw-#{version}-macos-universal.zip"
  name "blueclaw"
  desc "Status dashboard for ZMK keyboards, especially split keyboards"
  homepage "https://github.com/devgony/blueclaw"

  depends_on :macos

  app "blueclaw.app"

  # The app is not notarized: with the quarantine flag on, macOS will not open it.
  postflight_steps do
    run "/usr/bin/xattr",
        args:         ["-dr", "com.apple.quarantine", "{{appdir}}/blueclaw.app"],
        must_succeed: false
  end

  # "Start at login" survives an upgrade: only `zap` removes its launch agent.
  uninstall quit: "io.github.devgony.blueclaw"

  zap launchctl: "blueclaw",
      trash:     [
        "~/Library/Application Support/blueclaw",
        "~/Library/LaunchAgents/blueclaw.plist",
      ]
end
