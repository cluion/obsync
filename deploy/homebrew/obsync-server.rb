class ObsyncServer < Formula
  desc "Open-source, self-hosted Obsidian Vault sync server"
  homepage "https://github.com/cluion/obsync"
  version "VERSION_PLACEHOLDER"

  depends_on "sqlite"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/cluion/obsync/releases/download/v#{version}/server_#{version}_darwin_arm64.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    else
      url "https://github.com/cluion/obsync/releases/download/v#{version}/server_#{version}_darwin_amd64.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/cluion/obsync/releases/download/v#{version}/server_#{version}_linux_arm64.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    else
      url "https://github.com/cluion/obsync/releases/download/v#{version}/server_#{version}_linux_amd64.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    end
  end

  def install
    bin.install "obsync-server"
  end

  test do
    system "#{bin}/obsync-server", "--version"
  end
end
