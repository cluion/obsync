class Obsync < Formula
  desc "Open-source, self-hosted Obsidian Vault sync client"
  homepage "https://github.com/cluion/obsync"
  version "VERSION_PLACEHOLDER"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/cluion/obsync/releases/download/v#{version}/obsync-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    else
      url "https://github.com/cluion/obsync/releases/download/v#{version}/obsync-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/cluion/obsync/releases/download/v#{version}/obsync-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    else
      url "https://github.com/cluion/obsync/releases/download/v#{version}/obsync-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_PLACEHOLDER"
    end
  end

  def install
    bin.install "obsync"
  end

  test do
    system "#{bin}/obsync", "--version"
  end
end
