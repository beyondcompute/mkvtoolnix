# Release url, sha256, and bottle do blocks are populated per tag in beyondcompute/homebrew-tap.
class Mkvtui < Formula
  desc "Terminal UI and headless core for remuxing Matroska files"
  homepage "https://github.com/beyondcompute/mkvtoolnix"
  url "https://github.com/beyondcompute/mkvtoolnix/archive/refs/tags/mkvtui-v0.0.2.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license "GPL-2.0-or-later"

  livecheck do
    url :stable
    regex(/^mkvtui-v?(\d+(?:\.\d+)+)$/i)
  end

  depends_on "autoconf" => :build
  depends_on "automake" => :build
  depends_on "cmark" => :build
  depends_on "docbook-xsl" => :build
  depends_on "gettext" => :build
  depends_on "nlohmann-json" => :build
  depends_on "pkgconf" => :build
  depends_on "qtmultimedia" => :build
  depends_on "qtsvg" => :build
  depends_on "rust" => :build
  depends_on "utf8cpp" => :build

  depends_on "boost"
  depends_on "flac"
  depends_on "fmt"
  depends_on "gmp"
  depends_on "libebml"
  depends_on "libmatroska"
  depends_on "libogg"
  depends_on "libvorbis"
  depends_on "pugixml"
  depends_on "qtbase"

  uses_from_macos "libxslt" => :build
  uses_from_macos "ruby" => :build

  on_macos do
    depends_on "gettext"
  end

  on_linux do
    depends_on "zlib-ng-compat"
  end

  def install
    rm_r(buildpath.glob("lib/*") - buildpath.glob("lib/{avilib,librmff}*"))

    ENV.append "CXXFLAGS", "-std=c++20"

    features = %w[flac gmp libebml libmatroska libogg libvorbis]
    extra_includes = features.map { |f| formula_opt_include(f).to_s }
    extra_includes << "#{formula_opt_include("utf8cpp")}/utf8cpp"
    extra_libs = features.map { |f| formula_opt_lib(f).to_s }

    system "./autogen.sh"
    system "./configure",
           "--with-boost=#{formula_opt_prefix("boost")}",
           "--with-boost-libdir=#{formula_opt_lib("boost")}",
           "--with-docbook-xsl-root=#{formula_opt_prefix("docbook-xsl")}/docbook-xsl",
           "--with-extra-includes=#{extra_includes.join(";")}",
           "--with-extra-libs=#{extra_libs.join(";")}",
           "--enable-gui",
           "--disable-dbus",
           *std_configure_args

    system "rake", "-j#{ENV.make_jobs}", "apps:mkvmerge", "apps:mkvextract", "apps:core"

    ENV["CARGO_TARGET_DIR"] = (buildpath/"target").to_s
    system "cargo", "install", "--no-track", *std_cargo_args(root: libexec, path: "tui-rust")
    system "cargo", "install", "--no-track", *std_cargo_args(root: libexec, path: "encode-rust")

    (libexec/"bin").install "src/mkvtoolnix-core/mkvtoolnix-core", "src/mkvmerge", "src/mkvextract"
    bin.install_symlink libexec/"bin/mkvtui"
  end

  def caveats
    <<~EOS
      Optional: install ffmpeg for audio track re-encoding support:
        brew install ffmpeg
    EOS
  end

  test do
    require "open3"

    state_dir = testpath/"state"
    state_dir.mkpath
    ENV["MTXCORE_TEST_MODE"] = "1"
    ENV["MKVTOOLNIX_GUI_STATE_DIR"] = state_dir.to_s
    ENV["MKVTOOLNIX_GUI_CONFIG_FILE"] = (state_dir/"prefs.ini").to_s
    ENV["MKVTUI_THEME"] = "plain"
    if OS.mac?
      qt_home = testpath/".qttest-home"
      qt_home.mkpath
      ENV["CFFIXED_USER_HOME"] = qt_home.to_s
    end

    assert_match version.to_s, shell_output("#{bin}/mkvtui --version")
    assert_match "Show.S01E01", shell_output("#{bin}/mkvtui --preview --size 100x24 --theme plain")
    system libexec/"bin/mkvmerge", "--version"
    system libexec/"bin/mkvextract", "--version"

    send_frame = lambda do |io, obj|
      payload = JSON.generate(obj).b
      io.write("Content-Length: #{payload.bytesize}\r\n\r\n#{payload}")
      io.flush
    end

    read_frame = lambda do |io, err_io|
      headers = {}
      loop do
        line = io.gets("\n")
        odie "unexpected EOF from RPC child: #{err_io.read}" unless line

        stripped = line.sub(/\r?\n\z/, "")
        break if stripped.empty?

        key, val = stripped.split(":", 2)
        headers[key.strip.downcase] = val.strip
      end
      length = Integer(headers.fetch("content-length"))
      JSON.parse(io.read(length))
    end

    call_rpc = lambda do |stdin, stdout, stderr, req_id, method, params = nil|
      req = { jsonrpc: "2.0", id: req_id, method: }
      req[:params] = params unless params.nil?
      send_frame.call(stdin, req)
      notifications = []
      loop do
        msg = read_frame.call(stdout, stderr)
        unless msg.key?("id")
          notifications << msg
          next
        end
        odie "mismatched RPC id: #{msg.inspect}" if msg["id"] != req_id
        odie "#{method} returned error: #{msg["error"].inspect}" if msg.key?("error")
        return [msg["result"], notifications]
      end
    end

    Open3.popen3((libexec/"bin/mtx-encode").to_s, "serve") do |stdin, stdout, stderr, wait_thr|
      hello, = call_rpc.call(stdin, stdout, stderr, 1, "core.hello")
      assert hello.key?("protocol") && hello.key?("capabilities")
      call_rpc.call(stdin, stdout, stderr, 2, "core.shutdown")
      stdin.close
      assert_equal 0, wait_thr.value.exitstatus
    end

    srt_path = testpath/"sub.srt"
    srt_path.write <<~EOS
      1
      00:00:01,000 --> 00:00:02,000
      Homebrew
    EOS

    jpg_path = testpath/"poster.jpg"
    jpg_b64 = <<~EOS
      /9j/4AAQSkZJRgABAQAASABIAAD/4QBMRXhpZgAATU0AKgAAAAgAAYdpAAQAAAAB
      AAAAGgAAAAAAA6ABAAMAAAABAAEAAKACAAQAAAABAAAAAaADAAQAAAABAAAAAQAA
      AAD/7QA4UGhvdG9zaG9wIDMuMAA4QklNBAQAAAAAAAA4QklNBCUAAAAAABDUHYzZ
      jwCyBOmACZjs+EJ+/8AAEQgAAQABAwEiAAIRAQMRAf/EAB8AAAEFAQEBAQEBAAAA
      AAAAAAABAgMEBQYHCAkKC//EALUQAAIBAwMCBAMFBQQEAAABfQECAwAEEQUSITFB
      BhNRYQcicRQygZGhCCNCscEVUtHwJDNicoIJChYXGBkaJSYnKCkqNDU2Nzg5OkNE
      RUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6g4SFhoeIiYqSk5SVlpeYmZqi
      o6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2drh4uPk5ebn6Onq8fLz
      9PX29/j5+v/EAB8BAAMBAQEBAQEBAQEAAAAAAAABAgMEBQYHCAkKC//EALURAAIB
      AgQEAwQHBQQEAAECdwABAgMRBAUhMQYSQVEHYXETIjKBCBRCkaGxwQkjM1LwFWJy
      0QoWJDThJfEXGBkaJicoKSo1Njc4OTpDREVGR0hJSlNUVVZXWFlaY2RlZmdoaWpz
      dHV2d3h5eoKDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXG
      x8jJytLT1NXW19jZ2uLj5OXm5+jp6vLz9PX29/j5+v/bAEMAAgICAgICAwICAwUD
      AwMFBgUFBQUGCAYGBgYGCAoICAgICAgKCgoKCgoKCgwMDAwMDA4ODg4ODw8PDw8P
      Dw8PD//bAEMBAgICBAQEBwQEBxALCQsQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ
      EBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ/90ABAAB/9oADAMBAAIRAxEAPwD4vooo
      r+Uz/fw//9k=
    EOS
    jpg_path.binwrite(jpg_b64.unpack1("m"))
    out_mkv = testpath/"out.mkv"

    Open3.popen3((libexec/"bin/mkvtoolnix-core").to_s, "serve") do |stdin, stdout, stderr, wait_thr|
      hello, = call_rpc.call(stdin, stdout, stderr, 1, "core.hello", { checkMkvmerge: true })
      assert_includes hello.fetch("capabilities"), "coverArt"

      new_res, = call_rpc.call(stdin, stdout, stderr, 2, "merge.new", { paths: [srt_path.to_s] })
      assert_equal 1, new_res.fetch("files").length
      assert_equal 1, new_res.fetch("tracks").length

      call_rpc.call(stdin, stdout, stderr, 3, "merge.set", { key: "destination", value: out_mkv.to_s })

      choices = [{ path: jpg_path.to_s }, { generate: true }, nil, nil]
      plan, = call_rpc.call(stdin, stdout, stderr, 4, "merge.previewCoverArt", { choices: })
      assert_equal ["cover.jpg", "small_cover.jpg", nil, nil], plan.fetch("names")

      call_rpc.call(stdin, stdout, stderr, 5, "merge.applyCoverArt", { choices:, preview: plan })

      run_res, notes = call_rpc.call(stdin, stdout, stderr, 6, "merge.run", { overwrite: true })
      assert run_res.fetch("started")

      finished = notes.find { |n| n["method"] == "merge.finished" }&.dig("params")
      while finished.nil?
        note = read_frame.call(stdout, stderr)
        finished = note["params"] if note["method"] == "merge.finished"
      end
      assert_equal "ok", finished["status"]

      call_rpc.call(stdin, stdout, stderr, 7, "core.shutdown")
      stdin.close
      assert_equal 0, wait_thr.value.exitstatus
    end

    info = JSON.parse(shell_output("#{libexec}/bin/mkvmerge -J #{out_mkv}"))
    assert_equal 1, info.fetch("tracks").length
    atts = info.fetch("attachments")
    assert_equal ["cover.jpg", "small_cover.jpg"], atts.map { |a| a["file_name"] }.sort
    atts.each { |att| assert_equal "image/jpeg", att["content_type"] }

    tui_out = shell_output("#{bin}/mkvtui --isolated --no-measure --once --size 120x24 #{out_mkv}")
    assert_match "out.mkv", tui_out
    assert_match "cover.jpg", tui_out
    assert_match "small_cover.jpg", tui_out
  end
end
