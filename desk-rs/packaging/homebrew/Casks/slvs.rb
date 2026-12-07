cask "slvs" do
  version "0.1.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/@REPO@/releases/download/v#{version}/slvs-#{version}-arm64.dmg"
  name "S.L.V.S."
  desc "Project panel for Claude Code agents"
  homepage "https://github.com/@REPO@"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on :macos

  app "S.L.V.S..app"

  # The build is not signed with an Apple Developer ID: without this Gatekeeper blocks the first launch.
  # The quarantine is removed from the staged app before it is moved to /Applications (no App Management prompt).
  preflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{staged_path}}/S.L.V.S..app"]
  end

  uninstall quit: "local.slvs"

  # LaunchAgents (autostart and CLIProxy) are removed only on zap, so `brew upgrade` keeps them.
  zap launchctl: [
        "local.slvs",
        "local.slvs.cliproxy",
      ],
      trash:     [
        "~/.local/share/slvs",
        "~/.slvs-tools",
        "~/Library/Application Support/slvs",
        "~/Library/Caches/local.slvs",
        "~/Library/HTTPStorages/local.slvs",
        "~/Library/LaunchAgents/local.slvs.cliproxy.plist",
        "~/Library/LaunchAgents/local.slvs.plist",
        "~/Library/Preferences/local.slvs.plist",
        "~/Library/Saved Application State/local.slvs.savedState",
        "~/Library/WebKit/local.slvs",
      ]

  caveats <<~EOS
    S.L.V.S. is not signed with an Apple Developer ID. The quarantine attribute
    is removed after installation, so the app opens without a Gatekeeper prompt.
    If macOS still reports the app as damaged, run:
      xattr -dr com.apple.quarantine "#{appdir}/S.L.V.S..app"

    S.L.V.S. needs Claude Code. If `claude` is not installed:
      curl -fsSL https://claude.ai/install.sh | bash
    then run `claude` once in Terminal to sign in.
  EOS
end
