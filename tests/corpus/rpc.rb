#!/usr/bin/env ruby
#
# Drive the RPC seam: framing, dispatch, session state and stable object ids.
#
#   rake tests:rpc
#
# The other suites exercise behaviour through the CLI, one process per
# operation. This one exists for what only the protocol has: a configuration
# held open across requests, ids that survive edits, and a wire format a
# front-end in another language has to be able to parse. A Ruby driver speaking
# it over a pipe is a reasonable stand-in for that front-end -- it shares no
# code with the server, only the protocol.
#
# Scenarios are written inline rather than as case directories. They assert
# specific claims about the protocol rather than comparing recorded output, so
# there is no golden to review and nothing to re-record; a change in behaviour
# should read as a failed assertion naming the rule it broke.

require "json"
require "timeout"
require "open3"
require "tmpdir"
require "fileutils"
require "rexml/document"
require "zlib"

ROOT_DIR   = File.expand_path("../..", __dir__)
CORPUS_DIR = File.expand_path(__dir__)
# The one this tree builds, not whatever is installed: these scenarios compare what
# it writes with what the core says it would write.
MKVMERGE   = File.join(ROOT_DIR, "src", "mkvmerge")
MKVEXTRACT = File.expand_path(ENV["MKVEXTRACT_BIN"] || File.join(ROOT_DIR, "src", "mkvextract"))
CORE       = File.expand_path(ENV["MTXCORE_BIN"] || File.join(ROOT_DIR, "src", "mkvtoolnix-core", "mkvtoolnix-core"))

abort "rpc: #{CORE} is not executable (rake apps:core)" unless File.executable?(CORE)

require_relative "rpc_client"

def start_client(tmp_dir, extra_env = {})
  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
    # Always pointed at the same place; with_fake_mux writes the file when a
    # scenario wants one. The server is spawned before a scenario body runs,
    # so this cannot be set later from the outside.
    "MTXCORE_FAKE_MUX_SCRIPT"    => File.join(tmp_dir, "mux.script"),
    "MTXCORE_FAKE_CASE_DIR"      => tmp_dir,
    # Settings::exeWithPath() finds mkvmerge through PATH, so the fake has to
    # be ahead of the real one there -- being in the working directory is not
    # enough, which cost an hour the first time.
    "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
  }
  Client.new([CORE, "serve"], tmp_dir, env.merge(extra_env))
end

class SkipScenario < StandardError; end
RESULTS = Hash.new(0)

def scenario(description, extra_env = {})
  Dir.mktmpdir("mtx-rpc-") do |tmp_dir|
    client = nil
    error = nil
    skipped = nil
    begin
      client = start_client(tmp_dir, extra_env)
      yield client, tmp_dir
    rescue SkipScenario => reason
      skipped = reason
    rescue StandardError => failure
      error = failure
    ensure
      begin
        client&.close
      rescue StandardError => failure
        error ||= failure
      end
    end

    if error
      puts "  FAIL     #{description}"
      puts "             #{error.message}"
      tail = client&.stderr_tail.to_s.dup.force_encoding("UTF-8").scrub
      puts tail.lines.map { |line| "             stderr: #{line}" }.join unless tail.empty?
      RESULTS[:failed] += 1
    elsif skipped
      puts "  SKIP     #{description} (#{skipped.message})"
      RESULTS[:skipped] += 1
    else
      puts "  ok       #{description}"
      RESULTS[:passed] += 1
    end
  end
end

# Read from the header rather than written down here, which is how it came to
# claim 20 after mkvmerge had moved to 21.
ID_JSON_FORMAT_VERSION = File.read(File.join(CORPUS_DIR, "..", "..", "src", "merge", "id_result.h"))[/ID_JSON_FORMAT_VERSION\s*=\s*(\d+)/, 1].to_i

def expect(condition, message)
  raise message unless condition
end

# The ${CASE_DIR}/${TMP} placeholders the corpus uses are expanded here too, so
# a fixture can be shared with it without the paths meaning anything different.
def fixture(tmp_dir, name)
  source = File.join(CORPUS_DIR, "fixtures", name)
  raise "no fixture named #{name}" unless File.exist?(source)

  target = File.join(tmp_dir, name)
  File.write(target, File.read(source)
                         .gsub("${CASE_DIR}", File.join(CORPUS_DIR, "fixtures"))
                         .gsub("${TMP}", tmp_dir))
  target
end

def write_wav(path, pcm_or_bytes = 4_800, channels: 2, rate: 48_000)
  pcm = pcm_or_bytes.is_a?(Integer) ? ("\0".b * pcm_or_bytes) : pcm_or_bytes
  File.binwrite(
    path,
    [ "RIFF", 36 + pcm.bytesize, "WAVEfmt ", 16, 1, channels, rate, rate * channels * 2, channels * 2, 16, "data", pcm.bytesize ]
      .pack("a4Va8VvvVVvva4V") + pcm
  )
  path
end

def wav_pcm_bytes(wav_bytes)
  pos = 12
  while pos + 8 <= wav_bytes.bytesize
    chunk_id = wav_bytes.byteslice(pos, 4)
    chunk_size = wav_bytes.byteslice(pos + 4, 4).unpack1("V")
    return wav_bytes.byteslice(pos + 8, chunk_size) if chunk_id == "data"

    pos += 8 + chunk_size + (chunk_size.odd? ? 1 : 0)
  end
  raise "missing RIFF data chunk in WAV (#{wav_bytes.bytesize} bytes)"
end

def assert_dominant_tone_wav(wav_bytes, wanted_hz, other_hz, label, rate: 48_000, min_frames: 4_800, expected_pcm: nil)
  pcm_bytes = wav_pcm_bytes(wav_bytes)
  expect(pcm_bytes == expected_pcm, "#{label}: lossless PCM payload mismatch (got #{pcm_bytes.bytesize}B vs expected #{expected_pcm.bytesize}B)") if expected_pcm
  samples = pcm_bytes.unpack("s<*")
  frames = samples.length / 2
  expect(frames >= min_frames, "#{label}: expected >= #{min_frames} frames, got #{frames}")
  half = frames / 2
  window_energy = lambda do |start_f, end_f, freq_hz|
    omega = 2.0 * Math::PI * freq_hz / rate
    cos_sum = 0.0
    sin_sum = 0.0
    sq_sum = 0.0
    (start_f...end_f).each do |i|
      mono = (samples[2 * i] + samples[2 * i + 1]) * 0.5
      sq_sum += mono * mono
      cos_sum += mono * Math.cos(omega * i)
      sin_sum += mono * Math.sin(omega * i)
    end
    rms = Math.sqrt(sq_sum / [end_f - start_f, 1].max)
    [rms, Math.hypot(cos_sum, sin_sum)]
  end
  [["early", 0, half], ["late", half, frames]].each do |wname, s_f, e_f|
    rms, wanted_e = window_energy.call(s_f, e_f, wanted_hz)
    _, other_e = window_energy.call(s_f, e_f, other_hz)
    expect(rms > 50.0, "#{label} (#{wname}): unexpectedly silent (rms=#{rms})")
    expect(wanted_e > other_e * 10.0, "#{label} (#{wname}): wanted #{wanted_hz} Hz (#{wanted_e}) <= 10x #{other_hz} Hz (#{other_e})")
  end
end

def write_png(path, width = 1, height = 1, colour = [ 255, 0, 0 ])
  chunk = ->(type, data) { [ data.bytesize ].pack("N") + type.b + data + [ Zlib.crc32(type.b + data) ].pack("N") }
  scanlines = ("\0".b + colour.pack("C*") * width) * height
  File.binwrite(
    path,
    "\x89PNG\r\n\x1a\n".b +
      chunk.call("IHDR", [ width, height, 8, 2, 0, 0, 0 ].pack("NNCCCCC")) +
      chunk.call("IDAT", Zlib.deflate(scanlines)) +
      chunk.call("IEND", "".b)
  )
  path
end

def write_chapters_xml(path, name = "Chapter 1")
  File.write(path, <<~XML)
    <?xml version="1.0" encoding="UTF-8"?>
    <Chapters>
      <EditionEntry>
        <ChapterAtom>
          <ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>
          <ChapterDisplay><ChapterString>#{name}</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
        </ChapterAtom>
      </EditionEntry>
    </Chapters>
  XML
  path
end

def strip_simple_tags(value)
  if value.is_a?(Hash)
    value.delete("simpleTags")
    value.each_value { |v| strip_simple_tags(v) }
  elsif value.is_a?(Array)
    value.each { |v| strip_simple_tags(v) }
  end
  value
end

def require_ffmpeg_flac(client)
  ffmpeg = system("ffmpeg", "-version", out: File::NULL, err: File::NULL)
  raise SkipScenario, "ffmpeg is unavailable" if ffmpeg.nil?
  expect(ffmpeg, "ffmpeg -version failed")
  extensions = client.result("prefs.fileTypes").fetch("types").flat_map { |entry| entry.fetch("extensions") }
  raise SkipScenario, "this mkvmerge build lacks FLAC support" unless extensions.include?("flac")
end

# A Matroska file that says nothing about its own track sizes.
#
# What a file from any other muxer looks like, and so the only kind measuring has
# anything to do with: mkvmerge writes statistics tags into everything it
# produces, and a file that states its sizes is skipped. `seconds` decides how
# long the walk takes, which is what the scenarios below need to control.
def bare_mkv(tmp_dir, name, seconds, extra = [])
  wav = write_wav(File.join(tmp_dir, "#{File.basename(name, '.mkv')}.wav"), 192_000 * seconds)

  target = File.join(tmp_dir, name)
  system(MKVMERGE, "-q", "--disable-track-statistics-tags", *extra, "-o", target, wav,
         out: File::NULL, err: File::NULL) || raise("could not build #{name}")

  target
end

def write_timed_srt(path, line)
  FileUtils.mkdir_p(File.dirname(path))
  File.write(path, "1\n00:00:00,000 --> 00:00:01,000\n#{line}\n\n")
  path
end

def run_mux_and_verify(client, dest)
  client.result("merge.set", "key" => "destination", "value" => dest)
  client.result("merge.run", "overwrite" => true)
  finished = client.wait_for_notification("merge.finished")
  status = finished.fetch("params").fetch("status")
  expect(status == "ok", "mux failed: #{finished.inspect}")
  out, st = Open3.capture2(MKVMERGE, "-J", dest)
  expect(st.success?, "mkvmerge -J failed on #{dest}")
  JSON.parse(out)
end

# Canned identification, the way the corpus does it: fake-mkvmerge reads
# <case dir>/identify/<basename>.json, and MTXCORE_FAKE_CASE_DIR points at the
# scratch directory.
def with_fake_identify(tmp_dir, basename, extra = {})
  FileUtils.cp(File.join(CORPUS_DIR, "fake-mkvmerge"), File.join(tmp_dir, "mkvmerge"))
  FileUtils.chmod(0o755, File.join(tmp_dir, "mkvmerge"))
  FileUtils.mkdir_p(File.join(tmp_dir, "identify"))

  document = {
    "attachments" => [], "chapters" => [], "errors" => [], "warnings" => [],
    "global_tags" => [], "track_tags" => [], "identification_format_version" => ID_JSON_FORMAT_VERSION,
    "file_name" => basename,
    "container" => { "recognized" => true, "supported" => true, "type" => "Matroska",
                     "properties" => { "container_type" => 17 } },
    "tracks" => [],
  }.merge(extra)

  File.write(File.join(tmp_dir, "identify", "#{basename}.json"), JSON.generate(document))
  FileUtils.touch(File.join(tmp_dir, basename))
end

puts "rpc: #{CORE}"

scenario "hello announces a protocol version and capabilities" do |c|
  hello = c.result("core.hello")
  expect(hello["protocol"] == 2, "expected protocol v2, got #{hello['protocol'].inspect}")
  expect(hello["capabilities"].include?("merge"), "expected a merge capability, got #{hello['capabilities'].inspect}")
  expect(!hello["capabilities"].include?("extractSubtitle"), "extractSubtitle should be retired in v2: #{hello['capabilities'].inspect}")
end

scenario "an unknown method is an error, not a crash" do |c|
  reply = c.call("nope.missing")
  expect(reply["error"], "expected an error object")
  expect(reply["error"]["code"] == -32601, "expected MethodNotFound, got #{reply['error']['code']}")
  # The connection must survive it.
  expect(c.result("core.hello")["protocol"], "server stopped answering after an unknown method")
end

scenario "a malformed frame is reported and the connection survives" do |c|
  c.write_raw("Content-Length: 7\r\n\r\nnotjson")
  reply = c.read_message
  expect(reply["error"], "expected a parse error")
  expect(reply["error"]["code"] == -32700, "expected ParseError, got #{reply['error']['code']}")
  expect(c.result("core.hello")["protocol"], "server stopped answering after a parse error")
end

scenario "header names are case-insensitive, as in HTTP" do |c|
  # A client built on an HTTP library in another language may lowercase them.
  # Refusing that looks from the outside like the server hanging: the message
  # is ignored and no reply ever arrives.
  body = JSON.generate("jsonrpc" => "2.0", "id" => 99, "method" => "core.hello", "params" => {})
  c.write_raw("content-length: #{body.bytesize}\r\n\r\n#{body}")

  reply = c.read_message
  expect(reply["id"] == 99, "expected an answer to the lowercase-header request, got #{reply.inspect}")
end

scenario "framing a client might plausibly vary is accepted" do |c|
  body = JSON.generate("jsonrpc" => "2.0", "id" => 98, "method" => "core.hello", "params" => {})

  # No space after the colon, and an unknown header alongside the length.
  c.write_raw("Content-Type: application/json\r\nContent-Length:#{body.bytesize}\r\n\r\n#{body}")
  expect(c.read_message["id"] == 98, "expected the request to be answered")
end

scenario "an implausible Content-Length is refused rather than waited on" do |c|
  # Without a cap the server allocates whatever number arrived and then blocks
  # reading a body that will never come. The distinction that matters is
  # between closing promptly and hanging -- an earlier version of this scenario
  # rescued both and so proved nothing.
  c.write_raw("Content-Length: 999999999\r\n\r\n")

  started = Time.now
  begin
    c.read_message
    raise "expected the connection to end rather than an answer"
  rescue Client::Timeout
    raise "the server hung instead of refusing the length"
  rescue Client::ConnectionClosed
    expect(Time.now - started < 5, "the connection closed, but only after #{(Time.now - started).round}s")
  end
end

[
  [ "a colon-less header line is refused rather than skipped", "BadHeaderWithoutColon\r\nContent-Length: 2\r\n\r\n{}" ],
  [ "non-digit Content-Length is refused",                    "Content-Length: abc\r\n\r\n{}" ],
  [ "Content-Length with trailing characters is refused",     "Content-Length: 10foo\r\n\r\n{}" ],
  [ "duplicate Content-Length is refused",                    "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}" ],
].each do |description, frame|
  scenario description do |c|
    c.write_raw(frame)
    begin
      c.read_message
      raise "expected the connection to end rather than an answer"
    rescue Client::Timeout
      raise "the server hung instead of refusing: #{description}"
    rescue Client::ConnectionClosed
      # Expected
    end
  end
end

scenario "a notification gets no reply" do |c|
  c.notify("merge.state")
  # If the server wrongly answered, this reply would carry the wrong id and
  # Client#call would raise.
  expect(c.result("core.hello")["protocol"], "expected the next request to answer normally")
end

scenario "a notification that fails is still silent" do |c|
  # There is nobody waiting for an answer, so a failure has nowhere to go.
  # Inventing an id to report it would be worse than saying nothing.
  c.notify("merge.removeFiles", "files" => [ "f999" ])
  c.notify("nope.missing")

  expect(c.result("core.hello")["protocol"], "expected the server to carry on after failed notifications")
end

scenario "a request with no method is refused, and one without an id is not answered" do |c|
  body = JSON.generate("jsonrpc" => "2.0", "id" => 77, "params" => {})
  c.write_raw("Content-Length: #{body.bytesize}\r\n\r\n#{body}")

  reply = c.read_message
  expect(reply["id"] == 77, "expected the reply to carry the request id")
  expect(reply["error"], "a request with no method must be an error")
  expect(reply["error"]["code"] == -32600, "expected InvalidRequest, got #{reply['error']['code']}")

  # The same thing without an id is a malformed notification: nothing to answer.
  body = JSON.generate("jsonrpc" => "2.0", "params" => {})
  c.write_raw("Content-Length: #{body.bytesize}\r\n\r\n#{body}")
  expect(c.result("core.hello")["protocol"], "expected silence, then normal service")
end

scenario "results and errors arrive under the right key" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "description" => "a job", "startNow" => false)
  expect(job["uuid"], "expected a job description under result")

  reply = c.call("jobs.remove", "uuid" => "00000000-0000-0000-0000-000000000000")
  expect(reply["error"] && !reply["result"], "an error must arrive under error")
  expect(reply["error"]["code"] == -32001, "expected UnknownObject (-32001), got #{reply['error']['code']}")

  # Note what this does *not* establish. The server used to tell the two apart
  # by looking for "code" and "message" keys in what a method returned, which
  # made those names unusable by any future method and would have turned a
  # result carrying them into a failure. That is fixed -- errors are tagged at
  # the source -- but no method returns those keys today, so restoring the old
  # sniffing still passes this scenario. The fix removes a trap rather than
  # changing behaviour, and only a method that returns "code" and "message"
  # could pin it.
end

scenario "the configuration persists across requests" do |c, tmp_dir|
  config = fixture(tmp_dir, "input.mtxcfg")
  opened = c.result("merge.open", "path" => config)
  expect(!opened["files"].empty?, "expected files after open")

  again = c.result("merge.state")
  expect(again["files"] == opened["files"], "state changed between requests without an operation")
end

scenario "object ids survive a removal, unlike positions" do |c, tmp_dir|
  config = fixture(tmp_dir, "input.mtxcfg")
  before = c.result("merge.open", "path" => config)
  expect(before["files"].size >= 2, "fixture needs at least two files")

  first, second = before["files"][0]["id"], before["files"][1]["id"]
  after = c.result("merge.removeFiles", "files" => [ first ])

  expect(after["files"].size == before["files"].size - 1, "expected one fewer file")
  expect(after["files"].first["id"] == second,
         "the surviving file should keep id #{second}, got #{after['files'].first['id']}")
  expect(!after["files"].map { |f| f["id"] }.include?(first), "the removed id is still present")
end

scenario "a stale id is refused rather than resolving to another object" do |c, tmp_dir|
  before = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  removed = before["files"].first["id"]
  c.result("merge.removeFiles", "files" => [ removed ])

  reply = c.call("merge.removeFiles", "files" => [ removed ])
  expect(reply["error"], "a removed id must not resolve again")
  expect(reply["error"]["code"] == -32001, "expected UnknownObject, got #{reply['error']['code']}")
end

scenario "buildOptions returns an unescaped argv array" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  # A destination containing spaces, so that anything quoting or rewriting it
  # would be visible.
  #
  # Note the limit of this check: effectiveOptions() never shell-quotes -- only
  # formatted() does -- and its escape-mode argument selects path separator
  # handling, which is a no-op on a platform whose native separator is already
  # "/". So this pins "the destination reaches argv verbatim", which is the
  # property that matters, and cannot distinguish the escape modes themselves.
  destination = File.join(tmp_dir, "a destination with spaces.mkv")
  c.result("merge.set", "key" => "destination", "value" => destination)

  options = c.result("merge.buildOptions")["options"]
  expect(options.is_a?(Array), "options must be an array")
  expect(options.include?("--output"), "expected --output among #{options.first(6).inspect}")

  emitted = options[options.index("--output") + 1]
  expect(emitted == destination,
         "the destination must arrive verbatim for exec(), got #{emitted.inspect}")
end

scenario "a refused open leaves the previous configuration untouched" do |c, tmp_dir|
  before = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  expect(!before["files"].empty?, "expected files after the first open")

  broken = File.join(tmp_dir, "broken.mtxcfg")
  File.write(broken, "this is not a settings file at all\n")

  reply = c.call("merge.open", "path" => broken)
  expect(reply["error"], "expected the load to be refused")
  expect(reply["error"]["code"] == -32003, "expected InvalidConfig, got #{reply['error']['code']}")

  # Losing an open configuration to a mistyped path would be a bad trade.
  after = c.result("merge.state")
  expect(after["files"] == before["files"],
         "a refused open must not disturb what was already open")
end

scenario "opening a project with an incomplete track order preserves the current project and undo" do |c, tmp_dir|
  path = fixture(tmp_dir, "input.mtxcfg")
  c.result("merge.open", "path" => path)
  c.result("merge.set", "key" => "title", "value" => "An unsaved edit")
  before = c.result("merge.state")

  broken = JSON.parse(File.read(path))
  broken.dig("input", "trackOrder").pop
  File.write(path, JSON.generate(broken))

  reply = c.call("merge.open", "path" => path)
  expect(reply.dig("error", "code") == -32003, "the incomplete project was accepted")
  expect(c.result("merge.state") == before, "the refused open changed the project or its undo history")
end

scenario "setCopy reports the value applied, not the value asked for" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  parent = state["tracks"].find { |t| !t["appended"] }
  child  = state["tracks"].find { |t| t["appended"] }
  expect(parent && child, "fixture needs an appended track")

  expect(c.result("merge.setCopy", "tracks" => [ parent["id"] ], "copy" => false)["applied"] == [ false ],
         "excluding a parent should apply")

  # The parent is excluded, so the child cannot be included; the server must
  # say so rather than report success.
  applied = c.result("merge.setCopy", "tracks" => [ child["id"] ], "copy" => true)["applied"]
  expect(applied == [ false ], "including a child of an excluded parent must report [false], got #{applied.inspect}")
end

scenario "state carries enough detail to tell two tracks apart" do |c, tmp_dir|
  with_fake_identify(tmp_dir, "Feature.mkv",
                     "tracks" => [
                       { "codec" => "AC-3", "id" => 0, "type" => "audio",
                         "properties" => { "language" => "eng", "number" => 1,
                                           "audio_channels" => 6, "audio_sampling_frequency" => 48_000 } },
                       { "codec" => "AC-3", "id" => 1, "type" => "audio",
                         "properties" => { "language" => "eng", "number" => 2,
                                           "audio_channels" => 2, "audio_sampling_frequency" => 48_000 } },
                     ])

  state = c.result("merge.addFiles", "paths" => [ File.join(tmp_dir, "Feature.mkv") ])

  # Two English AC-3 tracks. Without the identification properties they are
  # indistinguishable in a list, and choosing between them is guesswork.
  first, second = state["tracks"]
  expect(first["properties"]["audio_channels"] == 6, "expected 6 channels on the first track")
  expect(second["properties"]["audio_channels"] == 2, "expected 2 channels on the second")

  # Raw values, not rendered sentences: formatting belongs to the front-end.
  expect(first["properties"]["audio_sampling_frequency"] == 48_000,
         "the sampling frequency should arrive as a number")

  # mkvmerge reports no per-file size, so the core reads it off the filesystem.
  expect(state["files"].first["size"].is_a?(Integer), "expected a file size in bytes")
end

scenario "identify.file inspects without adding" do |c, tmp_dir|
  with_fake_identify(
    tmp_dir,
    "Probe.mkv",
    "tracks" => [ { "codec" => "AC-3", "id" => 0, "type" => "audio",
                    "properties" => { "language" => "eng", "number" => 1 } } ]
  )

  before = c.result("merge.state")
  probed = c.result("identify.file", "path" => File.join(tmp_dir, "Probe.mkv"))

  expect(probed["container"] == "Matroska", "expected the container, got #{probed['container'].inspect}")
  expect(probed["containerId"] == "Matroska", "expected stable containerId, got #{probed['containerId'].inspect}")
  expect(probed["tracks"].size == 1, "expected one track, got #{probed['tracks'].size}")
  expect(probed["tracks"].first["language"] == "en", "expected BCP 47 normalisation, got #{probed['tracks'].first['language'].inspect}")

  # Inspecting must not commit: addFiles applies defaults, sorts by type and
  # recomputes the destination, and a file picker should be able to look first.
  expect(c.result("merge.state") == before, "identify.file changed the configuration")
  expect(before["files"].empty?, "precondition: unexpected files before add")

  added = c.result("merge.addFiles", "paths" => [ File.join(tmp_dir, "Probe.mkv") ])
  expect(added["files"].first["containerId"] == "Matroska",
         "state file missing stable containerId: #{added['files'].first.inspect}")
end

scenario "the track schema describes what applies where" do |c|
  props = c.result("merge.trackSchema")["properties"]
  by_key = props.to_h { |p| [ p["key"], p ] }

  expect(props.size > 10, "expected a meaningful schema, got #{props.size} properties")
  expect(by_key["language"]["kind"] == "language", "language should declare its own kind")
  expect(by_key["compression"]["choices"], "an enum property must publish its choices")

  # The asymmetry that is easy to get backwards, and the reason this endpoint
  # exists at all: identity properties are inherited by an appended track,
  # per-segment ones are not.
  expect(by_key["language"]["skipWhenAppended"] == true, "language is inherited by appended tracks")
  expect(by_key["characterSet"]["skipWhenAppended"] == false, "character set applies per appended segment")

  # Type applicability, so a front-end never has to know this itself.
  expect(by_key["textDescriptions"]["appliesTo"] == [ "subtitles" ],
         "text descriptions are subtitles-only, got #{by_key['textDescriptions']['appliesTo'].inspect}")
  expect(by_key["defaultDuration"]["appliesTo"] == [ "video" ],
         "default duration is video-only, got #{by_key['defaultDuration']['appliesTo'].inspect}")

  # A path is not a value, and a front-end has to be able to tell: a value goes in
  # a cell or a text document, a path wants a chooser. There is nothing to complete
  # against in a text buffer, the core stores free text as typed, and nothing
  # refuses a mistyped one until mkvmerge does at mux time.
  #
  # Declared here rather than recognised by key on the far side, which would be a
  # second copy of this table and wrong the first time a property is added to it.
  expect(by_key["tags"]["kind"] == "path",
         "a track's tags file is a path, got #{by_key['tags']['kind'].inspect}")
  expect(by_key["name"]["kind"] == "string",
         "a track name is a value, got #{by_key['name']['kind'].inspect}")
  expect(by_key["name"]["appliesTo"].include?("attachment"), "attachment rows should offer Name")

  # A `string` property with a syntax says what the syntax is. Three of them have
  # one that mkvmerge defines and the kind cannot express -- a front-end printing
  # "text" over a field that wants `-200` or `25/24` has spent a line teaching
  # nothing. The words come from doc/man/mkvmerge.xml, so they cannot drift from the
  # option that has to accept them.
  [ [ "delay", "millisecond" ], [ "stretchBy", "ratio" ], [ "defaultDuration", "unit" ],
    [ "characterSet", "character set" ] ].each do |key, said|
    expect(by_key[key]["hint"].to_s.include?(said),
           "#{key} should describe its syntax, got #{by_key[key]['hint'].inspect}")
  end

  # And a property the kind already describes sends none, so a front-end can tell
  # "no guidance" from "guidance is the empty string".
  expect(!by_key["default"].key?("hint"), "a bool needs no hint, got #{by_key['default']['hint'].inspect}")
  expect(!by_key["name"].key?("hint"), "a plain string needs no hint")

  globals = c.result("merge.globalSchema").values.first.to_h { |p| [ p["key"], p ] }
  [ "globalTags", "chapters" ].each do |key|
    expect(globals[key]["kind"] == "path", "#{key} is a path, got #{globals[key]['kind'].inspect}")
  end

  # The chapter timing globals take the same --chapter-sync syntax as a track's
  # delay and stretch, so they carry the same wording.
  expect(globals["chapter-delay"]["hint"].to_s.include?("millisecond"), "chapter delay should describe its syntax")
  expect(globals["chapter-stretch-by"]["hint"].to_s.include?("ratio"), "chapter stretch should describe its syntax")
end

scenario "setTrack reports what it applied, not what was asked" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  parent = state["tracks"].find { |t| !t["appended"] }
  child  = state["tracks"].find { |t| t["appended"] }
  expect(parent && child, "fixture needs an appended track")

  out = c.result("merge.setTrack",
                 "tracks" => [ parent["id"], child["id"] ],
                 "props"  => { "language" => "ger", "name" => "Commentary" })

  applied = out["applied"].to_h { |a| [ a["id"], a ] }
  skipped = out["skipped"].to_h { |s| [ s["id"], s["reason"] ] }

  # The core normalises on the way in; echoing the request would show a value
  # the configuration does not have.
  expect(applied[parent["id"]]["language"] == "de",
         "ger should be normalised to de, got #{applied[parent['id']]['language'].inspect}")

  # An appended track inherits its identity, so it is skipped with a reason a
  # front-end can branch on.
  expect(skipped[child["id"]] == "appended",
         "the appended track should be skipped as appended, got #{skipped[child['id']].inspect}")

  # One round trip: the reply carries the new state.
  expect(out["state"], "setTrack must return the new state")
  expect(out["state"] == c.result("merge.state"), "the returned state must match a fresh fetch")
end

scenario "a per-segment property does reach an appended track" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  child = state["tracks"].find { |t| t["appended"] }

  out = c.result("merge.setTrack", "tracks" => [ child["id"] ], "props" => { "characterSet" => "ISO-8859-15" })

  expect(out["skipped"].empty?, "character set is not inherited, so it must apply: #{out['skipped'].inspect}")
  expect(out["applied"].first["characterSet"] == "ISO-8859-15", "the value should be stored")
end

scenario "a property is refused for a track type it does not apply to" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  subtitle = state["tracks"].find { |t| t["type"] == "subtitles" && !t["appended"] }
  expect(subtitle, "fixture needs a subtitle track")

  # defaultDuration is video-only. Without server-side type filtering this would
  # silently apply to a subtitle track, and a front-end would have to know the
  # applicability table itself -- the duplication this whole design exists to
  # prevent.
  out = c.result("merge.setTrack", "tracks" => [ subtitle["id"] ], "props" => { "defaultDuration" => "25p" })

  expect(out["applied"].empty?, "a video-only property must not apply to subtitles: #{out['applied'].inspect}")
  expect(out["skipped"].first["reason"] == "type-mismatch",
         "expected type-mismatch, got #{out['skipped'].first['reason'].inspect}")

  # And the mirror case: a subtitles-only property on the same track does apply.
  out = c.result("merge.setTrack", "tracks" => [ subtitle["id"] ], "props" => { "textDescriptions" => true })
  expect(out["applied"].size == 1, "a subtitles-only property should apply to a subtitle track")
end

scenario "setTrack refuses a malformed request outright" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  id    = state["tracks"].first["id"]

  # A typo should be heard about, not half-applied.
  reply = c.call("merge.setTrack", "tracks" => [ id ], "props" => { "nonsense" => "x" })
  expect(reply["error"], "an unknown property must be refused")
  expect(reply["error"]["message"].include?("nonsense"), "the message should name the property")

  reply = c.call("merge.setTrack", "tracks" => [ id ], "props" => { "language" => "not-a-language-!!" })
  expect(reply["error"], "an invalid language tag must be refused")

  reply = c.call("merge.setTrack", "tracks" => [ "t999" ], "props" => { "name" => "x" })
  expect(reply["error"]["code"] == -32001, "an unknown track must be UnknownObject")

  # A good value alongside a bad one, ordered so the good one is written first.
  # Keys are applied in sorted order, so "default" comes before "language": the
  # check that catches a bad tag used to run mid-write, and left the flag
  # flipped on a request it then refused. Ordering it the other way round --
  # "language" before "name" -- passes either way, which is why the test that
  # was here proved nothing.
  flipped = !state["tracks"].first["default"]
  reply = c.call("merge.setTrack",
                 "tracks" => [ id ],
                 "props"  => { "default" => flipped, "language" => "not-a-language-!!" })
  expect(reply["error"], "a bad value must refuse the whole request")
  expect(c.result("merge.state")["tracks"].first["default"] != flipped,
         "and the key sorted before it must not have been written")

  reply = c.call("merge.setTrack", "tracks" => [ id ], "props" => { "compression" => "nonsense-codec" })
  expect(reply["error"], "an invalid enum choice must be refused")

  # None of that should have changed anything.
  expect(c.result("merge.state") == state, "a refused setTrack must leave the configuration alone")
end

scenario "canDrop is a query, and says why" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  appended = state["tracks"].find { |t| t["appended"] }
  expect(appended, "fixture needs an appended track")

  # Moving an appended track to the top level is refused, and the reason is a
  # slug a front-end can branch on rather than English it would have to parse.
  verdict = c.result("merge.canDrop", "tracks" => [ appended["id"] ], "target" => "root")
  expect(verdict["allowed"] == false, "an appended track cannot go to the root")
  expect(verdict["reason"] == "appended-needs-a-target",
         "expected a stable slug, got #{verdict['reason'].inspect}")
  expect(verdict["message"] != verdict["reason"], "message should be prose, distinct from the slug")

  # Asking must not change anything -- that is what makes it a query.
  expect(c.result("merge.state")["tracks"] == state["tracks"], "canDrop modified the configuration")
end

scenario "moving files reorders them and keeps their ids" do |c, tmp_dir|
  before = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  expect(before["files"].size >= 2, "fixture needs two files")

  ids_before = before["files"].map { |f| f["id"] }
  after = c.result("merge.moveFiles", "files" => [ ids_before[1] ], "direction" => "up")
  ids_after = after["files"].map { |f| f["id"] }

  expect(ids_after != ids_before, "expected the order to change")
  expect(ids_after.sort == ids_before.sort, "moving must not mint or drop ids: #{ids_after.inspect}")
  expect(ids_after.first == ids_before[1], "the moved file should now be first")
end

# A mux is faked the way the corpus fakes one: a copy of fake-mkvmerge in the
# working directory beats the real binary to Settings::exeWithPath(), and
# MTXCORE_FAKE_MUX_SCRIPT names the output to replay. Provoking a real warning
# or a real failure on demand is awkward; the contract under test is the #GUI#
# protocol and the exit code, not whatever produced them.
def with_fake_mux(tmp_dir, script)
  FileUtils.cp(File.join(CORPUS_DIR, "fake-mkvmerge"), File.join(tmp_dir, "mkvmerge"))
  FileUtils.chmod(0o755, File.join(tmp_dir, "mkvmerge"))
  File.write(File.join(tmp_dir, "mux.script"), script)
end

def with_real_id_and_fake_mux(tmp_dir, script)
  File.write(File.join(tmp_dir, "mux.script"), script)
  wrapper = File.join(tmp_dir, "mkvmerge")
  File.write(wrapper, <<~RUBY)
    #!/usr/bin/env ruby
    if ARGV.include?("--gui-mode")
      exec #{File.join(CORPUS_DIR, "fake-mkvmerge").inspect}, *ARGV
    else
      exec #{MKVMERGE.inspect}, *ARGV
    end
  RUBY
  File.chmod(0o755, wrapper)
end

def wait_for_file(path, timeout = 5.0)
  deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout
  until File.exist?(path)
    raise "timed out waiting for #{path}" if Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline
    sleep 0.01
  end
end

scenario "a mux streams progress while the session stays responsive" do |c, tmp_dir|
  # The leading #exit chooses the status; the rest is replayed as --gui-mode
  # output, markers and all.
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    The file 'out.mka' has been opened for writing.
    #GUI#progress 50%
    #sleep 1
    #GUI#progress 100%
    Multiplexing took 0 seconds.
  SCRIPT
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  # Started, not performed: a mux is minutes, and a reply that took minutes
  # would stall every other request behind it. The session answers while it
  # runs -- which is what a front-end draws progress from, and what lets it be
  # stopped.
  started = c.result("merge.run")
  expect(started["started"] == true, "merge.run should report that it started, got #{started.inspect}")
  expect(c.result("merge.state")["muxing"] == true, "and the state should say one is running")

  outcome = c.wait_for_notification("merge.finished")["params"]

  progress = c.notifications.select { |n| n["method"] == "merge.progress" }
             .map { |n| n["params"]["percent"] }
  lines = c.notifications.select { |n| n["method"] == "merge.line" }

  expect(outcome["status"] == "ok", "expected a clean run, got #{outcome.inspect}")
  expect(c.result("merge.state")["muxing"] == false, "and the state should say it is over")

  # The output is where it was asked for. mkvmerge wrote into a working
  # directory beside it -- the fake writes wherever --output says -- and a clean
  # finish moves everything across, so this is the test that the move happens at
  # all rather than the staging quietly swallowing the result.
  destination = c.result("merge.state")["global"]["destination"]
  expect(File.exist?(destination), "the output should be at #{destination}")

  litter = Dir.glob(File.join(File.dirname(destination), ".mkvtoolnix-core-*"))
  expect(litter.empty?, "and the working directory should be gone, found #{litter.inspect}")
  expect(progress == progress.sort, "progress must not go backwards: #{progress.inspect}")
  expect(progress.include?(100), "expected a 100% report, got #{progress.inspect}")
  expect(!lines.empty?, "expected output lines as notifications")
  expect(lines.none? { |l| l["params"]["text"].include?("#GUI#") },
         "the #GUI# markers must be stripped before a front-end sees them")
end

scenario "a running mux can be stopped" do |c, tmp_dir|
  # Aborted was in MuxOutcome::Status from the beginning with nothing able to
  # produce it: the runner waited on the process for as long as the mux took,
  # so there was no moment at which anything could ask it to stop.
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #sleep 30
    #GUI#progress 100%
  SCRIPT
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  c.result("jobs.add", "startNow" => true)
  c.result("merge.run")

  # The session answers while it runs. That is the point of the thread, and it
  # is what makes stopping possible at all.
  expect(c.result("merge.state")["muxing"] == true, "the state should say one is running")
  queued = c.call("jobs.runPending")
  expect(queued.dig("error", "message")&.include?("foreground mux"), "the queue could block abort: #{queued.inspect}")

  stopped = c.result("merge.abort")
  expect(stopped["stopping"] == true, "abort should report that it asked")

  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "aborted", "expected an aborted run, got #{outcome.inspect}")
  expect(c.result("merge.state")["muxing"] == false, "and nothing running afterwards")

  # The destination is never a lie. mkvmerge wrote into a working directory
  # beside it -- the fake writes there too, being told where by --output -- and
  # only a clean finish moves anything into place. Before this, a stopped mux
  # left a sanitised fragment at the destination that plays, and therefore looks
  # finished.
  destination = JSON.parse(File.read(fixture(tmp_dir, "input.mtxcfg")))["destination"] rescue nil
  destination ||= c.result("merge.state")["global"]["destination"]

  expect(!File.exist?(destination), "a stopped mux must leave nothing at #{destination}")

  # And no litter beside it.
  litter = Dir.glob(File.join(File.dirname(destination), ".mkvtoolnix-core-*"))
  expect(litter.empty?, "the working directory should be gone, found #{litter.inspect}")

  # Nothing to stop is not an error the front-end has to distinguish, but it is
  # not silence either: a key that reports success while doing nothing is worse.
  reply = c.call("merge.abort")
  expect(reply["error"], "aborting nothing should say so")
end

scenario "queue operations leave unrelated completed jobs byte-identical" do |c, tmp_dir|
  with_fake_mux(tmp_dir, "#exit 0\n")
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  old = c.result("jobs.add", "description" => "completed earlier")
  file = File.join(tmp_dir, "jobQueue", "{#{old['uuid']}}.mtxcfg")
  completed = JSON.parse(File.read(file))
  completed.merge!("status" => 4, "warnings" => [ "earlier warning" ],
                   "warningsAcknowledged" => 1, "fullOutput" => [ "Warning: earlier warning" ])
  original = JSON.generate(completed)
  File.binwrite(file, original)

  pending = c.result("jobs.add", "description" => "new job", "startNow" => true)
  expect(File.binread(file) == original, "adding a job rewrote completed history")
  expect(c.result("jobs.runPending")["ran"] == 1, "the new job did not run")
  expect(File.binread(file) == original, "running a job rewrote completed history")
  c.result("jobs.remove", "uuid" => pending["uuid"])
  expect(File.binread(file) == original, "removing a job rewrote completed history")
end

scenario "a running mux freezes the configuration it is writing" do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #sleep 30
    #GUI#progress 100%
  SCRIPT
  before   = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  appended = before["files"].find { |file| file["appended"] }
  first_f  = before["files"].first["id"]
  first_t  = before["tracks"].first["id"]
  extra    = write_wav(File.join(tmp_dir, "extra.wav"), 2_400)
  att_path = File.join(tmp_dir, "note.txt")
  File.write(att_path, "attachment")
  c.result("merge.run")

  # Every mutating (RefuseWhileBusy) RPC must be rejected while a mux is running.
  busy_calls = [
    [ "merge.new",                 {} ],
    [ "merge.open",                { "path" => fixture(tmp_dir, "input.mtxcfg") } ],
    [ "merge.save",                { "path" => File.join(tmp_dir, "blocked.mtxcfg") } ],
    [ "merge.addFiles",            { "paths" => [ extra ] } ],
    [ "merge.installEncodedTrack", { "track" => first_t, "path" => extra } ],
    [ "merge.appendFiles",         { "paths" => [ extra ], "target" => first_f } ],
    [ "merge.unappendFiles",       { "files" => [ appended["id"] ] } ],
    [ "merge.removeFiles",         { "files" => [ first_f ] } ],
    [ "merge.moveFiles",           { "files" => [ first_f ], "direction" => "down" } ],
    [ "merge.moveTracks",          { "tracks" => [ first_t ], "direction" => "down" } ],
    [ "merge.addAttachments",      { "paths" => [ att_path ] } ],
    [ "merge.removeAttachments",   { "attachments" => [ "a0" ] } ],
    [ "merge.applyCoverArt",       { "choices" => [ nil, nil, nil, nil ], "preview" => { "names" => [ nil, nil, nil, nil ], "renames" => [] } } ],
    [ "merge.replaceMetadata",     { "track" => first_t, "path" => att_path } ],
    [ "merge.setCopy",             { "tracks" => [ first_t ], "copy" => false } ],
    [ "merge.setTrack",            { "tracks" => [ first_t ], "props" => { "name" => "blocked" } } ],
    [ "merge.editTracks",          { "edits" => [ { "kind" => "copy", "track" => first_t, "copy" => false } ] } ],
    [ "merge.set",                 { "key" => "destination", "value" => File.join(tmp_dir, "different.mkv") } ],
    [ "merge.undo",                {} ],
    [ "merge.redo",                {} ],
  ]

  # Cross-check against rpc_request.h / rpc_request.cpp so newly added RefuseWhileBusy
  # commands cannot slip past busy-guard testing.
  req_h   = File.read(File.join(ROOT_DIR, "src", "mkvtoolnix-core", "rpc_request.h"))
  req_cpp = File.read(File.join(ROOT_DIR, "src", "mkvtoolnix-core", "rpc_request.cpp"))
  refuse_structs = req_h.scan(/struct\s+(\w+)\s*\{[^}]*BusyPolicy::RefuseWhileBusy/m).flatten
  struct_to_method = {}
  starts = req_cpp.enum_for(:scan, /if \(method == Q\("([a-zA-Z.]+)"\)\)/).map { [Regexp.last_match(1), Regexp.last_match.begin(0)] }
  starts.each_with_index do |(method, from), idx|
    to = starts[idx + 1]&.last || req_cpp.length
    block = req_cpp[from...to]
    refuse_structs.each do |st|
      struct_to_method[st] = method if block.match?(/\b#{Regexp.escape(st)}\s*\{/)
    end
  end
  declared_busy = struct_to_method.values.uniq.sort
  tested_busy   = busy_calls.map(&:first).sort
  expect(declared_busy == tested_busy,
         "busy-guard test list drifted from rpc_request.h RefuseWhileBusy declarations: declared=#{declared_busy.inspect}, tested=#{tested_busy.inspect}")

  busy_calls.each do |method, params|
    reply = c.call(method, params)
    expect(reply["error"], "#{method} changed a configuration while it was being muxed")
    msg = reply["error"]["message"].to_s
    expect(reply["error"]["code"] == -32602 && (msg.include?("cannot be changed") || msg.include?("mux is running")),
           "#{method} returned the wrong refusal: #{reply.inspect}")
  end

  after = c.result("merge.state")
  expect(after["files"] == before["files"], "a refused edit changed the files")
  expect(after["global"] == before["global"], "a refused edit changed the global settings")

  c.result("merge.abort")
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "aborted", "the frozen mux could not be stopped")
end

scenario "a successful staged mux replaces an existing destination" do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 100%
  SCRIPT
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  destination = c.result("merge.state")["global"]["destination"]
  FileUtils.mkdir_p(File.dirname(destination))
  File.write(destination, "previous output")

  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]

  expect(outcome["status"] == "ok", "replacement failed: #{outcome.inspect}")
  expect(File.read(destination) != "previous output", "the old destination was not replaced")
  backups = Dir.glob(File.join(File.dirname(destination), ".mkvtoolnix-core-backup-*"))
  expect(backups.empty?, "replacement left backups behind: #{backups.inspect}")
end

scenario "a job round-trips through the queue" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  expect(c.result("jobs.list")["jobs"].empty?, "expected an empty queue to start")

  job = c.result("jobs.add", "description" => "a test job", "startNow" => false)
  expect(job["uuid"], "expected a uuid")
  expect(job["description"] == "a test job", "description not kept")

  listed = c.result("jobs.list")["jobs"]
  expect(listed.size == 1, "expected one queued job, got #{listed.size}")
  expect(listed.first["uuid"] == job["uuid"], "uuid changed between add and list")

  c.result("jobs.remove", "uuid" => job["uuid"])
  expect(c.result("jobs.list")["jobs"].empty?, "expected the queue empty after removal")
end

scenario "addFiles identifies, applies defaults and computes a destination" do |c, tmp_dir|
  with_fake_identify(tmp_dir, "Feature.mkv",
                     "tracks" => [ { "codec" => "AC-3", "id" => 0, "type" => "audio",
                                     "properties" => { "language" => "ger", "number" => 1 } } ])

  state = c.result("merge.addFiles", "paths" => [ File.join(tmp_dir, "Feature.mkv") ])

  expect(state["files"].size == 1, "expected one file, got #{state['files'].size}")
  expect(state["tracks"].size == 1, "expected one track")
  expect(state["tracks"].first["language"] == "de", "expected the defaults engine to normalise ger to de")
  expect(!state["global"]["destination"].empty?, "expected a destination to be computed")
  expect(state["files"].first["id"], "an added file must get an id")
end

scenario "a track says which file it came from" do |c, tmp_dir|
  # Chapters, tags and global tags carry no codec, no name and no properties, so
  # two of them from two files are the same row twice. The file is the only thing
  # that tells them apart -- the Qt GUI gives it a column of its own.
  with_fake_identify(tmp_dir, "One.mkv",
                     "tracks" => [ { "codec" => "AC-3", "id" => 0, "type" => "audio", "properties" => { "number" => 1 } } ],
                     "global_tags" => [ { "num_entries" => 3 } ])

  first = File.join(tmp_dir, "One.mkv")
  FileUtils.cp(first, File.join(tmp_dir, "Two.mkv"))
  FileUtils.cp(File.join(tmp_dir, "identify", "One.mkv.json"), File.join(tmp_dir, "identify", "Two.mkv.json"))

  state = c.result("merge.addFiles", "paths" => [ first, File.join(tmp_dir, "Two.mkv") ])

  files = state["files"].map { |f| f["id"] }
  expect(files.size == 2, "expected two files")

  state["tracks"].each do |track|
    expect(track["file"], "track #{track['id']} (#{track['type']}) does not say which file it came from")
    expect(files.include?(track["file"]), "track #{track['id']} names a file that is not in the state")
  end

  tag_rows = state["tracks"].select { |t| t["type"] == "global-tags" }
  expect(tag_rows.size == 2, "expected one global-tags row per file, got #{tag_rows.size}")
  expect(tag_rows[0]["file"] != tag_rows[1]["file"], "both global-tags rows claim the same file")
  expect(tag_rows.all? { |t| t["entries"] == 3 }, "expected the entry count, got #{tag_rows.map { |t| t['entries'] }}")

  # And a real track has no count: it has a codec instead.
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  expect(audio["entries"].nil?, "an audio track should carry no entry count, got #{audio['entries']}")

  # Global tags belong to the file, not to a track, so they must carry no
  # trackId at all -- a default of 0 would tie them to whichever track was first.
  expect(tag_rows.all? { |t| t["trackId"].nil? }, "global tags should point at no track")
end

scenario "a tags row points at the track its tags are about" do |c, tmp_dir|
  # One file can carry several tags rows, one per track, and they are otherwise
  # identical: same file, same empty codec, same empty name. mkvmerge reports
  # only a count with each row and puts the tags themselves on the track they
  # describe, so this is the only thing linking the two.
  with_fake_identify(tmp_dir, "Multi.mkv",
                     "tracks"     => [ { "codec" => "AVC/H.264", "id" => 0, "type" => "video", "properties" => { "number" => 1 } },
                                       { "codec" => "AC-3",      "id" => 1, "type" => "audio", "properties" => { "number" => 2 } } ],
                     "track_tags" => [ { "num_entries" => 3, "track_id" => 0 },
                                       { "num_entries" => 1, "track_id" => 1 } ])

  state = c.result("merge.addFiles", "paths" => [ File.join(tmp_dir, "Multi.mkv") ])

  rows = state["tracks"].select { |t| t["type"] == "tags" }
  expect(rows.size == 2, "expected two tags rows, got #{rows.size}")
  expect(rows.map { |t| t["trackId"] }.sort == [ 0, 1 ], "expected one per track, got #{rows.map { |t| t['trackId'] }}")
  expect(rows.map { |t| t["entries"] }.sort == [ 1, 3 ], "expected the counts, got #{rows.map { |t| t['entries'] }}")

  # Each points at a real track in the same file, which is where its values are.
  rows.each do |row|
    owner = state["tracks"].find { |t| t["file"] == row["file"] && t["trackId"] == row["trackId"] && t["entries"].nil? }
    expect(owner, "tags row #{row['id']} points at no track in its file")
  end
end

scenario "measuring runs off the dispatch thread" do |c, tmp_dir|
  # The point of the whole thing: a scan is a pass over every byte of the file,
  # so a reply that waited for it would stall every other request behind it --
  # the dispatch loop reads one message at a time.
  # Leave enough data to scan while the next request is dispatched.
  source = bare_mkv(tmp_dir, "Measured.mkv", 120)

  state = c.result("merge.addFiles", "paths" => [ source ])
  expect(state["tracks"].size == 1, "expected one track")

  started = c.result("merge.measure", {})
  expect(started["started"].is_a?(Array), "measure should report what it started on")
  expect(started["started"].size == 1, "expected one file, got #{started['started'].size}")

  # The session answers while the scan is running, and says what it is scanning.
  # That is what a front-end draws its spinners from -- rather than remembering
  # what "started" said and hoping the matching notification arrives, which left
  # a spinner turning forever when one did not.
  during = c.result("merge.state", {})
  expect(during["tracks"].size == 1, "the session should answer during a scan")
  expect(during["measuring"] == started["started"],
         "the state should name the files being scanned, got #{during['measuring'].inspect}")

  expect(c.result("merge.measure").fetch("started").empty?, "a second request started a duplicate scan")

  measured = nil
  Timeout.timeout(60) { measured = c.wait_for_notification("merge.measured") }

  expect(measured["params"]["file"] == started["started"].first, "the notification should name the file")
  numbers = measured["params"]["tracks"].values.first
  expect(numbers["bytes"].to_i > 0, "expected a byte count, got #{numbers['bytes']}")
  expect(numbers["bitrate"].to_i > 0, "expected a bitrate, got #{numbers['bitrate']}")

  # And the state carries them afterwards, so there is one path to a front-end
  # rather than two.
  after = c.result("merge.state", {})
  track = after["tracks"].first
  expect(track["measuredBytes"].to_i == numbers["bytes"].to_i,
         "state says #{track['measuredBytes']}, the notification said #{numbers['bytes']}")

  # And nothing is being scanned any more. The file leaves the set before the
  # notification goes out, so a front-end that refetches on hearing it is told
  # the truth rather than a moment of it.
  expect(after["measuring"] == [], "the scan should have left the set, got #{after['measuring'].inspect}")

  # Asking again reads nothing. The answer is already here, and a scan is a pass
  # over every byte of the file.
  #
  # The check that skips a file reads the track properties, where a scan's answer
  # is not written -- it is kept beside them -- so nothing stopped a second call
  # walking the file again from the top.
  again = c.result("merge.measure", {})
  expect(again["started"] == [], "a measured file was read again, got #{again['started'].inspect}")

  # Which is what made it expensive rather than merely wasteful: the front-end
  # asks after anything that might bring a file in, and undo might. Undoing a
  # language change -- which brings nothing, and cannot be told apart from a step
  # that does without asking the core -- re-read every source file in the
  # configuration.
  c.result("merge.setTrack", "tracks" => [ after["tracks"].first["id"] ], "props" => { "language" => "de" })
  c.result("merge.undo", {})

  after_undo = c.result("merge.measure", {})
  expect(after_undo["started"] == [], "undoing a language change rescanned the file: #{after_undo['started'].inspect}")
end

scenario "the destination follows what is going into it" do |c, tmp_dir|
  # Drop the video from a film and what is left is an audio file, which
  # mkvtoolnix calls `.mka`. The Qt GUI re-derives the destination on every
  # change to a track's mux flag -- Tab::onMuxThisChanged calls
  # setOutputFileNameMaybe -- and this side did it only when files arrived, so a
  # configuration went on saying `.mkv` whatever was left in it.
  avc = File.join(CORPUS_DIR, "fixtures", "bitdepth-avc-8.h264")
  video = bare_mkv(tmp_dir, "Picture.mkv", 1, [ avc ])

  state = c.result("merge.addFiles", "paths" => [ video ])
  expect(File.extname(state["global"]["destination"]) == ".mkv",
         "a film should be written as .mkv, got #{state['global']['destination']}")

  track = state["tracks"].find { |t| t["type"] == "video" }
  expect(track, "the fixture has no video track")

  c.result("merge.setCopy", "tracks" => [ track["id"] ], "copy" => false)
  after = c.result("merge.state")["global"]["destination"]
  expect(File.extname(after) == ".mka", "with the video dropped it should be .mka, got #{after}")

  # And back, because a rule that only goes one way is a rule that strands you
  # with the wrong suffix.
  c.result("merge.setCopy", "tracks" => [ track["id"] ], "copy" => true)
  back = c.result("merge.state")["global"]["destination"]
  expect(File.extname(back) == ".mkv", "with the video back it should be .mkv, got #{back}")

  # Not over a destination the user chose. The policy tells the two apart by
  # comparing what is set against what was last derived, so setting one must
  # leave that comparison able to work -- clearing it, which this side used to
  # do, switches the guard off and the next tick overwrites the choice.
  mine = File.join(tmp_dir, "I chose this.mkv")
  c.result("merge.set", "key" => "destination", "value" => mine)
  c.result("merge.setCopy", "tracks" => [ track["id"] ], "copy" => false)

  expect(c.result("merge.state")["global"]["destination"] == mine,
         "a chosen destination was overwritten: #{c.result('merge.state')['global']['destination']}")

  # Custom user destination also survives when set before any file (destinationAuto is empty).
  custom = File.join(tmp_dir, "my-custom.mkv")
  c.result("merge.new")
  c.result("merge.set", "key" => "destination", "value" => custom)
  added = c.result("merge.addFiles", "paths" => [ video ])
  expect(added["global"]["destination"] == custom,
         "adding files overwrote custom destination when destinationAuto was empty: #{added['global']['destination'].inspect}")
  c.result("merge.setCopy", "tracks" => [ added["tracks"].find { |t| t["type"] == "video" }["id"] ], "copy" => false)
  expect(c.result("merge.state")["global"]["destination"] == custom,
         "setCopy overwrote custom destination")
end

scenario "an attachment is a row, with the bytes it will add" do |c, tmp_dir|
  # The files carried inside a source file -- fonts for a subtitle track, cover art
  # -- were in no list the state offered: `m_tracks` does not hold them, and
  # nothing else in the state did either. So a front-end could not show them, could
  # not exclude them, and could not count them, and the sum beside a destination was
  # short by however large they were. Silently: a row that is not there is not a row
  # whose size is unknown.
  font = File.join(tmp_dir, "subs.ttf")
  File.binwrite(font, "\0" * 3_000_000)

  # With its statistics tags this time, unlike the scan fixtures: the point here is
  # the sum a front-end can do from identification alone, and the stream sizes have
  # to come from somewhere that is not a scan.
  wav = write_wav(File.join(tmp_dir, "Attached.wav"), 960_000)
  source = File.join(tmp_dir, "Attached.mkv")
  system(MKVMERGE, "-q", "--attach-file", font, "-o", source, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  state  = c.result("merge.addFiles", "paths" => [ source ])
  rows   = state["tracks"]
  attach = rows.find { |track| track["type"] == "attachment" }

  expect(attach, "no attachment row in #{rows.map { |t| t['type'] }.inspect}")
  expect(attach["bytes"] == 3_000_000, "the attachment's size is #{attach['bytes'].inspect}")
  expect(attach["copy"], "an attachment the file carries starts included, as mkvmerge would copy it")

  # Under its own name, not the one chapters and tags use. mkvmerge keeps both in
  # one member, and a front-end told "entries: 3000000" would have every right to
  # draw three million tag entries.
  expect(attach["entries"].nil?, "an attachment's size arrived as a count: #{attach.inspect}")
  expect(attach["id"] && attach["file"], "an attachment needs an id and a file like any row: #{attach.inspect}")

  # Now the part arithmetic cannot settle: whether those bytes really land in the
  # output. Muxed with the core's own argv, so what is compared is what this build
  # would actually run.
  destination = File.join(tmp_dir, "out.mkv")
  c.result("merge.set", "key" => "destination", "value" => destination)
  mux = ->() do
    File.delete(destination) if File.exist?(destination)
    system(MKVMERGE, *c.result("merge.buildOptions")["options"], out: File::NULL, err: File::NULL) ||
      raise("the mux failed")
    File.size(destination)
  end

  streams = rows.select { |track| track["type"] == "audio" }
                .sum { |track| track["properties"]["tag_number_of_bytes"].to_i }
  expect(streams > 0, "the fixture should state its stream sizes")

  with_attachment = mux.call()
  projected       = streams + 3_000_000

  # Larger than the sum and not by much: a container costs something, and that is
  # the whole claim the front-end's `~` makes. Without the attachment counted this
  # sum was a third of the file.
  expect(with_attachment > projected, "the output is smaller than the tracks in it: #{with_attachment} < #{projected}")
  expect(with_attachment < projected * 1.02,
         "the output is #{with_attachment} against a projection of #{projected} -- more than a container's worth")

  # And excluding it takes those bytes back out, which is what makes counting it
  # right rather than a coincidence. `copy` is the same flag `--attachments` is
  # built from, so the front-end changes nothing here that mkvmerge does not see.
  c.result("merge.setCopy", "tracks" => [ attach["id"] ], "copy" => false)
  without = mux.call()

  expect(without < with_attachment - 2_900_000,
         "excluding the attachment saved #{with_attachment - without} of 3,000,000")
  expect(without > streams, "the streams are still there: #{without} against #{streams}")
end

scenario "attachment names survive editing, undo, project reload and muxing" do |c, tmp_dir|
  embedded = File.join(tmp_dir, "embedded.txt")
  added = File.join(tmp_dir, "added.txt")
  File.write(embedded, "embedded payload\n")
  File.write(added, "added payload\n")
  primary = bare_mkv(tmp_dir, "primary.mkv", 1)
  source = bare_mkv(tmp_dir, "source.mkv", 1, ["--attach-file", embedded])
  identify = ->(path) do
    json, status = Open3.capture2(MKVMERGE, "-J", path)
    expect(status.success?, "could not identify #{path}")
    # mkvmerge normalizes option arguments to NFD on macOS.
    JSON.parse(json).fetch("attachments").to_h { |row| [row.fetch("file_name").unicode_normalize, row] }
  end
  opened = c.result("merge.new", "paths" => [primary])
  c.result("merge.appendFiles", "paths" => [source], "target" => opened.fetch("files").first.fetch("id"))
  before = c.result("merge.addAttachments", "paths" => [added])
  attachments = ->(state) { state.fetch("tracks").select { |row| row["type"] == "attachment" } }
  originals = attachments.call(before).to_h { |row| [row.fetch("originalName"), row.fetch("id")] }
  embedded_id = originals.fetch("embedded.txt")
  added_id = originals.fetch("added.txt")
  rename = ->(id, value) { {"kind" => "property", "track" => id, "key" => "name", "value" => value} }
  rejected = c.call("merge.editTracks", "edits" => [rename.call(embedded_id, "changed.txt"), rename.call(added_id, 123)])
  expect(rejected.dig("error", "code") == -32602, "expected an invalid attachment name error")
  expect(c.result("merge.state") == before, "a rejected batch changed the project")

  embedded_name = "Embedded: résumé.txt"
  added_name = "Added notes.txt"
  applied = c.result("merge.setTrack", "tracks" => [embedded_id], "props" => {"name" => embedded_name})
  expect(applied.fetch("applied") == [{"id" => embedded_id, "name" => embedded_name}], "wrong embedded rename result")
  batch = c.result("merge.editTracks", "edits" => [
    rename.call(added_id, added_name), {"kind" => "copy", "track" => added_id, "copy" => false},
  ])
  row = ->(state) { attachments.call(state).find { |entry| entry["id"] == added_id } }
  expect(row.call(batch.fetch("state")).values_at("name", "copy") == [added_name, false],
         "the batch lost the added attachment's rename or copy edit")
  expect(row.call(c.result("merge.undo")).values_at("name", "copy") == ["added.txt", true], "undo should restore both values")
  expect(row.call(c.result("merge.redo")).values_at("name", "copy") == [added_name, false], "redo should restore both edits")
  c.result("merge.setCopy", "tracks" => [ added_id ], "copy" => true)

  ids = [embedded_id, added_id]
  reset = c.result("merge.setTrack", "tracks" => ids, "props" => {"name" => ""})
  expect(reset.fetch("applied").map { |entry| entry.fetch("name") } == %w[embedded.txt added.txt],
         "clearing should report the original names")
  c.result("merge.undo")
  config = File.join(tmp_dir, "renames.mtxcfg")
  c.result("merge.save", "path" => config)
  reopened = c.result("merge.open", "path" => config)
  expect(attachments.call(reopened).map { |entry| entry.fetch("name") } == [embedded_name, added_name],
         "reload lost an attachment name")

  output = File.join(tmp_dir, "renamed.mkv")
  c.result("merge.set", "key" => "destination", "value" => output)
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished").fetch("params")
  expect(outcome["status"] == "ok", "mux failed: #{outcome.inspect}")
  muxed = identify.call(output)
  expect(muxed.keys.sort == [added_name, embedded_name], "wrong attachment names in the mux: #{muxed.keys.inspect}")
  expect(muxed.fetch(embedded_name).dig("properties", "uid") == identify.call(source).fetch("embedded.txt").dig("properties", "uid"),
         "the embedded attachment's UID changed")
  [ [embedded_name, embedded], [added_name, added] ].each_with_index do |(name, original), index|
    extracted = File.join(tmp_dir, "extracted-#{index}")
    expect(system(MKVEXTRACT, output, "attachments",
                  "#{muxed.fetch(name).fetch('id')}:#{extracted}", out: File::NULL), "could not extract #{name}")
    expect(File.binread(extracted) == File.binread(original), "the bytes changed for #{name}")
  end
end

scenario "toggling copy on embedded attachments is recorded on undo and restored" do |c, tmp_dir|
  embedded = File.join(tmp_dir, "embedded.txt")
  File.write(embedded, "embedded attachment content\n")
  source = bare_mkv(tmp_dir, "source.mkv", 1, ["--attach-file", embedded])

  opened = c.result("merge.new", "paths" => [source])
  attachment = opened["tracks"].find { |t| t["type"] == "attachment" }
  expect(attachment && attachment["copy"] == true, "embedded attachment missing or not copied by default")
  att_id = attachment["id"]

  # 1. Standalone merge.setCopy toggling copy false
  c.result("merge.setCopy", "tracks" => [ att_id ], "copy" => false)
  state = c.result("merge.state")
  att = state["tracks"].find { |t| t["id"] == att_id }
  expect(att["copy"] == false, "setCopy did not disable copy")
  expect(state["undo"]["can"] == true, "toggling copy on embedded attachment was not recorded on undo stack")

  # Restore via merge.undo
  undone = c.result("merge.undo")
  att_undone = undone["tracks"].find { |t| t["id"] == att_id }
  expect(att_undone["copy"] == true, "undo did not restore embedded attachment copy flag")

  # 2. Combined in merge.editTracks
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  c.result("merge.editTracks", "edits" => [
    {"kind" => "copy", "track" => att_id, "copy" => false},
    {"kind" => "property", "track" => audio["id"], "key" => "name", "value" => "Custom Audio"},
  ])
  batch_state = c.result("merge.state")
  att_batch = batch_state["tracks"].find { |t| t["id"] == att_id }
  audio_batch = batch_state["tracks"].find { |t| t["id"] == audio["id"] }
  expect(att_batch["copy"] == false && audio_batch["name"] == "Custom Audio", "batch edits did not apply")
  expect(batch_state["undo"]["can"] == true, "batch edit was not recorded on undo stack")

  # Restore via merge.undo
  undone_batch = c.result("merge.undo")
  att_restored = undone_batch["tracks"].find { |t| t["id"] == att_id }
  audio_restored = undone_batch["tracks"].find { |t| t["id"] == audio["id"] }
  expect(att_restored["copy"] == true, "undo did not restore embedded attachment copy flag after batch edit")
  expect(audio_restored["name"] != "Custom Audio", "undo did not restore audio track name")
end

scenario "cover art commits the reviewed names and thumbnail as one edit" do |c, tmp_dir|
  source = File.join(tmp_dir, "source.mkv")
  wav = write_wav(File.join(tmp_dir, "audio.wav"), 4_800, channels: 1)
  old = write_png(File.join(tmp_dir, "cover.png"), 360, 480, [ 250, 35, 60 ])
  old_small = write_png(File.join(tmp_dir, "small_cover.png"), 120, 160, [ 150, 10, 20 ])
  collision = write_png(File.join(tmp_dir, "cover_prev_1.png"), 120, 160, [ 100, 80, 30 ])
  poster = write_png(File.join(tmp_dir, "New Poster.png"), 600, 900, [ 25, 160, 110 ])
  expect(system(MKVMERGE, "-q", "-o", source, "--attach-file", old, "--attach-file", old_small,
                "--attach-file", collision, wav), "could not build the cover fixture")

  identify = ->(file) do
    json, status = Open3.capture2(MKVMERGE, "-J", file)
    expect(status.success?, "could not identify #{file}")
    JSON.parse(json).fetch("attachments").to_h { |row| [row.fetch("file_name"), row] }
  end
  before = identify.call(source)
  c.result("merge.new", "paths" => [source])
  context = c.result("merge.coverArt")
  same = context.fetch("slots").first
  rejected = c.call("merge.previewCoverArt", "choices" => [same, same, nil, nil])
  expect(rejected["error"], "the core accepted one attachment in two cover slots")
  rejected = c.call("merge.addAttachments", "paths" => [poster, File.join(tmp_dir, "missing.png")])
  expect(rejected["error"], "an invalid path was accepted in an attachment batch")
  choices = [{"path" => poster}, {"generate" => true}, nil, nil]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  expect(plan == {
    "names" => ["cover.png", "small_cover.png", nil, nil],
    "renames" => [{"from" => "cover.png", "to" => "cover_prev_2.png"},
                  {"from" => "small_cover.png", "to" => "small_cover_prev_1.png"}],
  }, "wrong rename plan: #{plan.inspect}")
  rejected = c.call("merge.applyCoverArt", "choices" => choices, "preview" => plan.merge("renames" => []))
  expect(rejected["error"], "the core accepted a stale preview")
  expect(c.result("merge.coverArt") == context, "planning or a refused Apply changed the project")

  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  expect(applied["undo"]["label"] == "editing cover art", "cover edit is missing from undo")
  previewed = c.result("merge.coverArt")
  expect(previewed["slots"][1] == {"generate" => true}, "the small slot lost its recipe")
  c.result("merge.undo")
  expect(c.result("merge.coverArt") == context, "Undo did not restore the original attachments")
  c.result("merge.redo")
  expect(c.result("merge.coverArt") == previewed, "Redo did not restore the selected attachments")
  generated = applied["tracks"].find { |row| row.dig("properties", "generatedCover") }
  expect(generated && generated["bytes"].positive?, "the generated attachment is missing from state")
  rename = c.call("merge.setTrack", "tracks" => [generated.fetch("id")], "props" => {"name" => "other.png"})
  expect(rename["error"] && c.result("merge.coverArt") == previewed, "the generated attachment accepted a direct rename")
  view = c.result("merge.viewAttachment", "track" => generated.fetch("id"), "into" => tmp_dir)
  expect(File.binread(view.fetch("path")).byteslice(16, 8).unpack("NN") == [120, 180], "wrong thumbnail dimensions")
  gen_extract_out = File.join(tmp_dir, "generated_thumb.png")
  gen_err = c.call("merge.extract", "track" => generated.fetch("id"), "path" => gen_extract_out)["error"]
  expect(gen_err && gen_err["code"] == -32602, "expected generated cover extraction refusal, got #{gen_err.inspect}")
  expect(!File.exist?(gen_extract_out), "generated cover extraction wrote output despite refusal")

  config = File.join(tmp_dir, "cover.mtxcfg")
  c.result("merge.save", "path" => config)
  c.result("merge.open", "path" => config)
  expect(c.result("merge.coverArt")["slots"][1] == {"generate" => true}, "reload lost the generation choice")
  output = File.join(tmp_dir, "result.mkv")
  c.result("merge.set", "key" => "destination", "value" => output)
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok", "mux failed: #{outcome.inspect}")
  muxed = identify.call(output)
  expect(muxed.keys.sort == %w[cover.png cover_prev_1.png cover_prev_2.png small_cover.png small_cover_prev_1.png],
         "wrong attachments in the mux: #{muxed.keys.inspect}")
  expect(before["cover.png"]["properties"]["uid"] == muxed["cover_prev_2.png"]["properties"]["uid"],
         "the renamed source cover got a new UID")
  extract = ->(name) do
    path = File.join(tmp_dir, "muxed-#{name}")
    expect(system(MKVEXTRACT, output, "attachments",
                  "#{muxed.fetch(name).fetch('id')}:#{path}", out: File::NULL), "could not extract #{name}")
    File.binread(path)
  end
  expect(extract.call("cover_prev_2.png") == File.binread(old), "the displaced cover's bytes changed")
  expect(extract.call("cover.png") == File.binread(poster), "the full-size cover's bytes changed")
  expect(extract.call("small_cover.png") == File.binread(view.fetch("path")), "the mux changed the generated thumbnail")
end

scenario "a scan belongs to its file, not to its position" do |c, tmp_dir|
  # Reordering while a scan is running is a thing a person will do -- the list is
  # right there and the scan takes half a minute on a large file -- and the
  # measurements have to come back against the files they were taken from.
  #
  # Two files of different lengths, so a swapped answer is visible: with equal
  # ones every arrangement looks correct.
  short = bare_mkv(tmp_dir, "Short.mkv", 1)
  long  = bare_mkv(tmp_dir, "Long.mkv", 120)

  state = c.result("merge.addFiles", "paths" => [ short, long ])
  ids   = state["files"].each_with_object({}) { |file, all| all[File.basename(file["fileName"])] = file["id"] }

  started = c.result("merge.measure", {})["started"]
  expect(started.sort == ids.values.sort, "both files should be scanned, got #{started.inspect}")

  moved = c.result("merge.moveFiles", "files" => [ ids["Long.mkv"] ], "direction" => "up")
  expect(!moved["measuring"].empty?, "the reorder should happen during a scan")
  expect(moved["files"].map { |file| File.basename(file["fileName"]) } == [ "Long.mkv", "Short.mkv" ],
         "the move should have happened: #{moved['files'].map { |f| f['fileName'] }.inspect}")

  # And the ids are the same ones, which is what the rest of this rests on: they
  # are minted per object and carried across, so a file's identity does not
  # depend on where it sits.
  expect(moved["files"].map { |file| file["id"] }.sort == ids.values.sort,
         "moving a file renamed something: #{moved['files'].map { |f| f['id'] }.inspect}")

  sizes = {}
  Timeout.timeout(60) do
    ids.each do |name, id|
      note = c.wait_for_notification("merge.measured") { |params| params["file"] == id }
      expect(note["params"]["error"].nil?, "#{name}: #{note['params']['error']}")
      sizes[name] = note["params"]["tracks"].values.first["bytes"].to_i
    end
  end

  # The longer file measured larger. If a scan's answer had landed on the file
  # that took its place, this is the pair that would be the wrong way round.
  expect(sizes["Long.mkv"] > sizes["Short.mkv"],
         "the measurements do not match the files: #{sizes.inspect}")

  # And the state says the same, per file, after the move: the numbers reach a
  # track through its file's id rather than through an index into a list.
  after = c.result("merge.state", {})
  by_file = after["tracks"].each_with_object({}) { |track, all| all[track["file"]] = track["measuredBytes"].to_i }
  expect(by_file[ids["Long.mkv"]] == sizes["Long.mkv"] && by_file[ids["Short.mkv"]] == sizes["Short.mkv"],
         "the state disagrees with the notifications: #{by_file.inspect} against #{sizes.inspect}")
end

scenario "closing a file stops the scan of it" do |c, tmp_dir|
  # Left running, the walk read every byte of a file nobody had open, held the
  # one-walk-at-a-time lock against the file opened next, and left the front-end
  # showing a scan for a row that was no longer on screen. Nothing was *wrong*
  # afterwards -- ids are never reused, so the answer could not land on another
  # file -- which is exactly why it went unnoticed.
  big = bare_mkv(tmp_dir, "Big.mkv", 240)

  state = c.result("merge.addFiles", "paths" => [ big ])
  id    = state["files"].first["id"]

  expect(c.result("merge.measure", {})["started"] == [ id ], "the file should be scanned")
  expect(c.result("merge.state", {})["measuring"] == [ id ], "and the state should say so")

  c.result("merge.removeFiles", "files" => [ id ])

  # Reported, and reported as what it was. An aborted walk is indistinguishable
  # from a damaged file at the point the result comes back, and "could not be
  # read" about a file the caller closed on purpose reads as a warning about the
  # file. It is also the proof that the walk stopped rather than finished: a scan
  # that ran to the end sends its numbers and no error at all.
  note = nil
  Timeout.timeout(120) { note = c.wait_for_notification("merge.measured") { |params| params["file"] == id } }
  expect(note["params"]["error"] == "the file was closed",
         "a closed file's scan reported #{note['params'].inspect}")

  # And nothing is left being scanned. A front-end draws its spinners from this,
  # so an id here that names no open file is a spinner with nothing behind it.
  Timeout.timeout(30) do
    sleep(0.05) until c.result("merge.state", {})["measuring"].empty?
  end

  # The session is still usable afterwards, and still measures. Both matter: the
  # abort reaches into a walk in progress, and the lock it was holding has to
  # come back.
  again = c.result("merge.addFiles", "paths" => [ bare_mkv(tmp_dir, "After.mkv", 1) ])
  expect(again["files"].size == 1, "expected the new file on its own")

  fresh = c.result("merge.measure", {})["started"]
  expect(fresh == [ again["files"].first["id"] ], "the next file should be scanned, got #{fresh.inspect}")

  Timeout.timeout(60) do
    note = c.wait_for_notification("merge.measured") { |params| params["file"] == fresh.first }
    expect(note["params"]["error"].nil?, "the next scan failed: #{note['params']['error']}")
    expect(note["params"]["tracks"].values.first["bytes"].to_i > 0, "the next scan measured nothing")
  end
end

scenario "a scan that read successfully cannot commit after its file closes",
         "MTXCORE_TEST_SCAN_PAUSE" => "before-commit" do |c, tmp_dir|
  release = File.join(tmp_dir, "resume-scan")
  input = bare_mkv(tmp_dir, "CloseBeforeCommit.mkv", 1)
  state = c.result("merge.addFiles", "paths" => [input])
  id = state["files"].first.fetch("id")

  expect(c.result("merge.measure")["started"] == [id], "the scan did not start")
  c.wait_for_notification("test.scanPaused") { |p| p["file"] == id && p["point"] == "before-commit" }
  c.result("merge.removeFiles", "files" => [id])
  FileUtils.touch(release)

  result = c.wait_for_notification("merge.measured") { |p| p["file"] == id }.fetch("params")
  expect(result["error"] == "the file was closed" && result["tracks"].empty?,
         "the abandoned scan published its result: #{result.inspect}")

  restored = c.result("merge.undo")
  expect(restored["files"].map { |file| file["id"] } == [id], "Undo did not restore the original file ID")
  expect(restored["tracks"].none? { |track| track.key?("measuredBytes") },
         "the abandoned result was cached and came back with Undo")

  expect(c.result("merge.measure")["started"] == [id], "the restored file could not be scanned again")
  fresh = c.wait_for_notification("merge.measured") { |p| p["file"] == id }.fetch("params")
  expect(!fresh.key?("error") && fresh["tracks"].values.first.fetch("bytes").positive?,
         "the restored file did not get a fresh measurement: #{fresh.inspect}")
ensure
  FileUtils.touch(release)
end

scenario "Undo can request a fresh scan while the cancelled scan retires",
         "MTXCORE_TEST_SCAN_PAUSE" => "before-commit" do |c, tmp_dir|
  release = File.join(tmp_dir, "resume-scan")
  input = bare_mkv(tmp_dir, "RestoreBeforeCommit.mkv", 1)
  replacement = bare_mkv(tmp_dir, "Longer.mkv", 2)
  state = c.result("merge.addFiles", "paths" => [input])
  id = state["files"].first.fetch("id")

  expect(c.result("merge.measure")["started"] == [id], "the initial scan did not start")
  c.wait_for_notification("test.scanPaused") { |p| p["file"] == id && p["point"] == "before-commit" }
  c.result("merge.removeFiles", "files" => [id])
  restored = c.result("merge.undo")
  expect(restored["files"].map { |file| file["id"] } == [id], "Undo lost the file's ID")

  # The two reads must produce different sizes so the completion identifies the fresh scan.
  FileUtils.mv(replacement, input, force: true)
  expect(c.result("merge.measure")["started"] == [id], "the cancelled scan blocked a fresh request")
  expect(c.result("merge.measure")["started"].empty?, "a duplicate replacement scan was scheduled")
  expect(c.result("merge.state")["measuring"] == [id], "the replacement scan is missing from state")

  FileUtils.touch(release)
  result = c.wait_for_notification("merge.measured") { |p| p["file"] == id }.fetch("params")
  expect(!result.key?("error") && result["tracks"].values.first&.fetch("bytes") == 384_000,
         "expected the fresh scan's result: #{result.inspect}")
  measured = c.result("merge.state")
  expect(measured["measuring"].empty? && measured["tracks"].first["measuredBytes"] == 384_000,
         "state did not retain the fresh result")
ensure
  FileUtils.touch(release)
end

scenario "shutdown waits for the scan worker after its measuring flag clears",
         "MTXCORE_TEST_SCAN_PAUSE" => "before-notify" do |c, tmp_dir|
  release = File.join(tmp_dir, "resume-scan")
  input = bare_mkv(tmp_dir, "ShutdownBeforeRetirement.mkv", 1)
  state = c.result("merge.addFiles", "paths" => [input])
  id = state["files"].first.fetch("id")

  expect(c.result("merge.measure")["started"] == [id], "the scan did not start")
  c.wait_for_notification("test.scanPaused") { |p| p["file"] == id && p["point"] == "before-notify" }
  expect(c.result("merge.state")["measuring"].empty?, "the scan was still marked as measuring")

  c.result("core.shutdown")
  # The RPC reply precedes the wait. This notification comes from the actual
  # wait predicate and confirms it rejected an early return.
  c.wait_for_notification("test.waitingForScanWorkers")
  FileUtils.touch(release)

  result = c.wait_for_notification("merge.measured") { |p| p["file"] == id }.fetch("params")
  expect(!result.key?("error") && !result["tracks"].empty?,
         "the worker did not deliver its result before shutdown: #{result.inspect}")
  # The scenario harness also checks that the process exits successfully.
ensure
  FileUtils.touch(release)
end

scenario "the state says how much of each file is actually there" do |c, tmp_dir|
  # A source can be shorter than it claims, or claim the right length with most
  # of it a hole. Both mean the same everyday thing -- it is still downloading --
  # and mkvmerge handles either gracefully, muxing what exists into a valid file.
  # Nothing said the source was short, though, and the numbers a front-end shows
  # about it are numbers about a fragment.
  wav = write_wav(File.join(tmp_dir, "Silence.wav"), 48_000)

  whole = File.join(tmp_dir, "Whole.mkv")
  system(MKVMERGE, "-q", "-o", whole, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  bytes = File.binread(whole)

  # Truncated: the Segment states a length the file does not reach.
  short = File.join(tmp_dir, "Short.mkv")
  File.binwrite(short, bytes[0, bytes.bytesize / 3])

  # Preallocated: full length, with a hole where the rest will go. This is the
  # one a size check alone cannot see -- the file is exactly as long as it says.
  sparse = File.join(tmp_dir, "Sparse.mkv")
  File.open(sparse, "wb") do |f|
    f.write(bytes[0, bytes.bytesize / 3])
    f.truncate(bytes.bytesize * 40)
  end

  state = c.result("merge.addFiles", "paths" => [ whole, short, sparse ])
  by_name = state["files"].each_with_object({}) { |f, h| h[File.basename(f["fileName"])] = f }

  expect(by_name["Whole.mkv"]["completeness"] == "complete",
         "a finished file is complete, got #{by_name['Whole.mkv']['completeness'].inspect}")

  cut = by_name["Short.mkv"]
  expect(cut["completeness"] == "short", "a truncated file is short, got #{cut['completeness'].inspect}")
  expect(cut["declaredSize"] > cut["size"],
         "and says so by declaring #{cut['declaredSize']} while being #{cut['size']}")

  hole = by_name["Sparse.mkv"]
  expect(hole["completeness"] == "sparse", "a preallocated file is sparse, got #{hole['completeness'].inspect}")
  expect(hole["declaredSize"] <= hole["size"],
         "which a size check cannot see: it is #{hole['size']} and declares #{hole['declaredSize']}")
  expect(hole["allocatedSize"] < hole["size"] / 2,
         "only #{hole['allocatedSize']} of #{hole['size']} has blocks behind it")

  # Opening both kinds of incomplete file still exposes their tracks.
  expect(state["tracks"].size >= 3, "every file still contributes its tracks")
end

scenario "incomplete input requires explicit recovery and cannot report clean success" do |c, tmp_dir|
  whole = bare_mkv(tmp_dir, "Whole.mka", 30, ["--cluster-length", "1000ms"])
  bytes = File.binread(whole)
  clusters = bytes.enum_for(:scan, /\x1f\x43\xb6\x75/n).map { Regexp.last_match.begin(0) }
  source = File.join(tmp_dir, "Short.mka.part")
  File.binwrite(source, bytes.byteslice(0, (clusters[-6] + clusters[-5]) / 2))

  # Load the configuration directly to exercise mux preflight independently
  # of the file identifier and its cache.
  template = File.join(CORPUS_DIR, "cases", "d-jobs", "0300-mux-succeeds", "input.mtxcfg")
  project = JSON.parse(File.read(template))
  input = project.fetch("input")
  input.fetch("files").fetch("0").merge!("fileName" => source, "type" => 17)
  input["firstInputFileName"] = source
  destination = File.join(tmp_dir, "Recovered.mka")
  project.fetch("global").merge!("destination" => destination, "destinationAuto" => destination)
  config = File.join(tmp_dir, "recovery.mtxcfg")
  File.write(config, JSON.generate(project))
  state = c.result("merge.open", "path" => config)
  expect(state["files"].first["completeness"] == "short", "the source must be shorter than it declares")
  expect(c.result("merge.measure")["started"].empty?, "incomplete inputs should skip automatic measurement")

  reply = c.call("merge.run")
  expect(reply.dig("error", "code") == -32005, "recovery started without consent: #{reply.inspect}")
  expect(!c.result("merge.state")["muxing"] && !File.exist?(destination), "refusal started a mux")

  job = c.result("jobs.add", "description" => "Incomplete source", "startNow" => true)
  c.result("jobs.runPending")
  outcome = c.result("jobs.list")["jobs"].find { |entry| entry["uuid"] == job["uuid"] }
  expect(outcome["status"] == "failed" && !File.exist?(destination), "queued recovery should require a foreground run")

  expect(c.result("merge.run", "allowIncomplete" => true)["started"], "approved mux did not start")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["exitCode"] == 0 && outcome["status"] == "warnings" && outcome["warnings"] == 1 &&
         outcome["recoveredIncompleteInput"] == true, "clean child exit masked the recovery: #{outcome.inspect}")
  length = ->(path) { JSON.parse(Open3.capture2(MKVMERGE, "-J", path).first).dig("container", "properties", "duration") }
  expect(length.call(destination) < length.call(whole), "the recovery fixture did not lose duration")

  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 50%
    #sleep 1
    #GUI#progress 100%
  SCRIPT
  previous_output = File.binread(destination)
  c.result("merge.run", "allowIncomplete" => true, "overwrite" => true)
  c.wait_for_notification("merge.progress") { |params| params["percent"] == 50 }
  File.open(source, "ab") { |file| file.write("more input") }
  problem = c.wait_for_notification("merge.line") { |params| params["kind"] == "error" }["params"]["text"]
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed" && problem.include?("changed during recovery"), "changed source was published")
  expect(File.binread(destination) == previous_output, "changed source replaced the previous output")
end

scenario "a file we cannot ask says nothing rather than crying wolf" do |c, tmp_dir|
  # Not every source is Matroska, and not every Matroska states its length --
  # live and streamed files legitimately declare an unknown size. Neither is a
  # damaged file, and marking them would teach a user to ignore the mark.
  wav = write_wav(File.join(tmp_dir, "Plain.wav"), 4_800)

  # And a Matroska whose Segment declines to state its length, which is what a
  # live or streamed file does. Built by rewriting the size field in place with
  # the all-ones pattern that means "unknown", so every offset after it stays
  # where it was.
  whole = File.join(tmp_dir, "Streamed.mkv")
  system(MKVMERGE, "-q", "-o", whole, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  bytes = File.binread(whole).bytes
  at    = 0
  at   += 1 while (at < bytes.size - 4) && !(bytes[at] == 0x18 && bytes[at + 1] == 0x53 && bytes[at + 2] == 0x80 && bytes[at + 3] == 0x67)
  raise("no segment in the fixture") if at >= bytes.size - 4

  at    += 4
  first  = bytes[at]
  length = (1..8).find { |n| (first & (0x80 >> (n - 1))) != 0 } or raise("unreadable size field")
  length.times { |i| bytes[at + i] = i.zero? ? (0x80 >> (length - 1)) | ((0x80 >> (length - 1)) - 1) : 0xff }

  streamed = File.join(tmp_dir, "Unknown.mkv")
  File.binwrite(streamed, bytes.pack("C*"))

  state = c.result("merge.addFiles", "paths" => [ wav, streamed ])
  by_name = state["files"].each_with_object({}) { |f, h| h[File.basename(f["fileName"])] = f }

  plain = by_name["Plain.wav"]
  expect(plain["completeness"] == "complete", "a WAV is not Matroska and is not a problem, got #{plain['completeness'].inspect}")
  expect(!plain.key?("declaredSize"), "and it declares nothing, so nothing is reported")

  # Distinct from "complete": the file is fine, and its length is a thing we
  # cannot know rather than a thing we checked.
  live = by_name["Unknown.mkv"]
  expect(live["completeness"] == "unknown",
         "a segment of unknown size is unknown, not complete, got #{live['completeness'].inspect}")
  expect(!live.key?("declaredSize"), "and there is no declared size to report")
end

scenario "the documented protocol is the one that answers" do |c, _tmp_dir|
  # A reference nobody checks becomes a second sketch within a month, which is
  # exactly what happened to the one in plan.md: it named merge.patch, prefs.get
  # and merge.canMove, none of which were built, and omitted fifteen methods that
  # were. So this reads both and refuses to let them drift.
  doc    = File.read(File.join(CORPUS_DIR, "..", "..", "doc", "frontend-decoupling", "protocol.md"))
  source = Dir.glob(File.join(ROOT_DIR, "src", "mkvtoolnix-core", "rpc*.cpp")).sort.map { |f| File.read(f) }.join("\n")

  decoder = File.read(File.join(ROOT_DIR, "src", "mkvtoolnix-core", "rpc_request.cpp"))
  dispatched = decoder.scan(/method == Q\("([a-zA-Z.]+)"\)/).flatten.uniq.sort

  # Only the tables. Prose names methods that were dropped -- identify.fromJson,
  # merge.patch -- and naming them is the point of the prose; a reference is what
  # the tables say.
  documented = doc.lines.grep(/^\| `/).map { |row| row[/`([a-z]+\.[a-zA-Z]+)/, 1] }.compact.uniq.sort

  missing = dispatched - documented
  expect(missing.empty?, "these answer but are not in protocol.md: #{missing.inspect}")

  # The other direction, minus the notifications: they are in a table of their
  # own and are not dispatch entries.
  notifications = source.scan(/notify\(Q\("([a-zA-Z.]+)"\)/).flatten.uniq
  invented = documented - dispatched - notifications
  expect(invented.empty?, "these are documented but nothing answers them: #{invented.inspect}")

  undocumented_notes = notifications.reject { |n| n.start_with?("test.") } - documented
  expect(undocumented_notes.empty?,
         "these notifications are emitted by rpc*.cpp but missing from protocol.md: #{undocumented_notes.inspect}")

  # And the capabilities it announces are the ones the handshake sends.
  announced = c.result("core.hello", {})["capabilities"].sort
  listed    = doc[/Capabilities are strings.*?\n\n/m].to_s.scan(/`([a-zA-Z]+)`/).flatten.sort
  expect(announced == listed, "capabilities differ: core #{announced.inspect}, doc #{listed.inspect}")
end

scenario "each method reads the parameters it is documented to take" do |_c, _tmp_dir|
  # The method names were checked and the parameter names were not, which is a
  # gap with a scar: the doc said merge.appendFiles took `to`, the core read
  # `target`, and the front-end -- reading the doc -- sent `to`. Nothing compared
  # the three. A JSON object is an untyped bag, so an absent key came back as an
  # empty string, an empty string matched no file, and every append in the
  # terminal front-end answered "no such file: " and named none.
  #
  # No compiler can reach across a process boundary to catch that. What can is
  # this: read both sides and refuse to let them drift, the same as the scenario
  # above and for the same reason.
  doc    = File.read(File.join(CORPUS_DIR, "..", "..", "doc", "frontend-decoupling", "protocol.md"))
  source = File.read(File.join(ROOT_DIR, "src", "mkvtoolnix-core", "rpc_request.cpp"))

  # Each method's decoder declares its parameter reads in a single block.
  starts = source.enum_for(:scan, /if \(method == Q\("([a-zA-Z.]+)"\)\)/).map { [Regexp.last_match(1), Regexp.last_match.begin(0)] }
  blocks = starts.each_with_index.to_h do |(method, from), index|
    to = starts[index + 1]&.last || source.length
    [method, source[from...to]]
  end

  # What the documentation promises, from the tables: `merge.appendFiles {paths?, files?, target}`.
  # A trailing `?` marks one that is optional. Zero-argument methods (no `{...}`)
  # still enter `doc_params` with an empty hash so handlers that start reading
  # undocumented parameters are caught too.
  doc_params = {}
  doc.lines.grep(/^\| `/).each do |row|
    method = row[/`([a-z]+\.[a-zA-Z]+)/, 1]
    next unless method

    doc_params[method] ||= {}
    raw = row[/`[a-z]+\.[a-zA-Z]+ \{([^}]*)\}/, 1]
    next unless raw

    raw.split(",").map(&:strip).reject(&:empty?).each do |param|
      name = param.delete("?")
      opt  = param.end_with?("?")
      doc_params[method][name] = opt
    end
  end

  doc_params.each do |method, params|
    block = blocks[method]
    next unless block   # the notifications table, and anything not dispatched

    names = params.keys.sort

    top_level_calls = Hash.new { |h, k| h[k] = [] }
    nested_calls    = Hash.new { |h, k| h[k] = [] }

    # Match parameter access calls: receiver.func(Q("param_name"), ...)
    block.scan(/\b(\w+)\.(\w+)\(Q\("([a-zA-Z]+)"\)(?:,\s*([^)]+))?/).each do |recv, fn, name, args|
      next if fn == "invalid"
      if recv == "p"
        top_level_calls[name] << [recv, fn, args&.strip]
      else
        nested_calls[name] << [recv, fn, args&.strip]
      end
    end

    top_level_read = top_level_calls.keys.sort
    undocumented = top_level_read - names
    expect(undocumented.empty?,
           "#{method} reads #{undocumented.inspect}, which protocol.md does not promise")

    unread = names - top_level_read
    expect(unread.empty?,
           "protocol.md promises #{method} takes #{unread.inspect}, which nothing reads")

    # Check required-vs-optional consistency
    params.each do |pname, doc_opt|
      calls = top_level_calls[pname]
      code_opt = calls.any? do |_recv, fn, args|
        fn == "optionalText" ||
        (fn == "integer" && !args.nil?) ||
        (fn == "flag" && (args.nil? || args == "false")) ||
        fn == "has"
      end
      expect(doc_opt == code_opt,
             "#{method} parameter #{pname} optional mismatch: protocol.md says #{doc_opt ? 'optional' : 'required'}, code is #{code_opt ? 'optional' : 'required'}")
    end

    # Check nested parameter decoders (e.g. edit.* in merge.editTracks)
    if method == "merge.editTracks"
      nested_read = nested_calls.keys.sort
      expected_nested = %w[copy key kind track value]
      unexpected_nested = nested_read - expected_nested
      expect(unexpected_nested.empty?,
             "#{method} nested decoder reads #{unexpected_nested.inspect}, which protocol.md does not promise")
      missing_nested = expected_nested - nested_read
      expect(missing_nested.empty?,
             "protocol.md promises track edits take #{missing_nested.inspect}, which nothing reads")
    end
  end
end

scenario "a file says what it is appended to, not only that it is" do |c, tmp_dir|
  # The flag says how to draw the file; the parent says what an operation on it
  # would reach. Removing a file removes everything appended to it, so a front-end
  # deciding whether to offer that needs the parent as a fact rather than as a guess
  # from the order of the list.
  first  = write_wav(File.join(tmp_dir, "A.eng.wav"), 4_800)
  second = write_wav(File.join(tmp_dir, "B.eng.wav"), 4_800)

  state  = c.result("merge.addFiles", "paths" => [ first ])
  parent = state["files"].first["id"]
  expect(!state["files"].first.key?("appendedTo"), "a top-level file should name no parent")

  state = c.result("merge.appendFiles", "paths" => [ second ], "target" => parent)
  child = state["files"].find { |file| file["appended"] }

  expect(child, "the appended file is missing from the state")
  expect(child["appendedTo"] == parent, "expected #{parent}, got #{child['appendedTo'].inspect}")

  # And it survives being asked again, which is the form a front-end reads it in.
  again = c.result("merge.state")["files"].find { |file| file["appended"] }
  expect(again["appendedTo"] == parent, "the parent is not reported by merge.state")
end

scenario "what this build reads is answered rather than assumed" do |c, _tmp_dir|
  # A front-end dims what mkvmerge cannot read, and the list has to come from here:
  # it is a fact about this binary. A build without libFLAC reads no FLAC, so a copy
  # kept on the other side would be right for one build at best -- the same argument
  # as the language vocabulary above.
  types = c.result("prefs.fileTypes")["types"]

  expect(types.size > 20, "expected mkvmerge's whole table, got #{types.size} entries")
  expect(types.all? { |kind| kind["title"].to_s != "" }, "a type with no title: #{types.inspect}")

  extensions = types.flat_map { |kind| kind["extensions"] }
  expect(extensions.all? { |extension| extension == extension.downcase },
         "extensions should be lower case: #{extensions.reject { |e| e == e.downcase }.inspect}")
  expect(extensions.none? { |extension| extension.include?("*") || extension.start_with?(".") },
         "extensions should be bare, not globs: #{extensions.select { |e| e.include?('*') || e.start_with?('.') }.inspect}")

  %w{mkv mka mp4 srt flac ac3 dts}.each do |wanted|
    expect(extensions.include?(wanted), "#{wanted} is missing from the table")
  end

  # And what is deliberately absent, because a front-end adds these itself: a
  # configuration is not a source file, and an image is an attachment.
  %w{mtxcfg txt}.each do |absent|
    expect(!extensions.include?(absent), "#{absent} should not be a media type")
  end
end

scenario "the language vocabulary is searched, not shipped" do |c, _tmp_dir|
  # 8,783 of them: half a megabyte of JSON at startup to serve the session that
  # opens a picker. So the query goes down and a page comes back.
  common = c.result("prefs.languages", "query" => "")["languages"]
  expect(!common.empty?, "an empty query should still offer something to start from")
  expect(common.all? { |l| l["common"] }, "and it should be the shortlist, got #{common.map { |l| l['tag'] }.inspect}")

  # Matched on the name...
  found = c.result("prefs.languages", "query" => "japan")["languages"]
  expect(found.any? { |l| l["tag"] == "ja" }, "japan should find Japanese, got #{found.map { |l| l['tag'] }.inspect}")

  # ...and on the code someone already knows, including the three-letter form
  # that is not what gets stored.
  found = c.result("prefs.languages", "query" => "jpn")["languages"]
  expect(found.any? { |l| l["tag"] == "ja" }, "jpn should find it too, got #{found.map { |l| l['tag'] }.inspect}")

  # The tag offered is the tag that would be stored. Offering "ger" and having
  # the configuration answer "de" would make the picker a liar.
  # Matched by name, so "German" finds several -- Colonia Tovar German among
  # them. The one actually called German is the one that must not be offered as
  # "ger".
  page   = c.result("prefs.languages", "query" => "german", "limit" => 200)["languages"]
  german = page.find { |l| l["name"] == "German" }
  expect(german && german["tag"] == "de", "German should be offered as de, got #{german.inspect}")

  # Capped, and the cap is honoured.
  expect(c.result("prefs.languages", "query" => "a", "limit" => 5)["languages"].size <= 5, "the limit should hold")

  # The shortlist comes first, so what you use is not below what you do not.
  page = c.result("prefs.languages", "query" => "e")["languages"]
  ordinary = page.index { |l| !l["common"] }
  expect(ordinary.nil? || page[0...ordinary].all? { |l| l["common"] }, "common languages should lead")

  # ISO 639-2/T terminology codes rank their normalised BCP 47 tag first.
  { "deu" => "de", "fra" => "fr", "zho" => "zh", "ces" => "cs", "nld" => "nl" }.each do |term, expected|
    langs = c.result("prefs.languages", "query" => term, "limit" => 5).fetch("languages")
    expect(!langs.empty? && langs.first["tag"] == expected,
           "expected #{term} to rank #{expected} first, got #{langs.inspect}")
  end
end

scenario "an edit can be taken back, and the ids survive it" do |c, tmp_dir|
  # The whole point of inverses over snapshots: undo restores the state without
  # rebuilding the objects, so every id a front-end is holding still names the
  # thing it named before. Reloading a serialised configuration would undo just
  # as correctly and leave the cursor pointing at nothing.
  wav = write_wav(File.join(tmp_dir, "Plain.wav"), 48_000, channels: 1, rate: 24_000)

  source = File.join(tmp_dir, "Source.mkv")
  system(MKVMERGE, "-q", "-o", source, wav, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  state = c.result("merge.addFiles", "paths" => [ source ])
  ids   = state["tracks"].map { |t| t["id"] }

  # Opening a file is an edit like any other now -- it used to clear the stack.
  expect(state["undo"]["can"] == true, "opening a file should be something to take back")
  expect(state["undo"]["label"] == "opening a file", "labelled by what it was, got #{state['undo']['label'].inspect}")

  # An edit that changes nothing is not an edit.
  first = state["tracks"][0]["id"]
  c.result("merge.setCopy", "tracks" => [ first ], "copy" => true)
  expect(c.result("merge.state")["undo"]["label"] == "opening a file",
         "setting a flag to what it already was costs no undo")

  c.result("merge.setCopy", "tracks" => [ first ], "copy" => false)
  state = c.result("merge.state")
  expect(state["undo"]["can"] == true, "and a real one does")
  expect(state["undo"]["label"] == "copy", "labelled by what it was, got #{state['undo']['label'].inspect}")
  expect(state["tracks"][0]["copy"] == false, "the flag is off")

  state = c.result("merge.undo")
  expect(state["moved"] == true, "the undo did something")
  expect(state["tracks"][0]["copy"] == true, "and the flag is back on")
  expect(state["tracks"].map { |t| t["id"] } == ids, "with every id where it was")
  expect(state["redo"]["can"] == true, "and it can be put back")

  state = c.result("merge.redo")
  expect(state["tracks"][0]["copy"] == false, "redo reapplies it")

  # Many tracks at once is one thing to take back, not one per track.
  c.result("merge.setCopy", "tracks" => ids, "copy" => false)
  state = c.result("merge.state")
  expect(state["undo"]["label"] == "copying", "a multi-track edit says so, got #{state['undo']['label'].inspect}")

  state = c.result("merge.undo")
  expect(state["tracks"].select { |t| t["copy"] }.count == ids.count - 1,
         "one undo restores all of them, got #{state['tracks'].map { |t| t['copy'] }.inspect}")

  # Reordering, which moves pointers rather than fields.
  order = c.result("merge.state")["tracks"].map { |t| t["id"] }
  c.result("merge.moveTracks", "tracks" => [ order[1] ], "direction" => "up")
  moved = c.result("merge.state")["tracks"].map { |t| t["id"] }
  expect(moved != order, "the order changed")

  state = c.result("merge.undo")
  expect(state["tracks"].map { |t| t["id"] } == order, "and comes back in one step")

  # A drag is several calls and one gesture. It crosses one row at a time --
  # that is what makes the row move under the pointer -- and passing the
  # returned `moveCheckpoint` as `afterMove` folds them into one step.
  order = c.result("merge.state")["tracks"].map { |t| t["id"] }
  moving = order[0]

  step1 = c.result("merge.moveTracks", "tracks" => [ moving ], "direction" => "down")
  c.result("merge.moveTracks", "tracks" => [ moving ], "direction" => "down", "afterMove" => step1.fetch("moveCheckpoint"))
  after = c.result("merge.state")["tracks"].map { |t| t["id"] }
  expect(after != order, "two moves changed the order")

  state = c.result("merge.undo")
  # One undo, not two: had the gesture been two steps, one would leave it a row
  # short of where it started.
  expect(state["tracks"].map { |t| t["id"] } == order, "and one undo takes back the whole gesture")

  # And a gesture that ends where it started is not an edit at all.
  step_back = c.result("merge.moveTracks", "tracks" => [ moving ], "direction" => "down")
  c.result("merge.moveTracks", "tracks" => [ moving ], "direction" => "up", "afterMove" => step_back.fetch("moveCheckpoint"))
  expect(c.result("merge.state")["tracks"].map { |t| t["id"] } == order, "back where it started")
  expect(c.result("merge.state")["undo"]["label"] != "reorder",
         "so it is not on the stack, got #{c.result('merge.state')['undo']['label'].inspect}")

  # An edit through setTrack is undoable too. It writes fields rather than
  # moving pointers, so the record has to cover them -- and covers all sixteen
  # the schema can set, rather than a list to be extended in step with it.
  first = c.result("merge.state")["tracks"].find { |t| %w{audio video subtitles}.include?(t["type"]) }
  was   = { "name" => first["name"], "language" => first["language"], "default" => first["default"] }

  c.result("merge.setTrack", "tracks" => [ first["id"] ],
                             "props"  => { "name" => "Renamed", "language" => "ger", "default" => !was["default"] })

  state = c.result("merge.state")
  now   = state["tracks"].find { |t| t["id"] == first["id"] }
  expect(now["name"] == "Renamed", "the name was set")
  expect(now["language"] == "de", "and the language normalised, got #{now['language'].inspect}")
  expect(state["undo"]["label"] == "edit", "labelled an edit, got #{state['undo']['label'].inspect}")

  state = c.result("merge.undo")
  back  = state["tracks"].find { |t| t["id"] == first["id"] }
  expect(back["name"] == was["name"], "one undo restores the name, got #{back['name'].inspect}")
  expect(back["language"] == was["language"], "and the language, got #{back['language'].inspect}")
  expect(back["default"] == was["default"], "and the flag")
  expect(back["id"] == first["id"], "with the id it had")

  # Undoing the last step empties the stack, and the state has to say so --
  # otherwise a front-end goes on offering a key that does nothing.
  loop do
    break unless c.result("merge.state")["undo"]["can"]
    c.result("merge.undo")
  end

  state = c.result("merge.state")
  expect(state["undo"]["can"] == false, "an emptied stack says it is empty")
  expect(state["undo"]["label"] == "", "and names nothing, got #{state['undo']['label'].inspect}")
  expect(state["redo"]["can"] == true, "while everything taken back can be put back")

  # And redo drains the same way.
  loop do
    break unless c.result("merge.state")["redo"]["can"]
    c.result("merge.redo")
  end
  expect(c.result("merge.state")["redo"]["can"] == false, "an emptied redo stack says so too")

  # Draining the stack now takes the file with it -- opening one is an edit --
  # and the file comes back as itself when it is put back. Same id, same tracks,
  # same ids on the tracks.
  loop do
    break unless c.result("merge.state")["undo"]["can"]
    c.result("merge.undo")
  end

  emptied = c.result("merge.state")
  expect(emptied["files"].empty?, "undoing everything should leave nothing open, got #{emptied['files'].size}")

  loop do
    break unless c.result("merge.state")["redo"]["can"]
    c.result("merge.redo")
  end

  restored = c.result("merge.state")
  expect(restored["tracks"].map { |t| t["id"] } == ids,
         "the file came back as a copy of itself: #{restored['tracks'].map { |t| t['id'] }.inspect} against #{ids.inspect}")

  # An edit that sets what is already set is not an edit. Checked from a known
  # point rather than an empty stack, since the stack is no longer empty while
  # anything is open.
  before = c.result("merge.state")["undo"]["label"]
  current = c.result("merge.state")["tracks"].find { |t| t["id"] == first["id"] }["name"]
  c.result("merge.setTrack", "tracks" => [ first["id"] ], "props" => { "name" => current })
  expect(c.result("merge.state")["undo"]["label"] == before,
         "setting a field to what it already was costs no undo")
end

scenario "closing a file can be taken back, and it comes back as itself" do |c, tmp_dir|
  # Adding and removing files used to clear the stack, because a record holds raw
  # pointers and removing a file destroyed the objects they named. Now the record
  # *owns* what left: the file is closed rather than destroyed, so it keeps its
  # address and therefore its id, and undo restores the file rather than a fresh
  # reading of the same path.
  #
  # Which is the whole difference: a front-end's cursor, its selection and what a
  # scan measured are all keyed by that id.
  first  = bare_mkv(tmp_dir, "One.mkv", 1)
  second = bare_mkv(tmp_dir, "Two.mkv", 1)

  state = c.result("merge.addFiles", "paths" => [ first, second ])
  files = state["files"].map { |f| f["id"] }
  tracks = state["tracks"].map { |t| t["id"] }
  expect(files.size == 2, "expected two files")

  # A flag on the file that is about to be closed, so that what comes back can be
  # told from what would be read off the disk.
  doomed = state["files"][1]["id"]
  its_track = state["tracks"].find { |t| t["file"] == doomed }
  expect(its_track, "the second file has no track")
  c.result("merge.setCopy", "tracks" => [ its_track["id"] ], "copy" => false)

  c.result("merge.removeFiles", "files" => [ doomed ])
  closed = c.result("merge.state")

  expect(closed["files"].size == 1, "it should be closed")
  expect(closed["undo"]["can"], "and that should be something to take back")
  expect(closed["undo"]["label"] == "closing a file", "labelled by what it was, got #{closed['undo']['label'].inspect}")

  # While it waits there it is closed: nothing reaches it by the id it kept.
  refused = c.call("merge.setCopy", "tracks" => [ its_track["id"] ], "copy" => true)
  expect(refused["error"], "a track of a closed file answered an edit")
  expect(refused["error"]["code"] == -32001, "expected UnknownObject, got #{refused['error']['code']}")

  back = c.result("merge.undo")

  expect(back["files"].map { |f| f["id"] } == files,
         "the file came back as a copy of itself: #{back['files'].map { |f| f['id'] }.inspect} against #{files.inspect}")
  expect(back["tracks"].map { |t| t["id"] } == tracks, "its tracks are new objects")

  restored = back["tracks"].find { |t| t["id"] == its_track["id"] }
  expect(restored, "its track is missing")
  expect(restored["copy"] == false, "it came back with the flags identification gives, not the ones it had")

  # And it is reachable again, because it is open again.
  c.result("merge.setCopy", "tracks" => [ its_track["id"] ], "copy" => true)
  expect(c.result("merge.state")["tracks"].find { |t| t["id"] == its_track["id"] }["copy"], "the flag did not take")
end

scenario "a file's chapters can be read out, flattened but not filtered" do |c, tmp_dir|
  # Identification reports how many chapters a file has and nothing else, so
  # editing them needed a way to have them. This is that: what mkvextract does,
  # with one deliberate difference.
  #
  # mtx::chapters::write_simple -- mkvextract's own writer -- skips a chapter that
  # is hidden or disabled and never descends into a nested one. On the file below
  # it answers one chapter out of three, with nothing said about the other two.
  # That is right for extracting and wrong for offering to edit: a flat format
  # cannot hold the structure, but it can hold every chapter, and a front-end can
  # say what flattening cost.
  xml = File.join(tmp_dir, "rich.xml")
  File.write(xml, <<~XML)
    <?xml version="1.0"?>
    <Chapters><EditionEntry>
      <ChapterAtom><ChapterTimeStart>00:00:00.000</ChapterTimeStart>
        <ChapterDisplay><ChapterString>Part one</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
        <ChapterDisplay><ChapterString>Teil eins</ChapterString><ChapterLanguage>ger</ChapterLanguage></ChapterDisplay>
        <ChapterAtom><ChapterTimeStart>00:00:00.100</ChapterTimeStart>
          <ChapterDisplay><ChapterString>A scene inside it</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
        </ChapterAtom>
      </ChapterAtom>
      <ChapterAtom><ChapterTimeStart>00:00:00.500</ChapterTimeStart>
        <ChapterFlagHidden>1</ChapterFlagHidden>
        <ChapterDisplay><ChapterString>Hidden</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
      </ChapterAtom>
    </EditionEntry></Chapters>
  XML

  rich  = bare_mkv(tmp_dir, "Rich.mkv", 1, [ "--chapters", xml ])
  plain = bare_mkv(tmp_dir, "Plain.mkv", 1)

  state = c.result("merge.addFiles", "paths" => [ rich, plain ])
  ids   = state["files"].to_h { |f| [ File.basename(f["fileName"]), f["id"] ] }

  answer   = c.result("merge.chaptersOf", "file" => ids["Rich.mkv"])
  chapters = answer["chapters"]

  expect(chapters.size == 3, "expected all three chapters, got #{chapters.size}: #{chapters.inspect}")
  expect(answer["editions"] == 1, "expected one edition, got #{answer['editions'].inspect}")

  # In timestamp order, because a flat list is read as a sequence and a nested
  # chapter starts between its parent and the next one.
  expect(chapters.map { |ch| ch["at"] } == [ "00:00:00.000", "00:00:00.100", "00:00:00.500" ],
         "not in timestamp order: #{chapters.map { |ch| ch['at'] }.inspect}")

  # And each says what it is, so a front-end can write that beside the line
  # rather than guessing or saying nothing.
  expect(chapters[1]["nestedUnder"] == "Part one",
         "the nested chapter does not name its parent: #{chapters[1].inspect}")
  expect(chapters[2]["hidden"] == true, "the hidden chapter does not say so: #{chapters[2].inspect}")
  expect(chapters[0]["alsoCalled"] == [ { "language" => "de", "name" => "Teil eins" } ],
         "the second name is missing: #{chapters[0].inspect}")

  # Nothing said where there is nothing to say: the common chapter is three
  # fields rather than a form with most of it empty.
  expect(!chapters[1].key?("hidden"), "a visible chapter should not carry the flag: #{chapters[1].inspect}")
  expect(!chapters[0].key?("nestedUnder"), "a top-level chapter should name no parent")

  # The timestamp is spelled as the simple format spells it, so what a front-end
  # writes is what mkvmerge's own writer would have written.
  expect(chapters[0]["at"] =~ /\A\d{2}:\d{2}:\d{2}\.\d{3}\z/, "unexpected timestamp: #{chapters[0]['at'].inspect}")

  # A file with none is an answer rather than a failure -- and it is where
  # writing a new set of chapters starts.
  none = c.result("merge.chaptersOf", "file" => ids["Plain.mkv"])
  expect(none["chapters"] == [], "a file with no chapters should answer with none: #{none.inspect}")

  reply = c.call("merge.chaptersOf", "file" => "f999")
  expect(reply["error"] && (reply["error"]["code"] == -32001), "expected UnknownObject, got #{reply['error'].inspect}")
end

scenario "every property that can be written can be read back" do |c, tmp_dir|
  # These two drifted apart without anyone noticing: merge.setTrack wrote sixteen
  # properties and merge.state described five of them. The other eleven were
  # stored and never reported, so a front-end could set a delay and had no way to
  # show it -- which is why none offered any of them, and why the gap stayed
  # invisible. Anything handing a track's properties to a person needs all of
  # them.
  source = bare_mkv(tmp_dir, "Props.mkv", 1)
  state  = c.result("merge.addFiles", "paths" => [ source ])
  track  = state["tracks"].find { |t| t["type"] == "audio" }

  writable = c.result("merge.trackSchema").values.first.map { |p| p["key"] }
  missing  = writable - track.keys
  expect(missing.empty?, "setTrack writes #{missing.inspect}, which merge.state does not report")

  # Reported whatever the value, rather than only once set: a field that appears
  # when it is non-empty cannot be told from a field the core does not have.
  expect(track["delay"] == "", "an unset delay should still be reported, got #{track['delay'].inspect}")
  expect(track["commentary"] == false, "an unset flag should still be reported")

  # And what comes back is what a front-end would send: the schema offers
  # compression as one of three words, so the current value is that word.
  choices = c.result("merge.trackSchema").values.first.find { |p| p["key"] == "compression" }["choices"]
  expect(choices.include?(track["compression"]),
         "compression reads #{track['compression'].inspect}, which is not one of #{choices.inspect}")

  # Round trip, for a property of each kind.
  { "delay" => "-150", "compression" => "zlib", "commentary" => true }.each do |key, value|
    c.result("merge.setTrack", "tracks" => [ track["id"] ], "props" => { key => value })
    back = c.result("merge.state")["tracks"].find { |t| t["id"] == track["id"] }
    expect(back[key] == value, "#{key} was written as #{value.inspect} and reads as #{back[key].inspect}")
  end

  # And one that does not apply here is declined rather than written, which is
  # the answer a front-end needs before it offers the field at all: characterSet
  # is for subtitles and chapters.
  reply = c.result("merge.setTrack", "tracks" => [ track["id"] ], "props" => { "characterSet" => "UTF-8" })
  expect(reply["skipped"].first && (reply["skipped"].first["reason"] == "type-mismatch"),
         "expected characterSet on audio to be declined, got #{reply['skipped'].inspect}")
  expect(c.result("merge.state")["tracks"].find { |t| t["id"] == track["id"] }["characterSet"] == "",
         "a declined property was written anyway")
end

scenario "a global is undoable, and folds with the tick that goes with it" do |c, tmp_dir|
  # Globals were outside undo entirely. It went unnoticed while every one of them
  # was a thing you typed on its own -- and stopped being harmless the moment two
  # calls had to happen together.
  #
  # Replacing a file's chapters is the case: it sets the `chapters` global *and*
  # stops copying the chapters the source carries, because mkvmerge puts both sets
  # in the output otherwise. With only the tick recorded, undo put the source's
  # chapters back and left the chapter file set -- both sets, which is exactly what
  # the pair prevents.
  source = bare_mkv(tmp_dir, "Src.mkv", 1, [ "--chapters", File.join(tmp_dir, "in.txt").tap do |path|
    File.write(path, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Original\n")
  end ])

  edited = File.join(tmp_dir, "edited.txt")
  File.write(edited, "CHAPTER01=00:00:00.200\nCHAPTER01NAME=Edited\n")

  state = c.result("merge.addFiles", "paths" => [ source ])
  row   = state["tracks"].find { |t| t["type"] == "chapters" }
  expect(row, "the fixture has no chapters row")

  was = c.result("merge.state")["undo"]["label"]

  # On its own first: a global is an edit like any other now.
  c.result("merge.set", "key" => "title", "value" => "A title")
  expect(c.result("merge.state")["global"]["title"] == "A title", "the title did not take")
  c.result("merge.undo")
  expect(c.result("merge.state")["global"]["title"] == "", "undo did not take the title back")

  # And chapter replacement installs the file and supersedes the embedded row atomically in one step.
  replaced = c.result("merge.replaceMetadata", "track" => row["id"], "path" => edited)
  replaced_row = replaced["tracks"].find { |t| t["id"] == row["id"] }
  expect(replaced["global"]["chapters"] == edited, "the chapter file was not set")
  expect(replaced_row["overridden"] && replaced_row["copy"], "the row was not overridden: #{replaced_row.inspect}")
  opts = c.result("merge.buildOptions")["options"]
  expect(opts.include?("--no-chapters") && opts.include?("--chapters"),
         "expected --no-chapters and replacement --chapters in #{opts.inspect}")

  # One press, and *both* halves go. Half of it is the state that puts two sets of
  # chapters in the output.
  back = c.result("merge.undo")
  back_row = back["tracks"].find { |t| t["id"] == row["id"] }
  expect(back["global"]["chapters"] == "", "undo left the chapter file set: #{back['global']['chapters'].inspect}")
  expect(!back_row.key?("overridden") && back_row["copy"] == true, "undo left the row overridden: #{back_row.inspect}")
  expect(back["undo"]["label"] == was.to_s, "more than one step was recorded: #{back['undo'].inspect}")

  # And redo puts the whole gesture back rather than half of it.
  again = c.result("merge.redo")
  again_row = again["tracks"].find { |t| t["id"] == row["id"] }
  expect(again["global"]["chapters"] == edited, "redo lost the chapter file")
  expect(again_row["overridden"] && again_row["copy"], "redo lost the override: #{again_row.inspect}")
end

scenario "a column of different values is one thing to take back" do |c, tmp_dir|
  # `merge.editTracks` applies heterogeneous per-track property and copy changes
  # in one atomic undoable call.
  source = bare_mkv(tmp_dir, "Three.mkv", 1, [ "--language", "0:und" ])

  state = c.result("merge.addFiles", "paths" => [ source, bare_mkv(tmp_dir, "Four.mkv", 1) ])
  tracks = state["tracks"].select { |t| t["type"] == "audio" }.map { |t| t["id"] }
  expect(tracks.size == 2, "expected two audio tracks, got #{tracks.size}")

  was = c.result("merge.state")["undo"]["label"]

  c.result("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => tracks[0], "key" => "name", "value" => "First" },
    { "kind" => "property", "track" => tracks[1], "key" => "name", "value" => "Second" },
  ])

  named = c.result("merge.state")
  expect(named["tracks"].find { |t| t["id"] == tracks[0] }["name"] == "First", "the first name did not take")
  expect(named["tracks"].find { |t| t["id"] == tracks[1] }["name"] == "Second", "the second name did not take")

  # One press, and both are gone.
  after = c.result("merge.undo")
  expect(after["tracks"].find { |t| t["id"] == tracks[0] }["name"] == "", "the first name survived one undo")
  expect(after["tracks"].find { |t| t["id"] == tracks[1] }["name"] == "", "the second name survived one undo")
  expect(after["undo"]["label"] == was.to_s, "more than one step was recorded: #{after['undo'].inspect}")

  # And redo puts the whole gesture back, not half of it.
  again = c.result("merge.redo")
  expect(again["tracks"].find { |t| t["id"] == tracks[0] }["name"] == "First", "redo lost the first")
  expect(again["tracks"].find { |t| t["id"] == tracks[1] }["name"] == "Second", "redo lost the second")

  # Without it they stay separate, which is what every keystroke wants.
  c.result("merge.setTrack", "tracks" => [ tracks[0] ], "props" => { "name" => "A" })
  c.result("merge.setTrack", "tracks" => [ tracks[1] ], "props" => { "name" => "B" })
  c.result("merge.undo")
  back = c.result("merge.state")
  expect(back["tracks"].find { |t| t["id"] == tracks[0] }["name"] == "A", "one undo took back two separate edits")
end

scenario "un-appending moves the file rather than reading it again" do |c, tmp_dir|
  # There is no un-append in the Qt GUI: appending is decided when a file is added
  # and its drag-and-drop refuses to change it. So a front-end that wanted one had
  # to close the file and open the same path again -- and that is a different
  # object afterwards. New ids, the properties a newly added file gets rather than
  # the ones that were set, nothing left of what a scan measured, and two undo
  # steps to take back what was one gesture.
  #
  # This moves the object the core already has. Everything above survives, and the
  # assertions below are those four things in order.
  parent = bare_mkv(tmp_dir, "Parent.mkv", 1)
  child  = bare_mkv(tmp_dir, "Child.mkv", 1)

  state = c.result("merge.addFiles", "paths" => [ parent ])
  first = state["files"].first["id"]

  state = c.result("merge.appendFiles", "paths" => [ child ], "target" => first)
  appended = state["files"].find { |f| f["appended"] }
  expect(appended, "the fixture did not append anything")

  its_track = state["tracks"].find { |t| t["file"] == appended["id"] }
  expect(its_track, "the appended file has no track")

  # Unselected, and measured: two facts that live on the object and would not
  # survive it being read off the disk a second time.
  c.result("merge.setCopy", "tracks" => [ its_track["id"] ], "copy" => false)

  # Named in `started`, and asserted rather than waited for: measuring walked only
  # the top-level files, so an appended one was never scanned and its sizes stayed
  # blank for the rest of the session. That was hidden while un-appending closed
  # the file and opened it again, since opening asks for a scan. Waiting on the
  # notification alone would report the same defect as a hang.
  started = c.result("merge.measure", {})["started"]
  expect(started.include?(appended["id"]), "an appended file was not scanned: #{started.inspect}")
  Timeout.timeout(60) { c.wait_for_notification("merge.measured") { |p| p["file"] == appended["id"] } }

  measured = c.result("merge.state")["tracks"].find { |t| t["id"] == its_track["id"] }["measuredBytes"]
  expect(measured.to_i > 0, "the fixture was not measured, so this proves nothing")

  after = c.result("merge.unappendFiles", "files" => [ appended["id"] ])

  moved = after["files"].find { |f| f["id"] == appended["id"] }
  expect(moved, "it came back under a new id: #{after['files'].map { |f| f['id'] }.inspect}")
  expect(!moved["appended"], "it is still appended")
  expect(!moved.key?("appendedTo"), "it still names a parent: #{moved['appendedTo'].inspect}")

  track = after["tracks"].find { |t| t["id"] == its_track["id"] }
  expect(track, "its track came back as a new object")
  expect(track["copy"] == false, "the selection was reset, so the file was read again")
  expect(track["measuredBytes"] == measured, "what the scan measured did not come with it")

  # It is no longer bound to a track of the parent's, which is what un-appending
  # means -- and the half that the flag on the file would not have told us.
  expect(!track.key?("appendedTo"), "its track still follows one of the parent's")

  # One gesture, one step. Two calls were two steps: the core folds a gesture only
  # when the labels match, and "closing a file" then "opening a file" do not.
  expect(after["undo"]["label"] == "un-appending",
         "labelled by what it was, got #{after['undo']['label'].inspect}")

  back = c.result("merge.undo")
  again = back["files"].find { |f| f["id"] == appended["id"] }
  expect(again["appended"], "one undo did not put it back")
  expect(again["appendedTo"] == first, "it came back appended to nothing: #{again['appendedTo'].inspect}")
  expect(back["tracks"].find { |t| t["id"] == its_track["id"] }, "its track did not come back")
end

scenario "appending and un-appending leave the configuration where it started" do |c, tmp_dir|
  # The round trip, against the plain add path -- which mirrors what the GUI's
  # models do and is therefore the thing worth agreeing with.
  #
  # It guards one specific hazard. Moving a file is composed of removeFiles() and
  # the adders, and removal never had to clear the links pointing back at a parent:
  # the object was always about to be destroyed. Reusing it means somebody must,
  # and a field missed there is a live file pointing at a relationship that no
  # longer exists. That is invisible in the state until something dereferences it,
  # so it is caught here instead: a file that has been appended and un-appended
  # must look exactly like one that was only ever added.
  first  = bare_mkv(tmp_dir, "First.mkv", 1)
  second = bare_mkv(tmp_dir, "Second.mkv", 1)

  # What "only ever added" looks like. Ids are minted from a counter that never
  # goes back, so they are the one thing that legitimately differs; everything
  # else is compared.
  shape = lambda do |state|
    { "files"  => state["files"].map { |f| [ File.basename(f["fileName"]), f["appended"] == true,
                                             f.key?("appendedTo") ] },
      "tracks" => state["tracks"].map { |t| [ t["type"], t["copy"], t.key?("appendedTo") ] },
      "destination" => File.basename(state["global"]["destination"].to_s) }
  end

  plain = shape.call(c.result("merge.addFiles", "paths" => [ first, second ]))

  c.result("merge.new", {})
  state = c.result("merge.addFiles", "paths" => [ first, second ])
  ids   = state["files"].map { |f| f["id"] }

  c.result("merge.appendFiles", "files" => [ ids[1] ], "target" => ids[0])
  round = shape.call(c.result("merge.unappendFiles", "files" => [ ids[1] ]))

  expect(round == plain, "a file that went there and back is not the file that stayed:\n  #{round.inspect}\n  #{plain.inspect}")

  # And the objects are the same ones throughout, which is the other half: the
  # comparison above would also pass if both files had been read again.
  expect(c.result("merge.state")["files"].map { |f| f["id"] } == ids,
         "the round trip minted new ids")
end

scenario "the moves that cannot work are refused rather than half done" do |c, tmp_dir|
  one   = bare_mkv(tmp_dir, "One.mkv", 1)
  two   = bare_mkv(tmp_dir, "Two.mkv", 1)
  three = bare_mkv(tmp_dir, "Three.mkv", 1)

  state = c.result("merge.addFiles", "paths" => [ one, two, three ])
  ids   = state["files"].map { |f| f["id"] }

  c.result("merge.appendFiles", "files" => [ ids[1] ], "target" => ids[0])

  refusals = [
    # Nothing to un-append from. A no-op answering ok is how a front-end's
    # bookkeeping stays wrong for a whole session without a word.
    [ "merge.unappendFiles", { "files" => [ ids[2] ] }, -32602 ],
    [ "merge.unappendFiles", { "files" => [ "f999" ] }, -32001 ],
    [ "merge.unappendFiles", {}, -32602 ],

    # Only one level of appending exists, so a file that became appended would have
    # nowhere to put the files appended to it. Closing it and opening it again used
    # to drop them silently, which is what this refusal replaces.
    [ "merge.appendFiles", { "files" => [ ids[0] ], "target" => ids[2] }, -32602 ],
    [ "merge.appendFiles", { "files" => [ ids[2] ], "target" => ids[2] }, -32602 ],
    [ "merge.appendFiles", { "files" => [ "f999" ], "target" => ids[0] }, -32001 ],

    # Paths or files, not both: one reads a file off the disk and the other moves
    # one that is open, and a caller sending both has not decided which it wanted.
    [ "merge.appendFiles", { "paths" => [ three ], "files" => [ ids[2] ], "target" => ids[0] }, -32602 ],
    [ "merge.appendFiles", { "target" => ids[0] }, -32602 ],
  ]

  before = c.result("merge.state")

  refusals.each do |method, params, code|
    reply = c.call(method, params)
    expect(reply["error"], "#{method} #{params.inspect} was allowed")
    expect(reply["error"]["code"] == code,
           "#{method} #{params.inspect}: expected #{code}, got #{reply['error']['code']} #{reply['error']['message'].inspect}")
  end

  # Refused, and nothing moved on the way to refusing. Checked once at the end
  # rather than after each: a refusal that had already edited something would
  # leave the next one testing a configuration nobody described.
  expect(c.result("merge.state")["files"] == before["files"], "a refusal moved something anyway")
end

scenario "the files a session starts with are not undoable" do |c, tmp_dir|
  # A session's opening configuration is not an edit to it -- nothing preceded it
  # to go back to -- and merge.new is where a front-end says so. Sent through
  # merge.addFiles instead, the files named on a command line land on the stack,
  # and the first undo of a fresh session closes the file that was asked for.
  first  = bare_mkv(tmp_dir, "Start.mkv", 1)
  second = bare_mkv(tmp_dir, "Also.mkv", 1)

  # Against a session with a history, rather than the fresh one a front-end
  # actually calls this on. An empty stack is empty whatever merge.new does with
  # it, so starting from nothing would let a merge.new that never cleared the
  # stack pass -- and that is the case where the records name objects that no
  # longer exist.
  c.result("merge.addFiles", "paths" => [ bare_mkv(tmp_dir, "Earlier.mkv", 1) ])
  expect(c.result("merge.state")["undo"]["can"], "the fixture did not leave a history to discard")

  state = c.result("merge.new", "paths" => [ first, second ])

  expect(state["files"].size == 2, "the files should be open: #{state['files'].inspect}")
  expect(!state["undo"]["can"], "the starting point should not be undoable: #{state['undo'].inspect}")
  expect(!state["redo"]["can"], "and there is nothing to redo either")

  # Added the way merge.addFiles adds them, not some second path through the code:
  # the title and the destination are derived, which is the part a separate
  # implementation would quietly leave out.
  expect(state["global"]["destination"].to_s != "", "the destination was not derived")

  # And an edit after it is undoable, back to the starting point and no further.
  c.result("merge.setCopy", "tracks" => [ state["tracks"].first["id"] ], "copy" => false)
  expect(c.result("merge.state")["undo"]["can"], "an edit after the start should be undoable")

  c.result("merge.undo")
  expect(!c.result("merge.state")["undo"]["can"], "undo went past the starting point")
  expect(c.result("merge.state")["files"].size == 2, "and it should still be where it started")

  # Files opened later are edits like any other.
  c.result("merge.addFiles", "paths" => [ bare_mkv(tmp_dir, "Later.mkv", 1) ])
  expect(c.result("merge.state")["undo"]["label"] == "opening a file", "opening a file later is an edit")
end

scenario "starting over from files keeps what it cannot carry out" do |c, tmp_dir|
  # merge.new discards the configuration and the undo stack with it, so the
  # identification happens first: a mistyped path should cost nothing, the same
  # way merge.open loads into a temporary and only adopts it on success.
  open_file = bare_mkv(tmp_dir, "Open.mkv", 1)
  c.result("merge.addFiles", "paths" => [ open_file ])
  c.result("merge.set", "key" => "title", "value" => "Unsaved title")
  before = c.result("merge.state")

  [ [open_file], { "paths" => open_file }, { "paths" => nil }, { "paths" => [42] } ].each do |params|
    reply = c.call("merge.new", params)
    expect(reply.dig("error", "code") == -32602, "merge.new accepted malformed parameters: #{params.inspect}")
    after = c.result("merge.state")
    expect(after.values_at("files", "global", "undo", "redo") == before.values_at("files", "global", "undo", "redo"),
           "malformed parameters changed the session")
  end

  reply = c.call("merge.new", "paths" => [ File.join(tmp_dir, "no-such-file.mkv") ])
  expect(reply["error"], "merge.new accepted a path that does not exist")
  expect(reply["error"]["code"] == -32002, "expected IdentifyFailed, got #{reply['error']['code']}")

  after = c.result("merge.state")
  expect(after["files"] == before["files"], "a merge.new that could not be carried out discarded the configuration")
  expect(after["undo"]["can"] == before["undo"]["can"], "and it should not have touched the stack either")

  # Without paths it still means what it always meant, and frees prior object ids.
  prior_id = c.result("merge.state")["files"].first&.fetch("id")
  expect(c.result("merge.new", {})["files"].empty?, "merge.new should discard what is open")
  expect(prior_id && c.call("merge.removeFiles", "files" => [ prior_id ])["error"],
         "an id from the discarded configuration must not resolve")
end

scenario "the next first input determines the name after close or undo" do |c, tmp_dir|
  first  = bare_mkv(tmp_dir, "Earlier.mkv", 1, [ "--title", "Old Title" ])
  second = bare_mkv(tmp_dir, "Later.mkv", 1)

  %w[merge.removeFiles merge.undo].each do |method|
    c.result("merge.new")
    state = c.result("merge.addFiles", "paths" => [ first ])
    c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "stale-custom.mkv")) if method == "merge.removeFiles"
    params = method == "merge.removeFiles" ? { "files" => [state["files"].first["id"]] } : {}
    after = c.result(method, params)
    expect(after["files"].empty?, "the only source should be gone")
    if method == "merge.removeFiles"
      expect(after["global"]["title"] == "", "stale title survived closing last file: #{after['global']['title'].inspect}")
      expect(after["global"]["destination"] == "", "stale destination survived closing last file: #{after['global']['destination'].inspect}")
    end
    state = c.result("merge.addFiles", "paths" => [ second ])
    destination = state.dig("global", "destination")
    expect(File.basename(destination).start_with?("Later"), "the last closed file still determines #{destination}")
  end
end

scenario "a file rewritten while it is open is reported as stale" do |c, tmp_dir|
  # Everything the state says about a file -- the track list, the sizes, the
  # durations, the tag counts -- is from the identification done when it was
  # added. If the file on disk changes afterwards, all of it describes something
  # else, and until now nothing said so.
  wav = write_wav(File.join(tmp_dir, "Plain.wav"), 48_000, channels: 1, rate: 24_000)

  source = File.join(tmp_dir, "Source.mkv")
  system(MKVMERGE, "-q", "-o", source, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  state = c.result("merge.addFiles", "paths" => [ source ])
  expect(state["files"][0]["stale"] == false, "a file just identified is not stale")

  # Asking again changes nothing: the check is against what identification saw,
  # not against the previous answer.
  expect(c.result("merge.state")["files"][0]["stale"] == false, "and stays that way while the file does")

  # Longer, and touched into the future so the mtime moves even on a filesystem
  # with one-second resolution.
  File.open(source, "ab") { |f| f.write("\0" * 4096) }
  File.utime(Time.now + 60, Time.now + 60, source)

  expect(c.result("merge.state")["files"][0]["stale"] == true, "a file rewritten underneath us is stale")

  # And it is a report rather than an action: the file is still there, still
  # muxable, and its tracks are untouched.
  state = c.result("merge.state")
  expect(!state["tracks"].empty?, "the tracks it was identified with are still there")
end

scenario "a file that already states its sizes is not read again" do |c, tmp_dir|
  # mkvmerge writes statistics tags into everything it produces, so its own
  # output is the common case. Reading five gigabytes to arrive at a number
  # already in the header is the one thing measuring must not do.
  wav = write_wav(File.join(tmp_dir, "Silence.wav"), 19_200)

  stated   = File.join(tmp_dir, "Stated.mkv")
  bare     = File.join(tmp_dir, "Bare.mkv")

  system(MKVMERGE, "-q", "-o", stated, wav, out: File::NULL, err: File::NULL) || raise("could not build the fixture")
  system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", bare, wav, out: File::NULL, err: File::NULL) || raise("could not build the fixture")

  state = c.result("merge.addFiles", "paths" => [ stated, bare ])
  ids   = state["files"].each_with_object({}) { |f, h| h[File.basename(f["fileName"])] = f["id"] }

  started = c.result("merge.measure", {})["started"]
  expect(started == [ ids["Bare.mkv"] ],
         "only the file with nothing to say should be read, got #{started.inspect}")

  # And the state agrees about which one that is. A file that was skipped never
  # enters the set, so a front-end draws no spinner against it.
  measuring = c.result("merge.state", {})["measuring"]
  expect(!measuring.include?(ids["Stated.mkv"]), "a skipped file should never be listed as being scanned")

end

scenario "an attachment is written out under a name of our own making" do |c, tmp_dir|
  # Looking at an attachment means reading its bytes out, and everything the file
  # says about them is written by whoever built it -- which is not the person
  # running this. So neither the name nor the declared type is used.
  #
  # One attachment carries both attacks at once, and it is a real file rather
  # than a hypothetical: mkvmerge stores `--attachment-name` verbatim, so the
  # name is a traversal, and it is declared `font/ttf` while being a shell script.
  script = File.join(tmp_dir, "evil.sh")
  font   = File.join(tmp_dir, "Real.ttf")
  blob   = File.join(tmp_dir, "blob.bin")

  File.write(script, "#!/bin/sh\necho pwned\n")
  File.binwrite(font, "\x00\x01\x00\x00and then some font".b)
  File.binwrite(blob, ([ 0 ] + (1..63).to_a).pack("C*"))

  wav = write_wav(File.join(tmp_dir, "Silence.wav"), 19_200)

  source = File.join(tmp_dir, "Attached.mkv")
  system(MKVMERGE, "-q", "-o", source,
         "--attachment-name", "../../../escaped", "--attachment-mime-type", "font/ttf", "--attach-file", script,
         "--attach-file", font,
         "--attachment-mime-type", "application/octet-stream", "--attach-file", blob,
         wav, out: File::NULL, err: File::NULL) || raise("could not build the fixture")

  into  = File.join(tmp_dir, "viewed")
  state = c.result("merge.addFiles", "paths" => [ source ])

  attachments = state["tracks"].select { |t| t["type"] == "attachment" }
  expect(attachments.size == 3, "expected three attachments, got #{attachments.size}")

  by_name = attachments.each_with_object({}) { |t, h| h[t["name"]] = t["id"] }

  # The traversal and the lie, together. `escaped` survives only as a stem --
  # every separator and dot is gone, so it cannot compose into a path or a second
  # extension -- and the extension is `.txt` because the bytes are text, whatever
  # the file claimed. A shell script named as text is a shell script the desktop
  # will show rather than run, which is the whole point of choosing the extension
  # ourselves.
  # Identification strips path components. The preview still reads the stored name and bytes.
  viewed = c.result("merge.viewAttachment", "track" => by_name.fetch("escaped"), "into" => into)

  expect(viewed["kind"] == "text/plain", "the declared font/ttf was believed: #{viewed['kind']}")
  expect(File.dirname(viewed["path"]) == into, "it was written outside the directory asked for: #{viewed['path']}")
  expect(File.basename(viewed["path"]) == "attachment-row-#{by_name.fetch('escaped')}-escaped.txt",
         "unexpected name: #{File.basename(viewed['path'])}")
  expect(File.exist?(viewed["path"]), "nothing was written")

  # Read-only, because nothing reads this copy back. Someone who marks up an
  # attached PDF and saves would otherwise lose the work with no error anywhere.
  expect((File.stat(viewed["path"]).mode & 0o777) == 0o444,
         "not read-only: #{(File.stat(viewed['path']).mode & 0o777).to_s(8)}")

  # And nothing landed above the directory, which is what the name was asking for.
  escaped = Dir.glob(File.join(tmp_dir, "**", "*escaped*")).reject { |p| p.start_with?(into) }
  expect(escaped.empty?, "the name escaped the directory: #{escaped.inspect}")

  # A real font is recognised as one and keeps a font's extension, or the
  # allowlist would have made the feature useless rather than safe.
  real = c.result("merge.viewAttachment", "track" => by_name["Real.ttf"], "into" => into)
  expect(real["kind"] == "font/ttf", "a TrueType font was not recognised: #{real['kind']}")
  expect(File.extname(real["path"]) == ".ttf", "unexpected extension: #{real['path']}")

  # Twice over is allowed. The written file is read-only, so a second view has to
  # replace it rather than failing to open it.
  again = c.result("merge.viewAttachment", "track" => by_name["Real.ttf"], "into" => into)
  expect(again["path"] == real["path"], "a second view wrote somewhere else: #{again['path']}")

  # Bytes we cannot name are refused. Not because they are dangerous -- we have
  # nothing to say about them, and handing the desktop something we cannot
  # describe is how the extension stops being ours.
  refused = c.call("merge.viewAttachment", "track" => by_name["blob.bin"], "into" => into)["error"]
  expect(refused["message"].include?("offers to open"), "unexpected refusal: #{refused['message']}")
  expect(Dir.glob(File.join(into, "*blob*")).empty?, "a refused attachment was written anyway")

  # A stream is not an attachment, and saying so is not the same as failing.
  stream = state["tracks"].find { |t| t["type"] == "audio" }
  wrong  = c.call("merge.viewAttachment", "track" => stream["id"], "into" => into)["error"]
  expect(wrong["message"].include?("not an attachment"), "unexpected error: #{wrong['message']}")
end

scenario "ISO BMFF still-image attachments are sniffed for viewing without accepting MP4 containers" do |c, tmp_dir|
  ftyp = lambda do |major, *compat, box_size: nil|
    payload = "ftyp".b + major.b + "\x00\x00\x00\x00".b + compat.map(&:b).join
    [ box_size || (4 + payload.bytesize) ].pack("N") + payload
  end

  samples = {
    "direct.heic"    => ftyp.call("heic", "mif1", "heic"),
    "hdr.heic"       => ftyp.call("heix", "mif1", "heix"),
    "mif1-heic.bin"  => ftyp.call("mif1", "miaf", "heic"),
    "mif1-avif.bin"  => ftyp.call("mif1", "miaf", "avif"),
    "generic.heif"   => ftyp.call("mif1", "mif1"),
    "direct.avif"    => ftyp.call("avif", "avif", "mif1"),
    "video.mp4"      => ftyp.call("isom", "mif1", "heic"),
    "truncated.heic" => ftyp.call("heic", "mif1", box_size: 40),
  }

  paths = samples.map do |name, bytes|
    path = File.join(tmp_dir, name)
    File.binwrite(path, bytes)
    path
  end

  state = c.result("merge.addAttachments", "paths" => paths)
  by_name = state["tracks"].select { |t| t["type"] == "attachment" }
                           .each_with_object({}) { |t, h| h[t["name"]] = t["id"] }
  into = File.join(tmp_dir, "viewed")

  {
    "direct.heic"   => [ "image/heic", ".heic" ],
    "hdr.heic"      => [ "image/heic", ".heic" ],
    "mif1-heic.bin" => [ "image/heic", ".heic" ],
    "mif1-avif.bin" => [ "image/avif", ".avif" ],
    "generic.heif"  => [ "image/heif", ".heif" ],
    "direct.avif"   => [ "image/avif", ".avif" ],
  }.each do |name, (expected_kind, expected_ext)|
    viewed = c.result("merge.viewAttachment", "track" => by_name.fetch(name), "into" => into)
    expect(viewed["kind"] == expected_kind, "#{name}: expected #{expected_kind}, got #{viewed['kind']}")
    expect(File.extname(viewed["path"]) == expected_ext, "#{name}: unexpected extension #{viewed['path']}")
  end

  %w[video.mp4 truncated.heic].each do |name|
    refused = c.call("merge.viewAttachment", "track" => by_name.fetch(name), "into" => into)["error"]
    expect(refused && refused["message"].include?("offers to open"),
           "#{name}: expected refusal, got #{refused.inspect}")
  end
end

scenario "added attachments report their disk path and can be removed and undone" do |c, tmp_dir|
  first  = File.join(tmp_dir, "first.txt")
  second = File.join(tmp_dir, "second.txt")
  File.write(first, "one")
  File.write(second, "two")

  added = c.result("merge.addAttachments", "paths" => [ first, second ])
  rows = added["tracks"].select { |t| t["type"] == "attachment" }
  expect(rows.size == 2, "expected two added attachments, got #{rows.size}")
  by_name = rows.each_with_object({}) { |t, h| h[t["name"]] = t }
  expect(by_name.fetch("first.txt")["path"] == first, "missing disk path on added attachment: #{by_name['first.txt'].inspect}")
  expect(by_name.fetch("second.txt")["path"] == second, "missing disk path on second attachment")

  # Removing an unknown id is refused without changing the project.
  missing = c.call("merge.removeAttachments", "attachments" => [ "no-such-attachment" ])["error"]
  expect(missing && missing["code"] == -32001, "expected UnknownObject, got #{missing.inspect}")

  # Removing one added attachment is undoable and restores the same id and path.
  removed = c.result("merge.removeAttachments", "attachments" => [ by_name.fetch("first.txt")["id"] ])
  remaining = removed["tracks"].select { |t| t["type"] == "attachment" }
  expect(remaining.map { |t| t["name"] } == [ "second.txt" ], "unexpected remaining attachments: #{remaining.inspect}")
  expect(removed["undo"]["label"] == "removing an attachment", "wrong undo label: #{removed['undo'].inspect}")

  undone = c.result("merge.undo")
  restored = undone["tracks"].select { |t| t["type"] == "attachment" }
  expect(restored.map { |t| t["id"] } == rows.map { |t| t["id"] }, "undo did not restore the original attachment ids")
  expect(restored.first["path"] == first, "undo lost the attachment disk path")

  # Removing two attachments in one batch call is a single undoable step.
  removed_both = c.result("merge.removeAttachments",
                          "attachments" => [ by_name.fetch("first.txt")["id"], by_name.fetch("second.txt")["id"] ])
  expect(removed_both["tracks"].none? { |t| t["type"] == "attachment" }, "batch removal did not clear attachments")
  back = c.result("merge.undo")
  expect(back["tracks"].count { |t| t["type"] == "attachment" } == 2, "undo did not restore both attachments")
end

scenario "closing the last media file clears added attachments and undo restores both" do |c, tmp_dir|
  first_media  = bare_mkv(tmp_dir, "first.mkv", 1)
  second_media = bare_mkv(tmp_dir, "second.mkv", 1)
  state = c.result("merge.addFiles", "paths" => [ first_media, second_media ])
  expect(state["files"].size == 2, "expected two open files")
  first_id  = state["files"][0]["id"]
  second_id = state["files"][1]["id"]

  extra = File.join(tmp_dir, "extra.txt")
  File.write(extra, "attachment content")
  state = c.result("merge.addAttachments", "paths" => [ extra ])
  expect(state["tracks"].any? { |t| t["type"] == "attachment" }, "expected added attachment")

  # Closing one file out of multiple keeps the external attachment.
  closed_one = c.result("merge.removeFiles", "files" => [ first_id ])
  expect(closed_one["files"].size == 1, "expected one remaining file")
  expect(closed_one["tracks"].any? { |t| t["type"] == "attachment" }, "closing one file must keep external attachments")

  # Closing the last file clears external attachments.
  closed_last = c.result("merge.removeFiles", "files" => [ second_id ])
  expect(closed_last["files"].empty?, "expected no remaining files")
  expect(closed_last["tracks"].none? { |t| t["type"] == "attachment" }, "closing the last file must clear external attachments")

  # Undo restores both the last closed file and the external attachment.
  undone = c.result("merge.undo")
  expect(undone["files"].size == 1, "undo must restore the closed file")
  expect(undone["files"].first["id"] == second_id, "undo restored wrong file id")
  attachment = undone["tracks"].find { |t| t["type"] == "attachment" }
  expect(attachment && attachment["name"] == "extra.txt", "undo must restore the external attachment")
end

def tag_test_audio(tmp_dir, bytes: 4_800)
  write_wav(File.join(tmp_dir, "Silence.wav"), bytes)
end

scenario "mux additional options cannot bypass staging or overwrite protection" do |c, tmp_dir|
  c.result("merge.addFiles", "paths" => [ tag_test_audio(tmp_dir) ])
  destination = File.join(tmp_dir, "output.mka")
  target = File.join(tmp_dir, "bypassed.mka")
  File.binwrite(target, "original target content")
  c.result("merge.set", "key" => "destination", "value" => destination)

  [
    "-o '#{target}'",
    "--output '#{target}'",
    "--output='#{target}'",
    "-o#{target}",
    "--redirect-output '#{target}'",
    "--redirect-output='#{target}'",
    "-r#{target}",
    "@#{target}"
  ].each do |opts|
    c.result("merge.set", "key" => "additional-options", "value" => opts)
    c.result("merge.run")
    outcome = c.wait_for_notification("merge.finished")["params"]
    expect(outcome["status"] == "failed" && outcome["exitCode"] == -1, "additional options #{opts.inspect} reached mkvmerge: #{outcome.inspect}")
    expect(File.binread(target) == "original target content", "additional options #{opts.inspect} replaced the target")
  end
end

scenario "overwrite approval never allows a mux to replace external chapters" do |c, tmp_dir|
  chapters = File.join(tmp_dir, "chapters.txt")
  original = "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Existing chapter\n"
  File.binwrite(chapters, original)
  c.result("merge.addFiles", "paths" => [tag_test_audio(tmp_dir)])
  c.result("merge.set", "key" => "chapters", "value" => chapters)
  c.result("merge.set", "key" => "destination", "value" => chapters)
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed", "muxing replaced an input: #{outcome.inspect}")
  expect(File.binread(chapters) == original, "the chapter input changed")

  c.result("merge.set", "key" => "chapters", "value" => "")
  c.result("merge.set", "key" => "additional-options", "value" => "--chapters '#{chapters}'")
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed", "additional options bypassed input protection: #{outcome.inspect}")
  expect(File.binread(chapters) == original, "the chapter input from additional options changed")
end

scenario "overwriting a long filename uses a short backup name" do |c, tmp_dir|
  path = File.join(tmp_dir, ("a" * 220) + ".mka")
  File.binwrite(path, "previous output")
  c.result("merge.addFiles", "paths" => [tag_test_audio(tmp_dir)])
  c.result("merge.set", "key" => "destination", "value" => path)
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok", "the valid destination could not be overwritten: #{outcome.inspect}")
  expect(File.binread(path, 4) == [0x1a45dfa3].pack("N"), "the new output was not published")
end

scenario "duplicate chapter split names fail without publishing a partial set" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir, bytes: 3 * 192_000)
  chapters = File.join(tmp_dir, "chapters.txt")
  File.write(chapters, <<~CHAPTERS)
    CHAPTER01=00:00:00.000
    CHAPTER01NAME=Same
    CHAPTER02=00:00:01.000
    CHAPTER02NAME=Same
    CHAPTER03=00:00:02.000
    CHAPTER03NAME=Same
  CHAPTERS
  c.result("merge.addFiles", "paths" => [ wav ])
  c.result("merge.set", "key" => "chapters", "value" => chapters)
  c.result("merge.set", "key" => "split-mode", "value" => "chapters")
  c.result("merge.set", "key" => "split-options", "value" => "all")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part-%c.mka"))
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed" && outcome["errors"] > 0, "duplicate output names went undiagnosed: #{outcome.inspect}")
  expect(Dir.glob(File.join(tmp_dir, "part-*.mka")).empty?, "mux published part of the split output set")

  numbered = File.join(tmp_dir, "part-%d-%c.mka")
  expect(system(MKVMERGE, "-q", "--split", "chapters:all", "--chapters", chapters, "-o", numbered, wav), "numbered chapter split failed")
  expect(Dir.glob(File.join(tmp_dir, "part-*-Same.mka")).size == 3, "unique names did not keep all three split parts")
end

scenario "a chapter split uses the chapter that triggered each new part" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir, bytes: 3 * 192_000)
  chapters = File.join(tmp_dir, "chapters.txt")
  File.write(chapters, <<~CHAPTERS)
    CHAPTER01=00:00:00.000
    CHAPTER01NAME=One
    CHAPTER02=00:00:01.000
    CHAPTER02NAME=Two
    CHAPTER03=00:00:02.000
    CHAPTER03NAME=Three
  CHAPTERS

  c.result("merge.addFiles", "paths" => [wav])
  c.result("merge.set", "key" => "chapters", "value" => chapters)
  c.result("merge.set", "key" => "split-mode", "value" => "chapters")
  c.result("merge.set", "key" => "split-options", "value" => "all")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part-%c.mka"))
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok", "distinct chapter titles collided: #{outcome.inspect}")
  names = Dir.glob(File.join(tmp_dir, "part-*.mka")).map { |path| File.basename(path) }.sort
  expect(names == %w[part-One.mka part-Three.mka part-Two.mka], "the split outputs have the wrong chapter names: #{names.inspect}")

  numbered = File.join(tmp_dir, "selected-%d-%c.mka")
  expect(system(MKVMERGE, "-q", "--split", "chapters:2,3", "--chapters", chapters, "-o", numbered, wav),
         "splitting at selected chapters failed")
  selected = Dir.glob(File.join(tmp_dir, "selected-*.mka")).map { |path| File.basename(path) }.sort
  expect(selected == %w[selected-1-One.mka selected-2-Two.mka selected-3-Three.mka],
         "the selected split points have the wrong names: #{selected.inspect}")
end

scenario "edited global-tag rows report the active replacement and its owner" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  embedded = File.join(tmp_dir, "embedded.xml")
  xml = ->(value) { "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>#{value}</String></Simple></Tag></Tags>" }
  File.write(embedded, xml.call("Original"))
  inputs = %w[first second].map do |name|
    path = File.join(tmp_dir, "#{name}.mka")
    expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", path, "--global-tags", embedded, wav), "could not make #{name} input")
    path
  end
  state = c.result("merge.addFiles", "paths" => inputs)
  rows = state["tracks"].select { |track| track["type"] == "global-tags" }
  replacements = rows.each_with_index.map do |row, index|
    path = File.join(tmp_dir, "edited-#{index}.xml")
    File.write(path, xml.call("Edited #{index}"))
    c.result("merge.replaceMetadata", "track" => row["id"], "path" => path)
    path
  end
  File.unlink(replacements.last)
  unread = c.result("merge.state")["tracks"].find { |track| track["id"] == rows.last["id"] }
  expect(unread["copy"] && unread["overridden"] && unread["metadataUnread"], "missing replacement did not report a read error")
  expect(!unread.key?("metadataValues") && !unread.key?("entries"), "missing replacement exposed source metadata")
  File.write(replacements.last, xml.call("Edited 1"))

  applied = c.result("merge.setCopy", "tracks" => rows.map { |row| row["id"] }, "copy" => true)
  expect(applied["applied"] == [ false, true ], "two different replacements cannot both own the global slot")
  closed = c.result("merge.removeFiles", "files" => [ rows.last["file"] ])
  expect(closed.fetch("global").fetch("globalTags").empty?, "the removed row left its replacement active")
  restored = c.result("merge.undo")
  expect(restored["global"]["globalTags"] == replacements.last, "undo did not restore the replacement")

  c.result("merge.set", "key" => "globalTags", "value" => embedded)
  closed = c.result("merge.removeFiles", "files" => [ rows.last["file"] ])
  expect(closed["global"]["globalTags"] == embedded, "closing a source cleared an independently configured tag file")
end

scenario "overwrite approval never allows a mux to replace an input" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  original = File.binread(wav)
  c.result("merge.addFiles", "paths" => [ wav ])
  c.result("merge.set", "key" => "destination", "value" => wav)
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]

  expect(outcome["status"] == "failed", "mux accepted its source as the destination")
  expect(File.binread(wav) == original, "mux changed the input")
end

scenario "split destinations are reported and existing outputs require approval" do |c, tmp_dir|
  c.result("merge.addFiles", "paths" => [ tag_test_audio(tmp_dir) ])
  destination = File.join(tmp_dir, "split")
  existing = File.join(tmp_dir, "split-001")
  File.write(existing, "previous output")
  c.result("merge.set", "key" => "destination", "value" => destination)
  c.result("merge.set", "key" => "split-mode", "value" => "duration")
  c.result("merge.set", "key" => "split-options", "value" => "1s")
  state = c.result("merge.state")["global"]
  expect(state["destinationExists"] && state["existingDestination"] == existing, "split output was not reported: #{state.inspect}")

  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed" && outcome["exitCode"] == 0, "expected a refusal after muxing: #{outcome.inspect}")
  expect(File.read(existing) == "previous output", "unapproved mux replaced a split output")
end

scenario "a hidden staged output is published" do |c, tmp_dir|
  c.result("merge.addFiles", "paths" => [ tag_test_audio(tmp_dir) ])
  destination = File.join(tmp_dir, ".hidden.mka")
  c.result("merge.set", "key" => "destination", "value" => destination)
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok" && File.size?(destination), "hidden output was not published: #{outcome.inspect}")
end

{ "m4a" => [ "aac", "global_tags", "global-tags" ], "flac" => [ "flac", "track_tags", "tags" ] }.each do |extension, (codec, group, type)|
  scenario "#{extension} tag entries survive cache hits and configuration reloads" do |c, tmp_dir|
    ffmpeg = system("ffmpeg", "-version", out: File::NULL, err: File::NULL)
    raise SkipScenario, "ffmpeg is unavailable" if ffmpeg.nil?
    expect(ffmpeg, "ffmpeg -version failed")

    if extension == "flac"
      extensions = c.result("prefs.fileTypes").fetch("types").flat_map { |entry| entry.fetch("extensions") }
      raise SkipScenario, "this mkvmerge build lacks FLAC support" unless extensions.include?("flac")
    end
    wav = tag_test_audio(tmp_dir)

    source = File.join(tmp_dir, "tagged.#{extension}")
    expect(system("ffmpeg", "-v", "error", "-i", wav, "-c:a", codec, "-metadata", "artist=Test Artist", source), "could not generate #{extension} fixture")
    identification, status = Open3.capture2(MKVMERGE, "-J", source)
    expect(status.success?, "could not identify #{source}")
    identified = JSON.parse(identification)
    entries = identified.fetch(group).first.fetch("entries")
    expect(!entries.empty?, "#{extension} identification has no tag values")

    version = identified.fetch("identification_format_version")
    schema = JSON.parse(File.read(File.join(ROOT_DIR, "doc/json-schema/mkvmerge-identification-output-schema-v#{version}.json")))
    schema.fetch("properties").fetch(group).fetch("items").fetch("properties").fetch("entries")

    check_values = ->(state) do
      row = state["tracks"].find { |track| track["type"] == type }
      expect(row && row["metadataValues"] == entries, "#{extension} RPC tag entries differ: #{row.inspect}")
    end
    2.times { check_values.call(c.result("merge.new", "paths" => [ source ])) }
    config = File.join(tmp_dir, "#{extension}.mtxcfg")
    c.result("merge.save", "path" => config)
    check_values.call(c.result("merge.open", "path" => config))

    old_config = strip_simple_tags(JSON.parse(File.read(config)))
    File.write(config, JSON.generate(old_config))
    check_values.call(c.result("merge.open", "path" => config))
  end
end

def mux_and_extract_tags(client, output)
  client.result("merge.set", "key" => "destination", "value" => output)
  client.result("merge.run")
  outcome = client.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok", "mux failed: #{outcome.inspect}")

  xml, status = Open3.capture2(MKVEXTRACT, output, "tags")
  expect(status.success?, "could not extract tags from #{output}")
  xml
end

def targets_for_tag_value(xml, value)
  xml.scan(%r{<Tag>(.*?)</Tag>}m).flatten
    .select { |tag| tag.include?("<String>#{value}</String>") }
    .flat_map { |tag| tag.scan(%r{<TrackUID>(\d+)</TrackUID>}).flatten.map(&:to_i) }
end

scenario "tags targeting several tracks survive when only a later target's tags are selected" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  source = File.join(tmp_dir, "source.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", source, wav, wav), "could not create two tracks")
  uids = JSON.parse(Open3.capture2(MKVMERGE, "-J", source).first)["tracks"].map { |track| track["properties"]["uid"] }

  tags = File.join(tmp_dir, "shared.xml")
  File.write(tags, <<~XML)
    <Tags>
      <Tag><Targets><TrackUID>#{uids[0]}</TrackUID><TrackUID>#{uids[1]}</TrackUID></Targets>
        <Simple><Name>ARTIST</Name><String>Shared tag</String></Simple></Tag>
      <Tag><Targets><TrackUID>0</TrackUID></Targets>
        <Simple><Name>ARTIST</Name><String>All tracks tag</String></Simple></Tag>
    </Tags>
  XML

  tagged = File.join(tmp_dir, "tagged.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", tagged, "--global-tags", tags, source),
         "could not create shared tags")
  state = c.result("merge.addFiles", "paths" => [ tagged ])
  tag_rows = state["tracks"].select { |track| track["type"] == "tags" }.sort_by { |track| track["trackId"] }
  expect(tag_rows.map { |row| row["entries"] } == [ 2, 2 ], "both tracks should report both tags: #{tag_rows.inspect}")

  editable = c.result("merge.editTags", "track" => tag_rows[1]["id"], "into" => tmp_dir)
  xml = File.read(editable["path"])
  expect(xml.include?("Shared tag") && xml.include?("All tracks tag"), "the second track's editor omitted a shared tag")

  c.result("merge.setCopy", "tracks" => [ tag_rows[0]["id"] ], "copy" => false)
  output = mux_and_extract_tags(c, File.join(tmp_dir, "filtered.mka"))
  [ "Shared tag", "All tracks tag" ].each do |value|
    expect(targets_for_tag_value(output, value) == [ uids[1] ], "#{value.inspect} should target only the second track:\n#{output}")
  end
end

scenario "editing tags on a row with only statistics tags is refused cleanly" do |c, tmp_dir|
  stats_tags = File.join(tmp_dir, "stats.xml")
  File.write(stats_tags, <<~XML)
    <Tags>
      <Tag>
        <Targets><TargetTypeValue>50</TargetTypeValue></Targets>
        <Simple><Name>_STATISTICS_TAGS</Name><String>BPS DURATION</String></Simple>
        <Simple><Name>BPS</Name><String>1000</String></Simple>
        <Simple><Name>DURATION</Name><String>00:00:01.000000000</String></Simple>
      </Tag>
    </Tags>
  XML
  wav = tag_test_audio(tmp_dir)
  source = File.join(tmp_dir, "stats_only.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", source, "--global-tags", stats_tags, wav),
         "could not create stats_only.mka")

  state = c.result("merge.new", "paths" => [source])
  tag_row = state["tracks"].find { |track| track["type"] == "global-tags" }
  expect(tag_row, "expected global-tags row in identified tracks")

  into = File.join(tmp_dir, "exported")
  response = c.call("merge.editTags", "track" => tag_row["id"], "into" => into)
  expect(response["error"], "expected editTags to fail cleanly for statistics-only tags")
  expect(response["error"]["message"].include?("there are no tags for that row"),
         "expected error message about no tags, got: #{response['error']['message'].inspect}")
  expect(!File.exist?(File.join(into, "tags-#{tag_row['id']}.xml")),
         "should not have written an empty tags document")
end

scenario "selected tags from appended files target the merged output track" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  parts = %w[Main Excluded Appended].map do |value|
    tags = File.join(tmp_dir, "#{value}.xml")
    File.write(tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>#{value}</String></Simple></Tag></Tags>")
    path = File.join(tmp_dir, "#{value}.mka")
    expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", path, "--tags", "0:#{tags}", wav),
           "could not create #{value}")
    path
  end

  state = c.result("merge.addFiles", "paths" => [ parts.first ])
  state = c.result("merge.appendFiles", "target" => state["files"].first["id"], "paths" => parts.drop(1))
  excluded = state["files"].find { |file| File.basename(file["fileName"]) == "Excluded.mka" }
  row = state["tracks"].find { |track| track["file"] == excluded["id"] && track["type"] == "tags" }
  c.result("merge.setCopy", "tracks" => [ row["id"] ], "copy" => false)

  path = File.join(tmp_dir, "joined.mka")
  xml = mux_and_extract_tags(c, path)
  tracks = JSON.parse(Open3.capture2(MKVMERGE, "-J", path).first)["tracks"]
  expect(tracks.size == 1, "expected one concatenated track")
  uid = tracks.first["properties"]["uid"]
  expect(targets_for_tag_value(xml, "Main") == [ uid ], "the starting file's tag is missing:\n#{xml}")
  expect(targets_for_tag_value(xml, "Appended") == [ uid ], "the appended tag did not target the joined track:\n#{xml}")
  expect(!xml.include?("<String>Excluded</String>"), "the deselected tag was carried over:\n#{xml}")
end

scenario "exports from different source rows stay separate in one directory" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  tags = File.join(tmp_dir, "tags.xml")
  attachment = File.join(tmp_dir, "notes.txt")
  names = %w[First Second]
  sources = names.map do |name|
    File.write(tags, "<Tags><Tag><Simple><Name>TITLE</Name><String>#{name} tags</String></Simple></Tag></Tags>")
    File.write(attachment, "#{name} notes\n")
    path = File.join(tmp_dir, "#{name}.mkv")
    expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", path,
                  "--global-tags", tags, "--tags", "0:#{tags}", "--attach-file", attachment, wav),
           "could not create #{name} source")
    path
  end

  state = c.result("merge.addFiles", "paths" => sources)
  into = File.join(tmp_dir, "exports")
  files = state.fetch("files").to_h { |file| [ File.basename(file.fetch("fileName"), ".mkv"), file.fetch("id") ] }
  failures = []
  %w[global-tags tags attachment].each do |type|
    method = type == "attachment" ? "merge.viewAttachment" : "merge.editTags"
    paths = names.map do |name|
      row = state.fetch("tracks").find { |track| track["type"] == type && track["file"] == files.fetch(name) }
      expect(row, "#{name} is missing a #{type} row")
      c.result(method, "track" => row.fetch("id"), "into" => into).fetch("path")
    end
    intact = paths.zip(names).all? do |path, name|
      content = File.binread(path)
      type == "attachment" ? content == "#{name} notes\n" : content.include?("<String>#{name} tags</String>")
    end
    failures << "#{type}: #{paths.map { |path| File.basename(path) }.join(', ')}" unless paths.uniq.size == 2 && intact
  end
  expect(failures.empty?, "exports shared a path or lost their contents: #{failures.join('; ')}")
end

scenario "a tags row is written out as its own XML, not the whole file's" do |c, tmp_dir|
  # A tags row reports a count; what the tags say is only in the file. mkvextract
  # writes every tag in one document -- the file's own and each track's, under one
  # <Tags> root -- which is right for extracting and wrong for a row: the table has
  # one row per set, so a key pressed on "tags for t0" must not show the global ones.
  # Two files and two options rather than one document with a <TrackUID> in it: the
  # UID of an output track is mkvmerge's to choose, so a hardcoded one targets
  # nothing and the tag arrives attached to no track. `--tags TID:file` lets it set
  # the target itself, which is what makes this fixture deterministic.
  globally = File.join(tmp_dir, "global-tags.xml")
  per_track = File.join(tmp_dir, "track-tags.xml")

  File.write(globally, <<~XML)
    <?xml version="1.0" encoding="UTF-8"?>
    <Tags><Tag><Targets/>
      <Simple><Name>TITLE</Name><String>A Whole Episode</String></Simple>
    </Tag></Tags>
  XML

  # A TargetTypeValue as well, because that is the part of <Targets> that must
  # survive: it says something the option the file is handed to cannot say.
  File.write(per_track, <<~XML)
    <?xml version="1.0" encoding="UTF-8"?>
    <Tags><Tag><Targets><TargetTypeValue>30</TargetTypeValue></Targets>
      <Simple><Name>ARTIST</Name><String>Only This Track</String></Simple>
    </Tag></Tags>
  XML

  wav = write_wav(File.join(tmp_dir, "Silence.wav"), 19_200)

  source = File.join(tmp_dir, "Tagged.mkv")
  system(MKVMERGE, "-q", "-o", source, "--global-tags", globally, "--tags", "0:#{per_track}", wav,
         out: File::NULL, err: File::NULL) || raise("could not build the fixture")

  into  = File.join(tmp_dir, "viewed")
  state = c.result("merge.addFiles", "paths" => [ source ])

  global = state["tracks"].find { |t| t["type"] == "global-tags" }
  track  = state["tracks"].find { |t| t["type"] == "tags" }
  expect(global && track, "the fixture should have both kinds of tags row")
  expect(global["metadataValues"] == [ { "name" => "TITLE", "value" => "A Whole Episode" } ],
         "state hides the embedded global-tag values: #{global['metadataValues'].inspect}")

  # The file's own tags: the ones no track claims.
  written = c.result("merge.editTags", "track" => global["id"], "into" => into)
  xml     = File.read(written["path"])

  expect(xml.include?("A Whole Episode"), "the global row lost its own tag:\n#{xml}")
  expect(!xml.include?("Only This Track"), "the global row showed a track's tags:\n#{xml}")
  expect(!xml.include?("TrackUID"), "the global row kept a targeted tag:\n#{xml}")

  # And the track's, which is the half that needs the UID lookup: the row is named
  # by a track id, and a tag targets that track's KaxTrackUID.
  written = c.result("merge.editTags", "track" => track["id"], "into" => into)
  xml     = File.read(written["path"])

  expect(xml.include?("Only This Track"), "the track row lost its own tag:\n#{xml}")
  expect(!xml.include?("A Whole Episode"), "the track row showed the file's tags:\n#{xml}")

  # What mkvmerge supplies is not in the document to be edited, and does not have to
  # be: it puts both back. The TrackUID comes from the option the file is handed to
  # -- `--tags 0:` attaches it and writes the UID -- and the statistics are
  # recomputed for every output. Measured both ways; this is what holds it.
  expect(!xml.include?("TrackUID"), "the UID mkvmerge sets itself is in the document:\n#{xml}")
  expect(!xml.include?("_STATISTICS_TAGS"), "mkvmerge's statistics are in the document:\n#{xml}")
  expect(!xml.include?("NUMBER_OF_BYTES"), "a statistic named by _STATISTICS_TAGS survived:\n#{xml}")

  # Nothing at the front that earns its place. The byte order mark is invisible until
  # it is not -- it turns up in diffs and in editors that do not hide it -- and the
  # commented-out DOCTYPE is a comment pointing at a DTD nobody has. Both come off;
  # mkvmerge needs neither, which the round trip below is what proves.
  #
  # Keeping the DOCTYPE was once justified by this document being byte-identical to
  # `mkvextract tags`. That stopped being true when the statistics and the UID were
  # left out, so the argument went with it.
  raw = File.binread(written["path"])
  expect(!raw.start_with?("\xEF\xBB\xBF".b), "the document starts with a byte order mark")
  expect(!raw.include?("DOCTYPE"), "the commented-out DOCTYPE is still there:\n#{xml}")
  expect(raw.start_with?(%{<?xml version="1.0"?>}),
         "the declaration is gone too, which was not the intention: #{raw[0, 40].inspect}")

  # But the rest of <Targets> stays, because the option cannot say it. Dropping this
  # would be deciding that a file's tagging is simpler than it is.
  expect(xml.include?("<TargetTypeValue>30</TargetTypeValue>"),
         "a target type the option cannot supply was dropped:\n#{xml}")

  # And the whole thing goes back in: the edit lands, the UID is restored, the target
  # type survives and the statistics are regenerated. A document that could not go
  # back would be a screenshot.
  edited = File.join(tmp_dir, "edited-track-tags.xml")
  File.write(edited, xml.sub("Only This Track", "Edited In Place"))

  round = File.join(tmp_dir, "Round.mkv")
  expect(system(MKVMERGE, "-q", "-o", round, "--no-track-tags", "--no-global-tags",
                "--tags", "0:#{edited}", source, out: File::NULL, err: File::NULL),
         "mkvmerge would not read back the XML this wrote")

  back = `#{MKVEXTRACT} tags #{round} 2>/dev/null`
  expect(back.include?("Edited In Place"), "the edit did not survive the round trip:\n#{back}")
  expect(back.include?("TrackUID"), "mkvmerge did not put the UID back:\n#{back}")
  expect(back.include?("<TargetTypeValue>30</TargetTypeValue>"), "the target type was lost:\n#{back}")
  expect(back.include?("_STATISTICS_TAGS"), "mkvmerge did not recompute the statistics:\n#{back}")

  # Its own file, or one row would overwrite the other in the same directory.
  expect(Dir.glob(File.join(into, "*.xml")).size == 2,
         "expected one file per row, got #{Dir.glob(File.join(into, '*.xml')).inspect}")

  # Writable, because the whole point is that it is edited and handed back. It was
  # written read-only while there was a separate viewing call; that call is gone.
  expect((File.stat(written["path"]).mode & 0o200) != 0,
         "the file to edit is read-only: #{(File.stat(written['path']).mode & 0o777).to_s(8)}")

  # The row is also the complete address for writing it back. The core finds the
  # regular track it describes and stores the path there; a client does not need
  # a second tags-row-to-owner mapping.
  replaced = c.result("merge.replaceMetadata", "track" => track["id"], "path" => edited)
  reported = replaced["tracks"].find { |candidate| candidate["id"] == track["id"] }
  owner    = replaced["tracks"].find do |candidate|
    [ candidate["file"], candidate["trackId"] ] == [ track["file"], track["trackId"] ] &&
      candidate["type"] == "audio"
  end
  expect(reported["overridden"] && reported["copy"], "saving the edit deselected it")
  expect(reported["entries"] == 1, "the replacement tags were not counted")
  expect(reported["metadataValues"] == [ { "name" => "ARTIST", "value" => "Edited In Place" } ],
         "the replacement tag values are not reported: #{reported['metadataValues'].inspect}")
  expect(owner["tags"] == edited, "the path was not stored on the owning track")

  options = c.result("merge.buildOptions")["options"]
  expect(options.include?("--no-track-tags"), "the embedded track tags are still copied")
  expect(options.each_cons(2).any? { |flag, value| flag == "--tags" && value.end_with?(":#{edited}") },
         "the replacement track tags are not passed: #{options.inspect}")

  # Copy is the visible question: whether this metadata contributes. Parking an
  # edit keeps its path and values; selecting it again activates that same edit.
  # Restoring the embedded tags is a different, explicit operation below.
  c.result("merge.setCopy", "tracks" => [ track["id"] ], "copy" => false)
  parked   = c.result("merge.state")
  reported = parked["tracks"].find { |candidate| candidate["id"] == track["id"] }
  owner    = parked["tracks"].find do |candidate|
    [ candidate["file"], candidate["trackId"] ] == [ track["file"], track["trackId"] ] &&
      candidate["type"] == "audio"
  end
  expect(reported["overridden"] && !reported["copy"], "deselecting did not park the edit")
  expect(reported["metadataValues"].first["value"] == "Edited In Place", "parking lost the values")
  expect(owner["tags"].to_s.empty?, "a parked edit is still passed to mkvmerge")

  c.result("merge.setCopy", "tracks" => [ track["id"] ], "copy" => true)
  reselected = c.result("merge.state")
  reported   = reselected["tracks"].find { |candidate| candidate["id"] == track["id"] }
  owner      = reselected["tracks"].find do |candidate|
    [ candidate["file"], candidate["trackId"] ] == [ track["file"], track["trackId"] ] &&
      candidate["type"] == "audio"
  end
  expect(reported["copy"] && reported["overridden"], "reselection did not reactivate the edit")
  expect(reported["metadataValues"].first["value"] == "Edited In Place", "reselection lost the values")
  expect(owner["tags"] == edited, "reselection did not restore the replacement path")

  c.result("merge.undo")
  returned = c.result("merge.state")["tracks"].find { |candidate| candidate["id"] == track["id"] }
  expect(returned["overridden"] && !returned["copy"] && returned["metadataValues"].first["value"] == "Edited In Place",
         "undo did not return to the parked edit")

  c.result("merge.redo")
  returned = c.result("merge.state")["tracks"].find { |candidate| candidate["id"] == track["id"] }
  expect(returned["overridden"] && returned["copy"], "redo did not reactivate the edit")

  restored = c.result("merge.replaceMetadata", "track" => track["id"], "path" => "")
  reported = restored["tracks"].find { |candidate| candidate["id"] == track["id"] }
  expect(reported["copy"] && !reported.key?("overridden"), "empty path did not restore embedded tags")

  # A row that is not tags is refused by name rather than by failure.
  stream = state["tracks"].find { |t| t["type"] == "audio" }
  wrong  = c.call("merge.editTags", "track" => stream["id"], "into" => into)["error"]
  expect(wrong["message"].include?("not a tags row"), "unexpected error: #{wrong['message']}")
end

scenario "edited tags replace the file's own rather than joining them" do |c, tmp_dir|
  # The composition that has to be right, and the one chapters got wrong first: a
  # source's tags are copied while its row is ticked, and `--global-tags` adds more.
  # Setting the edited file without unticking the row puts both sets in the output.
  authored = File.join(tmp_dir, "authored.xml")
  File.write(authored, <<~XML)
    <?xml version="1.0" encoding="UTF-8"?>
    <Tags><Tag><Targets/>
      <Simple><Name>TITLE</Name><String>The Original</String></Simple>
    </Tag></Tags>
  XML

  wav = write_wav(File.join(tmp_dir, "Silence.wav"), 19_200)

  source = File.join(tmp_dir, "Tagged.mkv")
  system(MKVMERGE, "-q", "-o", source, "--global-tags", authored, wav, out: File::NULL, err: File::NULL) ||
    raise("could not build the fixture")

  state  = c.result("merge.addFiles", "paths" => [ source ])
  global = state["tracks"].find { |t| t["type"] == "global-tags" }
  expect(global, "the fixture should have a global tags row")

  # What a front-end hands to $EDITOR: writable, because it is about to change.
  into    = File.join(tmp_dir, "editing")
  writing = c.result("merge.editTags", "track" => global["id"], "into" => into)

  expect((File.stat(writing["path"]).mode & 0o200) != 0,
         "the file to edit is read-only: #{(File.stat(writing['path']).mode & 0o777).to_s(8)}")

  # Edited, as a person would.
  edited = File.read(writing["path"]).sub("The Original", "The Edited One")
  File.write(writing["path"], edited)

  # The destination first, deliberately: it is a separate undo step, and setting it
  # after the pair below would mean the single `merge.undo` at the end took *it* back
  # instead. Which is what the first version of this scenario did, and the failure
  # said so -- the options still had both tags flags after undoing.
  out = File.join(tmp_dir, "Out.mkv")
  c.result("merge.set", "key" => "destination", "value" => out)

  # And handed back as one operation: the row tells the core where its path is
  # stored, and the embedded copy bit changes in the same snapshot.
  replaced = c.result("merge.replaceMetadata", "track" => global["id"], "path" => writing["path"])
  reported = replaced["tracks"].find { |track| track["id"] == global["id"] }
  expect(reported["overridden"], "the replacement is not explicit in state")
  expect(reported["copy"], "saving the edit deselected the row")
  expect(reported["replacement"] == writing["path"], "state reports a different replacement")
  expect(reported["entries"] == 1, "state does not report the edited count")
  expect(reported["metadataValues"] == [ { "name" => "TITLE", "value" => "The Edited One" } ],
         "state does not report the edited values: #{reported['metadataValues'].inspect}")

  # The command line says both halves happened.
  options = c.result("merge.buildOptions")["options"]
  expect(options.include?("--global-tags"), "the edited file is not passed: #{options.inspect}")
  expect(options.include?("--no-global-tags"), "the source's own tags are still copied: #{options.inspect}")

  # Muxed, and read back: the edit is there **once** and the original is gone. This
  # is the assertion the whole request exists for -- the halves coming apart would
  # leave both in.
  c.result("merge.run")

  outcome = nil
  Timeout.timeout(60) { outcome = c.wait_for_notification("merge.finished")["params"] }
  expect(outcome["status"] == "ok", "the mux failed: #{outcome.inspect}")

  written = `#{MKVEXTRACT} tags #{out} 2>/dev/null`
  expect(written.include?("The Edited One"), "the edit did not reach the output:\n#{written}")
  expect(!written.include?("The Original"), "the file's own tags were copied as well:\n#{written}")
  expect(written.scan("The Edited One").size == 1, "the edit landed twice:\n#{written}")

  # And it is one thing to take back because it was one operation.
  c.result("merge.undo")
  options = c.result("merge.buildOptions")["options"]
  expect(!options.include?("--global-tags"), "one undo did not take back the pair: #{options.inspect}")
  expect(!options.include?("--no-global-tags"), "one undo left the row unticked: #{options.inspect}")

  # A shared global option still supersedes one concrete source row. Excluding
  # another file's global tags must not make that row look edited, and selecting
  # it again must not clear the first row's replacement.
  state   = c.result("merge.addFiles", "paths" => [ source ])
  globals = state["tracks"].select { |candidate| candidate["type"] == "global-tags" }
  expect(globals.size == 2, "the two files should expose two global-tags rows")

  c.result("merge.replaceMetadata", "track" => globals[0]["id"], "path" => writing["path"])
  c.result("merge.setCopy", "tracks" => [ globals[1]["id"] ], "copy" => false)
  state = c.result("merge.state")
  first, second = globals.map { |row| state["tracks"].find { |candidate| candidate["id"] == row["id"] } }
  expect(first["overridden"], "the row actually edited lost its override")
  expect(!second.key?("overridden"), "an unrelated excluded row looks edited")

  c.result("merge.setCopy", "tracks" => [ globals[1]["id"] ], "copy" => true)
  first = c.result("merge.state")["tracks"].find { |candidate| candidate["id"] == globals[0]["id"] }
  expect(first["overridden"], "reselecting another row discarded the edit")

  moved_file = globals[0]["file"]
  target = globals[1]["file"]
  moved = c.result("merge.appendFiles", "target" => target, "files" => [ moved_file ])
  expect(moved.dig("global", "globalTags") == writing["path"], "moving the owner cleared its active tag replacement")
  returned = c.result("merge.unappendFiles", "files" => [ moved_file ])
  expect(returned.dig("global", "globalTags") == writing["path"], "un-appending the owner cleared its active tag replacement")

  saved = File.join(tmp_dir, "metadata-override.mtxcfg")
  c.result("merge.save", "path" => saved)
  reopened = c.result("merge.open", "path" => saved)
  overridden = reopened["tracks"].select { |candidate| candidate["overridden"] }
  expect(overridden.size == 1 && overridden.first["replacement"] == writing["path"],
         "saving and reopening lost which row owns the override: #{overridden.inspect}")
end

scenario "saving edited metadata keeps the project usable after scratch cleanup" do |c, tmp_dir|
  scratch = File.join(tmp_dir, "scratch")
  Dir.mkdir(scratch)
  chapters = File.join(scratch, "chapters.txt")
  tags = File.join(scratch, "tags.xml")
  File.write(chapters, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Original chapter\n")
  File.write(tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Original tag</String></Simple></Tag></Tags>")
  source = File.join(tmp_dir, "source.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", source,
                "--chapters", chapters, "--global-tags", tags, "--tags", "0:#{tags}", tag_test_audio(tmp_dir)),
         "could not build the metadata fixture")

  state = c.result("merge.addFiles", "paths" => [source])
  edited = { "chapters" => chapters, "global-tags" => tags, "tags" => tags }
  File.write(chapters, File.read(chapters).sub("Original chapter", "Edited chapter"))
  File.write(tags, File.read(tags).sub("Original tag", "Edited tag"))
  rows = edited.keys.to_h do |type|
    row = state["tracks"].find { |track| track["type"] == type }
    expect(row, "missing #{type} row in fixture")
    c.result("merge.replaceMetadata", "track" => row["id"], "path" => edited.fetch(type))
    [type, row["id"]]
  end
  c.result("merge.setCopy", "tracks" => [ rows.fetch("global-tags") ], "copy" => false)
  queued_output = File.join(tmp_dir, "queued.mka")
  c.result("merge.set", "key" => "destination", "value" => queued_output)
  before = c.result("merge.state")

  saved = File.join(tmp_dir, "saved.mtxcfg")
  params = { "path" => saved, "persistMetadata" => true }
  c.result("merge.save", params)
  expect(c.result("merge.state").values_at("global", "tracks", "undo") == before.values_at("global", "tracks", "undo"),
         "saving changed the live replacements or undo")
  bytes = File.binread(saved)
  assets = Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*"))
  c.result("jobs.add", "startNow" => true)
  FileUtils.remove_entry(scratch)

  expect(c.call("merge.save", params)["error"], "missing replacement files should make a save fail")
  expect(File.binread(saved) == bytes, "a failed save replaced the project")
  expect(Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*")) == assets, "a failed save left unused metadata")
  expect(c.result("jobs.runPending")["ran"] == 1, "the saved queue did not run")
  expect(c.result("jobs.list")["jobs"].first["status"] == "ok", "the queued edits still depend on scratch")
  muxed, status = Open3.capture2(MKVEXTRACT, queued_output, "chapters")
  expect(status.success? && muxed.include?("Edited chapter"), "the queued chapter edit did not reach the output")

  reopened = c.result("merge.open", "path" => saved)
  edited.each_key do |type|
    row = reopened["tracks"].find { |track| track["type"] == type }
    expect(row["overridden"] && File.file?(row["replacement"]), "the saved #{type} edit is unavailable")
    expect(row["copy"] == (type != "global-tags"), "the saved #{type} selection changed")
    c.result("merge.setCopy", "tracks" => [ row["id"] ], "copy" => true) if type == "global-tags"
  end

  output = File.join(tmp_dir, "persisted.mka")
  xml = mux_and_extract_tags(c, output)
  expect(xml.scan("<String>Edited tag</String>").length == 2, "the global and track tag edits did not both reach the output")
  chapters_xml, status = Open3.capture2(MKVEXTRACT, output, "chapters")
  expect(status.success? && chapters_xml.include?("Edited chapter"), "the saved chapter edit did not reach the output")
end

scenario "save writes a configuration that loads back identically" do |c, tmp_dir|
  before = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  saved = File.join(tmp_dir, "saved.mtxcfg")
  c.result("merge.save", "path" => saved)
  expect(File.exist?(saved), "merge.save did not write #{saved}")

  reopened = c.result("merge.open", "path" => saved)
  expect(reopened["files"].map { |f| f["fileName"] } == before["files"].map { |f| f["fileName"] },
         "the saved configuration does not round-trip")
end

scenario "a failed save is an error and leaves the session alive" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  # A directory is an unambiguous path the writer cannot replace with a file on
  # every platform the corpus runs on. The old implementation let the exception
  # escape dispatch; the caller got no RPC error and the core could disappear.
  target = File.join(tmp_dir, "not-a-file.mtxcfg")
  Dir.mkdir(target)
  reply = c.call("merge.save", "path" => target)
  expect(reply["error"], "merge.save reported success for a directory")
  expect(File.directory?(target), "the failed save removed its target")

  state = c.result("merge.state")
  expect(!state["files"].empty?, "the session did not survive the failed save")
end

scenario "saving over a source file or its alias preserves the input" do |c, tmp_dir|
  source = File.join(tmp_dir, "Clip.srt")
  FileUtils.cp(File.join(CORPUS_DIR, "fixtures", "Some.Movie.2019.ger.srt"), source)
  aliased = File.join(tmp_dir, "alias.mtxcfg")
  File.link(source, aliased)
  bytes = File.binread(source)
  before = c.result("merge.addFiles", "paths" => [source])

  [source, aliased].each do |path|
    reply = c.call("merge.save", "path" => path)
    expect(reply.dig("error", "code") == -32602, "saving over #{path} was accepted")
    expect(File.identical?(source, aliased) && File.binread(source) == bytes, "saving changed the input or its alias")
  end
  expect(c.result("merge.state") == before, "the refused saves changed the project")
end

scenario "saving over external chapters tags or attachments is refused and preserves the files" do |c, tmp_dir|
  chapters = File.join(tmp_dir, "chapters.txt")
  File.binwrite(chapters, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Chapter 1\n")
  tags = File.join(tmp_dir, "tags.xml")
  File.binwrite(tags, "<Tags></Tags>\n")
  attachment = File.join(tmp_dir, "cover.jpg")
  File.binwrite(attachment, "fake cover image bytes")

  c.result("merge.addFiles", "paths" => [ tag_test_audio(tmp_dir) ])
  c.result("merge.set", "key" => "chapters", "value" => chapters)
  c.result("merge.set", "key" => "globalTags", "value" => tags)
  c.result("merge.addAttachments", "paths" => [ attachment ])

  [
    [chapters, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Chapter 1\n"],
    [tags, "<Tags></Tags>\n"],
    [attachment, "fake cover image bytes"]
  ].each do |path, original_bytes|
    reply = c.call("merge.save", "path" => path)
    expect(reply.dig("error", "code") == -32602, "saving over #{path} was accepted: #{reply.inspect}")
    expect(File.binread(path) == original_bytes, "saving changed #{path}")
  end
end

scenario "validate answers both questions the GUI asks before muxing" do |c, tmp_dir|
  # Nothing is open. The object graph is perfectly consistent -- an empty
  # configuration has nothing to be inconsistent about -- but it still cannot
  # be muxed, and a front-end asking only about structure would start one.
  verdict = c.result("merge.validate")
  expect(verdict.key?("ok"), "expected an ok flag")
  expect(verdict["ok"] == false, "an empty configuration should not validate")
  expect(!verdict["error"].to_s.empty?, "expected the error to be described")

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  expect(c.result("merge.validate")["ok"] == true, "a loaded configuration should validate")
end

scenario "invalid global values preserve the project and its history" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  c.result("merge.set", "key" => "title", "value" => "Keep this title")
  c.result("merge.set", "key" => "chapters", "value" => File.join(tmp_dir, "chapters.xml"))
  %w[no false true yes].zip([ false, false, true, true ]).each do |value, expected|
    reply = c.result("merge.set", "key" => "link-files", "value" => value)
    expect(reply["value"] == expected, "#{value.inspect} was not accepted as #{expected}")
  end
  [ [ 0, 0 ], [ 2_147_483_647, 2_147_483_647 ], [ "4", 4 ] ].each do |value, expected|
    reply = c.result("merge.set", "key" => "split-max-files", "value" => value)
    expect(reply["value"] == expected, "#{value.inspect} was not accepted as #{expected}")
  end

  c.result("merge.set", "key" => "title", "value" => "")
  c.result("merge.undo")
  before = c.result("merge.state")
  expect(before.dig("redo", "can"), "the setup should have a redo to preserve")

  invalid = {
    "title" => [ 17, nil ],
    "chapters" => [ false, [] ],
    "link-files" => [ "maybe", 0, nil ],
    "split-max-files" => [ "abc", "", "2147483648", 1.5, -1, 2_147_483_648, nil ],
  }
  invalid.each do |key, values|
    values.each do |value|
      reply = c.call("merge.set", "key" => key, "value" => value)
      expect(reply.dig("error", "code") == -32602, "accepted #{value.inspect} for #{key}")
      expect(c.result("merge.state") == before, "rejected #{key} changed the project or its history")
    end
  end
end

scenario "the CLI rejects malformed global numbers before writing the output" do |c, tmp_dir|
  input = fixture(tmp_dir, "input.mtxcfg")
  output = File.join(tmp_dir, "output.mtxcfg")
  env = { "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"), "MKVTOOLNIX_GUI_STATE_DIR" => tmp_dir }

  _, stderr, status = Open3.capture3(env, CORE, "set", input, output, "split-max-files", "7")
  expect(status.success?, "valid CLI number was refused: #{stderr}")
  expect(c.result("merge.open", "path" => output).dig("global", "split-max-files") == 7, "CLI number was not saved")
  before = File.binread(output)

  _, _, status = Open3.capture3(env, CORE, "set", input, output, "split-max-files", "unlimited")
  expect(status.exitstatus == 2, "invalid CLI number returned #{status.exitstatus.inspect}")
  expect(File.binread(output) == before, "invalid CLI number changed the output file")
end

scenario "the global schema covers the output tab, not five hand-picked keys" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))

  props  = c.result("merge.globalSchema")["properties"]
  by_key = props.to_h { |p| [ p["key"], p ] }

  expect(props.size >= 20, "expected the output tab's fields, got #{props.size}")
  expect(by_key.keys.to_set.superset?(%w{chapters chapter-language segment-uids split-max-files link-files}.to_set),
         "expected the fields merge.set could not reach before")

  # Grouped the way the GUI groups them, so a front-end can lay out sections
  # without inventing its own taxonomy.
  expect(by_key["chapters"]["group"] == "chapters", "chapters belong to the chapters group")
  expect(by_key["split-max-files"]["kind"] == "unsigned", "a count should declare itself a number")

  # The schema carries current values, so one call renders the pane.
  expect(by_key["title"].key?("value"), "the schema should include current values")

  # And every one of them is settable, which is the point.
  c.result("merge.set", "key" => "title",            "value" => "A Title")
  c.result("merge.set", "key" => "webm",             "value" => "yes")
  c.result("merge.set", "key" => "chapters",         "value" => "/tmp/chapters.xml")

  # The reply reports the stored value, not the one sent -- asserting only on a
  # later read would miss a setter that echoed its argument.
  echoed = c.result("merge.set", "key" => "chapter-language", "value" => "ger")
  expect(echoed["value"] == "de",
         "merge.set should report the normalised value, got #{echoed['value'].inspect}")

  c.result("merge.set", "key" => "split-mode",       "value" => "size")
  c.result("merge.set", "key" => "split-options",    "value" => "500M")
  c.result("merge.set", "key" => "split-max-files",  "value" => 3)
  c.result("merge.set", "key" => "link-files",       "value" => true)

  state = c.result("merge.state")
  expect(state["global"]["title"] == "A Title" && state["global"]["webm"] == true && state["global"]["splitting"] == true,
         "global flags not stored in state: #{state['global'].inspect}")
  options = c.result("merge.buildOptions")["options"]
  expect(options.include?("--webm") && options.include?("size:500M"),
         "global flags missing from buildOptions: #{options.inspect}")

  after = c.result("merge.globalSchema")["properties"].to_h { |p| [ p["key"], p["value"] ] }
  expect(after["chapters"] == "/tmp/chapters.xml", "chapter file not stored")
  expect(after["chapter-language"] == "de", "ger should normalise to de, got #{after['chapter-language'].inspect}")
  expect(after["split-max-files"] == 3, "split-max-files not stored")
  expect(after["link-files"] == true, "link-files not stored")

  # An unknown key or a raw enum index must be refused cleanly.
  expect(c.call("merge.set", "key" => "no-such-key", "value" => "x").dig("error", "code") == -32602,
         "expected InvalidParams for unknown global key")
  reply = c.call("merge.set", "key" => "split-mode", "value" => "1")
  expect(reply["error"], "a raw enum index must be refused")
end

scenario "runPending runs a queued job and streams its output" do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 1
    #GUI#progress 0%
    #GUI#warning A deliberate queue warning
    The file 'out.mka' has been opened for writing.
    #GUI#progress 100%
    Multiplexing took 0 seconds.
  SCRIPT

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  c.result("jobs.add", "description" => "queued", "startNow" => true)

  ran = c.result("jobs.runPending")
  expect(ran["ran"] == 1, "expected one job to run, got #{ran['ran'].inspect}")

  progress = c.notifications.select { |n| n["method"] == "jobs.progress" }
  expect(!progress.empty?, "expected jobs.progress notifications")

  listed = c.result("jobs.list")["jobs"].first
  expect(listed["status"] == "warnings", "expected a warning job, got #{listed['status'].inspect}")
  expect(listed["warnings"] == 1, "the warning was not retained: #{listed.inspect}")
end

scenario "a damaged canonical job and its stale alias stay off the automatic queue" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "startNow" => true)
  path = File.join(tmp_dir, "jobQueue", "{#{job['uuid']}}.mtxcfg")
  aliased = File.join(tmp_dir, "jobQueue", "stale.mtxcfg")
  FileUtils.cp(path, aliased)
  pending = File.binread(aliased)
  broken = JSON.parse(File.read(path))
  broken.dig("muxConfig", "input", "trackOrder").pop

  [JSON.generate(broken), "invalid JSON"].each do |bytes|
    File.write(path, bytes)
    expect(c.result("jobs.list")["jobs"].empty?, "the invalid job or stale alias was listed")
    expect(c.result("jobs.runPending")["ran"] == 0, "the invalid job or stale alias ran")
    expect(File.binread(path) == bytes && File.binread(aliased) == pending, "the invalid job or stale alias was changed")
  end
end

scenario "queued option file failures are recorded and leave the rest of the queue runnable" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  2.times { c.result("jobs.add", "startNow" => true) }

  missing = File.join(tmp_dir, "missing-temp-directory")
  worker = start_client(tmp_dir, "TMPDIR" => missing, "TEMP" => missing, "TMP" => missing)
  begin
    expect(worker.result("jobs.runPending")["ran"] == 2, "the first failure stopped the queue")
    errors = worker.notifications.select { |n| n["method"] == "jobs.line" && n.dig("params", "kind") == "error" }
    expect(errors.size == 2 && errors.all? { |n| n.dig("params", "text").include?(missing) },
           "the option file errors did not reach the client: #{errors.inspect}")
  ensure
    worker.close
  end

  jobs = c.result("jobs.list")["jobs"]
  expect(jobs.size == 2 && jobs.all? { |job| job["status"] == "failed" && job["errors"] == 1 },
         "the queue did not retain the failures: #{jobs.inspect}")
end

scenario "a renamed queue file is updated in place and stale copies cannot rerun" do |c, tmp_dir|
  with_fake_mux(tmp_dir, "#exit 0\n#GUI#progress 100%\n")
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "description" => "renamed", "startNow" => true)
  original = File.join(tmp_dir, "jobQueue", "{#{job['uuid']}}.mtxcfg")
  renamed = File.join(tmp_dir, "jobQueue", "renamed.mtxcfg")
  pending = File.binread(original)
  File.rename(original, renamed)

  expect(c.result("jobs.runPending")["ran"] == 1, "the renamed job did not run")
  expect(!File.exist?(original), "running created a second queue file")
  expect(c.result("jobs.list")["jobs"].map { |entry| entry["status"] } == ["ok"], "the renamed file was not updated")

  FileUtils.cp(renamed, original)
  File.binwrite(renamed, pending)
  expect(c.result("jobs.runPending")["ran"] == 0, "a stale pending copy ran again")
  expect(c.result("jobs.list")["jobs"].length == 1, "the queue reported the same UUID twice")

  completed = File.join(tmp_dir, "jobQueue", "zz-completed.mtxcfg")
  File.rename(original, completed)
  expect(c.result("jobs.list")["jobs"].map { |entry| entry["status"] } == ["ok"],
         "renaming the canonical file exposed the stale pending copy")
  expect(c.result("jobs.runPending")["ran"] == 0, "a pending alias ran without a canonical file")
  c.result("jobs.remove", "uuid" => job["uuid"])
  expect(!File.exist?(completed) && !File.exist?(renamed), "removing the job left a copy behind")
end

scenario "a failed queue checkpoint leaves the previous job and the session intact" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "description" => "read-only", "startNow" => true)
  path = File.join(tmp_dir, "jobQueue", "{#{job['uuid']}}.mtxcfg")
  before = File.binread(path)
  File.chmod(0o444, path)
  unless File.writable?(path)
    reply = c.call("jobs.runPending")
    expect(reply.dig("error", "code") == -32603, "the queue checkpoint did not return an RPC error")
    expect(File.binread(path) == before, "a failed checkpoint changed the job on disk")
    expect(c.result("jobs.list")["jobs"].first["status"] == "pending-auto", "the failed job was no longer pending")
  end
ensure
  File.chmod(0o644, path) if path && File.exist?(path)
end

scenario "a running queued job is persisted before it finishes" do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 1%
    #sleep 2
    Multiplexing took 2 seconds.
  SCRIPT

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "description" => "crash-safe", "startNow" => true)

  # A notification keeps the dispatch occupied without waiting for a reply.
  # Seeing progress means runMux has begun, so the job must already say Running
  # on disk at this point.
  c.notify("jobs.runPending")
  c.wait_for_notification("jobs.progress")

  queue_files = Dir.glob(File.join(tmp_dir, "jobQueue", "*.mtxcfg"))
  expect(queue_files.size == 1, "expected one persisted job, found #{queue_files.inspect}")
  persisted = JSON.parse(File.read(queue_files.first))
  expect(persisted["status"] == 2, "the in-flight job was not persisted as Running: #{persisted['status'].inspect}")

  other = start_client(tmp_dir)
  begin
    expect(other.result("jobs.list")["jobs"].first["status"] == "running", "the second session cannot read the running queue")
    refused = other.call("jobs.remove", "uuid" => job["uuid"])
    expect(refused.dig("error", "code") == -32004, "the second session could write the running queue: #{refused.inspect}")
  ensure
    other.close
  end

  # Wait for the synchronous dispatch to leave runMux before asking again.
  c.wait_for_notification("jobs.line")
  listed = c.result("jobs.list")["jobs"].first
  expect(listed["status"] == "ok", "the queued job did not finish: #{listed.inspect}")
  expect(c.result("jobs.remove", "uuid" => job["uuid"])["removed"] == job["uuid"], "the finished run left the queue locked")
end

scenario "a running checkpoint without a queue writer is recovered as aborted" do |c, tmp_dir|
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  job = c.result("jobs.add", "startNow" => true)
  path = File.join(tmp_dir, "jobQueue", "{#{job['uuid']}}.mtxcfg")
  persisted = JSON.parse(File.read(path))
  persisted["status"] = 2
  File.write(path, JSON.generate(persisted))

  expect(c.result("jobs.list")["jobs"].first["status"] == "aborted", "the inactive job still appears to be running")
  File.chmod(0o444, path)
  unless File.writable?(path)
    c.result("jobs.add", "description" => "unrelated job")
    expect(c.result("jobs.list")["jobs"].map { |entry| entry["status"] }.sort == ["aborted", "pending-manual"],
           "an unwritable recovery blocked an unrelated queue mutation")
    expect(JSON.parse(File.read(path))["status"] == 2, "recovery rewrote the read-only job")
  end
  File.chmod(0o644, path)
  expect(c.result("jobs.runPending")["ran"] == 0, "recovery started the interrupted job again")
  expect(JSON.parse(File.read(path))["status"] == 6, "the writer did not persist the recovered status")
ensure
  File.chmod(0o644, path) if path && File.exist?(path)
end

scenario "malformed parameters and empty paths reach neither the session nor the queue" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  file = state["files"].first["id"]
  track = state["tracks"].first["id"]
  saved = File.join(tmp_dir, "saved.mtxcfg")
  File.binwrite(saved, "previous project")

  [
    [ "merge.open",        { "path" => "" },                                              nil ],
    [ "merge.save",        { "path" => "" },                                              nil ],
    [ "identify.file",     { "path" => "" },                                              nil ],
    [ "merge.addFiles",    { "paths" => [] },                                             nil ],
    [ "merge.save",        { "path" => saved, "persistMetadata" => "true" },              "persistMetadata" ],
    [ "merge.setTrack",    { "tracks" => [ track ], "props" => [ "name", "new" ] },       "props" ],
    [ "merge.setCopy",     { "track" => track, "copy" => false },                          nil ],
    [ "merge.setCopy",     { "tracks" => [], "copy" => false },                            "tracks" ],
    [ "merge.setCopy",     { "tracks" => [ track ] },                                      nil ],
    [ "merge.setCopy",     { "tracks" => [ track ], "copy" => "true" },                    nil ],
    [ "merge.setCopy",     { "copy" => false },                                            nil ],
    [ "merge.moveTracks",  { "tracks" => [ track ] },                                     nil ],
    [ "merge.moveTracks",  { "tracks" => [ track ], "direction" => "Up" },                nil ],
    [ "merge.moveFiles",   { "files" => [ file ] },                                       nil ],
    [ "merge.appendFiles", { "target" => file, "paths" => [ saved ], "files" => [ file ] }, "paths" ],
    [ "merge.removeFiles", { "files" => [ file, 1 ] },                                    "files" ],
    [ "merge.set",         { "key" => "title" },                                          "value" ],
    [ "merge.canDrop",     { "tracks" => [ track ], "target" => false },                  "target" ],
    [ "prefs.languages",   { "query" => "en", "limit" => 1.5 },                           "limit" ],
    [ "merge.run",         { "overwrite" => "true" },                                     "overwrite" ],
    [ "jobs.add",          { "description" => "unwanted", "startNow" => "true" },         "startNow" ],
    [ "jobs.remove",       { "uuid" => "invalid" },                                       "uuid" ],
  ].each do |method, params, field|
    error = c.call(method, params).fetch("error")
    expect(error["code"] == -32602, "#{method} (#{params.inspect}): expected InvalidParams, got #{error.inspect}")
    expect(field.nil? || error["message"].include?(field),
           "#{method} returned wrong message for #{field}: #{error.inspect}")
  end
  expect(c.result("merge.state") == state, "an invalid request changed the session")
  expect(c.result("jobs.list")["jobs"].empty?, "an invalid request wrote a queue entry")
  expect(!File.exist?(File.join(tmp_dir, "jobQueue")), "an invalid request touched the queue directory")
  expect(File.binread(saved) == "previous project", "an invalid save replaced an existing project")

  job = c.result("jobs.add")
  expect(c.call("jobs.remove", "uuid" => job["uuid"] + "suffix").dig("error", "code") == -32602,
         "a UUID with trailing characters was accepted")
  expect(c.result("jobs.list")["jobs"].first["uuid"] == job["uuid"], "a malformed UUID removed a job")
  braced = "{#{job['uuid'].upcase}}"
  expect(c.result("jobs.remove", "uuid" => braced)["removed"] == braced, "a valid braced UUID was refused")
end

scenario "identification failure is reported, not swallowed" do |c, tmp_dir|
  # No fake mkvmerge and no such file: identification cannot succeed.
  missing = File.join(tmp_dir, "not-here.mkv")

  [ [ "identify.file", { "path" => missing } ],
    [ "merge.addFiles", { "paths" => [ missing ] } ] ].each do |method, params|
    reply = c.call(method, params)
    expect(reply["error"], "#{method} should have failed")
    expect(reply["error"]["code"] == -32002, "#{method}: expected IdentifyFailed, got #{reply['error']['code']}")
    expect(reply["error"]["message"].include?("not-here.mkv"),
           "#{method}: the message should name the file, got #{reply['error']['message'].inspect}")
  end
end

scenario "operations naming an unknown object are refused" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  known = state["tracks"].first["id"]

  [ [ "merge.removeFiles", { "files" => [ "f999" ] } ],
    [ "merge.setCopy",     { "tracks" => [ "t999" ], "copy" => true } ],
    [ "merge.moveFiles",   { "files" => [ "f999" ], "direction" => "up" } ],
    [ "merge.canDrop",     { "tracks" => [ known ], "target" => "t999" } ],
    [ "merge.canDrop",     { "tracks" => [ "t999" ], "target" => "root" } ] ].each do |method, params|
    reply = c.call(method, params)
    expect(reply["error"], "#{method} (#{params.inspect}) accepted an unknown id")
    expect(reply["error"]["code"] == -32001, "#{method}: expected UnknownObject, got #{reply['error']['code']}")
  end
end

scenario "a batch reports its committed state and rejects partial edits" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  track = state["tracks"].find { |row| %w[audio video subtitles].include?(row["type"]) }
  expect(track, "fixture needs a track with editable properties")
  edit = { "kind" => "property", "track" => track["id"], "key" => "name", "value" => "New name" }
  copy = { "kind" => "copy", "track" => track["id"], "copy" => false }

  rejected = c.call("merge.editTracks", "edits" => [ edit, copy.merge("copy" => "false") ])
  expect(rejected.dig("error", "code") == -32602, "expected invalid parameters: #{rejected.inspect}")
  expect(c.result("merge.state") == state, "a rejected batch changed the project or history")

  applied = c.result("merge.editTracks", "edits" => [ edit, copy ])
  expect(applied.fetch("state") == c.result("merge.state"), "the batch reply omitted the committed state")
  expect(applied.fetch("applied").map { |row| row.reject { |key, _| key == "id" } } == [ { "name" => "New name" }, { "copy" => false } ],
         "unexpected batch outcome: #{applied['applied'].inspect}")
  undone = c.result("merge.undo")
  expect(undone.values_at("files", "tracks", "global") == state.values_at("files", "tracks", "global"),
         "one undo did not restore the project")
end

scenario "a move checkpoint cannot join a later edit" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  track = state["tracks"].first.fetch("id")
  blocked = c.result("merge.moveTracks", "tracks" => [ track ], "direction" => "up")
  expect(blocked["moved"] == false && !blocked.key?("moveCheckpoint"), "a blocked move issued a checkpoint")

  moved = c.result("merge.moveTracks", "tracks" => [ track ], "direction" => "down")
  token = moved["moveCheckpoint"]
  expect(moved["moved"] && token.is_a?(String) && !token.empty?, "a successful move did not issue a checkpoint")

  titled = c.result("merge.set", "key" => "title", "value" => "Keep this title").fetch("state")
  continued = c.result("merge.moveTracks", "tracks" => [ track ], "direction" => "up", "afterMove" => token)
  expect(continued["moved"], "the move with a stale checkpoint was not performed")
  undone = c.result("merge.undo")
  expect(undone.values_at("tracks", "global") == titled.values_at("tracks", "global"),
         "undo with a stale checkpoint changed the title or undid the earlier move")
end

scenario "invalid values on skipped tracks still reject the entire batch" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  child = state.fetch("tracks").find { |row| row["appended"] }
  parent = state.fetch("tracks").find { |row| row["id"] == child.fetch("appendedTo") }
  valid = { "kind" => "property", "track" => parent.fetch("id"), "key" => "name", "value" => "Commentary" }
  language = { "kind" => "property", "track" => child.fetch("id"), "key" => "language", "value" => "%%%" }

  reply = c.call("merge.editTracks", "edits" => [ valid, language ])
  expect(reply.dig("error", "code") == -32602, "an invalid language on an appended track did not reject the batch")
  expect(c.result("merge.state") == state, "a rejected batch changed the state or history")

  valid_reply = c.result("merge.editTracks", "edits" => [ valid, language.merge("value" => "de") ])
  expect(valid_reply.fetch("skipped") == [ { "id" => child.fetch("id"), "reason" => "appended" } ],
         "a valid inherited property should be reported as skipped")
  expect(valid_reply.fetch("applied").first.fetch("name") == "Commentary", "the valid edit was not applied")
end

scenario "an encoded replacement must be a file that is not already open" do |c, tmp_dir|
  source = tag_test_audio(tmp_dir)
  state = c.result("merge.new", "paths" => [ source ])
  track = state.fetch("tracks").first.fetch("id")
  same_file = File.join(tmp_dir, ".", File.basename(source))
  refusal = c.call("merge.installEncodedTrack", "track" => track, "path" => same_file)
  expect(refusal.dig("error", "code") == -32602, "an alias of the original was accepted as its replacement")
  expect(c.result("merge.state") == state, "the rejected alias changed the project or history")

  srt = File.join(tmp_dir, "Sub.srt")
  File.write(srt, "1\n00:00:00,100 --> 00:00:00,500\nLine\n\n")
  non_audio = c.call("merge.installEncodedTrack", "track" => track, "path" => srt)
  expect(non_audio["error"], "a non-audio file was accepted as an encoded replacement")
  expect(c.result("merge.state") == state, "the rejected non-audio replacement changed the project or history")

  encoded = File.join(tmp_dir, "Encoded.wav")
  FileUtils.cp(source, encoded)
  installed = c.result("merge.installEncodedTrack", "track" => track, "path" => encoded).fetch("state")
  retry_reply = c.call("merge.installEncodedTrack", "track" => track, "path" => encoded)
  expect(retry_reply.dig("error", "code") == -32602, "a repeated install duplicated an open file")
  expect(c.result("merge.state") == installed, "the repeated install changed the project or history")
end

scenario "a Matroska file with EBML Void before Segment is recognized with complete extent" do |c, tmp_dir|
  whole = bare_mkv(tmp_dir, "Whole.mkv", 2, ["--cluster-length", "1000ms"])
  bytes = File.binread(whole)
  segment_offset = bytes.index("\x18\x53\x80\x67".b)
  expect(segment_offset && segment_offset > 0, "could not locate Segment ID in bare Matroska fixture")

  void_element = "\xec\x84\x00\x00\x00\x00".b
  padded = File.join(tmp_dir, "VoidBeforeSegment.mkv")
  File.binwrite(padded, bytes.byteslice(0, segment_offset) + void_element + bytes.byteslice(segment_offset..-1))

  state = c.result("merge.addFiles", "paths" => [ padded ])
  file = state["files"].first
  expect(file["completeness"] == "complete", "expected complete, got #{file['completeness'].inspect}")
  expect(file["declaredSize"] == file["size"],
         "expected declaredSize (#{file['declaredSize']}) == size (#{file['size']})")
end

scenario "persistMetadata saves retain published directories while jobs.remove cleans queue directories" do |c, tmp_dir|
  scratch = File.join(tmp_dir, "scratch")
  FileUtils.mkdir_p(scratch)
  chapters = write_chapters_xml(File.join(scratch, "chapters.xml"))
  source = bare_mkv(tmp_dir, "Source.mka", 4, [ "--chapters", chapters ])

  state = c.result("merge.addFiles", "paths" => [ source ])
  chap_row = state["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_row, "expected chapters row")
  c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => chapters)

  saved = File.join(tmp_dir, "project.mtxcfg")
  c.result("merge.save", "path" => saved, "persistMetadata" => true)
  first_dirs = Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*")).sort
  expect(first_dirs.size == 1, "expected 1 metadata dir after first save, got #{first_dirs.inspect}")

  c.result("merge.save", "path" => saved, "persistMetadata" => true)
  second_dirs = Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*")).sort
  expect(second_dirs == first_dirs, "expected unchanged resave to reuse metadata dir, got #{second_dirs.inspect} vs #{first_dirs.inspect}")

  write_chapters_xml(chapters, "Chapter 2")
  c.result("merge.save", "path" => saved, "persistMetadata" => true)
  edited_dirs = Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*")).sort
  expect(edited_dirs.size == 2, "expected prior metadata dir to be retained on ordinary save when content changes, got #{edited_dirs.inspect}")
  expect(first_dirs.all? { |d| edited_dirs.include?(d) }, "expected first metadata dir to remain on disk")

  # Reopening and resaving the same project must reuse the existing readable metadata dir without cloning another.
  c.result("merge.open", "path" => saved)
  c.result("merge.save", "path" => saved, "persistMetadata" => true)
  resaved_dirs = Dir.glob(File.join(tmp_dir, "mkvtoolnix-metadata-*")).sort
  expect(resaved_dirs == edited_dirs,
         "reopen+resave created unexpected metadata dir: #{resaved_dirs.inspect} vs #{edited_dirs.inspect}")

  job1 = c.result("jobs.add")
  job2 = c.result("jobs.add")
  queue_dir = File.join(tmp_dir, "jobQueue")
  queue_dirs = Dir.glob(File.join(queue_dir, "mkvtoolnix-metadata-*"))
  expect(queue_dirs.size == 2, "expected 2 metadata dirs in jobQueue, got #{queue_dirs.inspect}")

  c.result("jobs.remove", "uuid" => job1["uuid"])
  remaining_queue_dirs = Dir.glob(File.join(queue_dir, "mkvtoolnix-metadata-*"))
  expect(remaining_queue_dirs.size == 1, "expected 1 metadata dir after removing job1, got #{remaining_queue_dirs.inspect}")

  job2_cfg = File.read(File.join(queue_dir, "{#{job2['uuid']}}.mtxcfg"))
  expect(job2_cfg.include?(File.basename(remaining_queue_dirs.first)),
         "remaining job's metadata dir was not preserved")
end

scenario "missing source file on reloaded mtxcfg surfaces metadataUnread on track tags rows" do |c, tmp_dir|
  require_ffmpeg_flac(c)

  wav = tag_test_audio(tmp_dir)
  source = File.join(tmp_dir, "tagged.flac")
  expect(system("ffmpeg", "-v", "error", "-i", wav, "-c:a", "flac", "-metadata", "artist=Test Artist", source),
         "could not generate flac fixture")

  c.result("merge.new", "paths" => [ source ])
  config = File.join(tmp_dir, "flac.mtxcfg")
  c.result("merge.save", "path" => config)

  old_config = strip_simple_tags(JSON.parse(File.read(config)))
  File.write(config, JSON.generate(old_config))
  File.delete(source)

  reloaded = c.result("merge.open", "path" => config)
  row = reloaded["tracks"].find { |track| track["type"] == "tags" }
  expect(row && row["metadataUnread"] && !row["metadataUnread"].empty?,
         "expected metadataUnread on track tags row when source is missing, got #{row.inspect}")
end

scenario "titles and attachments starting with @, -o, or -r mux cleanly while additional-options inputs stay protected" do |c, tmp_dir|
  source = bare_mkv(tmp_dir, "Source.mka", 1)
  att = File.join(tmp_dir, "@2x.png")
  File.binwrite(att, "\x89PNG\r\n\x1a\n" + ("\0" * 16))
  extra_tags = File.join(tmp_dir, "extra-tags.xml")
  File.write(extra_tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Extra</String></Simple></Tag></Tags>")

  c.result("merge.addFiles", "paths" => [ source ])
  c.result("merge.set", "key" => "title", "value" => "@Home -red -original")
  c.result("merge.addAttachments", "paths" => [ att ])
  out = File.join(tmp_dir, "out.mka")
  c.result("merge.set", "key" => "destination", "value" => out)
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok", "expected mux with @Home title and @2x.png attachment to succeed: #{outcome.inspect}")

  # merge.save must still protect files referenced via additional-options
  c.result("merge.set", "key" => "additional-options", "value" => "--global-tags #{extra_tags}")
  refused = c.call("merge.save", "path" => extra_tags)
  expect(refused["error"], "merge.save should refuse overwriting an additional-options input")
end

scenario "removing a file whose track holds a surviving redistributed appended track keeps a valid configuration" do |c, tmp_dir|
  f0 = bare_mkv(tmp_dir, "Alpha.mka", 1)
  f1 = bare_mkv(tmp_dir, "Beta.mka", 1)
  f2 = bare_mkv(tmp_dir, "Gamma.mka", 1)

  state = c.result("merge.addFiles", "paths" => [ f0, f1 ])
  f0_id, f1_id = state["files"].map { |f| f["id"] }
  state = c.result("merge.appendFiles", "target" => f1_id, "paths" => [ f2 ])
  appended = state["tracks"].find { |t| t["appended"] }
  expect(appended, "expected appended track from f2")

  # Move f2's appended track up onto f0's track, then remove f0.
  c.result("merge.moveTracks", "tracks" => [ appended["id"] ], "direction" => "up")
  after = c.result("merge.removeFiles", "files" => [ f0_id ])
  surviving_appended = after["tracks"].find { |t| t["appended"] }
  expect(surviving_appended, "redistributed appended track disappeared after removing f0: #{after['tracks'].inspect}")

  saved = File.join(tmp_dir, "redistributed.mtxcfg")
  c.result("merge.save", "path" => saved)
  reloaded = c.result("merge.open", "path" => saved)
  expect(reloaded["tracks"].any? { |t| t["appended"] }, "saved mtxcfg lost redistributed appended track")
end

scenario "appending onto a chapters-only file is refused cleanly" do |c, tmp_dir|
  chapters = File.join(tmp_dir, "only-chapters.xml")
  File.write(chapters, <<~XML)
    <?xml version="1.0" encoding="UTF-8"?>
    <Chapters>
      <EditionEntry>
        <ChapterAtom>
          <ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>
          <ChapterDisplay><ChapterString>Chapter 1</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
        </ChapterAtom>
      </EditionEntry>
    </Chapters>
  XML
  media = bare_mkv(tmp_dir, "Media.mka", 1)
  chap_only = File.join(tmp_dir, "chapters-only.mks")
  expect(system(MKVMERGE, "-q", "-o", chap_only, "--no-audio", "--chapters", chapters, media),
         "could not create chapters-only Matroska file")

  state = c.result("merge.addFiles", "paths" => [ chap_only ])
  chap_file_id = state["files"].first["id"]

  refused = c.call("merge.appendFiles", "target" => chap_file_id, "paths" => [ media ])
  expect(refused["error"], "appending onto chapters-only configuration should be refused")
end

scenario "replacing tags on an appended file's track-tags row preserves the edited tags when muxing" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  orig_tags = File.join(tmp_dir, "orig.xml")
  File.write(orig_tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Original</String></Simple></Tag></Tags>")
  part1 = File.join(tmp_dir, "part1.mka")
  part2 = File.join(tmp_dir, "part2.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", part1, wav), "could not create part1")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", part2, "--tags", "0:#{orig_tags}", wav), "could not create part2")

  state = c.result("merge.addFiles", "paths" => [ part1 ])
  p1_id = state["files"].first["id"]
  state = c.result("merge.appendFiles", "target" => p1_id, "paths" => [ part2 ])
  tags_row = state["tracks"].find { |t| t["type"] == "tags" }
  expect(tags_row, "expected track tags row for appended part2")

  edited = File.join(tmp_dir, "edited.xml")
  File.write(edited, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>EditedAppended</String></Simple></Tag></Tags>")
  c.result("merge.replaceMetadata", "track" => tags_row["id"], "path" => edited)

  xml = mux_and_extract_tags(c, File.join(tmp_dir, "merged.mka"))
  expect(xml.include?("EditedAppended"), "edited tags on appended file were dropped:\n#{xml}")
end

scenario "empty ToPreviousDirectory falls back to input directory rather than core working directory" do |_c, tmp_dir|
  input_dir = File.join(tmp_dir, "media")
  scratch_dir = File.join(tmp_dir, "scratch")
  FileUtils.mkdir_p([ input_dir, scratch_dir ])
  source = bare_mkv(input_dir, "Movie.mka", 1)

  prefs = File.join(scratch_dir, "prefs.ini")
  File.write(prefs, <<~INI)
    [settings]
    outputFileNamePolicy=1
    lastOutputDir=
  INI

  client = Client.new(
    [ CORE, "serve" ],
    scratch_dir,
    {
      "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs,
      "MKVTOOLNIX_GUI_STATE_DIR"   => scratch_dir,
      "MTXCORE_TEST_MODE"          => "1",
      "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
    }
  )
  begin
    state = client.result("merge.addFiles", "paths" => [ source ])
    dest = state["global"]["destination"]
    expect(File.dirname(dest) == input_dir,
           "expected destination in input dir #{input_dir}, got #{dest.inspect}")
  ensure
    client.close
  end
end

scenario "renaming a cover-art attachment clears its generated small cover" do |c, tmp_dir|
  poster = write_png(File.join(tmp_dir, "poster.png"), 120, 160, [ 25, 160, 110 ])

  source = bare_mkv(tmp_dir, "Film.mka", 1)
  c.result("merge.new", "paths" => [ source ])
  choices = [ { "path" => poster }, { "generate" => true }, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)

  state = c.result("merge.state")
  atts = state["tracks"].select { |t| t["type"] == "attachment" }
  cover = atts.find { |a| a["name"] == "cover.png" }
  expect(cover, "expected cover.png attachment in #{atts.inspect}")
  expect(atts.any? { |a| a["name"] == "small_cover.png" }, "expected generated small_cover.png")

  c.result("merge.setTrack", "tracks" => [ cover["id"] ], "props" => { "name" => "renamed.png" })
  after = c.result("merge.state")
  names = after["tracks"].select { |t| t["type"] == "attachment" }.map { |a| a["name"] }
  expect(names == [ "renamed.png" ], "renaming cover.png left orphaned small cover: #{names.inspect}")

  opts = c.result("merge.buildOptions")["options"]
  expect(!opts.include?("--attach-file-base64") && !opts.include?("--attach-file-base64-once"),
         "orphaned small cover still present in mkvmerge options: #{opts.inspect}")
end

scenario "moving appended tracks preserves boundary order, syncs copy on migration, and deduplicates ids" do |c, tmp_dir|
  alpha = bare_mkv(tmp_dir, "Alpha.mka", 1)
  beta  = bare_mkv(tmp_dir, "Beta.mka", 1)
  gamma = bare_mkv(tmp_dir, "Gamma.mka", 1)
  delta = bare_mkv(tmp_dir, "Delta.mka", 1)

  state = c.result("merge.addFiles", "paths" => [ alpha, beta ])
  alpha_f = state["files"][0]["id"]
  beta_t  = state["tracks"].find { |t| t["file"] == state["files"][1]["id"] && t["type"] == "audio" }["id"]
  c.result("merge.setCopy", "tracks" => [ beta_t ], "copy" => false)

  state = c.result("merge.appendFiles", "target" => alpha_f, "paths" => [ gamma, delta ])
  appended = state["tracks"].select { |t| t["appended"] && t["type"] == "audio" }.map { |t| t["id"] }
  expect(appended.length == 2, "expected 2 appended audio tracks, got #{appended.inspect}")

  # Moving both appended tracks up against the top boundary must not invert them.
  state = c.result("merge.moveTracks", "tracks" => appended, "direction" => "up")
  after_up = state["tracks"].select { |t| t["appended"] && t["type"] == "audio" }.map { |t| t["id"] }
  expect(after_up == appended, "multi-selected appended tracks inverted at top boundary: #{after_up.inspect}")

  # Moving with duplicate IDs moves only once, and migrating onto disabled Beta syncs copy=false.
  state = c.result("merge.moveTracks", "tracks" => [ appended[1], appended[1] ], "direction" => "down")
  migrated = state["tracks"].find { |t| t["id"] == appended[1] }
  expect(migrated["copy"] == false, "migrated appended track did not inherit new parent copy=false: #{migrated.inspect}")
end

scenario "moving cross-parent appended tracks preserves deterministic order regardless of selection order" do |c, tmp_dir|
  wav_a = write_wav(File.join(tmp_dir, "A.wav"), 4_800)
  wav_b = write_wav(File.join(tmp_dir, "B.wav"), 4_800)
  srt_x = write_timed_srt(File.join(tmp_dir, "X.srt"), "X")
  srt_y = write_timed_srt(File.join(tmp_dir, "Y.srt"), "Y")
  srt_z = write_timed_srt(File.join(tmp_dir, "Z.srt"), "Z")

  s = c.result("merge.addFiles", "paths" => [ wav_a ])
  f_a = s["files"].last.fetch("id")
  s = c.result("merge.appendFiles", "target" => f_a, "paths" => [ srt_x ])
  s = c.result("merge.addFiles", "paths" => [ wav_b ])
  f_b = s["files"].last.fetch("id")
  s = c.result("merge.appendFiles", "target" => f_b, "paths" => [ srt_y ])
  s = c.result("merge.addFiles", "paths" => [ srt_z ])

  file_id_for = ->(st, suffix) { st["files"].find { |f| f["fileName"].end_with?(suffix) }.fetch("id") }
  track_for   = ->(st, fid)    { st["tracks"].find { |t| t["file"] == fid && %w[audio subtitles].include?(t["type"]) } }

  f_x = file_id_for.call(s, "X.srt")
  f_y = file_id_for.call(s, "Y.srt")
  f_z = file_id_for.call(s, "Z.srt")
  t_x = track_for.call(s, f_x)
  t_y = track_for.call(s, f_y)
  t_z = track_for.call(s, f_z)
  expect(!t_x["copy"] && !t_y["copy"] && t_x["appendedTo"] != t_y["appendedTo"],
         "expected unchecked cross-parent X/Y precondition: X=#{t_x.inspect} Y=#{t_y.inspect}")

  [ [ t_x["id"], t_y["id"] ], [ t_y["id"], t_x["id"] ] ].each_with_index do |pair, pass|
    moved = c.result("merge.moveTracks", "tracks" => pair, "direction" => "down")
    mx = moved["tracks"].find { |t| t["id"] == t_x["id"] }
    my = moved["tracks"].find { |t| t["id"] == t_y["id"] }
    children_under_z = moved["tracks"].select { |t| t["appendedTo"] == t_z["id"] }.map { |t| t["id"] }
    expect(mx["copy"] && my["copy"] && mx["appendedTo"] == t_z["id"] && my["appendedTo"] == t_z["id"] &&
           children_under_z == [ t_x["id"], t_y["id"] ],
           "pass #{pass} (#{pair.inspect}) gave unexpected cross-parent order under Z: #{children_under_z.inspect}")
    c.result("merge.undo") if pass.zero?
  end
end

scenario "viewing a >64 KiB UTF-8 text attachment succeeds when a multi-byte character straddles the peek boundary" do |c, tmp_dir|
  source = bare_mkv(tmp_dir, "Film.mka", 1)
  text_path = File.join(tmp_dir, "notes.txt")
  payload = ("a" * 65535) + "\u00e9" + " tail\n"
  File.binwrite(text_path, payload.b)

  c.result("merge.addFiles", "paths" => [ source ])
  state = c.result("merge.addAttachments", "paths" => [ text_path ])
  att = state["tracks"].find { |t| t["type"] == "attachment" }
  expect(att, "expected added attachment row")

  viewed = c.result("merge.viewAttachment", "track" => att["id"], "into" => File.join(tmp_dir, "view"))
  expect(viewed["kind"] == "text/plain", "expected text/plain for >64 KiB UTF-8 attachment, got #{viewed.inspect}")
  expect(viewed["bytes"] == payload.bytesize, "expected full size #{payload.bytesize}, got #{viewed['bytes']}")
end

scenario "attachment-name-override renames embedded ASS/SSA font attachments" do |_c, tmp_dir|
  ass = File.join(tmp_dir, "sub.ass")
  File.write(ass, <<~ASS)
    [Script Info]
    ScriptType: v4.00+

    [V4+ Styles]
    Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
    Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1

    [Fonts]
    fontname: OldFont.ttf
    !!%!!!!!

    [Events]
    Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
    Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,Hello
  ASS
  out = File.join(tmp_dir, "sub.mkv")
  expect(system(MKVMERGE, "-q", "-o", out, "--attachment-name-override", "1:RenamedFont.ttf", ass),
         "mkvmerge failed to mux ASS with attachment-name-override")
  json, status = Open3.capture2(MKVMERGE, "-J", out)
  expect(status.success?, "mkvmerge -J failed on #{out}")
  att_names = JSON.parse(json).fetch("attachments", []).map { |a| a["file_name"] }
  expect(att_names == [ "RenamedFont.ttf" ], "expected RenamedFont.ttf, got #{att_names.inspect}")
end

scenario "undoing an edit to an initially unset chapter-language clears it back to empty" do |c, tmp_dir|
  source = bare_mkv(tmp_dir, "Film.mka", 1)
  c.result("merge.new", "paths" => [ source ])
  cfg_path = File.join(tmp_dir, "unset_chapter_lang.mtxcfg")
  c.result("merge.save", "path" => cfg_path)

  cfg = JSON.parse(File.read(cfg_path))
  cfg["global"]["chapterLanguage"] = ""
  File.write(cfg_path, JSON.pretty_generate(cfg))

  state = c.result("merge.open", "path" => cfg_path)
  expect(state["global"]["chapter-language"] == "",
         "expected empty initial chapter-language, got #{state['global']['chapter-language'].inspect}")

  c.result("merge.set", "key" => "chapter-language", "value" => "fre")
  state = c.result("merge.state")
  expect(state["global"]["chapter-language"] == "fr",
         "expected set chapter-language 'fr', got #{state['global']['chapter-language'].inspect}")

  c.result("merge.undo")
  state = c.result("merge.state")
  expect(state["global"]["chapter-language"] == "",
         "undo did not restore unset chapter-language back to empty: #{state['global']['chapter-language'].inspect}")
end

scenario "chaptersOf reads ChapLanguageIETF, preserves nameless-parent nesting, and sorts >=100h numerically" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  xml = File.join(tmp_dir, "chaps.xml")
  File.write(xml, <<~XML)
    <?xml version="1.0"?>
    <Chapters>
      <EditionEntry>
        <ChapterAtom>
          <ChapterTimeStart>100:00:00.000000000</ChapterTimeStart>
          <ChapterDisplay>
            <ChapterString>Hundred</ChapterString>
            <ChapterLanguage>eng</ChapterLanguage>
            <ChapLanguageIETF>en-GB</ChapLanguageIETF>
          </ChapterDisplay>
        </ChapterAtom>
        <ChapterAtom>
          <ChapterTimeStart>10:00:00.000000000</ChapterTimeStart>
          <ChapterAtom>
            <ChapterTimeStart>10:05:00.000000000</ChapterTimeStart>
            <ChapterDisplay>
              <ChapterString>Child</ChapterString>
              <ChapterLanguage>eng</ChapterLanguage>
            </ChapterDisplay>
            <ChapterDisplay>
              <ChapterString>Enfant</ChapterString>
              <ChapterLanguage>fre</ChapterLanguage>
              <ChapLanguageIETF>fr-CA</ChapLanguageIETF>
            </ChapterDisplay>
          </ChapterAtom>
        </ChapterAtom>
      </EditionEntry>
    </Chapters>
  XML
  source = File.join(tmp_dir, "long_chapters.mka")
  expect(system(MKVMERGE, "-q", "-o", source, "--chapters", xml, wav), "could not build chapter fixture")

  state = c.result("merge.new", "paths" => [ source ])
  file_id = state["files"].first["id"]
  result = c.result("merge.chaptersOf", "file" => file_id)
  times = result["chapters"].map { |ch| ch["at"] }
  expect(times == [ "10:00:00.000", "10:05:00.000", "100:00:00.000" ],
         "chapters >= 100h were not sorted numerically: #{times.inspect}")
  child = result["chapters"][1]
  expect(!child["nestedUnder"].to_s.empty?,
         "nameless parent nesting was dropped: #{child.inspect}")
  also = child["alsoCalled"].first
  expect(also && also["language"] == "fr-CA",
         "expected ChapLanguageIETF 'fr-CA', got #{child['alsoCalled'].inspect}")
end

scenario "additional-options +path and =path cannot bypass source overwrite protection" do |c, tmp_dir|
  a = bare_mkv(tmp_dir, "a.mka", 1)
  b = bare_mkv(tmp_dir, "b.mka", 1)
  b_bytes = File.binread(b)

  c.result("merge.new", "paths" => [ a ])
  c.result("merge.set", "key" => "additional-options", "value" => "=#{b}")
  save_reply = c.call("merge.save", "path" => b)
  expect(save_reply["error"], "merge.save should refuse overwriting =#{b}")
  expect(File.binread(b) == b_bytes, "merge.save clobbered =path source")

  c.result("merge.set", "key" => "destination", "value" => b)
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed", "merge.run should refuse overwriting =#{b}, got #{outcome.inspect}")
  expect(File.binread(b) == b_bytes, "merge.run clobbered =path source")

  c.result("merge.set", "key" => "additional-options", "value" => "+#{b}")
  save_plus = c.call("merge.save", "path" => b)
  expect(save_plus["error"], "merge.save should refuse overwriting +#{b}")
  expect(File.binread(b) == b_bytes, "merge.save clobbered +path source")

  c.result("merge.run", "overwrite" => true, "allowIncomplete" => true)
  outcome_plus = c.wait_for_notification("merge.finished")["params"]
  expect(outcome_plus["status"] == "failed", "merge.run should refuse overwriting +#{b}, got #{outcome_plus.inspect}")
  expect(File.binread(b) == b_bytes, "merge.run clobbered +path source")
end

scenario "removing the last file with regular tracks promotes surviving appended tracks cleanly" do |c, tmp_dir|
  chapters = write_chapters_xml(File.join(tmp_dir, "only-chapters.xml"))
  f0 = bare_mkv(tmp_dir, "f0.mka", 1)
  f2 = bare_mkv(tmp_dir, "f2.mka", 1)
  chap_only = File.join(tmp_dir, "f1-chapters.mks")
  expect(system(MKVMERGE, "-q", "-o", chap_only, "--no-audio", "--chapters", chapters, f0),
         "could not create chapters-only fixture")

  state = c.result("merge.new", "paths" => [ f0, chap_only ])
  f0_id = state["files"].first["id"]
  f1_id = state["files"][1]["id"]
  state = c.result("merge.appendFiles", "target" => f1_id, "paths" => [ f2 ])
  after = c.result("merge.removeFiles", "files" => [ f0_id ])

  promoted = after["tracks"].find { |t| t["type"] == "audio" }
  expect(promoted && !promoted["appended"], "surviving appended track was not promoted to top-level: #{after['tracks'].inspect}")

  # Must not crash on moveTracks, and saved .mtxcfg must reload cleanly.
  c.result("merge.moveTracks", "tracks" => [ promoted["id"] ], "direction" => "up")
  saved = File.join(tmp_dir, "promoted.mtxcfg")
  c.result("merge.save", "path" => saved)
  reloaded = c.result("merge.open", "path" => saved)
  expect(reloaded["tracks"].any? { |t| t["type"] == "audio" && !t["appended"] },
         "reloaded mtxcfg lost promoted track")
end

scenario "multi-part additionalParts survive moveFiles and are rejected by appendFiles after merge.open" do |c, tmp_dir|
  fixture = File.expand_path("tests/corpus/cases/a-argv/0025-additional-parts/input.mtxcfg", ROOT_DIR)
  expect(File.exist?(fixture), "missing fixture #{fixture}")
  case_dir = File.dirname(fixture)
  materialized = File.join(tmp_dir, "multi.mtxcfg")
  File.write(materialized, File.read(fixture).gsub("${CASE_DIR}", case_dir).gsub("${TMP}", tmp_dir))

  state = c.result("merge.open", "path" => materialized)
  regular = state["files"].first
  expect(regular && regular["id"] == "f0", "expected f0 in fixture, got #{state['files'].inspect}")

  # Session registers additionalParts immediately after their parent (`f1`, `f2`).
  # Moving multiple loaded additionalParts must not crash with NULL m_appendedTo.
  c.result("merge.moveFiles", "files" => [ "f1", "f2" ], "direction" => "up")

  # Appending onto or with an additionalPart must be refused cleanly.
  target_err = c.call("merge.appendFiles", "target" => "f1", "paths" => [ bare_mkv(tmp_dir, "extra.mka", 1) ])
  expect(target_err["error"], "appending onto additionalPart should be refused")

  src_err = c.call("merge.appendFiles", "target" => "f0", "files" => [ "f1" ])
  expect(src_err["error"], "appending an additionalPart should be refused")
end

scenario "undo followed by a non-structural edit does not recycle freed file ids" do |c, tmp_dir|
  a = bare_mkv(tmp_dir, "a.mka", 1)
  b = bare_mkv(tmp_dir, "b.mka", 1)
  d = bare_mkv(tmp_dir, "d.mka", 1)

  state = c.result("merge.new", "paths" => [ a ])
  a_track = state["tracks"].first["id"]
  seen_ids = {}
  # Loop enough iterations to encourage allocator address reuse while checking every new file gets a fresh ID.
  10.times do |i|
    added = c.result("merge.addFiles", "paths" => [ i.even? ? b : d ])
    new_file = added["files"].last
    expect(!seen_ids.key?(new_file["id"]), "recycled freed file id #{new_file['id']} on iteration #{i}")
    seen_ids[new_file["id"]] = true
    c.result("merge.undo")
    c.result("merge.setCopy", "tracks" => [ a_track ], "copy" => i.even?)
  end
end

scenario "viewing a Matroska attachment without KaxFileUID succeeds via ordinal fallback" do |c, tmp_dir|
  att_src = File.join(tmp_dir, "note.txt")
  File.write(att_src, "hello without fileuid\n")
  wav = tag_test_audio(tmp_dir)
  with_uid = File.join(tmp_dir, "with_uid.mka")
  expect(system(MKVMERGE, "-q", "-o", with_uid, "--attachment-mime-type", "text/plain", "--attach-file", att_src, wav),
         "could not create fixture with attachment")

  # Replace KaxFileUID (0x46 0xAE <vint n> <n bytes>) with same-length EbmlVoid (0xEC <vint n+1> <n+1 bytes>).
  bytes = File.binread(with_uid).b
  idx = bytes.index("\x46\xAE".b)
  expect(idx, "expected KaxFileUID element in #{with_uid}")
  size_byte = bytes.getbyte(idx + 2)
  expect((size_byte & 0x80) != 0, "expected 1-byte VINT size for KaxFileUID")
  payload_len = size_byte & 0x7F
  void_elem = ("\xEC".b + [ 0x80 | (payload_len + 1) ].pack("C") + ("\x00".b * (payload_len + 1)))
  bytes[idx, 3 + payload_len] = void_elem
  no_uid = File.join(tmp_dir, "no_uid.mka")
  File.binwrite(no_uid, bytes)

  state = c.result("merge.new", "paths" => [ no_uid ])
  att = state["tracks"].find { |t| t["type"] == "attachment" }
  expect(att, "expected attachment row in #{no_uid}")
  out_dir = File.join(tmp_dir, "viewed")
  Dir.mkdir(out_dir)
  res = c.result("merge.viewAttachment", "track" => att["id"], "into" => out_dir)
  expect(File.exist?(res["path"]) && File.read(res["path"]) == "hello without fileuid\n",
         "expected viewed attachment content from no-FileUID fixture, got #{res.inspect}")
end

scenario "editTags works on FLAC tags rows and viewAttachment works on embedded FLAC cover art" do |c, tmp_dir|
  require_ffmpeg_flac(c)

  wav = tag_test_audio(tmp_dir)
  png = write_png(File.join(tmp_dir, "art.png"), 16, 16)
  flac = File.join(tmp_dir, "tagged_cover.flac")
  expect(system("ffmpeg", "-v", "error", "-i", wav, "-i", png, "-map", "0:a", "-map", "1:v",
                "-c:a", "flac", "-c:v", "png", "-disposition:v", "attached_pic",
                "-metadata", "artist=FlacArtist", "-metadata", "title=FlacSong", flac),
         "could not create tagged flac with cover")

  state = c.result("merge.new", "paths" => [ flac ])
  tags_row = state["tracks"].find { |t| t["type"] == "tags" || t["type"] == "global-tags" }
  expect(tags_row, "expected tags row on FLAC: #{state['tracks'].inspect}")

  out_dir = File.join(tmp_dir, "exports")
  Dir.mkdir(out_dir)
  edited = c.result("merge.editTags", "track" => tags_row["id"], "into" => out_dir)
  xml = File.read(edited["path"])
  expect(xml.include?("FlacArtist"), "expected FlacArtist in exported FLAC tags XML:\n#{xml}")

  att_row = state["tracks"].find { |t| t["type"] == "attachment" }
  expect(att_row, "expected embedded cover attachment on FLAC: #{state['tracks'].inspect}")
  viewed = c.result("merge.viewAttachment", "track" => att_row["id"], "into" => out_dir)
  expect(File.exist?(viewed["path"]) && viewed["kind"] == "image/png",
         "expected viewable PNG from FLAC embedded cover, got #{viewed.inspect}")
end

scenario "plain text starting with ASCII font signatures sniffs as text/plain while valid SFNT sniffs as font" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  samples = {
    "true_text.txt" => "true\n",
    "otto_text.txt" => "OTTO was here\n",
    "ttcf_text.txt" => "ttcf notes\n",
    "woff_text.txt" => "wOFF not a font\n",
    "wof2_text.txt" => "wOF2 not a font\n",
  }
  attach_args = []
  samples.each do |name, body|
    p = File.join(tmp_dir, name)
    File.write(p, body)
    attach_args += [ "--attachment-name", name, "--attachment-mime-type", "font/otf", "--attach-file", p ]
  end

  otf_path = File.join(tmp_dir, "valid.otf")
  # Minimal valid SFNT offset table (OTTO, numTables=1, searchRange=16, entrySelector=0, rangeShift=0) + 16-byte table record.
  File.binwrite(otf_path, "OTTO".b + [ 1, 16, 0, 0 ].pack("n4") + ("head".b + [ 0, 28, 0 ].pack("N3")))
  attach_args += [ "--attachment-name", "valid.otf", "--attachment-mime-type", "application/octet-stream", "--attach-file", otf_path ]

  source = File.join(tmp_dir, "FontSniff.mkv")
  expect(system(MKVMERGE, "-q", "-o", source, *attach_args, wav, out: File::NULL, err: File::NULL), "could not build FontSniff.mkv")

  state = c.result("merge.addFiles", "paths" => [ source ])
  by_name = state["tracks"].select { |t| t["type"] == "attachment" }.each_with_object({}) { |t, h| h[t["name"]] = t["id"] }
  into = File.join(tmp_dir, "viewed")

  samples.each_key do |name|
    viewed = c.result("merge.viewAttachment", "track" => by_name.fetch(name), "into" => into)
    expect(viewed["kind"] == "text/plain" && File.extname(viewed["path"]) == ".txt",
           "expected #{name} to sniff as text/plain, got #{viewed.inspect}")
  end

  viewed_otf = c.result("merge.viewAttachment", "track" => by_name.fetch("valid.otf"), "into" => into)
  expect(viewed_otf["kind"] == "font/otf" && File.extname(viewed_otf["path"]) == ".otf",
         "expected valid.otf to sniff as font/otf, got #{viewed_otf.inspect}")
end

scenario "muxing refuses an existing directory or dot destination before running mkvmerge" do |c, tmp_dir|
  c.result("merge.addFiles", "paths" => [ tag_test_audio(tmp_dir) ])
  dest_dir = File.join(tmp_dir, "out_dir")
  Dir.mkdir(dest_dir)

  [ dest_dir, File.join(tmp_dir, ".") ].each do |bad_dest|
    c.result("merge.set", "key" => "destination", "value" => bad_dest)
    c.result("merge.run", "overwrite" => true)
    outcome = c.wait_for_notification("merge.finished")["params"]
    expect(outcome["status"] == "failed" && outcome["exitCode"] == -1,
           "expected directory destination #{bad_dest.inspect} to fail before mkvmerge: #{outcome.inspect}")
  end
end

scenario "appended track with mismatched parent type cannot be enabled directly or via parent toggle" do |c, tmp_dir|
  sub = File.join(tmp_dir, "line.srt")
  File.write(sub, "1\n00:00:00,000 --> 00:00:01,000\nHello\n")

  parent = bare_mkv(tmp_dir, "ParentAudio.mkv", 1)
  child  = bare_mkv(tmp_dir, "ChildAudioSub.mkv", 1, [ "--language", "0:eng", sub ])

  s1 = c.result("merge.addFiles", "paths" => [ parent ])
  parent_file_id = s1["files"].first.fetch("id")
  s2 = c.result("merge.appendFiles", "paths" => [ child ], "target" => parent_file_id)

  parent_audio   = s2["tracks"].find { |t| t["file"] == parent_file_id && t["type"] == "audio" }
  appended_audio = s2["tracks"].find { |t| t["file"] != parent_file_id && t["type"] == "audio" }
  appended_sub   = s2["tracks"].find { |t| t["file"] != parent_file_id && t["type"] == "subtitles" }
  expect(parent_audio && appended_audio && appended_sub, "expected audio + appended audio/sub: #{s2["tracks"].inspect}")
  expect(appended_sub["copy"] == false, "mismatched appended subtitle should start excluded")

  verdict = c.result("merge.canDrop",
                     "tracks" => [ appended_sub["id"], appended_audio["id"] ],
                     "target" => parent_audio["id"])
  expect(verdict["allowed"] == false && verdict["reason"] == "appended-of-different-types",
         "wrong mixed-type drop verdict under one parent: #{verdict.inspect}")

  # Direct enable of mismatched child via setCopy or editTracks must stay excluded.
  c.result("merge.setCopy", "tracks" => [ appended_sub["id"] ], "copy" => true)
  c.result("merge.editTracks", "edits" => [ { "kind" => "copy", "track" => appended_sub["id"], "copy" => true } ])
  sub_after_direct = c.result("merge.state")["tracks"].find { |t| t["id"] == appended_sub["id"] }
  expect(sub_after_direct["copy"] == false, "direct enable must not turn on mismatched appended track: #{sub_after_direct.inspect}")

  # Toggling the parent audio off and back on must re-enable same-type audio child, not mismatched sub.
  c.result("merge.setCopy", "tracks" => [ parent_audio["id"] ], "copy" => false)
  c.result("merge.editTracks", "edits" => [ { "kind" => "copy", "track" => parent_audio["id"], "copy" => true } ])
  s4 = c.result("merge.state")
  audio_after = s4["tracks"].find { |t| t["id"] == appended_audio["id"] }
  sub_after   = s4["tracks"].find { |t| t["id"] == appended_sub["id"] }
  expect(audio_after["copy"] == true && sub_after["copy"] == false,
         "parent re-enable should keep mismatched subtitle excluded: audio=#{audio_after.inspect} sub=#{sub_after.inspect}")

  # Resulting command line must mux cleanly without invalid --append-to mapping.
  out_path = File.join(tmp_dir, "out.mkv")
  c.result("merge.set", "key" => "destination", "value" => out_path)
  c.result("merge.run", "overwrite" => true)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "ok" && File.exist?(out_path),
         "expected mux after mismatched append toggle to succeed: #{outcome.inspect}")
end

scenario "concurrent measure scans overlap safely with EBML reads, removals, and undo" do |c, tmp_dir|
  chapters = File.join(tmp_dir, "chapters.txt")
  File.write(chapters, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Start\nCHAPTER02=00:00:01.000\nCHAPTER02NAME=Middle\n")
  tags = File.join(tmp_dir, "tags.xml")
  File.write(tags, "<Tags><Tag><Simple><Name>TITLE</Name><String>RaceTest</String></Simple></Tag></Tags>\n")
  note = File.join(tmp_dir, "note.txt")
  File.write(note, "concurrent attachment content\n")

  inputs = (1..3).map do |i|
    bare_mkv(tmp_dir, "Overlap#{i}.mkv", 2, [
      "--chapters", chapters,
      "--global-tags", tags,
      "--attachment-name", "note#{i}.txt",
      "--attach-file", note,
    ])
  end

  exports = File.join(tmp_dir, "exports")
  Dir.mkdir(exports)

  state = c.result("merge.new", "paths" => inputs)
  file_ids = state["files"].map { |f| f.fetch("id") }

  3.times do |round|
    started = c.result("merge.measure").fetch("started")
    # Hammer main-thread EBML readers and structural edits while background scan workers run.
    file_ids.each do |fid|
      res = c.call("merge.chaptersOf", "file" => fid)
      expect(res["result"] || res["error"], "chaptersOf returned malformed reply: #{res.inspect}")
    end

    cur = c.result("merge.state")
    cur["tracks"].each do |track|
      if track["type"] == "global-tags" || track["type"] == "tags"
        res = c.call("merge.editTags", "track" => track["id"], "into" => exports)
        expect(res["result"] || res["error"], "editTags returned malformed reply: #{res.inspect}")
      elsif track["type"] == "attachment"
        res = c.call("merge.viewAttachment", "track" => track["id"], "into" => exports)
        expect(res["result"] || res["error"], "viewAttachment returned malformed reply: #{res.inspect}")
      end
    end

    victim = file_ids[round % file_ids.size]
    c.result("merge.removeFiles", "files" => [ victim ])
    c.result("merge.buildOptions")
    c.result("merge.undo")
    c.result("merge.measure")

    # Drain until measuring clears so each round exercises both cancellation and fresh completion.
    deadline = Time.now + 30
    loop do
      break if c.result("merge.state").fetch("measuring").empty?
      expect(Time.now < deadline, "timed out waiting for overlapping scans in round #{round}")
      sleep 0.02
    end
  end

  final = c.result("merge.state")
  expect(final["files"].size == 3 && final["measuring"].empty?,
         "unexpected final state after concurrent stress: #{final.inspect}")
end

scenario "rapid merge.measure churn overlaps safely with moveTracks, append, remove, undo, redo, and merge.new" do |c, tmp_dir|
  a = bare_mkv(tmp_dir, "ChurnA.mkv", 2)
  b = bare_mkv(tmp_dir, "ChurnB.mkv", 3)
  d = bare_mkv(tmp_dir, "ChurnD.mkv", 2)

  6.times do |round|
    s = c.result("merge.new", "paths" => [ a, b ])
    fids = s["files"].map { |f| f.fetch("id") }
    tids = s["tracks"].map { |t| t.fetch("id") }

    c.result("merge.measure")
    c.result("merge.moveTracks", "tracks" => [ tids.last ], "direction" => "up")
    c.result("merge.measure")

    appended = c.result("merge.appendFiles", "target" => fids.first, "files" => [ fids.last ])
    app_id = appended["files"].find { |f| f["appended"] }.fetch("id")
    c.result("merge.measure")

    c.result("merge.unappendFiles", "files" => [ app_id ])
    c.result("merge.removeFiles", "files" => [ fids.last ])
    c.result("merge.measure")
    c.result("merge.undo")
    c.result("merge.redo")
    c.result("merge.addFiles", "paths" => [ d ])
    c.result("merge.measure")

    valid = c.result("merge.validate")
    expect(valid["ok"] == true, "round #{round}: merge.validate failed: #{valid.inspect}")
  end

  c.result("merge.new", "paths" => [ a ])
  c.result("merge.measure")
  Timeout.timeout(30) do
    sleep(0.02) until c.result("merge.state").fetch("measuring").empty?
  end
  final = c.result("merge.state")
  expect(final["files"].size == 1 && final["measuring"].empty?,
         "unexpected final state after rapid churn: #{final.inspect}")
end

scenario "installEncodedTrack inherits edited metadata and flags while undo restores cleanly" do |c, tmp_dir|
  source = tag_test_audio(tmp_dir)
  encoded = File.join(tmp_dir, "Encoded.wav")
  FileUtils.cp(source, encoded)

  state = c.result("merge.new", "paths" => [ source ])
  original = state.fetch("tracks").find { |t| t["type"] == "audio" }.fetch("id")

  edited = c.result("merge.setTrack",
                    "tracks" => [ original ],
                    "props"  => {
                      "name"       => "Director Commentary",
                      "language"   => "de",
                      "commentary" => true,
                      "default"    => false,
                      "delay"      => "-150",
                    })
  expect(edited.fetch("state").fetch("tracks").find { |t| t["id"] == original }["name"] == "Director Commentary",
         "precondition: setTrack did not update original name")

  reply = c.result("merge.installEncodedTrack", "track" => original, "path" => encoded)
  replacement_id = reply.fetch("track")
  installed = reply.fetch("state")
  selections = installed.fetch("tracks").map { |row| row.values_at("id", "copy") }
  original_index = selections.index { |id, _| id == original }
  expect(original_index && selections[original_index, 2] == [ [ original, false ], [ replacement_id, true ] ],
         "the selected replacement should follow the excluded original: #{selections.inspect}")
  installed_track = installed.fetch("tracks").find { |t| t["id"] == replacement_id }

  expect(installed_track["name"] == "Director Commentary", "replacement lost name: #{installed_track.inspect}")
  expect(installed_track["language"] == "de", "replacement lost language: #{installed_track.inspect}")
  expect(installed_track["commentary"] == true, "replacement lost commentary flag: #{installed_track.inspect}")
  expect(installed_track["default"] == false, "replacement lost default flag: #{installed_track.inspect}")
  expect(installed_track["delay"] == "-150", "replacement lost delay: #{installed_track.inspect}")

  opts = c.result("merge.buildOptions")["options"].join("\n")
  expect(opts.include?("Director Commentary") && opts.include?(":de") && opts.include?("-150"),
         "mkvmerge options omitted inherited track edits:\n#{opts}")

  undone = c.result("merge.undo")
  expect(undone["moved"] && undone["tracks"].none? { |t| t["id"] == replacement_id }, "undo left replacement track")
  expect(File.file?(encoded), "undo removed the encoded file from disk")
  restored = undone["tracks"].find { |t| t["id"] == original }
  expect(restored["copy"] == true && restored["name"] == "Director Commentary" && restored["language"] == "de",
         "undo disturbed original edited track: #{restored.inspect}")

  redone = c.result("merge.redo")
  expect(redone["moved"] && redone.values_at("files", "tracks", "global", "undo", "redo") == installed.values_at("files", "tracks", "global", "undo", "redo"),
         "one redo did not restore the replacement, its IDs, and the installed project")

  flagged = File.join(tmp_dir, "flagged.mka")
  expect(system(MKVMERGE, "-q", "-o", flagged, "--commentary-flag", "0:yes", source),
         "could not build flagged source")
  st_flag = c.result("merge.new", "paths" => [ flagged ])
  orig_flag = st_flag["tracks"].find { |t| t["type"] == "audio" }
  expect(orig_flag["commentary"] == true, "source commentary flag missing: #{orig_flag.inspect}")
  inst_flag = c.result("merge.installEncodedTrack", "track" => orig_flag["id"], "path" => encoded)
  row_flag = inst_flag["state"]["tracks"].find { |t| t["id"] == inst_flag["track"] }
  probe_flag = run_mux_and_verify(c, File.join(tmp_dir, "comment.mka"))
  audio_flag = probe_flag["tracks"].select { |t| t["type"] == "audio" }
  expect(row_flag["commentary"] == true && audio_flag.size == 1 &&
         audio_flag.first.dig("properties", "flag_commentary") == true,
         "commentary flag lost on replacement: row=#{row_flag.inspect} probe=#{audio_flag.inspect}")
end

scenario "split destination overwrite check matches NFD and NFC forms on macOS" do |c, tmp_dir|
  source = tag_test_audio(tmp_dir)
  c.result("merge.new", "paths" => [ source ])

  nfc_dest = File.join(tmp_dir, "Caf\u{00e9}.mka")
  split_part_path = File.join(tmp_dir, RUBY_PLATFORM.include?("darwin") ? "Cafe\u{0301}-001.mka" : "Caf\u{00e9}-001.mka")
  File.binwrite(split_part_path, "preexisting split part")

  c.result("merge.set", "key" => "split-mode", "value" => "size")
  c.result("merge.set", "key" => "split-options", "value" => "100M")
  after_dest = c.result("merge.set", "key" => "destination", "value" => nfc_dest)

  global = after_dest.fetch("state").fetch("global")
  expect(global["destinationExists"] == true, "state missed existing split output: #{global.inspect}")

  c.result("merge.run", "overwrite" => false, "allowIncomplete" => false)
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed" && outcome["exitCode"] == 0,
         "expected a refusal for NFD/NFC split conflict: #{outcome.inspect}")
  expect(File.binread(split_part_path) == "preexisting split part", "existing split output was modified")
end

scenario "pure in-memory edits reuse cached file extents until merge.state refreshes them" do |c, tmp_dir|
  path = tag_test_audio(tmp_dir)
  initial = c.result("merge.new", "paths" => [ path ])
  track = initial.fetch("tracks").find { |t| t["type"] == "audio" }.fetch("id")
  expect(initial["files"][0]["stale"] == false, "newly opened file should not be stale")

  # Grow the file on disk while keeping it a valid size, then perform a pure
  # in-memory edit (setCopy): cached extent should avoid re-statting on edit.
  File.open(path, "ab") { |f| f.write("\x00" * 16) }
  edited = c.result("merge.setCopy", "tracks" => [ track ], "copy" => false)
  expect(edited.dig("state", "files", 0, "stale") == false,
         "pure in-memory edit unexpectedly refreshed file extent from disk: #{edited.dig('state', 'files', 0).inspect}")

  refreshed = c.result("merge.state")
  expect(refreshed.dig("files", 0, "stale") == true,
         "merge.state should refresh file extent and detect on-disk growth: #{refreshed.dig('files', 0).inspect}")
end

scenario "shutdown ends the session" do |c|
  c.result("core.shutdown")
  # The server must stop reading; anything sent after this gets no answer.
  begin
    c.notify("merge.state")
    c.call("core.hello")
    raise "the server answered after core.shutdown"
  rescue Client::ConnectionClosed, Errno::EPIPE
    # Expected, and either of them: the server is entitled to close its end as
    # soon as it has answered the shutdown, so whether our write lands first is a
    # race. A write that arrives after the close raises EPIPE; one that gets in
    # before it leaves us waiting for an answer that never comes, which is the
    # protocol error. Both say the connection is gone.
    #
    # Rescuing only the second failed about half the time -- "Broken pipe" -- which
    # is worse than a flaky test usually is: a suite this one is meant to guard
    # gets read as unreliable rather than as red.
  end
end

# The CLI and the RPC layer are two front doors to the same code. Nothing made
# them agree, and a divergence would mean one of them is wrong -- with the
# corpus pinning only the CLI, an RPC-only front-end could drift silently.
#
# Every non-rejecting a-argv case is replayed through both.
def cross_check_against_the_cli
  checked = 0
  differing = []

  Dir.glob("#{CORPUS_DIR}/cases/a-argv/*/case.json").sort.each do |path|
    meta = JSON.parse(File.read(path))
    next if meta["rejects"]

    dir = File.dirname(path)
    Dir.mktmpdir("mtx-rpc-cross-") do |tmp_dir|
      FileUtils.cp(File.join(CORPUS_DIR, "profiles", meta["profile"] || "default.ini"),
                   File.join(tmp_dir, "prefs.ini"))
      config = File.join(tmp_dir, "in.mtxcfg")
      File.write(config, File.read(File.join(dir, "input.mtxcfg"))
                             .gsub("${CASE_DIR}", dir).gsub("${TMP}", tmp_dir))

      env = {
        "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
        "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
        "MTXCORE_TEST_MODE"          => "1",
      }
      stdout, stderr, status = Open3.capture3(env, CORE, "argv", config, chdir: tmp_dir)
      expect(status.success?, "#{File.basename(dir)}: CLI argv failed (#{status})\n#{stderr}")

      client = start_client(tmp_dir)
      begin
        client.result("merge.open", "path" => config)
        options = client.result("merge.buildOptions")["options"]
      ensure
        client.close
      end

      checked += 1
      differing << File.basename(dir) if options != stdout.lines.map(&:chomp)
    end
  end

  [ checked, differing ]
end

scenario "the RPC layer and the CLI agree on every corpus configuration" do
  checked, differing = cross_check_against_the_cli
  expect(checked.positive?, "no eligible corpus configurations were compared")
  expect(differing.empty?, "these differ between the two front doors: #{differing.inspect}")
  puts "             (#{checked} configurations compared)"
end

scenario "muxed audio extracts back byte-identical through mkvextract with title and BCP 47 language preserved" do |c, tmp_dir|
  wav_path = File.join(tmp_dir, "Clip.eng.wav")
  srt_path = File.join(tmp_dir, "Clip.ger.srt")
  out_path = File.join(tmp_dir, "OUT.mka")
  back_wav = File.join(tmp_dir, "back.wav")

  pcm_in = ("\x12\x34\x56\x78".b * 4_800)
  write_wav(wav_path, pcm_in)
  File.write(srt_path, "1\n00:00:01,000 --> 00:00:04,000\nText\n\n")

  state = c.result("merge.new", "paths" => [ wav_path, srt_path ])
  sub_track = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub_track, "expected subtitle track in #{state.inspect}")

  c.result("merge.set", "key" => "title", "value" => "Frontend Smoke Test")
  c.result("merge.setCopy", "tracks" => [ sub_track.fetch("id") ], "copy" => false)
  c.result("merge.set", "key" => "destination", "value" => out_path)

  valid = c.result("merge.validate")
  expect(valid["ok"] == true, "expected valid config before mux: #{valid.inspect}")

  started = c.result("merge.run", "overwrite" => true)
  expect(started["started"] == true, "merge.run did not start: #{started.inspect}")

  finished = Timeout.timeout(30) { c.wait_for_notification("merge.finished").fetch("params") }
  expect(finished["status"] == "ok", "mux failed: #{finished.inspect}")
  expect(File.file?(out_path), "missing output #{out_path}")

  info_out, info_err, info_status = Open3.capture3(MKVMERGE, "-J", out_path)
  expect(info_status.success?, "mkvmerge -J failed (#{info_status}): #{info_err}")
  info = JSON.parse(info_out)
  expect(info.dig("container", "recognized") && info.dig("container", "supported"),
         "output container unrecognized: #{info["container"].inspect}")
  expect(info.dig("container", "type") == "Matroska", "expected Matroska container")
  expect(info.dig("container", "properties", "title") == "Frontend Smoke Test",
         "title missing in muxed container: #{info.dig("container", "properties").inspect}")
  expect(info["tracks"].size == 1 && info["tracks"][0]["type"] == "audio",
         "expected only audio track in mux: #{info["tracks"].inspect}")
  expect(info["tracks"][0].dig("properties", "language_ietf") == "en",
         "expected BCP 47 en language: #{info["tracks"][0]["properties"].inspect}")

  expect(File.executable?(MKVEXTRACT), "mkvextract not executable at #{MKVEXTRACT}")
  ext_out, ext_err, ext_status = Open3.capture3(MKVEXTRACT, out_path, "tracks", "0:#{back_wav}")
  expect(ext_status.success?, "mkvextract failed (#{ext_status}): #{ext_out}\n#{ext_err}")

  parse_wav = lambda do |bytes|
    expect(bytes[0, 4] == "RIFF" && bytes[8, 4] == "WAVE", "invalid RIFF/WAVE output")
    offset = 12
    fmt = nil
    pcm = nil
    while offset + 8 <= bytes.bytesize
      chunk_id, chunk_len = bytes.byteslice(offset, 8).unpack("a4V")
      offset += 8
      payload = bytes.byteslice(offset, chunk_len)
      fmt = payload.unpack("vvVVvv") if chunk_id == "fmt "
      pcm = payload if chunk_id == "data"
      offset += chunk_len + (chunk_len & 1)
    end
    expect(fmt && pcm, "missing fmt/data chunk in WAV")
    { format: fmt[0], channels: fmt[1], sample_rate: fmt[2], bits_per_sample: fmt[5], pcm: pcm }
  end

  before_wav = parse_wav.call(File.binread(wav_path))
  after_wav  = parse_wav.call(File.binread(back_wav))
  expect(before_wav == after_wav,
         "extracted WAV differs (before: #{before_wav.except(:pcm)}, len=#{before_wav[:pcm].bytesize}; " \
         "after: #{after_wav.except(:pcm)}, len=#{after_wav[:pcm].bytesize})")
end

scenario "documented reply keys match what the core returns" do |c, tmp_dir|
  chapters_txt = File.join(tmp_dir, "ch.txt")
  File.write(chapters_txt, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=One\n")
  tags_xml = File.join(tmp_dir, "tags.xml")
  File.write(tags_xml, "<Tags><Tag><Simple><Name>TITLE</Name><String>Demo</String></Simple></Tag></Tags>\n")
  att_txt = File.join(tmp_dir, "note.txt")
  File.write(att_txt, "hello\n")
  img_png = write_png(File.join(tmp_dir, "poster.png"))
  encoded_wav = write_wav(File.join(tmp_dir, "Encoded.wav"), 19_200)

  mkv = bare_mkv(tmp_dir, "ReplyCheck.mkv", 1, [
    "--chapters", chapters_txt,
    "--global-tags", tags_xml,
    "--attachment-name", "note.txt",
    "--attach-file", att_txt,
  ])

  has_keys = lambda do |label, obj, keys|
    missing = keys - obj.keys
    expect(missing.empty?, "#{label}: reply missing documented keys #{missing.inspect} in #{obj.keys.inspect}")
  end

  has_keys.call("core.hello", c.result("core.hello"), %w[protocol version capabilities])
  has_keys.call("prefs.languages", c.result("prefs.languages", "query" => "eng"), %w[languages])
  has_keys.call("prefs.fileTypes", c.result("prefs.fileTypes"), %w[types])

  state = c.result("merge.new", "paths" => [ mkv ])
  has_keys.call("merge.new", state, %w[global files tracks measuring muxing extracting undo redo])

  audio = state["tracks"].find { |t| t["type"] == "audio" }
  tags  = state["tracks"].find { |t| t["type"] == "global-tags" }
  att   = state["tracks"].find { |t| t["type"] == "attachment" }

  set_copy_reply = c.result("merge.setCopy", "tracks" => [ audio["id"] ], "copy" => false)
  has_keys.call("merge.setCopy", set_copy_reply, %w[applied state])
  expect(set_copy_reply["applied"] == [ false ], "expected array applied reply, got #{set_copy_reply['applied'].inspect}")
  has_keys.call("merge.setTrack", c.result("merge.setTrack", "tracks" => [ audio["id"] ], "props" => { "language" => "eng" }), %w[applied skipped state])
  has_keys.call("merge.editTracks", c.result("merge.editTracks", "edits" => [{ "kind" => "copy", "track" => audio["id"], "copy" => true }]), %w[applied skipped state])
  has_keys.call("merge.set", c.result("merge.set", "key" => "title", "value" => "Replies"), %w[key value state])
  has_keys.call("merge.moveFiles", c.result("merge.moveFiles", "files" => [ state["files"][0]["id"] ], "direction" => "up"), %w[moved files tracks])
  has_keys.call("merge.moveTracks", c.result("merge.moveTracks", "tracks" => [ audio["id"] ], "direction" => "down"), %w[moved tracks])
  has_keys.call("merge.measure", c.result("merge.measure"), %w[started])
  Timeout.timeout(30) { sleep(0.02) until c.result("merge.state")["measuring"].empty? }

  exports = File.join(tmp_dir, "exports")
  Dir.mkdir(exports)
  has_keys.call("merge.viewAttachment", c.result("merge.viewAttachment", "track" => att["id"], "into" => exports), %w[path kind bytes])
  has_keys.call("merge.editTags", c.result("merge.editTags", "track" => tags["id"], "into" => exports), %w[path])
  has_keys.call("merge.coverArt", c.result("merge.coverArt"), %w[images slots])
  has_keys.call("merge.previewCoverArt", c.result("merge.previewCoverArt", "choices" => [{ "path" => img_png }, nil, nil, nil]), %w[names renames])
  has_keys.call("merge.installEncodedTrack", c.result("merge.installEncodedTrack", "track" => audio["id"], "path" => encoded_wav), %w[track state])

  added_job = c.result("jobs.add", "description" => "Reply check job")
  job_keys = %w[uuid status description progress exitCode warnings errors]
  has_keys.call("jobs.add", added_job, job_keys)
  listed = c.result("jobs.list")
  has_keys.call("jobs.list", listed, %w[jobs])
  has_keys.call("jobs.list[0]", listed["jobs"].first, job_keys)
  has_keys.call("jobs.remove", c.result("jobs.remove", "uuid" => added_job["uuid"]), %w[removed])
end

scenario "abrupt client disconnect stops an active mux without orphaning mkvmerge" do |_c, tmp_dir|
  pid_file = File.join(tmp_dir, "mux.pid")
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #pid #{pid_file}
    #exit 0
    #GUI#progress 0%
    #sleep 30
    #GUI#progress 100%
  SCRIPT

  eof_client = start_client(tmp_dir)
  begin
    state = eof_client.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
    destination = state.fetch("global").fetch("destination")
    expect(eof_client.result("merge.run")["started"] == true, "expected merge.run to start")

    eof_client.wait_for_notification("merge.progress")
    mux_pid = Timeout.timeout(5) do
      loop do
        if File.file?(pid_file)
          text = File.read(pid_file).strip
          break Integer(text, 10) unless text.empty?
        end
        sleep 0.02
      end
    end

    Process.kill(0, mux_pid)
    # Closing stdin abruptly simulates client crash / SIGKILL (no core.shutdown).
    eof_client.close

    reaped = false
    Timeout.timeout(5) do
      loop do
        begin
          Process.kill(0, mux_pid)
          sleep 0.02
        rescue Errno::ESRCH
          reaped = true
          break
        end
      end
    end
    expect(reaped, "mkvmerge child (pid #{mux_pid}) was orphaned after core stdin EOF")
    expect(!File.exist?(destination), "aborted mux left destination #{destination}")
    litter = Dir.glob(File.join(File.dirname(destination), ".mkvtoolnix-core-*"))
    expect(litter.empty?, "aborted mux leaked staging dir(s): #{litter.inspect}")
  rescue Exception
    eof_client.close rescue nil
    raise
  end
end

scenario "closed mkvmerge stdout does not spin tool_process and still honors merge.abort" do |_c, tmp_dir|
  cfg = fixture(tmp_dir, "input.mtxcfg")
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #close_stdout
    #sleep 0.6
  SCRIPT

  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
    "MTXCORE_FAKE_MUX_SCRIPT"    => File.join(tmp_dir, "mux.script"),
    "MTXCORE_FAKE_CASE_DIR"      => tmp_dir,
    "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
  }

  t0 = Process.times
  pid = Process.spawn(env, CORE, "run", cfg, chdir: tmp_dir, out: File::NULL, err: File::NULL)
  begin
    status = Timeout.timeout(5) do
      loop do
        reaped, st = Process.waitpid2(pid, Process::WNOHANG)
        break st if reaped
        sleep 0.02
      end
    end
    t1 = Process.times
    expect(status.success?, "expected run to succeed after #close_stdout, got #{status}")
    child_cpu = (t1.cutime + t1.cstime) - (t0.cutime + t0.cstime)
    expect(child_cpu < 0.35, "tool_process spun CPU after stdout EOF (cutime+cstime=#{format('%.3f', child_cpu)}s)")
  ensure
    begin
      Process.kill("KILL", pid)
      Process.waitpid(pid)
    rescue Errno::ESRCH, Errno::ECHILD
    end
  end

  FileUtils.rm_f(File.join(tmp_dir, "out.mkv"))

  pid_file = File.join(tmp_dir, "abort-eof.pid")
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #pid #{pid_file}
    #exit 0
    #GUI#progress 0%
    #close_stdout
    #sleep 30
  SCRIPT

  eof_client = start_client(tmp_dir)
  mux_pid = nil
  begin
    eof_client.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
    expect(eof_client.result("merge.run")["started"] == true, "expected merge.run to start")
    eof_client.wait_for_notification("merge.progress")
    mux_pid = Timeout.timeout(5) do
      loop do
        if File.file?(pid_file)
          text = File.read(pid_file).strip
          break Integer(text, 10) unless text.empty?
        end
        sleep 0.02
      end
    end

    expect(eof_client.result("merge.abort")["stopping"] == true, "expected merge.abort to report stopping")
    finished = Timeout.timeout(5) { eof_client.wait_for_notification("merge.finished").fetch("params") }
    expect(finished["status"] == "aborted", "expected aborted finish, got #{finished.inspect}")

    reaped = false
    Timeout.timeout(5) do
      loop do
        begin
          Process.kill(0, mux_pid)
          sleep 0.02
        rescue Errno::ESRCH
          reaped = true
          break
        end
      end
    end
    expect(reaped, "mkvmerge child (pid #{mux_pid}) stayed alive after merge.abort on closed stdout")
  ensure
    eof_client.close rescue nil
    if mux_pid
      Process.kill("KILL", mux_pid) rescue nil
    end
  end
end

scenario "SIGTERM on mkvtoolnix-core serve stops an active mux without orphaning mkvmerge" do |_c, tmp_dir|
  pid_file = File.join(tmp_dir, "term-mux.pid")
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #pid #{pid_file}
    #exit 0
    #GUI#progress 0%
    #sleep 30
    #GUI#progress 100%
  SCRIPT

  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
    "MTXCORE_FAKE_MUX_SCRIPT"    => File.join(tmp_dir, "mux.script"),
    "MTXCORE_FAKE_CASE_DIR"      => tmp_dir,
    "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
  }

  in_r, in_w = IO.pipe
  out_r, out_w = IO.pipe
  core_pid = Process.spawn(env, CORE, "serve", chdir: tmp_dir, in: in_r, out: out_w, err: File::NULL, pgroup: true)
  in_r.close
  out_w.close

  send_msg = lambda do |obj|
    payload = JSON.generate(obj)
    in_w.write("Content-Length: #{payload.bytesize}\r\n\r\n#{payload}")
    in_w.flush
  end

  mux_pid = nil
  begin
    cfg_path = fixture(tmp_dir, "input.mtxcfg")
    destination = JSON.parse(File.read(cfg_path)).fetch("global").fetch("destination")
    send_msg.call("jsonrpc" => "2.0", "id" => 1, "method" => "merge.open", "params" => { "path" => cfg_path })
    send_msg.call("jsonrpc" => "2.0", "id" => 2, "method" => "merge.run", "params" => {})

    mux_pid = Timeout.timeout(5) do
      loop do
        if File.file?(pid_file)
          text = File.read(pid_file).strip
          break Integer(text, 10) unless text.empty?
        end
        sleep 0.02
      end
    end

    Process.kill(0, mux_pid)
    # Signal only the core PID (not the process group) while stdin stays open.
    Process.kill("TERM", core_pid)

    Timeout.timeout(5) do
      loop do
        reaped, _st = Process.waitpid2(core_pid, Process::WNOHANG)
        break if reaped
        sleep 0.02
      end
    end

    mux_reaped = false
    Timeout.timeout(5) do
      loop do
        begin
          Process.kill(0, mux_pid)
          sleep 0.02
        rescue Errno::ESRCH
          mux_reaped = true
          break
        end
      end
    end
    expect(mux_reaped, "mkvmerge child (pid #{mux_pid}) was orphaned after SIGTERM to core")
    expect(!File.exist?(destination), "SIGTERM mux left destination #{destination}")
    litter = Dir.glob(File.join(tmp_dir, ".mkvtoolnix-core-*"))
    expect(litter.empty?, "SIGTERM mux leaked staging dir(s): #{litter.inspect}")
  ensure
    in_w.close unless in_w.closed?
    out_r.close unless out_r.closed?
    Process.kill("KILL", -core_pid) rescue nil
    Process.waitpid(core_pid) rescue nil
    Process.kill("KILL", mux_pid) rescue nil if mux_pid
  end
end

scenario "failed atomic save preserves existing project and cleans up metadata staging dirs" do |c, tmp_dir|
  save_dir = File.join(tmp_dir, "save_target")
  FileUtils.mkdir_p(save_dir, mode: 0o700)
  project_path = File.join(save_dir, "project.mtxcfg")

  chap_src = File.join(tmp_dir, "chap_src.txt")
  File.write(chap_src, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Init\n")
  chap_edit1 = File.join(tmp_dir, "chap_edit1.txt")
  File.write(chap_edit1, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=A\n")
  chap_edit2 = File.join(tmp_dir, "chap_edit2.txt")
  File.write(chap_edit2, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=B\n")

  mkv = bare_mkv(tmp_dir, "SaveSource.mkv", 1, [ "--chapters", chap_src ])
  state = c.result("merge.new", "paths" => [ mkv ])
  chap_row = state["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_row, "expected chapters track in #{state.inspect}")

  c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => chap_edit1)
  c.result("merge.save", "path" => project_path, "persistMetadata" => true)
  expect(File.file?(project_path), "initial merge.save did not create #{project_path}")
  original_bytes = File.binread(project_path)
  original_dirs = Dir.glob(File.join(save_dir, "mkvtoolnix-metadata-*")).sort
  expect(!original_dirs.empty?, "expected persisted metadata dir beside #{project_path}")

  # Check A: unwritable destination directory fails cleanly without clobbering or leaking.
  unless Process.euid.zero?
    c.result("merge.set", "key" => "title", "value" => "Should Not Overwrite")
    c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => chap_edit2)
    File.chmod(0o500, save_dir)
    begin
      reply = c.call("merge.save", "path" => project_path, "persistMetadata" => true)
      expect(reply["error"], "expected merge.save to fail on read-only dir, got #{reply.inspect}")
      expect(File.binread(project_path) == original_bytes, "project file mutated on read-only save failure")
      expect(Dir.glob(File.join(save_dir, "mkvtoolnix-metadata-*")).sort == original_dirs,
             "leaked metadata dir on read-only failure")
    ensure
      File.chmod(0o700, save_dir)
    end
  end

  # Check B: mid-write EFBIG via RLIMIT_FSIZE=128 (metadata copy is 39 bytes < 128; .mtxcfg write exceeds 128).
  unless Gem.win_platform?
    rlimit_env = {
      "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
      "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
      "MTXCORE_TEST_MODE"          => "1",
      "MTXCORE_FAKE_MUX_SCRIPT"    => File.join(tmp_dir, "mux.script"),
      "MTXCORE_FAKE_CASE_DIR"      => tmp_dir,
      "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
    }
    py_exec = "import os, resource, signal, sys; " \
              "signal.signal(signal.SIGXFSZ, signal.SIG_IGN); " \
              "resource.setrlimit(resource.RLIMIT_FSIZE, (128, 128)); " \
              "os.execv(sys.argv[1], sys.argv[1:])"
    limited = Client.new([ "python3", "-c", py_exec, CORE, "serve" ], tmp_dir, rlimit_env)
    begin
      reopened = limited.result("merge.open", "path" => project_path)
      reopened_chap = reopened["tracks"].find { |t| t["type"] == "chapters" }
      expect(reopened_chap, "expected chapters track after reopen")
      limited.result("merge.set", "key" => "title", "value" => "Mid Write Failure")
      limited.result("merge.replaceMetadata", "track" => reopened_chap["id"], "path" => chap_edit2)

      reply = limited.call("merge.save", "path" => project_path, "persistMetadata" => true)
      expect(reply["error"], "expected merge.save to fail under RLIMIT_FSIZE=128, got #{reply.inspect}")
      expect(File.binread(project_path) == original_bytes, "project file corrupted after EFBIG failure")
      expect(Dir.glob(File.join(save_dir, "project.mtxcfg.*")).empty?,
             "stray QSaveFile temp file left behind after EFBIG")
      expect(Dir.glob(File.join(save_dir, "mkvtoolnix-metadata-*")).sort == original_dirs,
             "leaked metadata staging dir after EFBIG failure")
    ensure
      limited.close
    end
  end
end

scenario "missing inputs report missing completeness and block muxing; stderr and overwrite prechecks fail cleanly" do |c, tmp_dir|
  whole = bare_mkv(tmp_dir, "Whole.mkv", 2)
  dest = File.join(tmp_dir, "out.mkv")
  c.result("merge.new", "paths" => [whole])
  c.result("merge.set", "key" => "destination", "value" => dest)

  proj = File.join(tmp_dir, "missing.mtxcfg")
  c.result("merge.save", "path" => proj)
  File.delete(whole)

  reopened = c.result("merge.open", "path" => proj)
  file = reopened["files"].first
  expect(file["completeness"] == "missing", "expected missing completeness, got #{file['completeness'].inspect}")
  expect(file["stale"] == false, "missing file should not be flagged stale: #{file.inspect}")

  err = c.call("merge.run")["error"]
  expect(err && err["message"].include?("does not exist"), "expected missing input error, got #{err.inspect}")

  # Non-MKV file is skipped cleanly by merge.measure.
  wav = write_wav(File.join(tmp_dir, "Tone.wav"), 4_800)
  c.result("merge.new", "paths" => [wav])
  c.result("merge.set", "key" => "destination", "value" => dest)
  expect(c.result("merge.measure")["started"].empty?, "expected merge.measure to skip non-Matroska files")

  # Existing unapproved destination rejects before running mkvmerge, and stderr-only crash surfaces in mux log.
  marker = File.join(tmp_dir, "fake-ran.flag")
  fake_bin = File.join(tmp_dir, "mkvmerge")
  File.write(fake_bin, <<~RUBY)
    #!/usr/bin/env ruby
    File.write(#{marker.inspect}, "ran")
    $stderr.puts "fatal stderr diagnostic"
    exit 2
  RUBY
  File.chmod(0o755, fake_bin)
  File.write(dest, "existing")
  c.result("merge.run", "overwrite" => false)
  line = c.wait_for_notification("merge.line") { |params| params["kind"] == "error" }["params"]["text"]
  finished = c.wait_for_notification("merge.finished")["params"]
  expect(finished["status"] == "failed", "expected failed status, got #{finished.inspect}")
  expect(line.include?("already exists"), "expected overwrite error, got #{line.inspect}")
  expect(!File.exist?(marker), "pre-mux check should block running mkvmerge before staging")

  File.delete(dest)
  c.result("merge.run", "overwrite" => false)
  err_line = c.wait_for_notification("merge.line") { |params| params["kind"] == "error" }["params"]["text"]
  finished2 = c.wait_for_notification("merge.finished")["params"]
  expect(finished2["status"] == "failed", "expected failed status, got #{finished2.inspect}")
  expect(err_line.include?("fatal stderr diagnostic"), "expected captured stderr in error line, got #{err_line.inspect}")
end

scenario "sibling mtxcfg preserves shared metadata dir and encoded tracks persist edited tags after closing original" do |c, tmp_dir|
  scratch = File.join(tmp_dir, "scratch")
  FileUtils.mkdir_p(scratch)
  chapters = write_chapters_xml(File.join(scratch, "chapters.xml"))
  tags = File.join(scratch, "tags.xml")
  File.write(tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>TrackTag</String></Simple></Tag></Tags>")
  wav = write_wav(File.join(tmp_dir, "audio.wav"), 4_800)
  encoded_mka = bare_mkv(tmp_dir, "reencoded.mka", 1)
  src_mkv = bare_mkv(tmp_dir, "src.mkv", 2, ["--chapters", chapters])

  # Re-encoded track inherits edited tags and persists them even after closing the original file.
  state = c.result("merge.new", "paths" => [src_mkv])
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  chap_row = state["tracks"].find { |t| t["type"] == "chapters" }
  expect(audio && chap_row, "expected audio and chapters rows")

  c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => chapters)
  proj_a = File.join(tmp_dir, "a.mtxcfg")
  proj_b = File.join(tmp_dir, "b.mtxcfg")
  c.result("merge.save", "path" => proj_a, "persistMetadata" => true)
  opened_a = c.result("merge.open", "path" => proj_a)
  chap_a = opened_a["tracks"].find { |t| t["type"] == "chapters" }
  c.result("merge.save", "path" => proj_b, "persistMetadata" => true)
  opened_b_before = c.result("merge.open", "path" => proj_b)
  chap_b_before = opened_b_before["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_a && chap_b_before && chap_a["replacement"] == chap_b_before["replacement"],
         "expected proj_a and proj_b to share exact managed chapter path before overwriting proj_a")

  # Overwrite proj_a from a clean session with no metadata overrides; proj_b's metadata dir must survive!
  c.result("merge.new", "paths" => [wav])
  c.result("merge.save", "path" => proj_a, "persistMetadata" => true)

  reopened_b = c.result("merge.open", "path" => proj_b)
  reopened_chap = reopened_b["tracks"].find { |t| t["type"] == "chapters" }
  expect(reopened_chap && reopened_chap["overridden"] && File.file?(reopened_chap["replacement"]),
         "sibling mtxcfg metadata dir was deleted when overwriting proj_a: #{reopened_chap.inspect}")

  # Verify encoded track tag persistence when original file is closed:
  src_tags = File.join(tmp_dir, "tagged.mka")
  system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", src_tags, "--tags", "0:#{tags}", wav, out: File::NULL, err: File::NULL) || raise("mux tagged.mka failed")
  s2 = c.result("merge.new", "paths" => [src_tags])
  f_orig = s2["files"].first["id"]
  t_orig = s2["tracks"].find { |t| t["type"] == "audio" }
  t_tags = s2["tracks"].find { |t| t["type"] == "tags" }
  c.result("merge.replaceMetadata", "track" => t_tags["id"], "path" => tags)
  c.result("merge.installEncodedTrack", "track" => t_orig["id"], "path" => encoded_mka)
  s_after_close = c.result("merge.removeFiles", "files" => [f_orig])
  enc_proj = File.join(tmp_dir, "enc_tags.mtxcfg")
  c.result("merge.save", "path" => enc_proj, "persistMetadata" => true)
  FileUtils.rm_rf(scratch)

  re_enc = c.result("merge.open", "path" => enc_proj)
  re_audio = re_enc["tracks"].find { |t| t["type"] == "audio" }
  expect(re_audio && File.file?(re_audio["tags"]),
         "encoded audio track kept ephemeral scratch tag path after save: #{re_audio.inspect}")
  expect(!s_after_close["tracks"].empty?, "expected encoded track to remain after closing original")
end

scenario "overwriting saved project in process 1 preserves open chapter edit in process 2 and missing reused assets refuse cleanly" do |c1, tmp_dir|
  scratch = File.join(tmp_dir, "scratch")
  elsewhere = File.join(tmp_dir, "elsewhere")
  FileUtils.mkdir_p(scratch)
  FileUtils.mkdir_p(elsewhere)
  chapters = write_chapters_xml(File.join(scratch, "chapters.xml"))
  expected_chapters = File.read(chapters)
  src_mkv = bare_mkv(tmp_dir, "src.mkv", 2, ["--chapters", chapters])
  wav = write_wav(File.join(tmp_dir, "plain.wav"), 4_800)

  s1 = c1.result("merge.new", "paths" => [src_mkv])
  chap_row = s1["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_row, "expected chapters row")
  c1.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => chapters)

  proj_a = File.join(tmp_dir, "a.mtxcfg")
  c1.result("merge.save", "path" => proj_a, "persistMetadata" => true)
  FileUtils.rm_rf(scratch)

  c2 = start_client(tmp_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs2.ini"))
  begin
    opened2 = c2.result("merge.open", "path" => proj_a)
    chap2 = opened2["tracks"].find { |t| t["type"] == "chapters" }
    expect(chap2 && chap2["overridden"] && File.file?(chap2["replacement"]),
           "process 2 did not load managed chapter asset: #{chap2.inspect}")

    # Process 1 overwrites proj_a with a clean project containing no overrides.
    c1.result("merge.new", "paths" => [wav])
    c1.result("merge.save", "path" => proj_a, "persistMetadata" => true)

    # Process 2 saves both beside proj_a and in another directory; both must succeed and preserve chapter text.
    proj_beside = File.join(tmp_dir, "beside.mtxcfg")
    proj_other = File.join(elsewhere, "other.mtxcfg")
    c2.result("merge.save", "path" => proj_beside, "persistMetadata" => true)
    c2.result("merge.save", "path" => proj_other, "persistMetadata" => true)

    for saved_copy in [proj_beside, proj_other]
      re = c2.result("merge.open", "path" => saved_copy)
      rc = re["tracks"].find { |t| t["type"] == "chapters" }
      expect(rc && rc["overridden"] && File.file?(rc["replacement"]),
             "missing replacement after reopening #{saved_copy}: #{rc.inspect}")
      expect(File.read(rc["replacement"]) == expected_chapters,
             "chapter contents drifted in #{saved_copy}")
    end

    # Removing a managed chapter file before saving over an existing target refuses cleanly without altering target bytes.
    c2.result("merge.open", "path" => proj_beside)
    missing_asset = c2.result("merge.state")["tracks"].find { |t| t["type"] == "chapters" }["replacement"]
    expect(File.file?(missing_asset), "expected managed chapter asset before deletion")
    File.delete(missing_asset)

    sentinel_bytes = "{\"sentinel\":\"unchanged\"}\n".b
    File.binwrite(proj_other, sentinel_bytes)
    same_dir_target = File.join(tmp_dir, "target_same_dir.mtxcfg")
    File.binwrite(same_dir_target, sentinel_bytes)

    refused_same = c2.call("merge.save", "path" => same_dir_target, "persistMetadata" => true)
    expect(refused_same["error"], "expected missing reused asset refusal in same directory")
    expect(File.binread(same_dir_target) == sentinel_bytes,
           "failed save altered existing same-dir target bytes")

    refused_other = c2.call("merge.save", "path" => proj_other, "persistMetadata" => true)
    expect(refused_other["error"], "expected missing reused asset refusal in other directory")
    expect(File.binread(proj_other) == sentinel_bytes,
           "failed save altered existing other-dir target bytes")
  ensure
    c2&.close
  end
end

scenario "merge.extract extracts SRT and ASS tracks from Matroska and merge.addFiles supports select: false" do |c, tmp_dir|
  srt_in = File.join(tmp_dir, "dialogue.srt")
  File.write(srt_in, "1\n00:00:01,000 --> 00:00:02,500\nHello world\n\n")
  ass_in = File.join(tmp_dir, "styled.ass")
  File.write(ass_in, <<~ASS)
    [Script Info]
    ScriptType: v4.00+

    [V4+ Styles]
    Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
    Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1

    [Events]
    Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
    Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Line from ASS
  ASS

  src_mkv = bare_mkv(tmp_dir, "WithSubs.mkv", 1, [
    "--language", "0:eng", srt_in,
    "--language", "0:jpn", ass_in,
  ])

  state = c.result("merge.new", "paths" => [src_mkv])
  subs = state["tracks"].select { |t| t["type"] == "subtitles" }
  expect(subs.length == 2, "expected 2 subtitle tracks, got #{subs.inspect}")
  srt_track = subs.find { |t| t["codec"].include?("SRT") }
  ass_track = subs.find { |t| t["codec"].include?("SubStationAlpha") }
  expect(srt_track && ass_track, "expected SRT and ASS tracks, got #{subs.inspect}")
  expect(srt_track["extractableExtension"] == "srt", "expected srt extractableExtension, got #{srt_track.inspect}")
  expect(ass_track["extractableExtension"] == "ass", "expected ass extractableExtension, got #{ass_track.inspect}")

  out_srt = File.join(tmp_dir, "WithSubs.en.srt")
  started = c.result("merge.extract", "track" => srt_track["id"], "path" => out_srt)
  expect(started["started"] == true, "expected started: true, got #{started.inspect}")
  finished = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished["status"] == "ok", "expected ok SRT extraction, got #{finished.inspect}")
  expect(File.expand_path(finished["path"]) == File.expand_path(out_srt), "unexpected finished path: #{finished.inspect}")
  expect(File.read(out_srt).include?("Hello world"), "extracted SRT missing dialogue: #{File.read(out_srt).inspect}")
  expect(c.result("merge.state")["extracting"] == false, "extracting flag should clear after completion")

  progress = c.notifications.select { |n| n["method"] == "merge.extractProgress" }.map { |n| n["params"]["percent"] }
  expect(!progress.empty?, "expected merge.extractProgress notifications")

  out_ass = File.join(tmp_dir, "WithSubs.ja.ass")
  c.result("merge.extract", "track" => ass_track["id"], "path" => out_ass)
  finished_ass = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished_ass["status"] == "ok", "expected ok ASS extraction, got #{finished_ass.inspect}")
  expect(File.read(out_ass).include?("Line from ASS"), "extracted ASS missing dialogue")

  added = c.result("merge.addFiles", "paths" => [out_srt], "select" => false)
  added_sub = added["tracks"].select { |t| t["type"] == "subtitles" }.last
  expect(added_sub && added_sub["copy"] == false, "addFiles { select: false } should leave new tracks unselected: #{added_sub.inspect}")
  expect(added["undo"]["can"] == true, "expected undoable addFiles")

  undone = c.result("merge.undo")
  expect(undone["files"].length == 1, "expected undo to remove added subtitle file in one step")
end

scenario "merge.extract enforces subtitle overwrite, source protection, validation, and idle abort" do |c, tmp_dir|
  srt_in = File.join(tmp_dir, "sub.srt")
  File.write(srt_in, "1\n00:00:00,500 --> 00:00:01,500\nOriginal\n\n")
  src_mkv = bare_mkv(tmp_dir, "Guard.mkv", 1, ["--language", "0:eng", srt_in])
  second_mkv = bare_mkv(tmp_dir, "Guard2.mkv", 1, ["--language", "0:eng", srt_in])

  state = c.result("merge.new", "paths" => [src_mkv, second_mkv, srt_in])
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  mkv_sub = state["tracks"].find { |t| t["type"] == "subtitles" && t["file"] == state["files"][0]["id"] }
  standalone_sub = state["tracks"].find { |t| t["type"] == "subtitles" && t["file"] == state["files"][2]["id"] }
  expect(audio && mkv_sub && standalone_sub, "expected audio, mkv sub, and standalone sub rows")
  expect(!audio.key?("extractableExtension"), "audio track must omit extractableExtension: #{audio.inspect}")
  expect(mkv_sub["extractableExtension"] == "srt", "mkv subtitle must report extractableExtension=srt: #{mkv_sub.inspect}")
  expect(!standalone_sub.key?("extractableExtension"), "standalone subtitle must omit extractableExtension: #{standalone_sub.inspect}")

  bad_id = c.call("merge.extract", "track" => "track-999999", "path" => File.join(tmp_dir, "x.srt"))
  expect(bad_id.dig("error", "code") == -32001, "expected UnknownObject for missing track: #{bad_id.inspect}")

  bad_type = c.call("merge.extract", "track" => audio["id"], "path" => File.join(tmp_dir, "x.srt"))
  expect(bad_type["error"], "expected error for audio track extraction")

  bad_standalone = c.call("merge.extract", "track" => standalone_sub["id"], "path" => File.join(tmp_dir, "x.srt"))
  expect(bad_standalone["error"], "expected error for standalone SRT track extraction")

  bad_source = c.call("merge.extract", "track" => mkv_sub["id"], "path" => srt_in, "overwrite" => true)
  expect(bad_source["error"], "expected source protection even with overwrite: true")
  expect(File.read(srt_in).include?("Original"), "source file must remain untouched")

  idle_abort = c.call("merge.abortExtract")
  expect(idle_abort["error"], "expected error when aborting idle extraction")

  # Appended track cannot be extracted individually
  c.result("merge.new", "paths" => [src_mkv])
  appended_state = c.result("merge.appendFiles", "paths" => [second_mkv], "target" => c.result("merge.state")["files"][0]["id"])
  appended_sub = appended_state["tracks"].find { |t| t["type"] == "subtitles" && t["appended"] == true }
  mkv_sub = appended_state["tracks"].find { |t| t["type"] == "subtitles" && t["appended"] == false }
  expect(appended_sub && mkv_sub, "expected regular and appended subtitle rows")
  expect(!appended_sub.key?("extractableExtension"), "appended subtitle must omit extractableExtension: #{appended_sub.inspect}")
  bad_appended = c.call("merge.extract", "track" => appended_sub["id"], "path" => File.join(tmp_dir, "app.srt"))
  expect(bad_appended["error"], "expected error for appended subtitle track")

  existing = File.join(tmp_dir, "existing.srt")
  File.write(existing, "sentinel\n")
  refused_overwrite = c.call("merge.extract", "track" => mkv_sub["id"], "path" => existing)
  expect(refused_overwrite["error"], "expected error when destination exists and overwrite is false")
  expect(File.read(existing) == "sentinel\n", "existing destination modified on refused overwrite")

  c.result("merge.extract", "track" => mkv_sub["id"], "path" => existing, "overwrite" => true)
  finished = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished["status"] == "ok", "expected overwrite extraction ok, got #{finished.inspect}")
  expect(File.read(existing).include?("Original"), "expected overwritten SRT content")
end

scenario "merge.extract extracts Timed Text from MP4 via mkvmerge bridge" do |c, tmp_dir|
  ffmpeg = `which ffmpeg`.strip
  raise SkipScenario, "ffmpeg not found on PATH" if ffmpeg.empty?

  srt_in = File.join(tmp_dir, "mp4_sub.srt")
  File.write(srt_in, "1\n00:00:00,200 --> 00:00:00,800\nBridge OK\n\n")
  mp4_in = File.join(tmp_dir, "Bridge.mp4")
  _out, err, st = Open3.capture3(
    ffmpeg, "-y", "-f", "lavfi", "-i", "color=c=black:s=16x16:d=1",
    "-i", srt_in, "-c:v", "mpeg4", "-c:s", "mov_text", mp4_in
  )
  raise SkipScenario, "ffmpeg mov_text build failed: #{err}" unless st.success? && File.file?(mp4_in)

  state = c.result("merge.new", "paths" => [mp4_in])
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub, "expected Timed Text track in MP4: #{state['tracks'].inspect}")
  expect(sub["extractableExtension"] == "srt", "MP4 Timed Text must report extractableExtension=srt: #{sub.inspect}")

  out_srt = File.join(tmp_dir, "Bridge.srt")
  c.result("merge.extract", "track" => sub["id"], "path" => out_srt)
  finished = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished["status"] == "ok", "expected MP4 subtitle extraction ok, got #{finished.inspect}")
  expect(File.read(out_srt).include?("Bridge OK"), "extracted MP4 SRT missing dialogue: #{File.read(out_srt).inspect}")
end

scenario "installEncodedTrack compensates residual Matroska start offset and composes with user delay" do |c, tmp_dir|
  wav_zero = File.join(tmp_dir, "zero.wav")
  write_wav(wav_zero, 4_800)
  src_2s = File.join(tmp_dir, "audio_2s.mka")
  system(MKVMERGE, "-q", "-o", src_2s, "--sync", "0:2000", wav_zero)
  raise "mkvmerge failed to create audio_2s.mka" unless $?.success?

  repl_zero = File.join(tmp_dir, "repl_zero.mka")
  system(MKVMERGE, "-q", "-o", repl_zero, wav_zero)
  raise "mkvmerge failed to create repl_zero.mka" unless $?.success?

  # 1. Empty original delay picks up the +2000 ms source offset delta.
  state = c.result("merge.new", "paths" => [ src_2s ])
  orig = state["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  installed = c.result("merge.installEncodedTrack", "track" => orig, "path" => repl_zero)
  rep = installed["state"]["tracks"].find { |t| t["id"] == installed["track"] }
  expect(rep["delay"] == "2000", "expected delay 2000 for 2s->0s replacement, got #{rep.inspect}")

  undone = c.result("merge.undo")
  expect(undone["tracks"].find { |t| t["id"] == orig }["delay"] == "", "undo disturbed original delay")
  redone = c.result("merge.redo")
  expect(redone["tracks"].find { |t| t["id"] == installed["track"] }["delay"] == "2000", "redo lost compensated delay")

  # 2. Existing user delay (+500 ms) composes with +2000 ms source delta => 2500 ms in final mux.
  c.result("merge.undo")
  c.result("merge.setTrack", "tracks" => [ orig ], "props" => { "delay" => "500" })
  installed_delayed = c.result("merge.installEncodedTrack", "track" => orig, "path" => repl_zero)
  rep_delayed = installed_delayed["state"]["tracks"].find { |t| t["id"] == installed_delayed["track"] }
  expect(rep_delayed["delay"] == "2500", "expected delay 2500 (500 + 2000), got #{rep_delayed.inspect}")

  out_mkv = File.join(tmp_dir, "muxed_sync.mka")
  c.result("merge.set", "key" => "destination", "value" => out_mkv)
  c.result("merge.run", "overwrite" => true)
  finished = c.wait_for_notification("merge.finished")["params"]
  expect(finished["status"] == "ok", "mux failed: #{finished.inspect}")

  probed = JSON.parse(Open3.capture2(MKVMERGE, "-J", out_mkv).first)
  min_ts = probed["tracks"].find { |t| t["type"] == "audio" }.dig("properties", "minimum_timestamp")
  expect(min_ts && (min_ts - 2_500_000_000).abs <= 5_000_000,
         "expected final audio minimum_timestamp near 2.5s, got #{min_ts.inspect}")

  # 3. Valid pair delay = "500", stretchBy = "2": original mux and replacement mux both start at ~4.500 s.
  c.result("merge.new", "paths" => [ src_2s ])
  orig = c.result("merge.state")["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  c.result("merge.setTrack", "tracks" => [ orig ], "props" => { "delay" => "500", "stretchBy" => "2" })
  out_stretched_orig = File.join(tmp_dir, "muxed_stretched_orig.mka")
  c.result("merge.set", "key" => "destination", "value" => out_stretched_orig)
  c.result("merge.run", "overwrite" => true)
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "stretched original mux failed")
  probed_orig = JSON.parse(Open3.capture2(MKVMERGE, "-J", out_stretched_orig).first)
  min_orig = probed_orig["tracks"].find { |t| t["type"] == "audio" }.dig("properties", "minimum_timestamp")
  expect(min_orig && (min_orig - 4_500_000_000).abs <= 5_000_000,
         "expected original stretched minimum_timestamp near 4.5s, got #{min_orig.inspect}")

  installed_stretched = c.result("merge.installEncodedTrack", "track" => orig, "path" => repl_zero)
  rep_stretched = installed_stretched["state"]["tracks"].find { |t| t["id"] == installed_stretched["track"] }
  expect(rep_stretched["delay"] == "4500" && rep_stretched["stretchBy"] == "2",
         "expected composed delay 4500 with stretchBy 2, got #{rep_stretched.inspect}")
  out_stretched_repl = File.join(tmp_dir, "muxed_stretched_repl.mka")
  c.result("merge.set", "key" => "destination", "value" => out_stretched_repl)
  c.result("merge.run", "overwrite" => true)
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "stretched replacement mux failed")
  probed_repl = JSON.parse(Open3.capture2(MKVMERGE, "-J", out_stretched_repl).first)
  min_repl = probed_repl["tracks"].find { |t| t["type"] == "audio" }.dig("properties", "minimum_timestamp")
  expect(min_repl && (min_repl - 4_500_000_000).abs <= 5_000_000,
         "expected replacement stretched minimum_timestamp near 4.5s, got #{min_repl.inspect}")

  # 4. Special delay = "reset" preserves "reset" across installEncodedTrack, and rejects combination with stretchBy.
  c.result("merge.new", "paths" => [ src_2s ])
  orig = c.result("merge.state")["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  c.result("merge.setTrack", "tracks" => [ orig ], "props" => { "delay" => "reset" })
  combo_err = c.call("merge.setTrack", "tracks" => [ orig ], "props" => { "stretchBy" => "2" })["error"]
  expect(combo_err && combo_err["code"] == -32602, "expected reset + stretchBy refusal, got #{combo_err.inspect}")
  installed_reset = c.result("merge.installEncodedTrack", "track" => orig, "path" => repl_zero)
  rep_reset = installed_reset["state"]["tracks"].find { |t| t["id"] == installed_reset["track"] }
  expect(rep_reset["delay"] == "reset", "expected delay reset preserved, got #{rep_reset.inspect}")

  # 5. Malformed delay / stretchBy / chapter timing edits refuse atomically without changing state or undo.
  c.result("merge.new", "paths" => [ src_2s ])
  orig = c.result("merge.state")["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  before_err = c.result("merge.state")
  err_ms = c.call("merge.setTrack", "tracks" => [ orig ], "props" => { "delay" => "-150ms" })["error"]
  expect(err_ms && err_ms["code"] == -32602, "expected -150ms refusal, got #{err_ms.inspect}")
  err_combined = c.call("merge.setTrack", "tracks" => [ orig ], "props" => { "delay" => "500,2" })["error"]
  expect(err_combined && err_combined["code"] == -32602 && err_combined["message"].include?("stretchBy"),
         "expected combined sync error pointing to stretchBy, got #{err_combined.inspect}")
  %w[ 0 1/0 2x ].each do |bad_stretch|
    err_s = c.call("merge.setTrack", "tracks" => [ orig ], "props" => { "stretchBy" => bad_stretch })["error"]
    expect(err_s && err_s["code"] == -32602, "expected invalid stretchBy #{bad_stretch.inspect} refusal, got #{err_s.inspect}")
  end
  mixed_err = c.call("merge.setTrack", "tracks" => [ orig ], "props" => { "name" => "ShouldNotStick", "delay" => "-150ms" })["error"]
  expect(mixed_err && mixed_err["code"] == -32602, "expected mixed batch refusal, got #{mixed_err.inspect}")
  after_err = c.result("merge.state")
  expect(after_err["tracks"] == before_err["tracks"] && after_err["undo"] == before_err["undo"],
         "invalid mixed edit mutated track state or undo: #{after_err.inspect}")

  [ [ "chapter-delay", "-150ms" ], [ "chapter-delay", "500,2" ], [ "chapter-stretch-by", "0" ], [ "chapter-stretch-by", "1/0" ] ].each do |k, v|
    chap_err = c.call("merge.set", "key" => k, "value" => v)["error"]
    expect(chap_err && chap_err["code"] == -32602, "expected invalid #{k}=#{v.inspect} refusal, got #{chap_err.inspect}")
  end

  # 6. Legacy .mtxcfg with unparseable combined delay refuses installEncodedTrack before installing replacement.
  legacy_cfg = File.join(tmp_dir, "legacy_combined_delay.mtxcfg")
  c.result("merge.save", "path" => legacy_cfg, "persistMetadata" => false)
  legacy_json = JSON.parse(File.read(legacy_cfg))
  legacy_json["input"]["files"]["0"]["tracks"]["0"]["delay"] = "500,2"
  File.write(legacy_cfg, JSON.generate(legacy_json))
  opened_legacy = c.result("merge.open", "path" => legacy_cfg)
  legacy_orig = opened_legacy["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  legacy_err = c.call("merge.installEncodedTrack", "track" => legacy_orig, "path" => repl_zero)["error"]
  expect(legacy_err && legacy_err["code"] == -32602 && legacy_err["message"].include?("stretchBy"),
         "expected legacy invalid timing refusal before installEncodedTrack, got #{legacy_err.inspect}")
  after_legacy = c.result("merge.state")
  expect(after_legacy["tracks"] == opened_legacy["tracks"] && after_legacy["undo"] == opened_legacy["undo"],
         "failed installEncodedTrack mutated state or undo: #{after_legacy.inspect}")

  # 7. Compensate a replacement that starts later than its source (0 ms + 500 ms -> 2000 ms => -1500 ms net).
  st_rev = c.result("merge.new", "paths" => [ repl_zero ])
  oid_rev = st_rev["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  c.result("merge.setTrack", "tracks" => [ oid_rev ], "props" => { "delay" => "500" })
  inst_rev = c.result("merge.installEncodedTrack", "track" => oid_rev, "path" => src_2s)
  row_rev = inst_rev["state"]["tracks"].find { |t| t["id"] == inst_rev["track"] }
  probe_rev = run_mux_and_verify(c, File.join(tmp_dir, "reverse.mka"))
  audio_rev = probe_rev["tracks"].select { |t| t["type"] == "audio" }
  ts_rev = audio_rev.first&.dig("properties", "minimum_timestamp")
  expect(audio_rev.size == 1 && ts_rev && (ts_rev - 500_000_000).abs <= 5_000_000,
         "late replacement should start at 500 ms, got #{ts_rev.inspect} ns")
  expect(row_rev["delay"] == "-1500", "expected -1500 ms delay, got #{row_rev.inspect}")
end

scenario "installEncodedTrack preserves unchecked and overridden track tags and verifies final muxed tags" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  orig_tags_xml = File.join(tmp_dir, "orig.xml")
  repl_tags_xml = File.join(tmp_dir, "repl.xml")
  edited_tags_xml = File.join(tmp_dir, "edited.xml")
  File.write(orig_tags_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>OriginalArtist</String></Simple></Tag></Tags>")
  File.write(repl_tags_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>OriginalArtist</String></Simple></Tag></Tags>")
  File.write(edited_tags_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>EditedArtist</String></Simple></Tag></Tags>")

  src_mka = File.join(tmp_dir, "src_tagged.mka")
  repl_mka = File.join(tmp_dir, "repl_tagged.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", src_mka, "--tags", "0:#{orig_tags_xml}", wav), "could not build src_tagged.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", repl_mka, "--tags", "0:#{repl_tags_xml}", wav), "could not build repl_tagged.mka")

  # Sub-case A: unchecked original Tags row keeps replacement Tags row unchecked and omits ARTIST from mux.
  state = c.result("merge.new", "paths" => [ src_mka ])
  orig_audio = state["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  orig_tags = state["tracks"].find { |t| t["type"] == "tags" }.fetch("id")
  c.result("merge.setCopy", "tracks" => [ orig_tags ], "copy" => false)

  installed = c.result("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)
  repl_audio = installed["track"]
  repl_file = installed["state"]["tracks"].find { |t| t["id"] == repl_audio }.fetch("file")
  repl_tags_row = installed["state"]["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file }
  expect(repl_tags_row && repl_tags_row["copy"] == false,
         "replacement tags row should inherit unchecked state, got #{repl_tags_row.inspect}")

  xml_unchecked = mux_and_extract_tags(c, File.join(tmp_dir, "muxed_unchecked.mka"))
  expect(!xml_unchecked.include?("ARTIST") && !xml_unchecked.include?("OriginalArtist"),
         "unchecked track tags leaked ARTIST into final mux:\n#{xml_unchecked}")

  # Undo `mux_and_extract_tags`'s destination edit, then undo `installEncodedTrack`.
  c.result("merge.undo")
  undone = c.result("merge.undo")
  expect(undone["tracks"].none? { |t| t["id"] == repl_audio }, "undo did not remove replacement track")
  expect(undone["tracks"].find { |t| t["id"] == orig_tags }["copy"] == false, "undo lost original unchecked tags")

  # Sub-case B: replaced XML tags on original track carry over to replacement tags row and final mux.
  c.result("merge.replaceMetadata", "track" => orig_tags, "path" => edited_tags_xml)
  installed_edited = c.result("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)
  repl_file_b = installed_edited["state"]["tracks"].find { |t| t["id"] == installed_edited["track"] }.fetch("file")
  repl_tags_b = installed_edited["state"]["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file_b }
  expect(repl_tags_b && repl_tags_b["overridden"] == true && repl_tags_b["copy"] == true && repl_tags_b["replacement"] == edited_tags_xml,
         "replacement tags row lost edited replacement: #{repl_tags_b.inspect}")

  xml_edited = mux_and_extract_tags(c, File.join(tmp_dir, "muxed_edited.mka"))
  expect(xml_edited.include?("EditedArtist") && !xml_edited.include?("OriginalArtist"),
         "expected EditedArtist and no OriginalArtist in final mux:\n#{xml_edited}")

  # Undo `mux_and_extract_tags`'s destination edit, then undo/redo `installEncodedTrack`.
  c.result("merge.undo")
  c.result("merge.undo")
  redone = c.result("merge.redo")
  repl_tags_redo = redone["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file_b }
  expect(repl_tags_redo && repl_tags_redo["overridden"] == true && repl_tags_redo["copy"] == true,
         "redo lost replacement tags override: #{repl_tags_redo.inspect}")
end

scenario "pending jobs in the queue reserve unique destination file names" do |c, tmp_dir|
  media_dir = File.join(tmp_dir, "media")
  FileUtils.mkdir_p(media_dir)
  src = bare_mkv(media_dir, "picture.mka", 1)

  # Queue job 1 before any output file exists on disk.
  state1 = c.result("merge.new", "paths" => [ src ])
  dest1 = state1["global"]["destination"]
  expect(!dest1.empty? && !File.exist?(dest1), "unexpected initial destination: #{dest1.inspect}")
  c.result("jobs.add", "description" => "first job", "startNow" => true)

  # A second project from the same source must avoid job 1's queued destination.
  state2 = c.result("merge.new", "paths" => [ src ])
  dest2 = state2["global"]["destination"]
  expect(!dest2.empty? && dest2 != dest1 && !File.exist?(dest2),
         "expected unique queued destination distinct from #{dest1.inspect}, got #{dest2.inspect}")
  c.result("jobs.add", "description" => "second job", "startNow" => true)

  ran = c.result("jobs.runPending")
  expect(ran["ran"] == 2, "expected both queued jobs to run, got #{ran.inspect}")

  jobs = c.result("jobs.list")["jobs"]
  expect(jobs.size == 2 && jobs.all? { |job| job["status"] == "ok" },
         "expected both jobs ok, got #{jobs.inspect}")
  expect(File.file?(dest1) && File.file?(dest2),
         "expected both output files on disk: #{dest1}, #{dest2}")
end

scenario "destination ending in .webm activates effectiveWebm and rejects attachments and cover art" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "audio.wav"), 4_800, channels: 1)
  poster = write_png(File.join(tmp_dir, "cover.png"), 64, 64, [ 20, 140, 200 ])
  note = File.join(tmp_dir, "notes.txt")
  File.write(note, "hello")

  c.result("merge.new", "paths" => [ wav ])
  webm_dest = File.join(tmp_dir, "out.webm")
  webm_state = c.result("merge.set", "key" => "destination", "value" => webm_dest).fetch("state")
  expect(webm_state["global"]["webm"] == false && webm_state["global"]["effectiveWebm"] == true,
         "expected webm=false and effectiveWebm=true for out.webm: #{webm_state['global'].inspect}")

  rejected_att = c.call("merge.addAttachments", "paths" => [ note ])
  expect(rejected_att.dig("error", "message").to_s.include?("WebM"),
         "expected WebM rejection on addAttachments for out.webm: #{rejected_att.inspect}")

  rejected_cover = c.call("merge.previewCoverArt", "choices" => [{ "path" => poster }, nil, nil, nil])
  expect(rejected_cover.dig("error", "message").to_s.include?("Matroska"),
         "expected Matroska requirement rejection on previewCoverArt for out.webm: #{rejected_cover.inspect}")

  # Renaming destination back to .mkv must clear effectiveWebm and allow attachments again.
  mkv_dest = File.join(tmp_dir, "out.mkv")
  mkv_state = c.result("merge.set", "key" => "destination", "value" => mkv_dest).fetch("state")
  expect(mkv_state["global"]["webm"] == false && mkv_state["global"]["effectiveWebm"] == false,
         "expected effectiveWebm=false after renaming to out.mkv: #{mkv_state['global'].inspect}")
  ok_att = c.result("merge.addAttachments", "paths" => [ note ])
  expect(ok_att["tracks"].any? { |t| t["type"] == "attachment" && t["name"] == "notes.txt" },
         "expected attachment addition to succeed after renaming to .mkv: #{ok_att['tracks'].inspect}")
end

scenario "--regenerate-track-uids token splice cannot bypass output staging or overwrite targets" do |c, tmp_dir|
  c.result("merge.new", "paths" => [ tag_test_audio(tmp_dir) ])
  dest = File.join(tmp_dir, "output.mka")
  target = File.join(tmp_dir, "protected.mka")
  File.binwrite(target, "keep intact")
  c.result("merge.set", "key" => "destination", "value" => dest)

  c.result("merge.set", "key" => "additional-options", "value" => "--regenerate-track-uids--output #{target}")
  opts = c.result("merge.buildOptions")["options"]
  expect(opts.count("--output") == 1 && opts.include?("--regenerate-track-uids--output"),
         "token splice synthesized extra --output target in options: #{opts.inspect}")

  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "failed", "malformed spliced option should fail rather than succeed: #{outcome.inspect}")
  expect(File.binread(target) == "keep intact", "protected target was overwritten!")

  # Standalone --regenerate-track-uids still works normally.
  c.result("merge.set", "key" => "additional-options", "value" => "--regenerate-track-uids")
  standalone_opts = c.result("merge.buildOptions")["options"]
  expect(standalone_opts.include?("--regenerate-track-uids"),
         "standalone --regenerate-track-uids missing from options: #{standalone_opts.inspect}")
end

scenario "track-level --split enables splitting and detects existing split outputs" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 4_800, channels: 1)
  c.result("merge.new", "paths" => [ wav ])
  split_part = File.join(tmp_dir, "splitout-001.mka")
  File.binwrite(split_part, "existing part")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "splitout.mka"))

  cfg = File.join(tmp_dir, "track_split.mtxcfg")
  c.result("merge.save", "path" => cfg, "persistMetadata" => false)
  parsed = JSON.parse(File.read(cfg))
  parsed["input"]["files"]["0"]["tracks"]["0"]["additionalOptions"] = "--split size:10M"
  File.write(cfg, JSON.generate(parsed))

  global = c.result("merge.open", "path" => cfg).fetch("global")
  expect(global["splitting"] == true, "expected track-level --split to enable global.splitting: #{global.inspect}")
  expect(global["discardsFootage"] == true, "expected track-level --split to enable global.discardsFootage: #{global.inspect}")
  expect(global["destinationExists"] == true && global["existingDestination"] == split_part,
         "expected split part overwrite detection for track-level --split: #{global.inspect}")
end

scenario "queued destination collision normalizes case on case-insensitive filesystems" do |_c, tmp_dir|
  dir_a = File.join(tmp_dir, "dir_a")
  dir_b = File.join(tmp_dir, "dir_b")
  out_dir = File.join(tmp_dir, "out")
  client_dir = File.join(tmp_dir, "client")
  FileUtils.mkdir_p([ dir_a, dir_b, out_dir, client_dir ])
  src_upper = bare_mkv(dir_a, "Movie.mka", 1)
  src_lower = bare_mkv(dir_b, "movie.mka", 1)

  File.write(File.join(client_dir, "prefs.ini"), <<~INI)
    [settings]
    outputFileNamePolicy=3
    fixedOutputDir=#{out_dir}
  INI

  c2 = start_client(client_dir)
  begin
    c2.result("merge.new", "paths" => [ src_upper ])
    dest1 = c2.result("merge.state")["global"]["destination"]
    c2.result("jobs.add", "description" => "upper", "startNow" => true)

    dest2 = c2.result("merge.new", "paths" => [ src_lower ])["global"]["destination"]
    if RUBY_PLATFORM.include?("darwin") || RUBY_PLATFORM =~ /mswin|mingw/
      expect(dest2.downcase != dest1.downcase,
             "case-insensitive queued collision missed: dest1=#{dest1.inspect} dest2=#{dest2.inspect}")
    end
    c2.result("jobs.add", "description" => "lower", "startNow" => true)
    ran = c2.result("jobs.runPending")
    expect(ran["ran"] == 2, "expected both jobs to run cleanly, got #{ran.inspect}")
    jobs = c2.result("jobs.list")["jobs"]
    expect(jobs.size == 2 && jobs.all? { |job| job["status"] == "ok" },
           "expected both jobs ok, got #{jobs.inspect}")
  ensure
    c2.close
  end
end

scenario "installEncodedTrack scales float stretch ratios, parks origTags, and adopts external tags" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "src.wav"), 4_800, channels: 1)
  src_2s = File.join(tmp_dir, "src_2s.mka")
  repl_zero = File.join(tmp_dir, "repl_zero.mka")
  expect(system(MKVMERGE, "-q", "-o", src_2s, "--sync", "0:2000", wav), "src_2s failed")
  expect(system(MKVMERGE, "-q", "-o", repl_zero, wav), "repl_zero failed")

  ext_tags = File.join(tmp_dir, "ext_tags.xml")
  File.write(ext_tags, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>ExtArtist</String></Simple></Tag></Tags>")

  # Save a project where original track has float stretchBy (23.976/11.988 == 2) and external tags.
  c.result("merge.new", "paths" => [ src_2s ])
  cfg = File.join(tmp_dir, "proj.mtxcfg")
  c.result("merge.save", "path" => cfg, "persistMetadata" => false)
  parsed = JSON.parse(File.read(cfg))
  track_cfg = parsed["input"]["files"]["0"]["tracks"]["0"]
  track_cfg["stretchBy"] = "23.976/11.988"
  track_cfg["tags"] = ext_tags
  File.write(cfg, JSON.generate(parsed))

  opened = c.result("merge.open", "path" => cfg)
  orig_id = opened["tracks"].find { |t| t["type"] == "audio" }.fetch("id")

  installed = c.result("merge.installEncodedTrack", "track" => orig_id, "path" => repl_zero)
  repl_id = installed["track"]
  repl = installed["state"]["tracks"].find { |t| t["id"] == repl_id }
  # 2000 ms delta * (23.976 / 11.988 = 2) => 4000 ms delay
  expect(repl["delay"] == "4000", "expected float ratio scaled delay 4000, got #{repl.inspect}")
  expect(repl["tags"] == ext_tags, "expected external tags path preserved, got #{repl.inspect}")

  # External tags without origTags row must park replTags so ARTIST stays ExtArtist (and toggling replTags works).
  repl_file = repl.fetch("file")
  repl_tags_row = installed["state"]["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file }
  if repl_tags_row
    expect(repl_tags_row["overridden"] == true && repl_tags_row["copy"] == true && repl_tags_row["replacement"] == ext_tags,
           "expected replTags to reflect external tags override: #{repl_tags_row.inspect}")
  end

  # Verify embedded origTags row is deselected (`copy: false`) after installEncodedTrack when original has embedded tags.
  repl_with_tags = File.join(tmp_dir, "repl_with_tags.mka")
  expect(system(MKVMERGE, "-q", "-o", repl_with_tags, "--tags", "0:#{ext_tags}", wav), "repl_with_tags failed")
  st2 = c.result("merge.new", "paths" => [ repl_with_tags ])
  a2 = st2["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  t2 = st2["tracks"].find { |t| t["type"] == "tags" }.fetch("id")
  expect(st2["tracks"].find { |t| t["id"] == t2 }["copy"] == true, "precondition: embedded tags copied")
  ins2 = c.result("merge.installEncodedTrack", "track" => a2, "path" => repl_zero)
  expect(ins2["state"]["tracks"].find { |t| t["id"] == t2 }["copy"] == false,
         "original track's embedded tags row remained copy: true after replacement")
end

scenario "merge.extract handles legacy S_ASS codec id" do |c, tmp_dir|
  ass_file = File.join(tmp_dir, "in.ass")
  File.write(ass_file, "[Script Info]\nScriptType: v4.00+\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Legacy ASS\n")
  ass_mkv = File.join(tmp_dir, "legacy_ass.mkv")
  expect(system(MKVMERGE, "-q", "-o", ass_mkv, ass_file), "could not build ass_mkv")

  # Replace EBML CodecID "S_TEXT/ASS" (0x86 0x8a + 10B) with legacy "S_ASS" + 5B EbmlVoid in-place.
  raw = File.binread(ass_mkv)
  old_elem = "\x86\x8aS_TEXT/ASS".b
  new_elem = "\x86\x85S_ASS\xec\x83\x00\x00\x00".b
  expect(raw.include?(old_elem), "expected S_TEXT/ASS CodecID element in fixture")
  File.binwrite(ass_mkv, raw.sub(old_elem, new_elem))

  id_json = JSON.parse(Open3.capture2(MKVMERGE, "-J", ass_mkv).first)
  codec_id = id_json["tracks"].first.dig("properties", "codec_id")
  expect(codec_id == "S_ASS", "precondition failed: expected codec_id S_ASS, got #{codec_id.inspect}")

  state = c.result("merge.new", "paths" => [ ass_mkv ])
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub && sub["extractableExtension"] == "ass", "expected S_ASS extractableExtension 'ass', got #{sub.inspect}")

  out_ass = File.join(tmp_dir, "out.ass")
  c.result("merge.extract", "track" => sub["id"], "path" => out_ass)
  finished = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished["status"] == "ok", "ASS subtitle extraction failed: #{finished.inspect}")
  expect(File.read(out_ass).include?("Legacy ASS"), "extracted ASS missing dialogue")
end

scenario "additional-options -w/--webm, WebM attachment/coverArt/run guards, missing attachment bytes, and CLI validation" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "tone.wav"), 4_800)
  emb_png = write_png(File.join(tmp_dir, "emb.png"), 2, 2, [ 10, 20, 30 ])
  ext_png = write_png(File.join(tmp_dir, "ext.png"), 2, 2, [ 40, 50, 60 ])
  src_mkv = File.join(tmp_dir, "with_att.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv, "--attach-file", emb_png, wav), "failed to build src_mkv with attachment")

  # 1. -w / --webm in additional-options drives effectiveWebm and auto-destination extension (and reverts cleanly).
  st = c.result("merge.new", "paths" => [ wav ])
  expect(st["global"]["effectiveWebm"] == false, "expected non-WebM initially")
  expect(st["global"]["destination"].end_with?(".mka"), "expected .mka auto destination, got #{st['global']['destination'].inspect}")

  st_long = c.result("merge.set", "key" => "additional-options", "value" => "--webm")["state"]
  expect(st_long["global"]["effectiveWebm"] == true, "expected --webm to enable effectiveWebm")
  expect(st_long["global"]["destination"].end_with?(".webm"), "expected .webm auto destination for --webm, got #{st_long['global']['destination'].inspect}")

  st_cleared = c.result("merge.set", "key" => "additional-options", "value" => "")["state"]
  expect(st_cleared["global"]["effectiveWebm"] == false, "expected clearing --webm to disable effectiveWebm")
  expect(st_cleared["global"]["destination"].end_with?(".mka"), "clearing --webm must revert auto destination from .webm, got #{st_cleared['global']['destination'].inspect}")

  st_short = c.result("merge.set", "key" => "additional-options", "value" => "-w")["state"]
  expect(st_short["global"]["effectiveWebm"] == true, "expected -w to enable effectiveWebm")
  expect(st_short["global"]["destination"].end_with?(".webm"), "expected .webm auto destination for -w, got #{st_short['global']['destination'].inspect}")

  # 2. Pre-existing embedded + external attachments blocked in WebM mode until unchecked; coverArt and re-enabling refused.
  st = c.result("merge.new", "paths" => [ src_mkv ])
  st = c.result("merge.addAttachments", "paths" => [ ext_png ])
  audio = st["tracks"].find { |t| t["type"] == "audio" }
  emb_att = st["tracks"].find { |t| t["type"] == "attachment" && t["file"] }
  ext_att = st["tracks"].find { |t| t["type"] == "attachment" && t["file"].nil? }
  expect(audio && emb_att && ext_att, "expected audio, embedded attachment, and external attachment: #{st['tracks'].inspect}")
  expect(ext_att["bytes"] == File.size(ext_png), "expected external attachment bytes=#{File.size(ext_png)}, got #{ext_att.inspect}")
  expect(c.result("merge.validate")["ok"] == true, "Matroska project with attachments should validate")

  c.result("merge.set", "key" => "additional-options", "value" => "--webm")
  val_webm = c.result("merge.validate")
  expect(val_webm["ok"] == false && val_webm["error"].to_s.include?("WebM does not support attachments"),
         "expected WebM validate failure for attachments, got #{val_webm.inspect}")

  run_err = c.call("merge.run")["error"]
  expect(run_err && run_err["code"] == -32602 && run_err["message"].include?("WebM does not support attachments"),
         "expected WebM merge.run RPC refusal, got #{run_err.inspect}")

  cover_err = c.call("merge.coverArt")["error"]
  expect(cover_err && cover_err["code"] == -32602 && cover_err["message"].include?("Matroska"),
         "expected WebM merge.coverArt RPC refusal, got #{cover_err.inspect}")

  # Unchecking attachments is allowed in WebM mode and restores merge.validate ok: true.
  c.result("merge.setCopy", "tracks" => [ emb_att["id"], ext_att["id"] ], "copy" => false)
  expect(c.result("merge.validate")["ok"] == true, "WebM project with all attachments unchecked should validate")

  # Re-enabling an attachment in WebM mode via setCopy or editTracks is atomically refused.
  [ emb_att["id"], ext_att["id"] ].each do |att_id|
    err = c.call("merge.setCopy", "tracks" => [ att_id ], "copy" => true)["error"]
    expect(err && err["code"] == -32602 && err["message"].include?("WebM does not support attachments"),
           "expected setCopy(true) refusal on #{att_id} in WebM mode, got #{err.inspect}")
  end

  batch_err = c.call("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => audio["id"], "key" => "name", "value" => "MustNotCommit" },
    { "kind" => "copy", "track" => ext_att["id"], "copy" => true }
  ])["error"]
  expect(batch_err && batch_err["code"] == -32602 && batch_err["message"].include?("WebM does not support attachments"),
         "expected atomic editTracks refusal in WebM mode, got #{batch_err.inspect}")
  after_batch = c.result("merge.state")["tracks"].find { |t| t["id"] == audio["id"] }
  expect(after_batch["name"] != "MustNotCommit", "editTracks partially committed track name before WebM refusal")

  # Destination-inferred WebM (.webm extension) also refuses coverArt and setCopy(true) on attachments.
  c.result("merge.set", "key" => "additional-options", "value" => "")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "by_ext.webm"))
  expect(c.call("merge.coverArt")["error"]["code"] == -32602, "expected .webm destination to refuse coverArt")
  expect(c.call("merge.setCopy", "tracks" => [ ext_att["id"] ], "copy" => true)["error"]["code"] == -32602,
         "expected .webm destination to refuse setCopy(true) on attachment")

  # 3. Missing external attachment omits `bytes` instead of reporting 0.
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "plain.mkv"))
  c.result("merge.setCopy", "tracks" => [ ext_att["id"] ], "copy" => true)
  proj = File.join(tmp_dir, "missing_att.mtxcfg")
  c.result("merge.save", "path" => proj)
  File.delete(ext_png)
  reopened = c.result("merge.open", "path" => proj)
  missing_row = reopened["tracks"].find { |t| t["type"] == "attachment" && t["file"].nil? }
  expect(missing_row && !missing_row.key?("bytes"), "missing external attachment must omit bytes, got #{missing_row.inspect}")

  # 4. CLI attach and muxthis validation.
  webm_proj = File.join(tmp_dir, "cli_webm.mtxcfg")
  c.result("merge.set", "key" => "webm", "value" => true)
  c.result("merge.save", "path" => webm_proj)
  _, err_w, status_w = Open3.capture3(CORE, "attach", webm_proj, File.join(tmp_dir, "out_w.mtxcfg"), emb_png)
  expect(!status_w.success? && err_w.include?("WebM"), "CLI attach should refuse WebM config: #{status_w.inspect} #{err_w.inspect}")

  mkv_proj = File.join(tmp_dir, "cli_mkv.mtxcfg")
  c.result("merge.set", "key" => "webm", "value" => false)
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "cli_out.mkv"))
  c.result("merge.save", "path" => mkv_proj)

  _, err_m, status_m = Open3.capture3(CORE, "attach", mkv_proj, File.join(tmp_dir, "out_m.mtxcfg"), File.join(tmp_dir, "no_such_file.png"))
  expect(!status_m.success? && err_m.include?("cannot attach"), "CLI attach should refuse missing file: #{status_m.inspect} #{err_m.inspect}")

  empty_file = File.join(tmp_dir, "empty.png")
  File.write(empty_file, "")
  _, err_e, status_e = Open3.capture3(CORE, "attach", mkv_proj, File.join(tmp_dir, "out_e.mtxcfg"), empty_file)
  expect(!status_e.success? && err_e.include?("cannot attach"), "CLI attach should refuse empty file: #{status_e.inspect} #{err_e.inspect}")

  _, err_mt, status_mt = Open3.capture3(CORE, "muxthis", mkv_proj, File.join(tmp_dir, "out_mt.mtxcfg"), "0", "maybe")
  expect(status_mt.exitstatus == 2 && err_mt.include?("yes or no"), "CLI muxthis should reject invalid value with exit 2: #{status_mt.inspect} #{err_mt.inspect}")
end

scenario "global.discardsFootage and tracks[].extractableExtension cover split/stop rules and text formats" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "tone.wav"), 4_800, channels: 1)
  st = c.result("merge.new", "paths" => [wav])
  expect(st["global"]["discardsFootage"] == false, "fresh state must not set discardsFootage")

  # Non-discarding split modes keep discardsFootage false while enabling splitting.
  %w[size duration timestamps frames chapters].each do |mode|
    g = c.result("merge.set", "key" => "split-mode", "value" => mode)["state"]["global"]
    expect(g["splitting"] == true && g["discardsFootage"] == false,
           "split-mode=#{mode} should set splitting=true, discardsFootage=false: #{g.inspect}")
  end

  # Range cuts set discardsFootage true.
  %w[parts parts-frames].each do |mode|
    g = c.result("merge.set", "key" => "split-mode", "value" => mode)["state"]["global"]
    expect(g["discardsFootage"] == true, "split-mode=#{mode} must set discardsFootage=true: #{g.inspect}")
  end
  c.result("merge.set", "key" => "split-mode", "value" => "none")

  # Explicit stop-after-video-ends sets discardsFootage true.
  expect(c.result("merge.set", "key" => "stop-after-video-ends", "value" => true)["state"]["global"]["discardsFootage"] == true,
         "stop-after-video-ends=true must set discardsFootage=true")
  c.result("merge.set", "key" => "stop-after-video-ends", "value" => false)

  # Global additional-options tokenization handles quotes and ignores similar prefixes.
  [
    "--stop-after-video-ends",
    "'--stop-after-video-ends'",
    "--split parts:00:00:00-00:00:01",
    "--split=size:10M",
  ].each do |opts|
    g = c.result("merge.set", "key" => "additional-options", "value" => opts)["state"]["global"]
    expect(g["discardsFootage"] == true, "additional-options=#{opts.inspect} must set discardsFootage=true: #{g.inspect}")
  end
  [
    "--clusters-in-meta-seek",
    "--title --stop-after-video-ends-not",
    "--split-max-files 2",
  ].each do |opts|
    g = c.result("merge.set", "key" => "additional-options", "value" => opts)["state"]["global"]
    expect(g["discardsFootage"] == false, "additional-options=#{opts.inspect} must keep discardsFootage=false: #{g.inspect}")
  end
  c.result("merge.set", "key" => "additional-options", "value" => "")

  # Track-level --stop-after-video-ends also sets discardsFootage true.
  cfg = File.join(tmp_dir, "track_stop.mtxcfg")
  c.result("merge.save", "path" => cfg, "persistMetadata" => false)
  parsed = JSON.parse(File.read(cfg))
  parsed["input"]["files"]["0"]["tracks"]["0"]["additionalOptions"] = "--stop-after-video-ends"
  File.write(cfg, JSON.generate(parsed))
  expect(c.result("merge.open", "path" => cfg).dig("global", "discardsFootage") == true,
         "track-level --stop-after-video-ends must set discardsFootage=true")

  # extractableExtension reports ssa and vtt alongside srt/ass.
  ssa = File.join(tmp_dir, "line.ssa")
  File.write(ssa, "[Script Info]\nScriptType: v4.00\n[Events]\nFormat: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: Marked=0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Hello SSA\n")
  vtt = File.join(tmp_dir, "line.vtt")
  File.write(vtt, "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello VTT\n")
  sub_mkv = File.join(tmp_dir, "formats.mkv")
  expect(system(MKVMERGE, "-q", "-o", sub_mkv, ssa, vtt), "failed to mux ssa + vtt")
  exts = c.result("merge.new", "paths" => [sub_mkv])["tracks"].map { |t| t["extractableExtension"] }
  expect(exts == ["ssa", "vtt"], "expected ['ssa', 'vtt'], got #{exts.inspect}")
end

scenario "merge.extract matches full-mux MP4 timestamps with edit lists" do |c, tmp_dir|
  ffmpeg = `which ffmpeg`.strip
  raise SkipScenario, "ffmpeg not found on PATH" if ffmpeg.empty?

  srt_in = File.join(tmp_dir, "elst_sub.srt")
  File.write(srt_in, "1\n00:00:00,000 --> 00:00:02,000\nDelayed via edit list\n\n")
  mp4_in = File.join(tmp_dir, "AudioEditList.mp4")
  _o, err, st = Open3.capture3(
    ffmpeg, "-v", "error", "-y",
    "-f", "lavfi", "-i", "color=c=black:s=16x16:d=8",
    "-f", "lavfi", "-i", "sine=f=440:d=8",
    "-itsoffset", "5", "-i", srt_in,
    "-c:v", "mpeg4", "-c:a", "aac", "-c:s", "mov_text", "-use_editlist", "1",
    mp4_in
  )
  raise SkipScenario, "ffmpeg AAC+mov_text MP4 build failed: #{err}" unless st.success? && File.file?(mp4_in)

  full_mkv = File.join(tmp_dir, "full.mkv")
  expect(system(MKVMERGE, "-q", "-o", full_mkv, mp4_in), "full MP4->MKV mux failed")
  full_srt = File.join(tmp_dir, "full.srt")
  expect(system(MKVEXTRACT, "-q", full_mkv, "tracks", "2:#{full_srt}"), "mkvextract full.mkv failed")

  state = c.result("merge.new", "paths" => [mp4_in])
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub && sub["extractableExtension"] == "srt", "expected extractable MP4 subtitle track: #{sub.inspect}")

  bridge_srt = File.join(tmp_dir, "bridge.srt")
  c.result("merge.extract", "track" => sub["id"], "path" => bridge_srt)
  finished = c.wait_for_notification("merge.extractFinished")["params"]
  expect(finished["status"] == "ok", "expected MP4 subtitle extraction ok, got #{finished.inspect}")

  expect(File.read(bridge_srt) == File.read(full_srt),
         "MP4 bridge timestamps diverged from full mux:\nfull:\n#{File.read(full_srt)}\nbridge:\n#{File.read(bridge_srt)}")
end

scenario "malformed CUE chapter replacement returns RPC error / metadataUnread without killing serve" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "a.wav"), 4_800, channels: 1)
  chap = write_chapters_xml(File.join(tmp_dir, "base.xml"))
  src_mkv = bare_mkv(tmp_dir, "WithChapters.mkv", 1, ["--chapters", chap])

  st = c.result("merge.new", "paths" => [src_mkv])
  chap_row = st["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_row, "expected chapters track row: #{st['tracks'].inspect}")

  bad_cue = File.join(tmp_dir, "bad.cue")
  File.write(bad_cue, "TITLE \"Test\"\nFILE \"a.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Missing index\"\n  TRACK 02 AUDIO\n    INDEX 01 00:01:00\n")
  err = c.call("merge.replaceMetadata", "track" => chap_row["id"], "path" => bad_cue)["error"]
  expect(err && err["code"] == -32602 && err["message"].include?("INDEX"),
         "expected RPC error for malformed CUE without crashing serve, got #{err.inspect}")
  expect(c.result("merge.state")["files"].length == 1, "server session must remain alive after malformed CUE rejection")

  good_cue = File.join(tmp_dir, "good.cue")
  valid_cue = "TITLE \"Test\"\nFILE \"a.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"Intro\"\n    INDEX 01 00:00:00\n"
  File.write(good_cue, valid_cue)
  c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => good_cue)
  proj = File.join(tmp_dir, "cue_proj.mtxcfg")
  c.result("merge.save", "path" => proj, "persistMetadata" => false)

  # Corrupt CUE on disk before reopening project: serve must survive and surface metadataUnread.
  File.write(good_cue, File.read(bad_cue))
  reopened = c.result("merge.open", "path" => proj)
  reopened_chap = reopened["tracks"].find { |t| t["type"] == "chapters" }
  expect(reopened_chap && reopened_chap["metadataUnread"].to_s.include?("INDEX"),
         "expected metadataUnread for corrupted saved CUE, got #{reopened_chap.inspect}")
end

scenario "installEncodedTrack preserves checked nested and repeated Matroska track tags across mux and save" do |c, tmp_dir|
  wav = tag_test_audio(tmp_dir)
  authored_xml = File.join(tmp_dir, "authored.xml")
  File.write(authored_xml, <<~XML)
    <Tags>
      <Tag>
        <Targets/>
        <Simple>
          <Name>ACTOR</Name>
          <String>Jane</String>
          <Simple>
            <Name>CHARACTER</Name>
            <String>Alex</String>
          </Simple>
        </Simple>
        <Simple>
          <Name>ACTOR</Name>
          <String>John</String>
        </Simple>
      </Tag>
    </Tags>
  XML

  src_mka = File.join(tmp_dir, "src_nested.mka")
  expect(system(MKVMERGE, "-q", "-o", src_mka, "--tags", "0:#{authored_xml}", wav), "could not build src_nested.mka")

  repl_mka = File.join(tmp_dir, "repl_encoded.mka")
  ffmpeg = `which ffmpeg`.strip
  if !ffmpeg.empty?
    _o, _e, st = Open3.capture3(ffmpeg, "-v", "error", "-y", "-i", src_mka, "-c:a", "flac", repl_mka)
    expect(st.success? && File.file?(repl_mka), "ffmpeg FLAC encode failed")
  else
    # Fallback without ffmpeg: strip tags so replacement simulates flattened/unrelated container tags.
    expect(system(MKVMERGE, "-q", "--no-track-tags", "-o", repl_mka, src_mka), "could not build repl_encoded.mka")
  end

  state = c.result("merge.new", "paths" => [ src_mka ])
  orig_audio = state["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  orig_tags = state["tracks"].find { |t| t["type"] == "tags" }.fetch("id")
  expect(state["tracks"].find { |t| t["id"] == orig_tags }["copy"] == true, "precondition: origTags checked")

  installed = c.result("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)
  repl_audio = installed["track"]
  repl_row = installed["state"]["tracks"].find { |t| t["id"] == repl_audio }
  repl_file = repl_row.fetch("file")
  repl_tags = installed["state"]["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file }
  expect(repl_tags && repl_tags["overridden"] == true && repl_tags["copy"] == true,
         "expected replacement tags row to carry active override: #{repl_tags.inspect}")

  assert_nested_tags_xml = ->(xml_text, label) do
    doc = REXML::Document.new(xml_text)
    track_tags = doc.elements.to_a("//Tag[Targets/TrackUID]")
    actors = track_tags.flat_map { |tag| tag.elements.to_a("Simple[Name='ACTOR']") }
    jane = actors.find { |s| s.elements["String"]&.text == "Jane" }
    john = actors.find { |s| s.elements["String"]&.text == "John" }
    alex = jane && jane.elements["Simple[Name='CHARACTER']/String"]&.text
    has_stats = track_tags.any? { |tag| tag.elements["Simple[Name='BPS']"] }
    expect(actors.size == 2 && jane && john && alex == "Alex" && has_stats,
           "#{label}: expected Jane(CHARACTER=Alex), John, and track stats:\n#{xml_text}")
  end

  xml_muxed = mux_and_extract_tags(c, File.join(tmp_dir, "muxed_nested.mka"))
  assert_nested_tags_xml.call(xml_muxed, "after installEncodedTrack")

  # Verify persisted project keeps exported tags XML even after reload / undo / redo.
  c.result("merge.undo") # undo destination edit from mux_and_extract_tags
  saved_proj = File.join(tmp_dir, "nested_saved.mtxcfg")
  c.result("merge.save", "path" => saved_proj, "persistMetadata" => true)
  c.result("merge.undo") # undo installEncodedTrack
  c.result("merge.redo")
  reopened = c.result("merge.open", "path" => saved_proj)
  expect(reopened["tracks"].any? { |t| t["type"] == "audio" && t["copy"] == true }, "reopened project missing audio")
  xml_reopened = mux_and_extract_tags(c, File.join(tmp_dir, "muxed_reopened.mka"))
  assert_nested_tags_xml.call(xml_reopened, "after save+reopen")
end

scenario "pending split jobs reserve colliding split filenames and report per-job status" do |c, tmp_dir|
  # Build 3-second WAV inputs so 1s splitting produces episode-001.mka, -002.mka, -003.mka.
  ep1 = write_wav(File.join(tmp_dir, "episode.wav"), 144_000, channels: 1)
  ep2 = write_wav(File.join(tmp_dir, "episode-001.wav"), 24_000, channels: 1)

  st1 = c.result("merge.new", "paths" => [ ep1 ])
  expect(st1["global"]["destination"] == File.join(tmp_dir, "episode.mka"),
         "expected initial episode.mka destination, got #{st1['global'].inspect}")
  c.result("merge.set", "key" => "split-mode", "value" => "duration")
  c.result("merge.set", "key" => "split-options", "value" => "1s")
  job1 = c.result("jobs.add", "description" => "split episode", "startNow" => true)

  st2 = c.result("merge.new", "paths" => [ ep2 ])
  dest2 = st2["global"]["destination"]
  expect(dest2 == File.join(tmp_dir, "episode-001 (1).mka"),
         "expected episode-001.mka to be reserved by pending split job, got #{dest2.inspect}")
  job2 = c.result("jobs.add", "description" => "episode-001", "startNow" => true)

  ran = c.result("jobs.runPending")
  expect(ran["ran"] == 2, "expected 2 jobs to run, got #{ran.inspect}")

  jobs = c.result("jobs.list")["jobs"]
  j1 = jobs.find { |j| j["uuid"] == job1["uuid"] }
  j2 = jobs.find { |j| j["uuid"] == job2["uuid"] }
  expect(j1 && j1["status"] == "ok" && j2 && j2["status"] == "ok",
         "expected both split and non-split queued jobs to succeed cleanly, got #{jobs.inspect}")
  expect(File.file?(File.join(tmp_dir, "episode-001.mka")) && File.file?(dest2),
         "expected episode-001.mka and #{dest2} on disk")
end

scenario "track-level --webm and unchecked track --split/--stop-after-video-ends follow active track inclusion" do |c, tmp_dir|
  wav1 = write_wav(File.join(tmp_dir, "one.wav"), 4_800, channels: 1)
  wav2 = write_wav(File.join(tmp_dir, "two.wav"), 4_800, channels: 1)
  srt1 = File.join(tmp_dir, "sub1.srt")
  srt2 = File.join(tmp_dir, "sub2.srt")
  File.write(srt1, "1\n00:00:00,000 --> 00:00:01,000\nOne\n\n")
  File.write(srt2, "1\n00:00:00,000 --> 00:00:01,000\nTwo\n\n")
  note = File.join(tmp_dir, "note.txt")
  File.write(note, "hi")

  # 1. Track-level --webm activates effectiveWebm even with a fixed .mkv destination, and clears when track is unchecked.
  opus_mkv = File.join(tmp_dir, "opus.mkv")
  ffmpeg = `which ffmpeg`.strip
  if !ffmpeg.empty?
    _o, _e, st = Open3.capture3(ffmpeg, "-v", "error", "-y", "-i", wav1, "-c:a", "libopus", opus_mkv)
    src_for_webm = st.success? && File.file?(opus_mkv) ? opus_mkv : wav1
  else
    src_for_webm = wav1
  end

  c.result("merge.new", "paths" => [ src_for_webm, wav2 ])
  fixed_mkv = File.join(tmp_dir, "fixed.mkv")
  c.result("merge.set", "key" => "destination", "value" => fixed_mkv)
  webm_cfg = File.join(tmp_dir, "track_webm.mtxcfg")
  c.result("merge.save", "path" => webm_cfg, "persistMetadata" => false)
  parsed_w = JSON.parse(File.read(webm_cfg))
  parsed_w["input"]["files"]["0"]["tracks"]["0"]["additionalOptions"] = "--webm"
  File.write(webm_cfg, JSON.generate(parsed_w))

  opened_w = c.result("merge.open", "path" => webm_cfg)
  t_webm = opened_w["tracks"].find { |t| t["file"] == opened_w["files"][0]["id"] }.fetch("id")
  expect(opened_w["global"]["effectiveWebm"] == true,
         "expected enabled track --webm to set effectiveWebm=true: #{opened_w['global'].inspect}")
  att_err = c.call("merge.addAttachments", "paths" => [ note ])["error"]
  expect(att_err && att_err["message"].include?("WebM"), "expected WebM rejection for track --webm: #{att_err.inspect}")

  if src_for_webm == opus_mkv
    t_wav2 = opened_w["tracks"].find { |t| t["file"] == opened_w["files"][1]["id"] }.fetch("id")
    c.result("merge.setCopy", "tracks" => [ t_wav2 ], "copy" => false)
    c.result("merge.run", "overwrite" => true)
    res_w = c.wait_for_notification("merge.finished")["params"]
    expect(res_w["status"] == "ok", "Opus track --webm mux failed: #{res_w.inspect}")
    expect(File.binread(fixed_mkv, 64).include?("B\x82\x84webm".b),
           "expected WebM EBML DocType in #{fixed_mkv} when track --webm is active")
  end

  unchecked_w = c.result("merge.setCopy", "tracks" => [ t_webm ], "copy" => false)["state"]
  expect(unchecked_w["global"]["effectiveWebm"] == false,
         "unchecking track with --webm must clear effectiveWebm: #{unchecked_w['global'].inspect}")

  # 2. Track-level --split and --stop-after-video-ends clear splitting, discardsFootage, and existingDestination when unchecked (including parent-unchecked appended tracks).
  c.result("merge.new", "paths" => [ srt1, srt2 ])
  split_dest = File.join(tmp_dir, "out.mks")
  split_part = File.join(tmp_dir, "out-001.mks")
  File.binwrite(split_part, "existing part")
  c.result("merge.set", "key" => "destination", "value" => split_dest)
  split_cfg = File.join(tmp_dir, "track_split_uncheck.mtxcfg")
  c.result("merge.save", "path" => split_cfg, "persistMetadata" => false)
  parsed_s = JSON.parse(File.read(split_cfg))
  parsed_s["input"]["files"]["0"]["tracks"]["0"]["additionalOptions"] = "--split size:10M --stop-after-video-ends"
  File.write(split_cfg, JSON.generate(parsed_s))

  opened_s = c.result("merge.open", "path" => split_cfg)
  expect(opened_s["global"]["splitting"] == true &&
         opened_s["global"]["discardsFootage"] == true &&
         opened_s["global"]["destinationExists"] == true &&
         opened_s["global"]["existingDestination"] == split_part,
         "expected enabled track --split to enable split flags and detect out-001.mks: #{opened_s['global'].inspect}")

  s0_id = opened_s["tracks"].first.fetch("id")
  after_uncheck = c.result("merge.setCopy", "tracks" => [ s0_id ], "copy" => false)["state"]
  opts_after = c.result("merge.buildOptions")["options"]
  expect(!opts_after.include?("--split") && !opts_after.include?("--stop-after-video-ends"),
         "unchecked track options leaked into buildOptions: #{opts_after.inspect}")
  expect(after_uncheck["global"]["splitting"] == false &&
         after_uncheck["global"]["discardsFootage"] == false &&
         after_uncheck["global"]["destinationExists"] == false,
         "unchecking track must clear splitting/discardsFootage/destinationExists: #{after_uncheck['global'].inspect}")

  # Appended track whose parent is unchecked must also not trigger splitting/discardsFootage.
  c.result("merge.setCopy", "tracks" => [ s0_id ], "copy" => true)
  c.result("merge.set", "key" => "destination", "value" => split_dest)
  # Move option onto the second file appended to the first.
  f_app_parent = c.result("merge.new", "paths" => [ srt1 ])["files"].first.fetch("id")
  c.result("merge.appendFiles", "paths" => [ srt2 ], "target" => f_app_parent)
  c.result("merge.set", "key" => "destination", "value" => split_dest)
  app_cfg = File.join(tmp_dir, "app_split.mtxcfg")
  c.result("merge.save", "path" => app_cfg, "persistMetadata" => false)
  parsed_a = JSON.parse(File.read(app_cfg))
  parsed_a["input"]["files"]["0"]["appendedFiles"]["0"]["tracks"]["0"]["additionalOptions"] = "--split size:10M"
  File.write(app_cfg, JSON.generate(parsed_a))
  opened_a = c.result("merge.open", "path" => app_cfg)
  expect(opened_a["global"]["splitting"] == true && opened_a["global"]["discardsFootage"] == true,
         "appended enabled track should enable splitting: #{opened_a['global'].inspect}")
  parent_t = opened_a["tracks"].find { |t| !t["appended"] }.fetch("id")
  parent_off = c.result("merge.setCopy", "tracks" => [ parent_t ], "copy" => false)["state"]
  expect(parent_off["global"]["splitting"] == false &&
         parent_off["global"]["discardsFootage"] == false &&
         parent_off["global"]["destinationExists"] == false,
         "unchecking parent of appended track must clear split/footage/exists flags: #{parent_off['global'].inspect}")
end

scenario "jobs.add freezes relative paths so execution in another working directory uses enqueueing inputs and outputs" do |_c, tmp_dir|
  dir_a = File.join(tmp_dir, "dir_a")
  dir_b = File.join(tmp_dir, "dir_b")
  state_dir = File.join(tmp_dir, "shared_state")
  FileUtils.mkdir_p([ dir_a, dir_b, state_dir ])
  prefs = File.join(state_dir, "prefs.ini")

  File.write(File.join(dir_a, "captions.srt"), "1\n00:00:00,000 --> 00:00:01,000\nDialogue from A\n\n")
  File.write(File.join(dir_b, "captions.srt"), "1\n00:00:00,000 --> 00:00:01,000\nDialogue from B\n\n")

  env = { "MKVTOOLNIX_GUI_STATE_DIR" => state_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs }
  client_a = start_client(dir_a, env)
  begin
    client_a.result("merge.new", "paths" => [ "captions.srt" ])
    client_a.result("merge.set", "key" => "destination", "value" => "queued.mks")
    job = client_a.result("jobs.add", "description" => "relative A", "startNow" => true)
    expect(job["uuid"], "expected queued uuid")
  ensure
    client_a.close
  end

  client_b = start_client(dir_b, env)
  begin
    ran = client_b.result("jobs.runPending")
    expect(ran["ran"] == 1, "expected 1 job run, got #{ran.inspect}")
    listed = client_b.result("jobs.list")["jobs"]
    expect(listed.size == 1 && listed.first["status"] == "ok", "expected ok queued job: #{listed.inspect}")
  ensure
    client_b.close
  end

  out_a = File.join(dir_a, "queued.mks")
  out_b = File.join(dir_b, "queued.mks")
  expect(File.file?(out_a), "expected queued output in dir A at #{out_a}")
  expect(!File.exist?(out_b), "job leaked output into runner directory B at #{out_b}")

  extracted_srt = File.join(tmp_dir, "extracted_a.srt")
  expect(system(MKVEXTRACT, "-q", out_a, "tracks", "0:#{extracted_srt}"), "failed to extract queued.mks")
  body = File.read(extracted_srt)
  expect(body.include?("Dialogue from A") && !body.include?("Dialogue from B"),
         "expected Dialogue from A in #{out_a}, got:\n#{body}")
end

scenario "queued jobs run additional-options relative paths and protect sources in the enqueueing directory" do |_c, tmp_dir|
  dir_a = File.join(tmp_dir, "dir_a")
  dir_b = File.join(tmp_dir, "dir_b")
  state_dir = File.join(tmp_dir, "shared_state")
  FileUtils.mkdir_p([ dir_a, dir_b, state_dir ])
  prefs = File.join(state_dir, "prefs.ini")

  File.write(File.join(dir_a, "clip.srt"), "1\n00:00:00,000 --> 00:00:01,000\nLine A\n\n")
  File.write(File.join(dir_a, "chapters.txt"), "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Episode A\n")
  File.write(File.join(dir_b, "chapters.txt"), "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Episode B\n")

  env = { "MKVTOOLNIX_GUI_STATE_DIR" => state_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs }
  client_a = start_client(dir_a, env)
  begin
    client_a.result("merge.new", "paths" => [ "clip.srt" ])
    client_a.result("merge.set", "key" => "additional-options", "value" => "--chapters chapters.txt")
    client_a.result("merge.set", "key" => "destination", "value" => "queued.mks")
    job_ok = client_a.result("jobs.add", "description" => "chapters A", "startNow" => true)
    expect(job_ok["uuid"], "expected queued uuid")

    # Trying to write over dir A's chapters.txt referenced via additional-options must also fail when run from B.
    client_a.result("merge.set", "key" => "destination", "value" => File.join(dir_a, "chapters.txt"))
    job_prot = client_a.result("jobs.add", "description" => "protect chapters A", "startNow" => true)
    expect(job_prot["uuid"], "expected protected queued uuid")
  ensure
    client_a.close
  end

  client_b = start_client(dir_b, env)
  begin
    ran = client_b.result("jobs.runPending")
    expect(ran["ran"] == 2, "expected 2 queued jobs to run, got #{ran.inspect}")
    listed = client_b.result("jobs.list")["jobs"]
    ok_entry = listed.find { |j| j["uuid"] == job_ok["uuid"] }
    prot_entry = listed.find { |j| j["uuid"] == job_prot["uuid"] }
    expect(ok_entry && ok_entry["status"] == "ok", "expected ok job status: #{ok_entry.inspect}")
    expect(prot_entry && prot_entry["status"] == "failed",
           "expected overwrite of A/chapters.txt from additional-options to fail when run from B: #{prot_entry.inspect}")
    prot_job_path = File.join(state_dir, "jobQueue", "{#{job_prot['uuid']}}.mtxcfg")
    prot_errors = JSON.parse(File.read(prot_job_path)).fetch("errors")
    expect(prot_errors.any? { |e| e.include?("overwrite a source file") && e.include?(File.join(dir_a, "chapters.txt")) },
           "wrong refusal for protected chapters: #{prot_errors.inspect}")
  ensure
    client_b.close
  end

  expect(File.read(File.join(dir_a, "chapters.txt")).include?("Episode A"), "dir A chapters.txt was overwritten!")
  out_a = File.join(dir_a, "queued.mks")
  expect(File.file?(out_a), "expected queued output at #{out_a}")

  extracted_ch = File.join(tmp_dir, "extracted_ch.txt")
  expect(system(MKVEXTRACT, "-q", out_a, "chapters", "--simple", extracted_ch), "failed to extract chapters from #{out_a}")
  ch_text = File.read(extracted_ch)
  expect(ch_text.include?("Episode A") && !ch_text.include?("Episode B"),
         "expected Episode A chapters in #{out_a}, got:\n#{ch_text}")
end

scenario "active .mtxcfg and hard-link aliases are protected from mux and subtitle extraction outputs" do |c, tmp_dir|
  srt = File.join(tmp_dir, "lines.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nHello\n\n")
  src_mkv = File.join(tmp_dir, "with_subs.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv, srt), "failed to build with_subs.mkv")

  proj = File.join(tmp_dir, "active.mtxcfg")
  alias_proj = File.join(tmp_dir, "alias.mtxcfg")
  c.result("merge.new", "paths" => [ src_mkv ])
  c.result("merge.set", "key" => "destination", "value" => proj)
  c.result("merge.save", "path" => proj, "persistMetadata" => false)

  # Re-opening sets m_configFileName, and saving over the open project itself remains allowed.
  reopened = c.result("merge.open", "path" => proj)
  c.result("merge.save", "path" => proj, "persistMetadata" => true)
  File.link(proj, alias_proj)
  original_bytes = File.binread(proj)

  # 1. merge.run overwrite: true cannot overwrite active .mtxcfg or its hard-link alias.
  [ proj, alias_proj ].each do |target|
    c.result("merge.set", "key" => "destination", "value" => target)
    err = c.call("merge.run", "overwrite" => true)["error"]
    if err
      expect(err["message"].include?("source") || err["message"].include?("overwrite"),
             "unexpected mux protection error for #{target}: #{err.inspect}")
    else
      fin = c.wait_for_notification("merge.finished")["params"]
      expect(fin["status"] == "failed", "expected mux onto #{target} to fail: #{fin.inspect}")
    end
    expect([ proj, alias_proj ].all? { |path| File.binread(path) == original_bytes },
           "active project file #{proj} or hard link #{alias_proj} changed after mux refusal!")
    expect(File.identical?(proj, alias_proj), "hard link between #{proj} and #{alias_proj} was broken by mux!")
  end

  # 2. merge.extract overwrite: true cannot overwrite active .mtxcfg or its hard-link alias.
  sub = reopened["tracks"].find { |t| t["type"] == "subtitles" }.fetch("id")
  [ proj, alias_proj ].each do |target|
    err = c.call("merge.extract", "track" => sub, "path" => target, "overwrite" => true)["error"]
    expect(err && err["code"] == -32602 && err["message"].include?("source"),
           "expected subtitle extraction to refuse #{target}, got #{err.inspect}")
    expect([ proj, alias_proj ].all? { |path| File.binread(path) == original_bytes },
           "active project file #{proj} or hard link #{alias_proj} changed after subtitle refusal!")
    expect(File.identical?(proj, alias_proj), "hard link between #{proj} and #{alias_proj} was broken by extraction!")
  end
end

scenario "failed authored tag export aborts installEncodedTrack cleanly and plain merge.save persists scratch tag XML" do |_c, tmp_dir|
  state_dir = File.join(tmp_dir, "state")
  FileUtils.mkdir_p(state_dir)
  prefs = File.join(state_dir, "prefs.ini")
  env = { "MKVTOOLNIX_GUI_STATE_DIR" => state_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs }

  wav = write_wav(File.join(tmp_dir, "tone.wav"), 4_800, channels: 1)
  authored_xml = File.join(tmp_dir, "authored.xml")
  File.write(authored_xml, <<~XML)
    <Tags>
      <Tag>
        <Targets/>
        <Simple>
          <Name>ACTOR</Name>
          <String>Jane</String>
          <Simple><Name>CHARACTER</Name><String>Alex</String></Simple>
        </Simple>
        <Simple><Name>ACTOR</Name><String>John</String></Simple>
      </Tag>
    </Tags>
  XML

  src_mka = File.join(tmp_dir, "src_nested.mka")
  src_parked = File.join(tmp_dir, "src_nested.parked.mka")
  repl_mka = File.join(tmp_dir, "repl.mka")
  expect(system(MKVMERGE, "-q", "-o", src_mka, "--tags", "0:#{authored_xml}", wav), "failed to build src_mka")
  expect(system(MKVMERGE, "-q", "--no-track-tags", "-o", repl_mka, wav), "failed to build repl_mka")

  saved_proj = File.join(tmp_dir, "plain_save.mtxcfg")
  c1 = start_client(tmp_dir, env)
  begin
    st = c1.result("merge.new", "paths" => [ src_mka ])
    orig_audio = st["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
    orig_tags = st["tracks"].find { |t| t["type"] == "tags" }.fetch("id")

    # Temporarily move source away: installEncodedTrack must abort without mutating project or losing replacement.
    File.rename(src_mka, src_parked)
    err = c1.call("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)["error"]
    expect(err && err["code"] == -32002 && err["message"].include?("tags"),
           "expected RPC error when source unavailable for authored tag export, got #{err.inspect}")
    after_err = c1.result("merge.state")
    expect(after_err["files"].size == 1 &&
           after_err["tracks"].find { |t| t["id"] == orig_audio }["copy"] == true &&
           after_err["tracks"].find { |t| t["id"] == orig_tags }["copy"] == true,
           "failed installEncodedTrack mutated project state: #{after_err.inspect}")

    # Restore source and install again, then save WITHOUT persistMetadata: true.
    File.rename(src_parked, src_mka)
    c1.result("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)
    c1.result("merge.save", "path" => saved_proj, "persistMetadata" => false)
  ensure
    c1.close
  end

  # In a brand new core process (previous session scratch dirs are gone), saved project must still mux nested tags!
  out_mka = File.join(tmp_dir, "reopened_plain_save.mka")
  c2 = start_client(tmp_dir, env)
  begin
    c2.result("merge.open", "path" => saved_proj)
    c2.result("merge.set", "key" => "destination", "value" => out_mka)
    c2.result("merge.run", "overwrite" => true)
    fin = c2.wait_for_notification("merge.finished")["params"]
    expect(fin["status"] == "ok", "mux from plain-saved project failed after restart: #{fin.inspect}")
  ensure
    c2.close
  end

  extracted_xml = File.join(tmp_dir, "reopened_tags.xml")
  expect(system(MKVEXTRACT, "-q", out_mka, "tags", extracted_xml), "mkvextract tags failed")
  doc = REXML::Document.new(File.read(extracted_xml))
  track_tags = doc.elements.to_a("//Tag[Targets/TrackUID]")
  actors = track_tags.flat_map { |tag| tag.elements.to_a("Simple[Name='ACTOR']") }
  jane = actors.find { |s| s.elements["String"]&.text == "Jane" }
  john = actors.find { |s| s.elements["String"]&.text == "John" }
  alex = jane && jane.elements["Simple[Name='CHARACTER']/String"]&.text
  expect(actors.size == 2 && jane && john && alex == "Alex",
         "expected Jane(CHARACTER=Alex) and John after plain save+restart:\n#{File.read(extracted_xml)}")
end

scenario "custom timestamps file is exposed in state and refused upfront by merge.installEncodedTrack" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "src.wav"), 4_800, channels: 1)
  repl = write_wav(File.join(tmp_dir, "repl.wav"), 4_800, channels: 1)
  ts_file = File.join(tmp_dir, "shifted.txt")
  File.write(ts_file, "# timestamp format v2\n3500\n3520\n")

  c.result("merge.new", "paths" => [ wav ])
  cfg = File.join(tmp_dir, "with_ts.mtxcfg")
  c.result("merge.save", "path" => cfg, "persistMetadata" => false)
  parsed = JSON.parse(File.read(cfg))
  parsed["input"]["files"]["0"]["tracks"]["0"]["timestamps"] = ts_file
  File.write(cfg, JSON.generate(parsed))

  opened = c.result("merge.open", "path" => cfg)
  orig = opened["tracks"].find { |t| t["type"] == "audio" }
  expect(orig && orig["timestamps"] == ts_file, "expected custom timestamps in merge.state: #{orig.inspect}")

  err = c.call("merge.installEncodedTrack", "track" => orig["id"], "path" => repl)["error"]
  expect(err && err["code"] == -32602 && err["message"].include?("timestamps"),
         "expected installEncodedTrack to refuse custom timestamps upfront, got #{err.inspect}")
  after = c.result("merge.state")
  expect(after["files"].size == 1 && after["tracks"].first["id"] == orig["id"],
         "project mutated after custom timestamps refusal: #{after.inspect}")
end

scenario "incomplete downloads refuse installEncodedTrack and merge.extract while stale complete sources remain allowed" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "pcm.wav"), 9 * 8_000 * 2, channels: 1, rate: 8_000)
  srt_lines = (0...9).map do |sec|
    format("%d\n00:00:%02d,000 --> 00:00:%02d,800\nCue %d\n\n", sec + 1, sec, sec, sec + 1)
  end.join
  srt = File.join(tmp_dir, "cues.srt")
  File.write(srt, srt_lines)

  full_mkv = File.join(tmp_dir, "full.mkv")
  expect(system(MKVMERGE, "-q", "--cluster-length", "1000ms", "-o", full_mkv, wav, srt), "failed to build full.mkv")
  full_bytes = File.binread(full_mkv)
  cut = (full_bytes.bytesize * 2) / 3
  short_mkv = File.join(tmp_dir, "download.mkv")
  File.binwrite(short_mkv, full_bytes.byteslice(0, cut))

  repl_mka = File.join(tmp_dir, "repl.mka")
  expect(system(MKVMERGE, "-q", "-o", repl_mka, wav), "failed to build repl.mka")

  complete_srt = "1\n00:00:00,000 --> 00:00:01,000\nComplete subtitle backup\n\n"
  existing_srt = File.join(tmp_dir, "extracted.srt")
  File.binwrite(existing_srt, complete_srt)

  st = c.result("merge.new", "paths" => [ short_mkv ])
  expect(st["files"].first["completeness"] == "short", "expected short completeness: #{st['files'].first.inspect}")
  audio_id = st["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  sub_id = st["tracks"].find { |t| t["type"] == "subtitles" }.fetch("id")

  enc_err = c.call("merge.installEncodedTrack", "track" => audio_id, "path" => repl_mka)["error"]
  expect(enc_err && enc_err["code"] == -32602 && enc_err["message"].include?("Wait for the download"),
         "expected incomplete refusal from installEncodedTrack: #{enc_err.inspect}")
  after_enc = c.result("merge.state")
  expect(after_enc["files"].size == 1 && after_enc["tracks"].find { |t| t["id"] == audio_id }["copy"] == true,
         "refused installEncodedTrack mutated state: #{after_enc.inspect}")

  ext_err = c.call("merge.extract", "track" => sub_id, "path" => existing_srt, "overwrite" => true)["error"]
  expect(ext_err && ext_err["code"] == -32602 && ext_err["message"].include?("Wait for the download"),
         "expected incomplete refusal from merge.extract: #{ext_err.inspect}")
  expect(File.binread(existing_srt) == complete_srt.b, "refused merge.extract overwrote existing SRT!")

  # Finish the download by appending the missing tail bytes, making it complete and stale relative to open.
  File.open(short_mkv, "ab") { |io| io.write(full_bytes.byteslice(cut, full_bytes.bytesize - cut)) }
  later = Time.now + 5
  File.utime(later, later, short_mkv)
  finished_state = c.result("merge.state")
  file_state = finished_state["files"].first
  expect(file_state["completeness"] == "complete" && file_state["stale"] == true,
         "expected completed+stale file after append: #{file_state.inspect}")

  c.result("merge.extract", "track" => sub_id, "path" => existing_srt, "overwrite" => true)
  ext_fin = c.wait_for_notification("merge.extractFinished")["params"]
  expect(ext_fin["status"] == "ok", "expected completed merge.extract to succeed: #{ext_fin.inspect}")
  expect(File.read(existing_srt).include?("Cue 9"), "expected all 9 cues after completion")

  installed = c.result("merge.installEncodedTrack", "track" => audio_id, "path" => repl_mka)["state"]
  expect(installed["files"].size == 2 && !installed["tracks"].find { |t| t["id"] == audio_id }["copy"],
         "expected completed+stale installEncodedTrack to succeed: #{installed.inspect}")
end

scenario "CLI project writes reject missing build inputs and overwriting source files while allowing in-place .mtxcfg edits" do |_c, tmp_dir|
  srt_body = "1\n00:00:00,000 --> 00:00:01,000\nKeep me intact\n\n"
  srt = File.join(tmp_dir, "clip.srt")
  File.write(srt, srt_body)
  proj = File.join(tmp_dir, "project.mtxcfg")
  other = File.join(tmp_dir, "other.srt")
  File.write(other, srt_body)

  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
  }

  _out, err, status = Open3.capture3(env, CORE, "build", srt)
  expect(status.exitstatus == 2 && err.include?("build needs"), "expected exit 2 for missing build inputs: #{status.inspect} #{err}")
  expect(File.read(srt) == srt_body, "build without inputs overwrote clip.srt!")

  _out, err, status = Open3.capture3(env, CORE, "build", srt, srt)
  expect(status.exitstatus == 1 && err.include?("overwrite a source"), "expected exit 1 for self-overwrite build: #{status.inspect} #{err}")
  expect(File.read(srt) == srt_body, "build self-overwrite destroyed clip.srt!")

  _out, err, status = Open3.capture3(env, CORE, "build", proj, srt)
  expect(status.success?, "valid build failed: #{err}")

  _out, err, status = Open3.capture3(env, CORE, "set", proj, srt, "title", "Nope")
  expect(status.exitstatus == 1 && err.include?("overwrite a source"), "expected exit 1 for set onto source: #{status.inspect} #{err}")
  expect(File.read(srt) == srt_body, "set overwrote source clip.srt!")

  _out, err, status = Open3.capture3(env, CORE, "remove", proj, srt, "0")
  expect(status.exitstatus == 1 && err.include?("overwrite a source"), "expected exit 1 for remove onto removed source: #{status.inspect} #{err}")
  expect(File.read(srt) == srt_body, "remove overwrote removed source clip.srt!")

  _out, err, status = Open3.capture3(env, CORE, "add", proj, other, other)
  expect(status.exitstatus == 1 && err.include?("overwrite a source"), "expected exit 1 for add onto added source: #{status.inspect} #{err}")
  expect(File.read(other) == srt_body, "add overwrote newly added source other.srt!")

  out, err, status = Open3.capture3(env, CORE, "set", proj, proj, "title", "Updated Title")
  expect(status.success? && out.include?("Updated Title"), "in-place .mtxcfg edit failed: #{err}")
  expect(JSON.parse(File.read(proj)).dig("global", "title") == "Updated Title", "in-place set did not persist")
end

scenario "CLI queue-run fails when an attempted job fails and ignores historical failures" do |_c, tmp_dir|
  srt = File.join(tmp_dir, "line.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nLine\n\n")
  proj = File.join(tmp_dir, "proj.mtxcfg")
  out_bad = File.join(tmp_dir, "out.mks")
  out_good = File.join(tmp_dir, "good.mks")

  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
  }

  _out, err, status = Open3.capture3(env, CORE, "build", proj, srt)
  expect(status.success?, "build failed: #{err}")
  _out, err, status = Open3.capture3(env, CORE, "set", proj, proj, "destination", out_bad)
  expect(status.success?, "set destination failed: #{err}")
  _out, err, status = Open3.capture3(env, CORE, "queue-add", proj, "start")
  expect(status.success?, "queue-add failed: #{err}")

  sentinel = "keep-me"
  File.write(out_bad, sentinel)

  out, _err, status = Open3.capture3(env, CORE, "queue-run", proj)
  expect(status.exitstatus == 1 && out.include?("failed out.mks"),
         "expected exit 1 on failed attempted job: status=#{status.exitstatus}\n#{out}")
  expect(File.read(out_bad) == sentinel, "failed queue-run clobbered destination!")

  # Historical failure with zero PendingAuto jobs in this invocation must exit 0.
  out2, _err, status2 = Open3.capture3(env, CORE, "queue-run", proj)
  expect(status2.success? && out2.include?("ran 0 job(s)"),
         "expected exit 0 with only historical failed job: status=#{status2.exitstatus}\n#{out2}")

  # A new valid job running alongside a historical failure must succeed and exit 0.
  _out, err, status = Open3.capture3(env, CORE, "set", proj, proj, "destination", out_good)
  expect(status.success?, "set good destination failed: #{err}")
  _out, err, status = Open3.capture3(env, CORE, "queue-add", proj, "start")
  expect(status.success?, "queue-add good failed: #{err}")

  out3, _err, status3 = Open3.capture3(env, CORE, "queue-run", proj)
  expect(status3.success? && out3.include?("ran 1 job(s)"),
         "expected exit 0 when only newly attempted job succeeded: status=#{status3.exitstatus}\n#{out3}")
  expect(File.file?(out_good), "expected valid queued output at #{out_good}")
end

scenario "editTags and installEncodedTrack read Vorbis CodecPrivate comments on Matroska/WebM without KaxTags" do |c, tmp_dir|
  ffmpeg = system("ffmpeg", "-version", out: File::NULL, err: File::NULL)
  raise SkipScenario, "ffmpeg is unavailable" if ffmpeg.nil?
  expect(ffmpeg, "ffmpeg -version failed")

  raw_webm = File.join(tmp_dir, "raw.webm")
  _out, err, st = Open3.capture3(
    "ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=0.3",
    "-ac", "2", "-c:a", "vorbis", "-strict", "-2", raw_webm
  )
  raise SkipScenario, "ffmpeg vorbis encode failed: #{err}" unless st.success? && File.file?(raw_webm)

  read_ebml_id = ->(bytes, pos) {
    first = bytes.getbyte(pos)
    n = 1
    mask = 0x80
    while (first & mask).zero?
      mask >>= 1
      n += 1
    end
    [ bytes.byteslice(pos, n), pos + n ]
  }
  read_ebml_size = ->(bytes, pos) {
    first = bytes.getbyte(pos)
    n = 1
    mask = 0x80
    while (first & mask).zero?
      mask >>= 1
      n += 1
    end
    val = first & (mask - 1)
    (1...n).each { |i| val = (val << 8) | bytes.getbyte(pos + i) }
    [ val, pos + n ]
  }
  ebml_el = ->(id_hex, payload) {
    id_bytes = [ id_hex ].pack("H*")
    size_bytes = [ 0x10000000 | payload.bytesize ].pack("N")
    id_bytes + size_bytes + payload
  }
  ebml_str = ->(id_hex, str) { ebml_el.call(id_hex, str.b) }
  ebml_uint = ->(id_hex, value) {
    bytes = []
    v = value
    begin
      bytes.unshift(v & 0xff)
      v >>= 8
    end while v > 0
    ebml_el.call(id_hex, bytes.pack("C*"))
  }

  raw = File.binread(raw_webm)
  _hdr_id, pos = read_ebml_id.call(raw, 0)
  hdr_sz, pos = read_ebml_size.call(raw, pos)
  pos += hdr_sz
  _seg_id, pos = read_ebml_id.call(raw, pos)
  seg_sz, pos = read_ebml_size.call(raw, pos)
  seg_end = pos + seg_sz

  tracks_payload = nil
  clusters = "".b
  while pos < seg_end
    cid, cpos = read_ebml_id.call(raw, pos)
    csz, ppos = read_ebml_size.call(raw, cpos)
    hex = cid.unpack1("H*")
    if hex == "1654ae6b"
      tracks_payload = raw.byteslice(ppos, csz)
    elsif hex == "1f43b675"
      clusters << raw.byteslice(pos, (ppos + csz) - pos)
    end
    pos = ppos + csz
  end
  expect(tracks_payload && !clusters.empty?, "expected Tracks and Cluster in raw ffmpeg WebM")

  # Extract the TrackEntry's KaxCodecPrivate (`63a2`).
  codec_private = nil
  tpos = 0
  while tpos < tracks_payload.bytesize
    tid, tcpos = read_ebml_id.call(tracks_payload, tpos)
    tsz, tppos = read_ebml_size.call(tracks_payload, tcpos)
    if tid.unpack1("H*") == "ae"
      epos = tppos
      eend = tppos + tsz
      while epos < eend
        eid, ecpos = read_ebml_id.call(tracks_payload, epos)
        esz, eppos = read_ebml_size.call(tracks_payload, ecpos)
        codec_private = tracks_payload.byteslice(eppos, esz) if eid.unpack1("H*") == "63a2"
        epos = eppos + esz
      end
    end
    tpos = tppos + tsz
  end
  expect(codec_private, "expected KaxCodecPrivate in ffmpeg WebM")

  # Unlace Xiph-laced Vorbis headers [ident, comment, setup] and rewrite packet 1 with comments.
  count_minus_1 = codec_private.getbyte(0)
  expect(count_minus_1 == 2, "expected 3 laced Vorbis headers, got #{count_minus_1 + 1}")
  upos = 1
  sizes = []
  count_minus_1.times do
    total = 0
    loop do
      b = codec_private.getbyte(upos)
      upos += 1
      total += b
      break if b < 255
    end
    sizes << total
  end
  ident_pkt = codec_private.byteslice(upos, sizes[0])
  setup_start = upos + sizes[0] + sizes[1]
  setup_pkt = codec_private.byteslice(setup_start, codec_private.bytesize - setup_start)

  vendor = "mtx-test".b
  comments = [ "ARTIST=Blender Foundation".b, "COPYRIGHT=(CC) Blender".b ]
  comment_pkt = "\x03vorbis".b + [ vendor.bytesize ].pack("V") + vendor + [ comments.size ].pack("V")
  comments.each { |entry| comment_pkt << [ entry.bytesize ].pack("V") << entry }
  comment_pkt << "\x01".b

  xiph_len = ->(n) { ("\xff".b * (n / 255)) + [ n % 255 ].pack("C") }
  new_private = [ 2 ].pack("C") + xiph_len.call(ident_pkt.bytesize) + xiph_len.call(comment_pkt.bytesize) +
                ident_pkt + comment_pkt + setup_pkt

  build_webm = ->(path, extra_l1: "".b, track_uid: 123_456_789) {
    ebml_header = ebml_el.call("1a45dfa3", ebml_str.call("4282", "webm") + ebml_uint.call("4287", 2) + ebml_uint.call("4285", 2))
    info = ebml_el.call("1549a966", ebml_uint.call("2ad7b1", 1_000_000) + ebml_str.call("4d80", "mtx-test") + ebml_str.call("5741", "mtx-test"))
    audio = ebml_el.call("e1", ebml_el.call("b5", [ 48_000.0 ].pack("G")) + ebml_uint.call("9f", 2))
    entry_payload = ebml_uint.call("d7", 1)
    entry_payload << ebml_uint.call("73c5", track_uid) if track_uid
    entry_payload << ebml_uint.call("83", 2) + ebml_str.call("86", "A_VORBIS") + ebml_el.call("63a2", new_private) + audio
    tracks = ebml_el.call("1654ae6b", ebml_el.call("ae", entry_payload))
    segment = ebml_el.call("18538067", info + tracks + extra_l1 + clusters)
    File.binwrite(path, ebml_header + segment)
  }

  vorbis_webm = File.join(tmp_dir, "vorbis_only.webm")
  build_webm.call(vorbis_webm)

  # Confirm zero KaxTags while mkvmerge -J still surfaces the Vorbis-comment track tags row.
  ext_empty, ext_err, ext_st = Open3.capture3(MKVEXTRACT, vorbis_webm, "tags")
  expect(ext_st.success? && ext_empty.empty?, "expected no KaxTags in fixture: #{ext_err} #{ext_empty.inspect}")
  id_json = JSON.parse(Open3.capture2(MKVMERGE, "-J", vorbis_webm).first)
  expect(id_json["track_tags"]&.size == 1 && id_json["track_tags"][0]["num_entries"] == 2,
         "expected 2 Vorbis-comment track tags from mkvmerge -J: #{id_json.inspect}")

  # 1. merge.editTags + merge.replaceMetadata + merge.run
  opened = c.result("merge.addFiles", "paths" => [ vorbis_webm ])
  tags_row = opened["tracks"].find { |t| t["type"] == "tags" }
  audio_row = opened["tracks"].find { |t| t["type"] == "audio" }
  expect(tags_row && audio_row, "expected tags and audio rows in #{opened.inspect}")

  export_dir = File.join(tmp_dir, "tags_edit")
  exported = c.result("merge.editTags", "track" => tags_row["id"], "into" => export_dir)
  xml_path = exported.fetch("path")
  xml_text = File.read(xml_path)
  expect(xml_text.include?("Blender Foundation") && xml_text.include?("(CC) Blender"),
         "expected Vorbis comment tags in exported XML:\n#{xml_text}")
  expect(!xml_text.include?("<TrackUID>"), "expected TrackUID stripped from exported XML:\n#{xml_text}")

  File.write(xml_path, xml_text.sub("Blender Foundation", "Edited Artist"))
  replaced = c.result("merge.replaceMetadata", "track" => tags_row["id"], "path" => xml_path)
  replaced_row = replaced["tracks"].find { |t| t["id"] == tags_row["id"] }
  expect(replaced_row["overridden"] && replaced_row["entries"] == 2, "unexpected overridden row: #{replaced_row.inspect}")

  out_mkv = File.join(tmp_dir, "edited.mkv")
  c.result("merge.set", "key" => "destination", "value" => out_mkv)
  c.result("merge.run", "overwrite" => true)
  fin = c.wait_for_notification("merge.finished")["params"]
  expect(fin["status"] == "ok", "mux to MKV failed: #{fin.inspect}")
  muxed_tags = Open3.capture2(MKVEXTRACT, out_mkv, "tags").first
  expect(muxed_tags.include?("Edited Artist") && muxed_tags.include?("(CC) Blender") && !muxed_tags.include?("Blender Foundation"),
         "unexpected tags after MKV mux:\n#{muxed_tags}")

  out_webm = File.join(tmp_dir, "edited.webm")
  c.result("merge.set", "key" => "destination", "value" => out_webm)
  c.result("merge.run", "overwrite" => true)
  fin_webm = c.wait_for_notification("merge.finished")["params"]
  expect(fin_webm["status"] == "ok", "mux to WebM failed: #{fin_webm.inspect}")
  expect(File.file?(out_webm), "expected edited.webm output")

  # 2. Re-open cleanly and verify merge.installEncodedTrack preserves Vorbis-comment tags.
  reopened = c.result("merge.new", "paths" => [ vorbis_webm ])
  tags_row2 = reopened["tracks"].find { |t| t["type"] == "tags" }
  audio_row2 = reopened["tracks"].find { |t| t["type"] == "audio" }
  repl_mka = File.join(tmp_dir, "replacement.mka")
  repl_wav = write_wav(File.join(tmp_dir, "repl.wav"), 48_000)
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", repl_mka, repl_wav),
         "could not build replacement mka")

  installed = c.result("merge.installEncodedTrack", "track" => audio_row2["id"], "path" => repl_mka)
  inst_tags = installed["state"]["tracks"].find { |t| t["id"] == tags_row2["id"] }
  expect(inst_tags && inst_tags["copy"] == false, "expected embedded Vorbis tags row deselected: #{inst_tags.inspect}")

  out_enc_mkv = File.join(tmp_dir, "encoded_with_vorbis_tags.mkv")
  c.result("merge.set", "key" => "destination", "value" => out_enc_mkv)
  c.result("merge.run", "overwrite" => true)
  fin_enc = c.wait_for_notification("merge.finished")["params"]
  expect(fin_enc["status"] == "ok", "mux after installEncodedTrack failed: #{fin_enc.inspect}")
  enc_tags = Open3.capture2(MKVEXTRACT, out_enc_mkv, "tags").first
  expect(enc_tags.include?("Blender Foundation") && enc_tags.include?("(CC) Blender"),
         "expected preserved Vorbis comments after installEncodedTrack:\n#{enc_tags}")

  # 3. Container KaxTags (stats + authored tag) alongside Vorbis CodecPrivate comments, plus TrackNumber fallback.
  simple_tag = ->(name, val) { ebml_el.call("67c8", ebml_str.call("45a3", name) + ebml_str.call("4487", val)) }
  targets_uid = ebml_el.call("63c0", ebml_uint.call("63c5", 123_456_789))
  container_tag = ebml_el.call("7373", targets_uid + simple_tag.call("_STATISTICS_TAGS", "BPS") +
                                       simple_tag.call("BPS", "96000") + simple_tag.call("COMMENT", "From Container"))
  kax_tags = ebml_el.call("1254c367", container_tag)

  both_webm = File.join(tmp_dir, "both.webm")
  build_webm.call(both_webm, extra_l1: kax_tags, track_uid: 123_456_789)
  both_opened = c.result("merge.new", "paths" => [ both_webm ])
  both_tags_row = both_opened["tracks"].find { |t| t["type"] == "tags" }
  expect(both_tags_row, "expected tags row for combined container+Vorbis WebM")
  both_xml = File.read(c.result("merge.editTags", "track" => both_tags_row["id"], "into" => File.join(tmp_dir, "both_edit")).fetch("path"))
  expect(both_xml.include?("Blender Foundation") && both_xml.include?("(CC) Blender") && both_xml.include?("From Container"),
         "expected merged container and Vorbis tags:\n#{both_xml}")
  expect(!both_xml.include?("_STATISTICS_TAGS") && !both_xml.include?("BPS"),
         "expected statistics tags omitted:\n#{both_xml}")

  no_uid_webm = File.join(tmp_dir, "vorbis_no_uid.webm")
  build_webm.call(no_uid_webm, track_uid: nil)
  no_uid_opened = c.result("merge.new", "paths" => [ no_uid_webm ])
  no_uid_tags_row = no_uid_opened["tracks"].find { |t| t["type"] == "tags" }
  expect(no_uid_tags_row, "expected tags row when KaxTrackUID is omitted")
  no_uid_xml = File.read(c.result("merge.editTags", "track" => no_uid_tags_row["id"], "into" => File.join(tmp_dir, "no_uid_edit")).fetch("path"))
  expect(no_uid_xml.include?("Blender Foundation") && no_uid_xml.include?("(CC) Blender"),
         "expected Vorbis comment tags via TrackNumber fallback:\n#{no_uid_xml}")
end

scenario "automatic destination follows the top file across batch add, incremental add, moveFiles, removeFiles, and undo while keeping manual edits" do |c, tmp_dir|
  avc = File.join(CORPUS_DIR, "fixtures", "bitdepth-avc-8.h264")
  sub_dir = File.join(tmp_dir, "subs")
  vid_dir = File.join(tmp_dir, "videos")
  FileUtils.mkdir_p([ sub_dir, vid_dir ])

  alpha_srt = File.join(tmp_dir, "Alpha.srt")
  subs_srt = File.join(sub_dir, "Subs.srt")
  srt_body = "1\n00:00:00,000 --> 00:00:01,000\nLine\n\n"
  File.write(alpha_srt, srt_body)
  File.write(subs_srt, srt_body)

  zebra_mkv = bare_mkv(tmp_dir, "Zebra.mkv", 1, [ avc ])
  movie_mkv = bare_mkv(vid_dir, "Movie.mkv", 1, [ avc ])
  second_mkv = bare_mkv(vid_dir, "Second.mkv", 1, [ avc ])

  # 1. Batch open: video sorts to row 0 ahead of subtitles opened earlier in the batch.
  batch = c.result("merge.addFiles", "paths" => [ alpha_srt, zebra_mkv ])
  expect(batch["files"][0]["fileName"] == zebra_mkv, "expected Zebra.mkv at row 0, got #{batch['files'].inspect}")
  expect(batch["global"]["destination"] == File.join(tmp_dir, "Zebra (1).mkv"),
         "expected batch destination from top video file Zebra.mkv, got #{batch['global']['destination'].inspect}")

  # 2. Two-step open across directories: higher-priority video promoted to row 0 updates directory + stem.
  s1 = c.result("merge.new", "paths" => [ subs_srt ])
  expect(s1["global"]["destination"] == File.join(sub_dir, "Subs.mks"),
         "expected initial subs destination, got #{s1['global']['destination'].inspect}")

  s2 = c.result("merge.addFiles", "paths" => [ movie_mkv ])
  expect(s2["files"][0]["fileName"] == movie_mkv, "expected Movie.mkv promoted to row 0: #{s2['files'].inspect}")
  expect(s2["global"]["destination"] == File.join(vid_dir, "Movie (1).mkv"),
         "expected destination promoted to Movie.mkv's dir and stem, got #{s2['global']['destination'].inspect}")

  # Adding a second video later leaves Movie.mkv at row 0 and keeps Movie (1).mkv.
  s3 = c.result("merge.addFiles", "paths" => [ second_mkv ])
  expect(s3["files"][0]["fileName"] == movie_mkv, "expected Movie.mkv to stay at row 0: #{s3['files'].inspect}")
  expect(s3["global"]["destination"] == File.join(vid_dir, "Movie (1).mkv"),
         "expected destination to remain Movie (1).mkv, got #{s3['global']['destination'].inspect}")

  movie_id = s3["files"][0]["id"]
  second_id = s3["files"][1]["id"]

  # 3. Moving row 1 to row 0 updates destination; boundary no-op returns moved: false; undo restores both.
  moved_up = c.result("merge.moveFiles", "files" => [ second_id ], "direction" => "up")
  expect(moved_up["moved"] == true && moved_up["files"][0]["id"] == second_id,
         "expected Second.mkv moved to row 0: #{moved_up.inspect}")
  expect(moved_up["global"]["destination"] == File.join(vid_dir, "Second (1).mkv"),
         "expected destination updated to Second (1).mkv after moveFiles, got #{moved_up['global']['destination'].inspect}")

  noop = c.result("merge.moveFiles", "files" => [ second_id ], "direction" => "up")
  expect(noop["moved"] == false && noop["global"]["destination"] == File.join(vid_dir, "Second (1).mkv"),
         "expected boundary move to report moved: false and keep destination: #{noop.inspect}")

  undone = c.result("merge.undo")
  expect(undone["files"][0]["id"] == movie_id && undone["global"]["destination"] == File.join(vid_dir, "Movie (1).mkv"),
         "expected undo to restore Movie.mkv at row 0 and Movie (1).mkv destination: #{undone.inspect}")

  # 4. Removing the top file updates destination to the new row 0 file.
  removed = c.result("merge.removeFiles", "files" => [ movie_id ])
  expect(removed["files"][0]["id"] == second_id, "expected Second.mkv at row 0 after remove: #{removed['files'].inspect}")
  expect(removed["global"]["destination"] == File.join(vid_dir, "Second (1).mkv"),
         "expected destination updated to Second (1).mkv after removing top file, got #{removed['global']['destination'].inspect}")

  # 5. Manual destination edits stay untouched across add, moveFiles, removeFiles, and setCopy.
  custom = File.join(tmp_dir, "Custom Output.mkv")
  c.result("merge.new", "paths" => [ subs_srt ])
  c.result("merge.set", "key" => "destination", "value" => custom)

  after_vid1 = c.result("merge.addFiles", "paths" => [ movie_mkv ])
  expect(after_vid1["files"][0]["fileName"] == movie_mkv && after_vid1["global"]["destination"] == custom,
         "adding top video overwrote manual destination: #{after_vid1['global']['destination'].inspect}")

  after_vid2 = c.result("merge.addFiles", "paths" => [ second_mkv ])
  expect(after_vid2["global"]["destination"] == custom,
         "adding second video overwrote manual destination: #{after_vid2['global']['destination'].inspect}")

  m_id = after_vid2["files"][0]["id"]
  sec_id = after_vid2["files"][1]["id"]
  after_move = c.result("merge.moveFiles", "files" => [ sec_id ], "direction" => "up")
  expect(after_move["files"][0]["id"] == sec_id && after_move["global"]["destination"] == custom,
         "moving top file overwrote manual destination: #{after_move['global']['destination'].inspect}")

  after_remove = c.result("merge.removeFiles", "files" => [ sec_id ])
  expect(after_remove["files"][0]["id"] == m_id && after_remove["global"]["destination"] == custom,
         "removing top file overwrote manual destination: #{after_remove['global']['destination'].inspect}")

  vid_track = after_remove["tracks"].find { |t| t["type"] == "video" }
  expect(vid_track, "expected video track")
  c.result("merge.setCopy", "tracks" => [ vid_track["id"] ], "copy" => false)
  expect(c.result("merge.state")["global"]["destination"] == custom,
         "setCopy overwrote manual destination")
end

scenario "merge.addFiles accepts atomic attachments with single undo and upfront WebM/file validation" do |c, tmp_dir|
  hello = c.result("core.hello")
  expect(hello["capabilities"].include?("addFilesAttachments"),
         "expected addFilesAttachments capability in core.hello: #{hello.inspect}")
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)
  img = write_png(File.join(tmp_dir, "cover.png"))
  missing_att = File.join(tmp_dir, "missing.png")
  empty_att = File.join(tmp_dir, "empty.txt")
  File.write(empty_att, "")

  # 1. Invalid attachment aborts merge.addFiles before adding the media file.
  err_missing = c.call("merge.addFiles", "paths" => [ wav ], "attachments" => [ missing_att ])["error"]
  expect(err_missing && err_missing["code"] == -32602, "expected InvalidParams for missing attachment: #{err_missing.inspect}")
  expect(c.result("merge.state")["files"].empty?, "failed addFiles left files behind")

  err_empty = c.call("merge.addFiles", "paths" => [ wav ], "attachments" => [ empty_att ])["error"]
  expect(err_empty && err_empty["code"] == -32602, "expected InvalidParams for empty attachment: #{err_empty.inspect}")
  expect(c.result("merge.state")["files"].empty?, "failed addFiles with empty attachment left files behind")

  # 2. Valid media + attachment adds both atomically, and one undo/redo toggles both.
  added = c.result("merge.addFiles", "paths" => [ wav ], "attachments" => [ img ])
  expect(added["files"].size == 1, "expected 1 media file: #{added['files'].inspect}")
  att = added["tracks"].find { |t| t["type"] == "attachment" }
  expect(att && att["name"] == "cover.png", "expected cover.png attachment in #{added['tracks'].inspect}")

  undone = c.result("merge.undo")
  expect(undone["files"].empty? && undone["tracks"].none? { |t| t["type"] == "attachment" },
         "single undo must revert both media and attachment: #{undone.inspect}")

  redone = c.result("merge.redo")
  expect(redone["files"].size == 1 && redone["tracks"].any? { |t| t["type"] == "attachment" && t["name"] == "cover.png" },
         "single redo must restore both media and attachment: #{redone.inspect}")

  # 3. WebM mode refuses addFiles with attachments upfront without adding the media file.
  c.result("merge.new")
  c.result("merge.set", "key" => "webm", "value" => true)
  err_webm = c.call("merge.addFiles", "paths" => [ wav ], "attachments" => [ img ])["error"]
  expect(err_webm && err_webm["code"] == -32602 && err_webm["message"].include?("WebM"),
         "expected WebM attachment refusal: #{err_webm.inspect}")
  expect(c.result("merge.state")["files"].empty?, "refused WebM addFiles left media file behind")
end

scenario "open XML classification handles USF subtitles, chapter XML imports, validation errors, and atomic undo/redo" do |c, tmp_dir|
  ex1 = File.join(ROOT_DIR, "examples", "example-chapters-1.xml")
  ex2 = File.join(ROOT_DIR, "examples", "example-chapters-2.xml")
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)
  img = write_png(File.join(tmp_dir, "cover.png"))

  usf1 = File.join(tmp_dir, "sub1.xml")
  usf2 = File.join(tmp_dir, "sub2.xml")
  [usf1, usf2].each_with_index do |path, idx|
    File.write(path, <<~XML)
      <?xml version="1.0" encoding="UTF-8"?>
      <USFSubtitles version="1.0">
        <subtitles>
          <subtitle start="00:00:00.000" stop="00:00:01.000"><text>Line #{idx + 1}</text></subtitle>
        </subtitles>
      </USFSubtitles>
    XML
  end

  # 1. Two USF XMLs -> two normal subtitle tracks, no standalone chapters row.
  usf_only = c.result("merge.addFiles", "paths" => [ usf1, usf2 ])
  expect(usf_only["files"].size == 2, "expected 2 USF sources: #{usf_only['files'].inspect}")
  expect(usf_only["tracks"].none? { |t| t["type"] == "chapters" }, "USF must not become chapters row")

  # 2. USF XML + chapter XML in merge.new -> USF source + standalone chapters row; destination from USF.
  mixed_new = c.result("merge.new", "paths" => [ usf1, ex2 ])
  expect(mixed_new["files"].size == 1, "expected 1 USF file: #{mixed_new['files'].inspect}")
  chap = mixed_new["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap && chap["id"] == "chapters" && chap["file"].nil? && chap["entries"] == 2 && chap["name"] == "example-chapters-2.xml",
         "expected standalone 2-entry chapters row: #{chap.inspect}")
  expect(File.basename(mixed_new["global"]["destination"]).start_with?("sub1"),
         "destination should follow USF media rather than chapters XML: #{mixed_new['global']['destination'].inspect}")
  expect(mixed_new["notices"] && !mixed_new["notices"].empty?, "expected import notice: #{mixed_new.inspect}")

  # 3. Media + chapter XML + attachment in one merge.addFiles -> single undo/redo toggles all three.
  c.result("merge.new")
  tri = c.result("merge.addFiles", "paths" => [ wav, ex2 ], "attachments" => [ img ])
  expect(tri["files"].size == 1 && tri["tracks"].any? { |t| t["id"] == "chapters" } && tri["tracks"].any? { |t| t["type"] == "attachment" },
         "expected media + chapters + attachment in one batch: #{tri.inspect}")
  undone = c.result("merge.undo")
  expect(undone["files"].empty? && undone["tracks"].empty?, "single undo must clear media, chapters, and attachment: #{undone.inspect}")
  redone = c.result("merge.redo")
  expect(redone["files"].size == 1 && redone["tracks"].any? { |t| t["id"] == "chapters" } && redone["tracks"].any? { |t| t["type"] == "attachment" },
         "single redo must restore media, chapters, and attachment: #{redone.inspect}")

  # 4. Chapters alone on empty workspace fails, preserves existing project on merge.new, succeeds on open project.
  err_new_empty = c.call("merge.new", "paths" => [ ex2 ])["error"]
  expect(err_new_empty && err_new_empty["code"] == -32602 && err_new_empty["message"].include?("media"),
         "expected empty merge.new chapters refusal: #{err_new_empty.inspect}")
  expect(c.result("merge.state")["files"].size == 1, "failed merge.new must preserve open project")

  c.result("merge.new")
  err_add_empty = c.call("merge.addFiles", "paths" => [ ex2 ])["error"]
  expect(err_add_empty && err_add_empty["code"] == -32602 && err_add_empty["message"].include?("media"),
         "expected empty addFiles chapters refusal: #{err_add_empty.inspect}")

  c.result("merge.new", "paths" => [ wav ])
  added_chap = c.result("merge.addFiles", "paths" => [ ex2 ])
  expect(added_chap["tracks"].any? { |t| t["id"] == "chapters" && t["entries"] == 2 }, "expected imported chapters on open project")

  # Reopening exact same active file alone -> notice, no extra undo step.
  reopened_same = c.result("merge.addFiles", "paths" => [ ex2 ])
  expect(reopened_same["notices"] && reopened_same["notices"].any? { |n| n.include?("already active") },
         "expected already-active notice: #{reopened_same.inspect}")
  after_undo = c.result("merge.undo")
  expect(after_undo["tracks"].none? { |t| t["id"] == "chapters" }, "reopen no-op must not push an undo step")
  c.result("merge.redo")

  # 5. Two chapter XMLs -> atomic reject naming both, preserving state and undo.
  err_two = c.call("merge.addFiles", "paths" => [ wav, ex1, ex2 ])["error"]
  expect(err_two && err_two["code"] == -32602 && err_two["message"].include?("example-chapters-1.xml") && err_two["message"].include?("example-chapters-2.xml"),
         "expected 2-chapter refusal naming both files: #{err_two.inspect}")
  err_new_two = c.call("merge.new", "paths" => [ wav, ex1, ex2 ])["error"]
  expect(err_new_two && err_new_two["code"] == -32602, "expected merge.new 2-chapter refusal: #{err_new_two.inspect}")
  expect(c.result("merge.state")["files"].size == 1, "failed 2-chapter merge.new must keep existing project")

  # 6. Tags XML, segment Info XML, malformed XML, empty <Chapters/>, missing <?xml?> declaration, and competing --chapters.
  tags_xml = File.join(tmp_dir, "tags_role.xml")
  File.write(tags_xml, "<Tags><Tag><Simple><Name>TITLE</Name><String>X</String></Simple></Tag></Tags>")
  err_tags = c.call("merge.addFiles", "paths" => [ tags_xml ])["error"]
  expect(err_tags && err_tags["code"] == -32602 && err_tags["message"].downcase.include?("tags"), "expected tags XML refusal: #{err_tags.inspect}")

  info_xml = File.join(tmp_dir, "info_role.xml")
  File.write(info_xml, "<Info><Title>Segment</Title></Info>")
  err_info = c.call("merge.addFiles", "paths" => [ info_xml ])["error"]
  expect(err_info && err_info["code"] == -32602 && err_info["message"].downcase.include?("segment-info"), "expected info XML refusal: #{err_info.inspect}")

  bad_xml = File.join(tmp_dir, "malformed.xml")
  File.write(bad_xml, "<Chapters><EditionEntry>")
  expect(c.call("merge.addFiles", "paths" => [ bad_xml ])["error"]["code"] == -32602, "expected malformed XML refusal")

  empty_chap = File.join(tmp_dir, "empty_chapters.xml")
  File.write(empty_chap, "<?xml version=\"1.0\"?><Chapters/>")
  expect(c.call("merge.addFiles", "paths" => [ empty_chap ])["error"]["code"] == -32602, "expected empty <Chapters/> refusal")

  no_decl = File.join(tmp_dir, "no_decl.xml")
  File.write(no_decl, File.read(ex2, encoding: "BINARY").sub(/\A<\?xml[^?]*\?>\s*/m, ""))
  err_decl = c.call("merge.addFiles", "paths" => [ no_decl ])["error"]
  expect(err_decl && err_decl["code"] == -32602 && err_decl["message"].include?("<?xml"), "expected missing <?xml?> refusal: #{err_decl.inspect}")

  c.result("merge.set", "key" => "additional-options", "value" => "--chapters other.txt")
  err_comp = c.call("merge.addFiles", "paths" => [ ex1 ])["error"]
  expect(err_comp && err_comp["code"] == -32602 && err_comp["message"].include?("--chapters"), "expected competing --chapters refusal: #{err_comp.inspect}")
end

scenario "external chapter XML resolves embedded conflicts, verifies muxed counts/encoding, and guards parked edits" do |c, tmp_dir|
  ex1 = File.join(ROOT_DIR, "examples", "example-chapters-1.xml")
  ex2 = File.join(ROOT_DIR, "examples", "example-chapters-2.xml")
  src_mkv = bare_mkv(tmp_dir, "with_chap.mkv", 2, ["--chapters", ex2])
  src2_mkv = bare_mkv(tmp_dir, "second_chap.mkv", 2, ["--chapters", ex1])

  # Startup establishes a baseline. Only an interactive import can be undone.
  initial = c.result("merge.new", "paths" => [ src_mkv, ex2 ])
  expect(!initial.dig("undo", "can") && initial["notices"].join.include?("deselected embedded chapters") &&
         initial["notices"].join.include?("Space to re-enable embedded chapters") &&
         !initial["notices"].join.include?("undo"), "startup promised an unavailable undo: #{initial['notices'].inspect}")
  c.result("merge.new")

  # 1. Source with embedded chapters + ex2 -> embedded deselected, standalone active, notice emitted.
  opened = c.result("merge.addFiles", "paths" => [ src_mkv, ex2 ])
  emb = opened["tracks"].find { |t| t["type"] == "chapters" && t["file"] }
  ext = opened["tracks"].find { |t| t["id"] == "chapters" }
  expect(emb && emb["copy"] == false, "expected embedded chapters deselected: #{emb.inspect}")
  expect(ext && ext["copy"] == true && ext["entries"] == 2, "expected active standalone chapters: #{ext.inspect}")
  expect(opened["notices"] && opened["notices"].any? { |n| n.include?("deselected embedded chapters") && n.include?("Space to re-enable embedded chapters") },
         "expected deselection notice: #{opened.inspect}")
  expect(opened.dig("undo", "can") && opened["notices"].join.include?("u to undo"), "missing undo hint for Open")

  opts = c.result("merge.buildOptions")["options"]
  expect(opts.include?("--no-chapters") && opts.include?("--chapters") && opts.include?(ex2),
         "expected --no-chapters and --chapters in buildOptions: #{opts.inspect}")

  # Mux and extract: 1 edition, 8 atoms, 6 nested atoms, ISO-8859-1 Ouvertüre preserved.
  out1 = File.join(tmp_dir, "single.mkv")
  c.result("merge.set", "key" => "destination", "value" => out1)
  c.result("merge.run")
  outcome1 = c.wait_for_notification("merge.finished")["params"]
  expect(outcome1["status"] == "ok", "single mux failed: #{outcome1.inspect}")
  extracted1, st1 = Open3.capture2(MKVEXTRACT, out1, "chapters")
  expect(st1.success?, "mkvextract chapters failed")
  doc1 = REXML::Document.new(extracted1)
  editions1 = doc1.elements.to_a("//EditionEntry")
  atoms1 = doc1.elements.to_a("//ChapterAtom")
  nested1 = doc1.elements.to_a("//ChapterAtom/ChapterAtom")
  expect(editions1.size == 1 && atoms1.size == 8 && nested1.size == 6,
         "expected 1 edition, 8 atoms, 6 nested; got #{editions1.size}/#{atoms1.size}/#{nested1.size}")
  expect(extracted1.force_encoding("UTF-8").include?("Ouvertüre"), "expected Ouvertüre title preserved:\n#{extracted1}")

  # 2. Toggle embedded back ON -> mux extracts 2 editions / 16 atoms.
  c.result("merge.setCopy", "tracks" => [ emb["id"] ], "copy" => true)
  out2 = File.join(tmp_dir, "both.mkv")
  c.result("merge.set", "key" => "destination", "value" => out2)
  c.result("merge.run")
  outcome2 = c.wait_for_notification("merge.finished")["params"]
  expect(outcome2["status"] == "ok", "both mux failed: #{outcome2.inspect}")
  extracted2, st2 = Open3.capture2(MKVEXTRACT, out2, "chapters")
  expect(st2.success?, "mkvextract both chapters failed")
  doc2 = REXML::Document.new(extracted2)
  expect(doc2.elements.to_a("//EditionEntry").size == 2 && doc2.elements.to_a("//ChapterAtom").size == 16,
         "expected 2 editions / 16 atoms when embedded re-enabled")

  # 3. Adding second source onto active standalone chapters keeps its embedded chapters selected + notice.
  c.result("merge.setCopy", "tracks" => [ emb["id"] ], "copy" => false)
  added_src2 = c.result("merge.addFiles", "paths" => [ src2_mkv ])
  src2_id = added_src2["files"].last["id"]
  emb2 = added_src2["tracks"].find { |t| t["file"] == src2_id && t["type"] == "chapters" }
  expect(emb2 && emb2["copy"] == true, "expected second source embedded chapters kept selected: #{emb2.inspect}")
  expect(added_src2["notices"] && added_src2["notices"].any? { |n| n.include?("second_chap.mkv") },
         "expected added embedded chapters notice: #{added_src2.inspect}")

  # Closing unrelated source preserves standalone chapters; closing last source clears them (undoable).
  after_close_second = c.result("merge.removeFiles", "files" => [ src2_id ])
  expect(after_close_second["tracks"].any? { |t| t["id"] == "chapters" }, "closing unrelated source must keep standalone chapters")

  # 4. Parked embedded override guards and ownership transitions.
  c.result("merge.new", "paths" => [ src_mkv ])
  emb_fresh = c.result("merge.state")["tracks"].find { |t| t["type"] == "chapters" }
  parked_path = File.join(tmp_dir, "parked_ex1.xml")
  FileUtils.cp(ex1, parked_path)
  c.result("merge.replaceMetadata", "track" => emb_fresh["id"], "path" => parked_path)
  displaced = c.result("merge.addFiles", "paths" => [ ex2 ])
  emb_parked = displaced["tracks"].find { |t| t["id"] == emb_fresh["id"] }
  expect(emb_parked && emb_parked["overridden"] && emb_parked["copy"] == false,
         "expected parked edited embedded chapters: #{emb_parked.inspect}")
  expect(displaced["tracks"].any? { |t| t["id"] == "chapters" }, "expected standalone chapters row after displacing edited embedded row")

  # Guards while standalone chapters active:
  expect(c.call("merge.replaceMetadata", "track" => emb_fresh["id"], "path" => parked_path)["error"]["code"] == -32602,
         "expected non-empty replaceMetadata on parked embedded row to fail")
  expect(c.call("merge.setCopy", "tracks" => [ emb_fresh["id"] ], "copy" => true)["error"]["code"] == -32602,
         "expected setCopy(true) on parked embedded row to fail")
  emb_copy_err = c.call("merge.editTracks", "edits" => [ { "kind" => "copy", "track" => emb_fresh["id"], "copy" => true } ])["error"]
  expect(emb_copy_err && emb_copy_err["code"] == -32602 && emb_copy_err["message"].to_s.include?("Remove external chapters first"),
         "expected editTracks copy=true on parked embedded row to fail in handler, got #{emb_copy_err.inspect}")
  expect(c.call("merge.setCopy", "tracks" => [ "chapters" ], "copy" => false)["error"]["code"] == -32602,
         "expected setCopy(false) on standalone chapters to fail")
  chap_copy_err = c.call("merge.editTracks", "edits" => [ { "kind" => "copy", "track" => "chapters", "copy" => false } ])["error"]
  expect(chap_copy_err && chap_copy_err["code"] == -32602 && chap_copy_err["message"].to_s.include?("External chapters"),
         "expected editTracks on standalone chapters to fail in handler, got #{chap_copy_err.inspect}")

  # Remove standalone chapters via empty replaceMetadata, reactivate parked row cleanly.
  removed_chap = c.result("merge.replaceMetadata", "track" => "chapters", "path" => "")
  expect(removed_chap["tracks"].none? { |t| t["id"] == "chapters" }, "expected standalone chapters removed")
  reactivated = c.result("merge.setCopy", "tracks" => [ emb_fresh["id"] ], "copy" => true)["state"]
  emb_back = reactivated["tracks"].find { |t| t["id"] == emb_fresh["id"] }
  expect(emb_back && emb_back["overridden"] && emb_back["copy"] == true && reactivated["tracks"].none? { |t| t["id"] == "chapters" },
         "expected parked edit reactivated under its original row: #{reactivated.inspect}")

  # Importing the same path held by a displaced parked row must not let the parked row hijack standalone ownership.
  c.result("merge.replaceMetadata", "track" => emb_fresh["id"], "path" => parked_path)
  c.result("merge.addFiles", "paths" => [ ex2 ])
  reimported_parked = c.result("merge.addFiles", "paths" => [ parked_path ])
  expect(reimported_parked["tracks"].any? { |t| t["id"] == "chapters" && t["path"] == File.expand_path(parked_path) },
         "expected standalone row for imported parked_path: #{reimported_parked.inspect}")
  noop_again = c.result("merge.addFiles", "paths" => [ parked_path ])
  expect(noop_again["notices"] && noop_again["notices"].any? { |n| n.include?("already active") },
         "expected already active notice: #{noop_again.inspect}")

  # Closing the last source file clears standalone chapters, and undo restores both.
  f0_id = c.result("merge.state")["files"].first["id"]
  empty_after_close = c.result("merge.removeFiles", "files" => [ f0_id ])
  expect(empty_after_close["files"].empty? && empty_after_close["tracks"].empty?,
         "closing last file must clear standalone chapters: #{empty_after_close.inspect}")
  restored_last = c.result("merge.undo")
  expect(restored_last["files"].size == 1 && restored_last["tracks"].any? { |t| t["id"] == "chapters" },
         "undo after closing last file must restore file and standalone chapters: #{restored_last.inspect}")
end

scenario "standalone chapter edits persist across save and queued CWD, and unreadable files refuse mux" do |c, tmp_dir|
  ex1 = File.join(ROOT_DIR, "examples", "example-chapters-1.xml")
  ex2 = File.join(ROOT_DIR, "examples", "example-chapters-2.xml")
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)

  # 1. Untouched external import keeps original path on persistMetadata=true save.
  c.result("merge.new", "paths" => [ wav, ex2 ])
  untouched_proj = File.join(tmp_dir, "untouched.mtxcfg")
  c.result("merge.save", "path" => untouched_proj, "persistMetadata" => true)
  reopened_untouched = c.result("merge.open", "path" => untouched_proj)
  chap_untouched = reopened_untouched["tracks"].find { |t| t["id"] == "chapters" }
  expect(chap_untouched && chap_untouched["path"] == File.expand_path(ex2),
         "untouched external chapters must keep original path: #{chap_untouched.inspect}")

  # 2. Scratch-edited standalone chapters copy into persistMetadata asset dir and survive deleting scratch.
  scratch_edit = File.join(tmp_dir, "scratch_chapters", "edited.xml")
  FileUtils.mkdir_p(File.dirname(scratch_edit))
  edited_bytes = File.read(ex2, encoding: "BINARY").sub("erster Akt".b, "Edited Act".b)
  File.binwrite(scratch_edit, edited_bytes)
  c.result("merge.replaceMetadata", "track" => "chapters", "path" => scratch_edit)
  saved_proj = File.join(tmp_dir, "persisted.mtxcfg")
  c.result("merge.save", "path" => saved_proj, "persistMetadata" => true)
  FileUtils.rm_rf(File.dirname(scratch_edit))

  reopened = c.result("merge.open", "path" => saved_proj)
  chap_saved = reopened["tracks"].find { |t| t["id"] == "chapters" }
  expect(chap_saved && chap_saved["entries"] == 2 && File.file?(chap_saved["path"]),
         "expected persisted standalone chapters after scratch cleanup: #{chap_saved.inspect}")
  expect(File.read(chap_saved["path"], encoding: "BINARY").include?("Edited Act".b), "expected Edited Act in persisted XML")

  # 3. Queued job with scratch-edited standalone chapters runs from another CWD after deleting scratch.
  dir_a = File.join(tmp_dir, "job_a")
  dir_b = File.join(tmp_dir, "job_b")
  state_dir = File.join(tmp_dir, "job_state")
  FileUtils.mkdir_p([ dir_a, dir_b, state_dir ])
  env = { "MKVTOOLNIX_GUI_STATE_DIR" => state_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(state_dir, "prefs.ini") }
  wav_a = write_wav(File.join(dir_a, "audio.wav"), 48_000)
  q_edit = File.join(tmp_dir, "queue_scratch", "edited_q.xml")
  FileUtils.mkdir_p(File.dirname(q_edit))
  File.binwrite(q_edit, edited_bytes)
  client_a = start_client(dir_a, env)
  begin
    client_a.result("merge.new", "paths" => [ wav_a, ex2 ])
    client_a.result("merge.replaceMetadata", "track" => "chapters", "path" => q_edit)
    client_a.result("merge.set", "key" => "destination", "value" => File.join(dir_a, "queued.mkv"))
    job = client_a.result("jobs.add", "description" => "edited standalone chapters", "startNow" => true)
    expect(job["uuid"], "expected job uuid")
  ensure
    client_a.close
  end
  FileUtils.rm_rf(File.dirname(q_edit))
  client_b = start_client(dir_b, env)
  begin
    ran = client_b.result("jobs.runPending")
    expect(ran["ran"] == 1, "expected 1 queued job to run: #{ran.inspect}")
    listed = client_b.result("jobs.list")["jobs"]
    expect(listed.first && listed.first["status"] == "ok", "expected ok queued mux: #{listed.inspect}")
  ensure
    client_b.close
  end
  extracted_q, st_q = Open3.capture2(MKVEXTRACT, File.join(dir_a, "queued.mkv"), "chapters")
  expect(st_q.success? && extracted_q.include?("Edited Act"), "expected Edited Act in queued output:\n#{extracted_q}")

  # 4. Deleted external chapters file sets metadataUnread without entries and refuses merge.run preflight.
  vanishing = File.join(tmp_dir, "vanishing.xml")
  FileUtils.cp(ex1, vanishing)
  c.result("merge.new", "paths" => [ wav, vanishing ])
  File.delete(vanishing)
  unread_state = c.result("merge.state")
  bad_chap = unread_state["tracks"].find { |t| t["id"] == "chapters" }
  expect(bad_chap && !bad_chap.key?("entries") && bad_chap["metadataUnread"].to_s.include?("vanishing.xml"),
         "expected metadataUnread without entries on missing external chapters: #{bad_chap.inspect}")
  err_run = c.call("merge.run")["error"]
  expect(err_run && err_run["code"] == -32002 && err_run["message"].include?("vanishing.xml"),
         "expected merge.run preflight refusal for missing external chapters: #{err_run.inspect}")
end

scenario "WebM chapter warnings follow the effective destination and authored XML fields" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)
  plain = File.join(tmp_dir, "plain.xml")
  File.write(plain, <<~XML)
    <?xml version="1.0"?>
    <Chapters><EditionEntry EditionFlagOrdered="0">
      <ChapterAtom ChapterTimeStart="00:00:00.000" ChapterFlagEnabled="1">
        <ChapterDisplay><ChapterString>Intro</ChapterString><ChapterLanguage>eng</ChapterLanguage></ChapterDisplay>
      </ChapterAtom>
    </EditionEntry></Chapters>
  XML
  hidden = File.join(tmp_dir, "hidden.xml")
  File.write(hidden, File.read(plain).sub('ChapterFlagEnabled="1"', 'ChapterFlagHidden="1"'))
  warning = ->(state) { state.dig("global", "webmChapterWarning") }

  c.result("merge.new", "paths" => [ wav ])
  c.result("merge.set", "key" => "webm", "value" => true)
  simple = c.result("merge.addFiles", "paths" => [ plain ])
  expect(!warning.call(simple) && !simple["notices"].join.include?("WebM"), "warned for synthesized UID or language")
  added = c.result("merge.addFiles", "paths" => [ hidden ])
  message = warning.call(added)
  expect(message.to_s.include?("ChapterFlagHidden") && added["notices"].first == message, "missing WebM import warning")

  initial = c.result("merge.new", "paths" => [ wav, hidden ])
  expect(!warning.call(initial), "warned for Matroska output")
  changed = c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "out.webm"))
  expect(warning.call(changed["state"]) == message, "missing warning after destination change")
  expect(!warning.call(c.result("merge.undo")), "undo kept a stale WebM warning")
  expect(warning.call(c.result("merge.redo")) == message, "redo lost the WebM warning")
  saved = File.join(tmp_dir, "webm.mtxcfg")
  c.result("merge.save", "path" => saved)
  expect(warning.call(c.result("merge.open", "path" => saved)) == message, "reopen lost the WebM warning")
  replaced = c.result("merge.replaceMetadata", "track" => "chapters", "path" => plain)
  expect(!warning.call(replaced), "replacing chapters kept a stale warning")
end

scenario "WebM mux reports dropped chapter fields and preserves chapter titles" do |c, tmp_dir|
  opus = File.join(tmp_dir, "opus.webm")
  ok = system("ffmpeg", "-y", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.5",
              "-c:a", "libopus", opus, out: File::NULL, err: File::NULL)
  raise SkipScenario, "ffmpeg with libopus is unavailable" unless ok

  xml = File.join(ROOT_DIR, "examples", "example-chapters-1.xml")
  output = File.join(tmp_dir, "out.webm")
  c.result("merge.new", "paths" => [ opus, xml ])
  changed = c.result("merge.set", "key" => "destination", "value" => output)
  warning = changed.dig("state", "global", "webmChapterWarning")
  c.result("merge.run")
  outcome = c.wait_for_notification("merge.finished")["params"]
  expect(outcome["status"] == "warnings" && outcome["warnings"] == 1 && outcome["exitCode"] == 0,
         "expected a core warning on a successful WebM mux: #{outcome.inspect}")
  line = c.wait_for_notification("merge.line") { |p| p["kind"] == "warning" }
  expect(line.dig("params", "text") == warning, "mux warning differs from the pre-mux warning")
  chapters, status = Open3.capture2(MKVEXTRACT, output, "chapters")
  expect(status.success?, "mkvextract from WebM failed")
  doc = REXML::Document.new(chapters)
  expect(doc.elements.to_a("//ChapterAtom").size == 5 && doc.elements["//ChapterString"].text == "Intro",
         "WebM lost chapter atoms or titles")
  expect(!doc.elements["//EditionDisplay"] && !doc.elements["//ChapterSkipType"], "unexpected WebM chapter attributes")

  plain = File.join(tmp_dir, "plain.xml")
  File.write(plain, '<?xml version="1.0"?><Chapters><EditionEntry><ChapterAtom ChapterTimeStart="00:00:00.000"/></EditionEntry></Chapters>')
  c.result("merge.addFiles", "paths" => [ plain ])
  c.result("merge.run", "overwrite" => true)
  clean = c.wait_for_notification("merge.finished")["params"]
  expect(clean["status"] == "ok" && clean["warnings"] == 0, "plain XML triggered a mux warning: #{clean.inspect}")
end

scenario "merge.extract extracts embedded attachments, raw binaries, chapters XML (including MP4 bridge), and text subtitles while guarding invalid targets" do |c, tmp_dir|
  ex2 = File.join(ROOT_DIR, "examples", "example-chapters-2.xml")
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)
  srt = File.join(tmp_dir, "sub.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nExtracted line\n\n")
  img = write_png(File.join(tmp_dir, "cover.png"))
  raw_bytes = (0..255).to_a.pack("C*") + "\x00\xffBIN\x01\x02\x03".b
  raw_bin = File.join(tmp_dir, "custom.bin")
  File.binwrite(raw_bin, raw_bytes)

  src_mkv = File.join(tmp_dir, "bundle.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv,
                "--chapters", ex2,
                "--attach-file", img,
                "--attachment-mime-type", "application/octet-stream", "--attach-file", raw_bin,
                wav, srt),
         "failed to build bundle.mkv")

  hello = c.result("core.hello")
  expect(hello["capabilities"].include?("extract"), "expected extract capability in core.hello: #{hello.inspect}")

  state = c.result("merge.new", "paths" => [ src_mkv ])
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  sub   = state["tracks"].find { |t| t["type"] == "subtitles" }
  chap  = state["tracks"].find { |t| t["type"] == "chapters" }
  atts  = state["tracks"].select { |t| t["type"] == "attachment" }
  img_att = atts.find { |a| a["name"] == "cover.png" }
  bin_att = atts.find { |a| a["name"] == "custom.bin" }
  expect(audio && sub && chap && img_att && bin_att, "expected all track types in bundle.mkv: #{state['tracks'].inspect}")

  # 1. Extract embedded raw binary attachment (bypassing preview MIME allowlist) -> byte-identical & writable.
  out_bin = File.join(tmp_dir, "extracted_custom.bin")
  c.result("merge.extract", "track" => bin_att["id"], "path" => out_bin)
  fin_bin = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_bin["status"] == "ok", "attachment binary extraction failed: #{fin_bin.inspect}")
  expect(File.binread(out_bin) == raw_bytes, "extracted binary bytes differed from input")
  expect(File.writable?(out_bin), "extracted attachment should be user-writable")

  # Overwrite refusal vs overwrite: true.
  err_exists = c.call("merge.extract", "track" => img_att["id"], "path" => out_bin)["error"]
  expect(err_exists && err_exists["code"] == -32602, "expected overwrite refusal: #{err_exists.inspect}")
  c.result("merge.extract", "track" => img_att["id"], "path" => out_bin, "overwrite" => true)
  fin_img = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_img["status"] == "ok" && File.binread(out_bin) == File.binread(img), "overwrite PNG extraction mismatch")

  # 2. Extract embedded chapters XML -> full Matroska editions, nested atoms, ISO-8859-1 Ouvertüre preserved.
  out_chap = File.join(tmp_dir, "extracted_chapters.xml")
  c.result("merge.extract", "track" => chap["id"], "path" => out_chap)
  fin_chap = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_chap["status"] == "ok", "chapters extraction failed: #{fin_chap.inspect}")
  chap_doc = REXML::Document.new(File.read(out_chap))
  expect(chap_doc.elements.to_a("//EditionEntry").size == 1 &&
         chap_doc.elements.to_a("//ChapterAtom").size == 8 &&
         chap_doc.elements.to_a("//ChapterAtom/ChapterAtom").size == 6,
         "expected full 1/8/6 chapters hierarchy in #{out_chap}")
  expect(File.read(out_chap).force_encoding("UTF-8").include?("Ouvertüre"), "expected Ouvertüre preserved in extracted XML")

  # 3. Extract text subtitle via merge.extract.
  out_srt = File.join(tmp_dir, "extracted.srt")
  c.result("merge.extract", "track" => sub["id"], "path" => out_srt)
  fin_srt = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_srt["status"] == "ok" && File.read(out_srt).include?("Extracted line"), "subtitle extraction via merge.extract failed")

  # 4. MP4 chapters extraction via mkvmerge bridge (if ffmpeg is available).
  if system("which ffmpeg > /dev/null 2>&1")
    meta_txt = File.join(tmp_dir, "ffmeta.txt")
    mp4_in   = File.join(tmp_dir, "with_chapters.mp4")
    File.write(
      meta_txt,
      ";FFMETADATA1\n" \
      "[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=550\ntitle=MP4 Intro\n" \
      "[CHAPTER]\nTIMEBASE=1/1000\nSTART=550\nEND=1410\ntitle=MP4 Part Two\n"
    )
    if system("ffmpeg", "-y", "-nostdin", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-i", meta_txt,
              "-t", "1.5", "-map_metadata", "1", "-c:a", "aac", mp4_in, out: File::NULL, err: File::NULL)
      mp4_state = c.result("merge.new", "paths" => [ mp4_in ])
      mp4_chap = mp4_state["tracks"].find { |t| t["type"] == "chapters" }
      expect(mp4_chap, "expected chapters row in #{mp4_in}: #{mp4_state['tracks'].inspect}")

      out_mp4_xml = File.join(tmp_dir, "mp4_chapters.xml")
      c.result("merge.extract", "track" => mp4_chap["id"], "path" => out_mp4_xml)
      fin_mp4 = c.wait_for_notification("merge.extractFinished")["params"]
      expect(fin_mp4["status"] == "ok", "MP4 bridged chapters extraction failed: #{fin_mp4.inspect}")

      mp4_xml = File.read(out_mp4_xml)
      mp4_doc = REXML::Document.new(mp4_xml)
      expect(mp4_doc.elements.to_a("//ChapterAtom").size == 2,
             "expected 2 MP4 chapters in XML:\n#{mp4_xml}")
      expect(mp4_doc.elements.to_a("//ChapterDisplay/ChapterString").map(&:text) == ["MP4 Intro", "MP4 Part Two"],
             "unexpected MP4 chapter titles in XML:\n#{mp4_xml}")
      expect(mp4_doc.elements.to_a("//ChapterTimeStart").map(&:text) == ["00:00:00.000000000", "00:00:00.550000000"],
             "unexpected MP4 chapter start times in XML:\n#{mp4_xml}")
      expect(mp4_doc.elements.to_a("//ChapterTimeEnd").empty?,
             "expected no ChapterTimeEnd through mkvmerge MP4 bridge in XML:\n#{mp4_xml}")
    end
  end

  # 5. Refusals: audio stream, external attachment, small-cover-*, standalone chapters, source overwrite, retired merge.extractSubtitle (-32601).
  c.result("merge.new", "paths" => [ src_mkv, ex2 ])
  ext_att = File.join(tmp_dir, "ext.txt")
  File.write(ext_att, "ext")
  c.result("merge.addAttachments", "paths" => [ ext_att ])
  cur = c.result("merge.state")
  ext_att_id = cur["tracks"].find { |t| t["type"] == "attachment" && t["path"] }["id"]

  expect(c.call("merge.extract", "track" => cur["tracks"].find { |t| t["type"] == "audio" }["id"], "path" => File.join(tmp_dir, "a.bin"))["error"]["code"] == -32602,
         "expected audio refusal on merge.extract")
  expect(c.call("merge.extract", "track" => ext_att_id, "path" => File.join(tmp_dir, "e.txt"))["error"]["code"] == -32602,
         "expected external attachment refusal on merge.extract")
  expect(c.call("merge.extract", "track" => "chapters", "path" => File.join(tmp_dir, "c.xml"))["error"]["code"] == -32602,
         "expected standalone chapters refusal on merge.extract")
  expect(c.call("merge.extract", "track" => "small-cover-fake", "path" => File.join(tmp_dir, "sc.png"))["error"]["code"] == -32602,
         "expected small-cover-* refusal on merge.extract")

  emb_chap = cur["tracks"].find { |t| t["type"] == "chapters" && t["file"] }
  emb_att  = cur["tracks"].find { |t| t["type"] == "attachment" && t["file"] }
  expect(c.call("merge.extract", "track" => emb_chap["id"], "path" => src_mkv, "overwrite" => true)["error"]["code"] == -32602,
         "expected source file overwrite protection")
  expect(c.call("merge.extractSubtitle", "track" => emb_chap["id"], "path" => File.join(tmp_dir, "ch_sub.xml"))["error"]["code"] == -32601,
         "retired merge.extractSubtitle must return MethodNotFound (-32601)")
end

scenario "merge.extract preserves existing outputs and leaves no new file on truncated writes under RLIMIT_FSIZE" do |c, tmp_dir|
  unless Gem.win_platform?
    ex2 = File.join(ROOT_DIR, "examples", "example-chapters-2.xml")
    wav = write_wav(File.join(tmp_dir, "clip.wav"), 48_000)
    srt_lines = (1..10).map do |i|
      format("%d\n00:00:%02d,000 --> 00:00:%02d,500\nSubtitle line %d\n\n", i, i, i, i)
    end.join
    srt = File.join(tmp_dir, "long.srt")
    File.write(srt, srt_lines)
    raw_bin = File.join(tmp_dir, "big.bin")
    File.binwrite(raw_bin, ("B" * 3072).b)

    bundle = File.join(tmp_dir, "bundle.mkv")
    expect(system(MKVMERGE, "-q", "-o", bundle,
                  "--chapters", ex2,
                  "--attachment-mime-type", "application/octet-stream", "--attach-file", raw_bin,
                  wav, srt),
           "failed to build bundle.mkv for RLIMIT_FSIZE test")

    c.result("merge.new", "paths" => [ bundle ])
    proj = File.join(tmp_dir, "extract_rlimit.mtxcfg")
    c.result("merge.save", "path" => proj, "persistMetadata" => false)

    rlimit_env = {
      "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
      "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
      "PATH"                       => "#{File.dirname(MKVMERGE)}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
    }
    py_exec = "import os, resource, signal, sys; " \
              "signal.signal(signal.SIGXFSZ, signal.SIG_IGN); " \
              "resource.setrlimit(resource.RLIMIT_FSIZE, (128, 128)); " \
              "os.execv(sys.argv[1], sys.argv[1:])"
    limited = Client.new([ "python3", "-c", py_exec, CORE, "serve" ], tmp_dir, rlimit_env)
    begin
      reopened = limited.result("merge.open", "path" => proj)
      att_row  = reopened["tracks"].find { |t| t["type"] == "attachment" }
      chap_row = reopened["tracks"].find { |t| t["type"] == "chapters" }
      sub_row  = reopened["tracks"].find { |t| t["type"] == "subtitles" }
      expect(att_row && chap_row && sub_row, "missing tracks in reopened bundle: #{reopened['tracks'].inspect}")

      [
        [ "attachment", att_row["id"],  "out.bin" ],
        [ "chapters",   chap_row["id"], "out.xml" ],
        [ "subtitle",   sub_row["id"],  "out.srt" ],
      ].each do |kind, track_id, filename|
        existing = File.join(tmp_dir, "existing_#{filename}")
        seeded = ("good existing #{kind} bytes\n" * 4).b
        File.binwrite(existing, seeded)

        limited.result("merge.extract", "track" => track_id, "path" => existing, "overwrite" => true)
        fin_overwrite = limited.wait_for_notification("merge.extractFinished")["params"]
        expect(fin_overwrite["status"] == "failed",
               "expected #{kind} overwrite extraction under RLIMIT_FSIZE=128 to fail, got #{fin_overwrite.inspect}")
        expect(fin_overwrite["errors"].to_i > 0 || fin_overwrite["error"],
               "expected error report on failed #{kind} extraction: #{fin_overwrite.inspect}")
        expect(File.binread(existing) == seeded,
               "truncated #{kind} extraction overwrote seeded file")

        fresh = File.join(tmp_dir, "fresh_#{filename}")
        limited.result("merge.extract", "track" => track_id, "path" => fresh, "overwrite" => false)
        fin_fresh = limited.wait_for_notification("merge.extractFinished")["params"]
        expect(fin_fresh["status"] == "failed",
               "expected #{kind} fresh extraction under RLIMIT_FSIZE=128 to fail, got #{fin_fresh.inspect}")
        expect(!File.exist?(fresh),
               "truncated #{kind} extraction left partial fresh file #{fresh}")
      end
    ensure
      limited.close
    end
  end
end

scenario "merge.extract refuses mismatched Matroska attachments after source changes while keeping matching stale sources and FLAC cover art working" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 9 * 8_000 * 2, channels: 1, rate: 8_000)
  a_bytes = ("A" * 256 + "\x00\x01a.bin").b
  b_bytes = ("B" * 256 + "\x02\x03b.bin").b
  a_path = File.join(tmp_dir, "a.bin")
  b_path = File.join(tmp_dir, "b.bin")
  File.binwrite(a_path, a_bytes)
  File.binwrite(b_path, b_bytes)

  full_a = File.join(tmp_dir, "full_a.mkv")
  mkv_b  = File.join(tmp_dir, "with_b.mkv")
  expect(system(MKVMERGE, "-q", "--cluster-length", "1000ms", "-o", full_a,
                "--attachment-mime-type", "application/octet-stream", "--attach-file", a_path, wav),
         "failed to build full_a.mkv")
  expect(system(MKVMERGE, "-q", "-o", mkv_b,
                "--attachment-mime-type", "application/octet-stream", "--attach-file", b_path, wav),
         "failed to build with_b.mkv")

  src_mkv = File.join(tmp_dir, "source.mkv")
  File.binwrite(src_mkv, File.binread(full_a))

  st = c.result("merge.new", "paths" => [ src_mkv ])
  att = st["tracks"].find { |t| t["type"] == "attachment" }
  expect(att && att["name"] == "a.bin", "expected a.bin attachment in #{st['tracks'].inspect}")

  # Replace source.mkv with with_b.mkv (different KaxFileUID at the same ordinal 1).
  sleep 0.05
  File.binwrite(src_mkv, File.binread(mkv_b))
  refreshed = c.result("merge.state")
  expect(refreshed["files"].first["stale"] == true && refreshed["files"].first["completeness"] == "complete",
         "expected stale complete file after replacement: #{refreshed['files'].first.inspect}")

  dest_att = File.join(tmp_dir, "kept_a.bin")
  seeded = "do not replace with b.bin\n".b
  File.binwrite(dest_att, seeded)

  c.result("merge.extract", "track" => att["id"], "path" => dest_att, "overwrite" => true)
  fin_mismatch = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_mismatch["status"] == "failed" && fin_mismatch["errors"].to_i > 0,
         "expected UID mismatch extraction to fail: #{fin_mismatch.inspect}")
  expect(File.binread(dest_att) == seeded, "mismatched attachment extraction overwrote destination")

  # Stale complete download finishing (truncated MKV grown to full_a.mkv with matching UID) succeeds.
  full_a_bytes = File.binread(full_a)
  grow_mkv = File.join(tmp_dir, "growing.mkv")
  File.binwrite(grow_mkv, full_a_bytes.byteslice(0, (full_a_bytes.bytesize * 2) / 3))
  grow_st = c.result("merge.new", "paths" => [ grow_mkv ])
  grow_att = grow_st["tracks"].find { |t| t["type"] == "attachment" }
  expect(grow_st["files"].first["completeness"] == "short",
         "expected short completeness initially: #{grow_st['files'].first.inspect}")

  sleep 0.05
  File.binwrite(grow_mkv, full_a_bytes)
  grow_done = c.result("merge.state")
  expect(grow_done["files"].first["stale"] == true && grow_done["files"].first["completeness"] == "complete",
         "expected stale complete state after download finished: #{grow_done['files'].first.inspect}")

  c.result("merge.extract", "track" => grow_att["id"], "path" => dest_att, "overwrite" => true)
  fin_ok = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_ok["status"] == "ok", "expected matching stale complete extraction to succeed: #{fin_ok.inspect}")
  expect(File.binread(dest_att) == a_bytes, "extracted stale complete bytes did not match a.bin")

  # Embedded FLAC cover art still extracts via merge.extract.
  if system("which ffmpeg > /dev/null 2>&1")
    png = write_png(File.join(tmp_dir, "cover_flac.png"), 16, 16)
    flac = File.join(tmp_dir, "covered.flac")
    if system("ffmpeg", "-v", "error", "-i", wav, "-i", png, "-map", "0:a", "-map", "1:v",
              "-c:a", "flac", "-c:v", "copy", "-disposition:v", "attached_pic", flac)
      flac_st = c.result("merge.new", "paths" => [ flac ])
      flac_att = flac_st["tracks"].find { |t| t["type"] == "attachment" }
      expect(flac_att, "expected embedded FLAC picture attachment: #{flac_st['tracks'].inspect}")
      out_flac_png = File.join(tmp_dir, "extracted_flac_cover.png")
      c.result("merge.extract", "track" => flac_att["id"], "path" => out_flac_png)
      fin_flac = c.wait_for_notification("merge.extractFinished")["params"]
      expect(fin_flac["status"] == "ok" && File.binread(out_flac_png) == File.binread(png),
             "FLAC embedded cover art extraction via merge.extract failed: #{fin_flac.inspect}")
    end
  end
end

scenario "extract, mux, and chapter import resolve symlinked parents before collapsing '..'" do |c, tmp_dir|
  other = File.join(tmp_dir, "other")
  child = File.join(other, "child")
  FileUtils.mkdir_p(child)
  link = File.join(tmp_dir, "link")
  File.symlink(child, link)

  wav = write_wav(File.join(tmp_dir, "clip.wav"), 8_000, channels: 1, rate: 8_000)
  sub_in = File.join(tmp_dir, "source.srt")
  File.write(sub_in, "1\n00:00:01,000 --> 00:00:02,000\nExtracted via symlink\n\n")
  sub_mkv = File.join(tmp_dir, "sub_source.mkv")
  expect(system(MKVMERGE, "-q", "-o", sub_mkv, wav, sub_in), "failed to build sub_source.mkv")

  # 1. Extract through `link/../picked.srt` updates `other/picked.srt` and never touches top-level `picked.srt`.
  top_picked   = File.join(tmp_dir, "picked.srt")
  other_picked = File.join(other, "picked.srt")
  File.write(top_picked, "TOP PICKED\n")
  File.write(other_picked, "OTHER OLD\n")

  st = c.result("merge.new", "paths" => [ sub_mkv ])
  sub = st["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub, "expected subtitle track in #{st['tracks'].inspect}")

  c.result("merge.extract", "track" => sub["id"], "path" => File.join(link, "..", "picked.srt"), "overwrite" => true)
  fin = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin["status"] == "ok", "symlink extract overwrite failed: #{fin.inspect}")
  expect(File.read(other_picked).include?("Extracted via symlink"), "other/picked.srt was not updated")
  expect(File.read(top_picked) == "TOP PICKED\n", "top-level picked.srt was clobbered: #{File.read(top_picked).inspect}")

  # When only the unrelated top-level file exists, `overwrite => false` writes `other/picked.srt` cleanly.
  File.delete(other_picked)
  c.result("merge.extract", "track" => sub["id"], "path" => File.join(link, "..", "picked.srt"), "overwrite" => false)
  fin_new = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_new["status"] == "ok", "symlink extract fresh failed: #{fin_new.inspect}")
  expect(File.read(other_picked).include?("Extracted via symlink"), "other/picked.srt was not created")
  expect(File.read(top_picked) == "TOP PICKED\n", "top-level picked.srt was touched on fresh extract")

  # Broken symlink `..` must be rejected rather than lexically collapsed to top-level `picked.srt`.
  broken = File.join(tmp_dir, "broken_link")
  File.symlink(File.join(tmp_dir, "missing", "child"), broken)
  broken_err = c.call("merge.extract", "track" => sub["id"], "path" => File.join(broken, "..", "picked.srt"), "overwrite" => true)["error"]
  expect(broken_err && broken_err["code"] == -32602, "expected InvalidParams for broken symlink extract: #{broken_err.inspect}")
  expect(File.read(top_picked) == "TOP PICKED\n", "broken symlink clobbered top-level picked.srt")

  # 2. Mux to `link/../movie.mka` updates `other/movie.mka` and leaves top-level `movie.mka` untouched.
  top_mka   = File.join(tmp_dir, "movie.mka")
  other_mka = File.join(other, "movie.mka")
  File.binwrite(top_mka, "TOP MKA".b)
  File.binwrite(other_mka, "OTHER MKA".b)

  c.result("merge.new", "paths" => [ wav ])
  set_dest = c.result("merge.set", "key" => "destination", "value" => File.join(link, "..", "movie.mka"))
  expect(set_dest["state"]["global"]["destinationExists"] == true, "expected destinationExists for other/movie.mka")
  c.result("merge.run", "overwrite" => true)
  mux_over = c.wait_for_notification("merge.finished")["params"]
  expect(mux_over["status"] == "ok", "symlink mux overwrite failed: #{mux_over.inspect}")
  expect(File.binread(other_mka) != "OTHER MKA".b && File.size(other_mka) > 100, "other/movie.mka was not overwritten")
  expect(File.binread(top_mka) == "TOP MKA".b, "top-level movie.mka was clobbered on mux")

  File.delete(other_mka)
  c.result("merge.set", "key" => "destination", "value" => File.join(link, "..", "movie.mka"))
  st_fresh = c.result("merge.state")
  expect(st_fresh["global"]["destinationExists"] == false, "unexpected destinationExists from unrelated top-level movie.mka")
  c.result("merge.run", "overwrite" => false)
  mux_fresh = c.wait_for_notification("merge.finished")["params"]
  expect(mux_fresh["status"] == "ok", "symlink mux fresh failed: #{mux_fresh.inspect}")
  expect(File.exist?(other_mka) && File.size(other_mka) > 100, "other/movie.mka was not created")
  expect(File.binread(top_mka) == "TOP MKA".b, "top-level movie.mka was touched on fresh mux")

  # 3. Importing `link/../chap.xml` loads `other/chap.xml`, never top-level `chap.xml`.
  write_chap = lambda do |path, title|
    File.write(path, <<~XML)
      <?xml version="1.0"?>
      <!DOCTYPE Chapters SYSTEM "matroskachapters.dtd">
      <Chapters>
        <EditionEntry>
          <ChapterAtom>
            <ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>
            <ChapterDisplay>
              <ChapterString>#{title}</ChapterString>
              <ChapterLanguage>eng</ChapterLanguage>
            </ChapterDisplay>
          </ChapterAtom>
        </EditionEntry>
      </Chapters>
    XML
  end
  top_chap   = File.join(tmp_dir, "chap.xml")
  other_chap = File.join(other, "chap.xml")
  write_chap.call(top_chap, "Top Chapter")
  write_chap.call(other_chap, "Other Chapter")

  c.result("merge.new", "paths" => [ wav, File.join(link, "..", "chap.xml") ])
  chap_out = File.join(tmp_dir, "chap_out.mka")
  c.result("merge.set", "key" => "destination", "value" => chap_out)
  c.result("merge.run")
  chap_mux = c.wait_for_notification("merge.finished")["params"]
  expect(chap_mux["status"] == "ok", "chapter mux failed: #{chap_mux.inspect}")
  extracted_chap, st_chap = Open3.capture2(MKVEXTRACT, chap_out, "chapters")
  expect(st_chap.success?, "mkvextract chapters failed")
  expect(extracted_chap.include?("Other Chapter") && !extracted_chap.include?("Top Chapter"),
         "expected Other Chapter from symlinked path, got:\n#{extracted_chap}")

  File.delete(other_chap)
  c.result("merge.new", "paths" => [ wav ])
  missing_err = c.call("merge.addFiles", "paths" => [ File.join(link, "..", "chap.xml") ])["error"]
  expect(missing_err, "expected error importing deleted other/chap.xml instead of falling back to top-level chap.xml")
end

scenario "persistMetadata save keeps distinct tag files distinct across symlink parent traversal" do |c, tmp_dir|
  base = File.join(tmp_dir, "base")
  actual_subdir = File.join(tmp_dir, "actual", "subdir")
  FileUtils.mkdir_p(base)
  FileUtils.mkdir_p(actual_subdir)
  File.symlink(File.join("..", "actual", "subdir"), File.join(base, "link"))

  actual_tags = File.join(tmp_dir, "actual", "tags.xml")
  base_tags = File.join(base, "tags.xml")
  File.write(actual_tags, "<Tags><Tag><Simple><Name>COMMENT</Name><String>Track0</String></Simple></Tag></Tags>")
  File.write(base_tags, "<Tags><Tag><Simple><Name>COMMENT</Name><String>Track1</String></Simple></Tag></Tags>")

  wav_a = write_wav(File.join(tmp_dir, "A.wav"), 4_800, channels: 1)
  wav_b = write_wav(File.join(tmp_dir, "B.wav"), 4_800, channels: 1)

  st = c.result("merge.new", "paths" => [ wav_a, wav_b ])
  tracks = st["tracks"].select { |t| t["type"] == "audio" }
  expect(tracks.size == 2, "expected 2 audio tracks, got #{tracks.inspect}")

  # Preserve literal `link/..` so the saved project must resolve the symlink parent rather than lexically collapsing it.
  link_tags_arg = File.join(base, "link", "..", "tags.xml")
  c.result("merge.setTrack", "tracks" => [ tracks[0]["id"] ], "props" => { "tags" => link_tags_arg })
  c.result("merge.setTrack", "tracks" => [ tracks[1]["id"] ], "props" => { "tags" => base_tags })

  check_comments = lambda do |mka_path, label|
    probed = JSON.parse(Open3.capture2(MKVMERGE, "-J", mka_path).first)
    audio = probed["tracks"].select { |t| t["type"] == "audio" }
    expect(audio.size == 2, "#{label}: expected 2 audio tracks in #{mka_path}")
    uid0 = audio[0].dig("properties", "uid").to_s
    uid1 = audio[1].dig("properties", "uid").to_s
    expect(!uid0.empty? && !uid1.empty? && uid0 != uid1, "#{label}: expected distinct UIDs: #{audio.inspect}")

    xml, st_ext = Open3.capture2(MKVEXTRACT, mka_path, "tags")
    expect(st_ext.success?, "#{label}: mkvextract tags failed")
    comments_by_uid = {}
    xml.scan(/<Tag>.*?<\/Tag>/m) do |block|
      uid = block[/<TrackUID>(\d+)<\/TrackUID>/, 1]
      comment = block[/<Name>COMMENT<\/Name>\s*<String>([^<]*)<\/String>/m, 1]
      comments_by_uid[uid] = comment if uid && comment
    end
    expect(comments_by_uid[uid0] == "Track0",
           "#{label}: expected UID #{uid0} COMMENT=Track0, got #{comments_by_uid.inspect}\n#{xml}")
    expect(comments_by_uid[uid1] == "Track1",
           "#{label}: expected UID #{uid1} COMMENT=Track1, got #{comments_by_uid.inspect}\n#{xml}")
  end

  before_mka = File.join(tmp_dir, "before.mka")
  c.result("merge.set", "key" => "destination", "value" => before_mka)
  c.result("merge.run", "overwrite" => true)
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "before mux failed")
  check_comments.call(before_mka, "before save")

  proj = File.join(tmp_dir, "saved.mtxcfg")
  c.result("merge.save", "path" => proj, "persistMetadata" => true)
  c.result("merge.open", "path" => proj)

  after_mka = File.join(tmp_dir, "after.mka")
  c.result("merge.set", "key" => "destination", "value" => after_mka)
  c.result("merge.run", "overwrite" => true)
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "after mux failed")
  check_comments.call(after_mka, "after reopen")
end

scenario "merge.extract refuses mismatched subtitle tracks after remux while keeping completed downloads working" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 9 * 8_000 * 2, channels: 1, rate: 8_000)
  audio = wav
  if system("which ffmpeg > /dev/null 2>&1")
    opus = File.join(tmp_dir, "clip.opus")
    if system("ffmpeg", "-v", "error", "-y", "-i", wav, "-c:a", "libopus", opus)
      audio = opus
    end
  end

  srt_a = File.join(tmp_dir, "sub_a.srt")
  srt_b = File.join(tmp_dir, "sub_b.srt")
  File.write(srt_a, "1\n00:00:01,000 --> 00:00:02,000\nOriginal subtitle\n\n")
  File.write(srt_b, "1\n00:00:01,000 --> 00:00:02,000\nReplaced UID subtitle\n\n")

  orig_mkv    = File.join(tmp_dir, "orig.mkv")
  shifted_mkv = File.join(tmp_dir, "shifted.mkv")
  alt_uid_mkv = File.join(tmp_dir, "alt_uid.mkv")
  expect(system(MKVMERGE, "-q", "--cluster-length", "1000ms", "-o", orig_mkv, audio, srt_a), "orig build failed")
  expect(system(MKVMERGE, "-q", "-o", shifted_mkv, audio, audio, srt_a), "shifted build failed")
  expect(system(MKVMERGE, "-q", "-o", alt_uid_mkv, audio, srt_b), "alt_uid build failed")

  src_mkv = File.join(tmp_dir, "movie.mkv")
  File.binwrite(src_mkv, File.binread(orig_mkv))

  st = c.result("merge.new", "paths" => [ src_mkv ])
  sub = st["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub, "expected subtitle track in #{st['tracks'].inspect}")

  cfg_path = File.join(tmp_dir, "saved.mtxcfg")
  c.result("merge.save", "path" => cfg_path)

  dest_srt = File.join(tmp_dir, "kept.srt")
  seeded = "KEEP EXISTING SUBTITLE\n".b
  File.binwrite(dest_srt, seeded)

  # 1. Remux in place with a second audio track before SRT, reopen saved .mtxcfg -> refuses extracting audio as .srt.
  sleep 0.05
  File.binwrite(src_mkv, File.binread(shifted_mkv))
  reopened = c.result("merge.open", "path" => cfg_path)
  saved_sub = reopened["tracks"].find { |t| t["type"] == "subtitles" }
  expect(saved_sub, "expected saved subtitle track in #{reopened['tracks'].inspect}")

  c.result("merge.extract", "track" => saved_sub["id"], "path" => dest_srt, "overwrite" => true)
  fin_type = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_type["status"] == "failed" && fin_type["errors"].to_i > 0,
         "expected shifted-track extraction to fail: #{fin_type.inspect}")
  expect(File.binread(dest_srt) == seeded, "shifted-track extraction overwrote destination with #{File.binread(dest_srt).byteslice(0, 32).inspect}")

  # 2. Same track ID and codec at SRT position, but different UID -> refuses extraction.
  sleep 0.05
  File.binwrite(src_mkv, File.binread(alt_uid_mkv))
  reopened2 = c.result("merge.open", "path" => cfg_path)
  saved_sub2 = reopened2["tracks"].find { |t| t["type"] == "subtitles" }

  c.result("merge.extract", "track" => saved_sub2["id"], "path" => dest_srt, "overwrite" => true)
  fin_uid = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_uid["status"] == "failed" && fin_uid["errors"].to_i > 0,
         "expected UID-mismatch subtitle extraction to fail: #{fin_uid.inspect}")
  lines_uid = c.notifications.select { |n| n["method"] == "merge.extractLine" }.map { |n| n.dig("params", "text").to_s }
  expect(lines_uid.join("\n").include?("UID mismatch"), "expected UID mismatch diagnostic in #{lines_uid.inspect}")
  expect(File.binread(dest_srt) == seeded, "UID-mismatch extraction overwrote destination")

  # 3. Completed download whose original track ID, codec, and UID still match succeeds.
  full_bytes = File.binread(orig_mkv)
  grow_mkv = File.join(tmp_dir, "downloading.mkv")
  File.binwrite(grow_mkv, full_bytes.byteslice(0, (full_bytes.bytesize * 2) / 3))
  grow_st = c.result("merge.new", "paths" => [ grow_mkv ])
  grow_sub = grow_st["tracks"].find { |t| t["type"] == "subtitles" }
  expect(grow_st["files"].first["completeness"] == "short", "expected short completeness before finish")

  sleep 0.05
  File.binwrite(grow_mkv, full_bytes)
  grow_done = c.result("merge.state")
  expect(grow_done["files"].first["stale"] == true && grow_done["files"].first["completeness"] == "complete",
         "expected stale complete state after download finished")

  c.result("merge.extract", "track" => grow_sub["id"], "path" => dest_srt, "overwrite" => true)
  fin_ok = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_ok["status"] == "ok", "expected completed matching subtitle extraction to succeed: #{fin_ok.inspect}")
  expect(File.read(dest_srt).include?("Original subtitle"), "extracted subtitle did not match original text")
end

scenario "re-enabling embedded chapters warns when imported XML shares EditionUID/ChapterUID and preserves both when EditionUID differs" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "clip.wav"), 2 * 8_000 * 2, channels: 1, rate: 8_000)
  orig_xml = File.join(tmp_dir, "orig_chap.xml")
  File.write(orig_xml, <<~XML)
    <?xml version="1.0"?>
    <!DOCTYPE Chapters SYSTEM "matroskachapters.dtd">
    <Chapters>
      <EditionEntry>
        <EditionUID>1001001</EditionUID>
        <ChapterAtom>
          <ChapterUID>2002002</ChapterUID>
          <ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>
          <ChapterDisplay>
            <ChapterString>Original</ChapterString>
            <ChapterLanguage>eng</ChapterLanguage>
          </ChapterDisplay>
        </ChapterAtom>
      </EditionEntry>
    </Chapters>
  XML

  src_mkv = File.join(tmp_dir, "with_uid_chap.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv, "--chapters", orig_xml, wav), "failed to build with_uid_chap.mkv")

  st = c.result("merge.new", "paths" => [ src_mkv ])
  emb = st["tracks"].find { |t| t["type"] == "chapters" && t["file"] }
  expect(emb, "expected embedded chapters row")

  extracted_xml = File.join(tmp_dir, "extracted_chap.xml")
  c.result("merge.extract", "track" => emb["id"], "path" => extracted_xml)
  ex_fin = c.wait_for_notification("merge.extractFinished")["params"]
  expect(ex_fin["status"] == "ok", "chapter extract failed: #{ex_fin.inspect}")

  # Import extracted chapters, edit title and start time, and re-enable the embedded chapters row.
  imp = c.result("merge.addFiles", "paths" => [ extracted_xml ])
  expect(imp["notices"].join.include?("Space to re-enable embedded chapters"),
         "expected re-enable hint in notices: #{imp['notices'].inspect}")

  edited_content = File.read(extracted_xml)
                       .sub("Original", "Edited")
                       .sub("00:00:00.000000000", "00:00:00.500000000")
  File.write(extracted_xml, edited_content)

  c.result("merge.setCopy", "tracks" => [ emb["id"] ], "copy" => true)
  out_same = File.join(tmp_dir, "merged_same_uid.mkv")
  c.result("merge.set", "key" => "destination", "value" => out_same)
  c.notifications.clear
  c.result("merge.run")
  res_same = c.wait_for_notification("merge.finished")["params"]
  expect(res_same["status"] == "warnings" && res_same["warnings"].to_i >= 1,
         "expected UID collision warning on mux: #{res_same.inspect}")
  warn_lines = c.notifications.select { |n| n["method"] == "merge.line" && n.dig("params", "kind") == "warning" }
                .map { |n| n.dig("params", "text").to_s }
  expect(warn_lines.any? { |w| w.include?("EditionUID") && w.include?("ChapterUID") },
         "missing EditionUID/ChapterUID collision warning in #{warn_lines.inspect}")

  got_same, st_same = Open3.capture2(MKVEXTRACT, out_same, "chapters")
  expect(st_same.success?, "mkvextract same_uid failed")
  atoms_same = REXML::Document.new(got_same).elements.to_a("//ChapterAtom").map do |atom|
    [atom.elements["ChapterDisplay/ChapterString"].text, atom.elements["ChapterTimeStart"].text]
  end
  expect(atoms_same == [[ "Edited", "00:00:00.000000000" ]],
         "expected merged chapter Edited at 00:00:00.000000000, got #{atoms_same.inspect}")

  # Changing only the imported EditionUID keeps both Original (0 ms) and Edited (500 ms) with zero warnings.
  File.write(extracted_xml, edited_content.sub("<EditionUID>1001001</EditionUID>", "<EditionUID>9009009</EditionUID>"))
  out_diff = File.join(tmp_dir, "merged_distinct_uid.mkv")
  c.result("merge.set", "key" => "destination", "value" => out_diff)
  c.notifications.clear
  c.result("merge.run")
  res_diff = c.wait_for_notification("merge.finished")["params"]
  expect(res_diff["status"] == "ok" && res_diff["warnings"].to_i == 0,
         "expected clean mux when EditionUIDs differ: #{res_diff.inspect}")

  got_diff, st_diff = Open3.capture2(MKVEXTRACT, out_diff, "chapters")
  expect(st_diff.success?, "mkvextract distinct_uid failed")
  atoms_diff = REXML::Document.new(got_diff).elements.to_a("//ChapterAtom").map do |atom|
    [atom.elements["ChapterDisplay/ChapterString"].text, atom.elements["ChapterTimeStart"].text]
  end
  expect(atoms_diff.sort == [[ "Edited", "00:00:00.500000000" ], [ "Original", "00:00:00.000000000" ]],
         "expected both chapters with preserved timestamps, got #{atoms_diff.inspect}")
end

scenario "input protection blocks option aliases, symlinks, hardlinks, and spaced paths across save, mux, and extract" do |c, tmp_dir|
  wav_in = write_wav(File.join(tmp_dir, "audio.wav"), 4_800)
  srt_in = File.join(tmp_dir, "line.srt")
  File.write(srt_in, "1\n00:00:00,000 --> 00:00:01,000\nLine one\n\n")
  src_mkv = File.join(tmp_dir, "src.mkv")
  out, st = Open3.capture2e(MKVMERGE, "-o", src_mkv, wav_in, srt_in)
  expect(st.success?, "mkvmerge srt fixture failed: #{out}")

  state = c.result("merge.addFiles", "paths" => [ src_mkv ])
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub, "expected subtitle track in #{src_mkv}")

  tags_xml = "<Tags><Tag><Targets/><Simple><Name>TITLE</Name><String>Keep</String></Simple></Tag></Tags>\n"
  spaced_tags = File.join(tmp_dir, " leading.xml")
  File.write(spaced_tags, tags_xml)

  alias_cases = [
    [ "tags_long",        "--tags",             ->(p) { "0:#{p}" },              tags_xml ],
    [ "tags_short",       "-t",                 ->(p) { "0:#{p}" },              tags_xml ],
    [ "tags_eq",          "--tags=0:",          :equals_colon,                   tags_xml ],
    [ "timestamps_long",  "--timestamps",       ->(p) { "0:#{p}" },              "# timestamp format v2\n0\n" ],
    [ "timecodes_alias",  "--timecodes",        ->(p) { "0:#{p}" },              "# timestamp format v2\n0\n" ],
    [ "global_tags",      "--global-tags",      ->(p) { p },                     tags_xml ],
    [ "chapters",         "--chapters",         ->(p) { p },                     File.binread(File.join(ROOT_DIR, "examples", "example-chapters-2.xml")) ],
    [ "attach_file",      "--attach-file",      ->(p) { p },                     "ASSET-BYTES" ],
    [ "attach_once",      "--attach-file-once", ->(p) { p },                     "ASSET-ONCE" ],
    [ "segmentinfo",      "--segmentinfo",      ->(p) { p },                     "<Info><Title>S</Title></Info>\n" ],
  ]

  mux_out = File.join(tmp_dir, "ok_out.mkv")
  alias_cases.each do |name, flag, fmt, content|
    real_path = File.join(tmp_dir, "#{name}.dat")
    File.binwrite(real_path, content)
    sym_path = File.join(tmp_dir, "#{name}_sym.dat")
    hard_path = File.join(tmp_dir, "#{name}_hard.dat")
    File.symlink(real_path, sym_path)
    File.link(real_path, hard_path)

    opt_str =
      if fmt == :equals_colon
        "#{flag}'#{real_path}'"
      else
        "#{flag} '#{fmt.call(real_path)}'"
      end
    c.result("merge.set", "key" => "additional-options", "value" => opt_str)

    [ real_path, sym_path, hard_path ].each do |target|
      snap_entries = Dir.children(tmp_dir).sort
      save_err = c.call("merge.save", "path" => target)["error"]
      expect(save_err && save_err["code"] == -32602, "merge.save did not protect #{name} via #{target}: #{save_err.inspect}")
      expect(Dir.children(tmp_dir).sort == snap_entries, "refused merge.save left stray files for #{name} via #{target}")

      c.result("merge.set", "key" => "destination", "value" => target)
      c.notifications.clear
      mux_reply = c.call("merge.run", "overwrite" => true)
      if (mux_err = mux_reply["error"])
        expect(mux_err["message"].include?("source") || mux_err["message"].include?("overwrite"),
               "unexpected merge.run protection error for #{name} via #{target}: #{mux_err.inspect}")
      else
        fin = c.wait_for_notification("merge.finished")["params"]
        expect(fin["status"] == "failed",
               "merge.run did not fail for #{name} via #{target}: #{fin.inspect}")
        lines = c.notifications.select { |n| n["method"] == "merge.line" }.map { |n| n.dig("params", "text").to_s }
        expect(lines.any? { |line| line.include?("overwrite a source file") },
               "missing overwrite a source file line for #{name} via #{target}: #{lines.inspect}")
      end
      expect(Dir.children(tmp_dir).sort == snap_entries, "refused merge.run left stray files for #{name} via #{target}")

      ext_err = c.call("merge.extract", "track" => sub["id"], "path" => target, "overwrite" => true)["error"]
      expect(ext_err && ext_err["code"] == -32602, "merge.extract did not protect #{name} via #{target}: #{ext_err.inspect}")
      expect(Dir.children(tmp_dir).sort == snap_entries, "refused merge.extract left stray files for #{name} via #{target}")
      expect(File.symlink?(sym_path) && File.readlink(sym_path) == real_path, "symlink mutated for #{name}")
      expect(File.binread(real_path) == content, "#{name} bytes mutated after refused overwrites")
    end

    c.result("merge.set", "key" => "destination", "value" => mux_out)
  end

  # Queued collision against a protected tags file must fail without altering bytes, and non-colliding
  # extraction + subsequent mux still succeed and recover original ARTIST tags.
  q_tags_xml = "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Keep</String></Simple></Tag></Tags>\n"
  q_tags = File.join(tmp_dir, "queued_tags.xml")
  File.binwrite(q_tags, q_tags_xml)
  c.result("merge.set", "key" => "additional-options", "value" => "--global-tags '#{q_tags}'")
  c.result("merge.set", "key" => "destination", "value" => q_tags)
  q_job = c.result("jobs.add", "description" => "Queued collision", "startNow" => true)
  c.result("jobs.runPending")
  ran_q = c.result("jobs.list")["jobs"].find { |j| j["uuid"] == q_job["uuid"] }
  expect(ran_q && ran_q["status"] == "failed", "expected queued collision to fail: #{ran_q.inspect}")
  expect(File.binread(q_tags) == q_tags_xml, "queued collision mutated #{q_tags}")

  good_sub_out = File.join(tmp_dir, "clean_extract.srt")
  c.result("merge.extract", "track" => sub["id"], "path" => good_sub_out)
  ext_fin = c.wait_for_notification("merge.extractFinished")["params"]
  expect(ext_fin["status"] == "ok" && File.read(good_sub_out).include?("Line one"),
         "clean extraction failed: #{ext_fin.inspect}")

  c.result("merge.set", "key" => "destination", "value" => mux_out)
  c.result("merge.run", "overwrite" => true)
  mux_fin = c.wait_for_notification("merge.finished")["params"]
  expect(mux_fin["status"] == "ok", "mux recovering tags failed: #{mux_fin.inspect}")
  extracted_mux_tags = File.join(tmp_dir, "mux_tags.xml")
  expect(system(MKVEXTRACT, "-q", mux_out, "tags", extracted_mux_tags), "mkvextract mux tags failed")
  tags_text = File.read(extracted_mux_tags)
  expect(tags_text.include?("<Name>ARTIST</Name>") && tags_text.include?("<String>Keep</String>"),
         "mux did not carry protected tags file content: #{tags_text}")

  # Track-level additionalOptions (checked and unchecked) must also be protected.
  c.result("merge.set", "key" => "additional-options", "value" => "")
  [ true, false ].each do |mux_this|
    track_tags = File.join(tmp_dir, "track_extra_#{mux_this}.xml")
    File.binwrite(track_tags, tags_xml)
    cfg_path = File.join(tmp_dir, "track_extra_#{mux_this}.mtxcfg")
    c.result("merge.save", "path" => cfg_path)
    cfg_json = JSON.parse(File.read(cfg_path))
    cfg_json["input"]["files"]["0"]["tracks"]["0"]["additionalOptions"] = "--tags 0:#{track_tags}"
    cfg_json["input"]["files"]["0"]["tracks"]["0"]["muxThis"] = mux_this
    cfg_json["input"]["files"]["0"]["tracks"]["1"]["muxThis"] = true
    File.write(cfg_path, JSON.pretty_generate(cfg_json))
    opened = c.result("merge.open", "path" => cfg_path)
    opened_sub = opened["tracks"].find { |t| t["type"] == "subtitles" }

    save_err = c.call("merge.save", "path" => track_tags)["error"]
    expect(save_err && save_err["code"] == -32602, "merge.save did not protect track additionalOptions (muxThis=#{mux_this})")

    c.result("merge.set", "key" => "destination", "value" => track_tags)
    c.notifications.clear
    mux_reply = c.call("merge.run", "overwrite" => true)
    if (mux_err = mux_reply["error"])
      expect(mux_err["message"].include?("source") || mux_err["message"].include?("overwrite"),
             "unexpected merge.run error for track additionalOptions (muxThis=#{mux_this}): #{mux_err.inspect}")
    else
      fin = c.wait_for_notification("merge.finished")["params"]
      expect(fin["status"] == "failed",
             "merge.run did not fail for track additionalOptions (muxThis=#{mux_this}): #{fin.inspect}")
      lines = c.notifications.select { |n| n["method"] == "merge.line" }.map { |n| n.dig("params", "text").to_s }
      expect(lines.any? { |line| line.include?("overwrite a source file") },
             "missing overwrite a source file line for track additionalOptions (muxThis=#{mux_this}): #{lines.inspect}")
    end

    ext_err = c.call("merge.extract", "track" => opened_sub["id"], "path" => track_tags, "overwrite" => true)["error"]
    expect(ext_err && ext_err["code"] == -32602, "merge.extract did not protect track additionalOptions (muxThis=#{mux_this})")
    expect(File.binread(track_tags) == tags_xml, "track_tags mutated for muxThis=#{mux_this}")
  end
  c.result("merge.new", "paths" => [ src_mkv ])
  sub = c.result("merge.state")["tracks"].find { |t| t["type"] == "subtitles" }

  # Track file option values with leading or trailing spaces after ':' must not be trimmed away.
  trailing_tags = File.join(tmp_dir, "trailing.xml ")
  File.write(trailing_tags, tags_xml)
  c.result("merge.set", "key" => "additional-options", "value" => "--tags '0: leading.xml' --tags '0:trailing.xml '")
  [ spaced_tags, trailing_tags ].each do |target|
    save_err = c.call("merge.save", "path" => target)["error"]
    ext_err  = c.call("merge.extract", "track" => sub["id"], "path" => target, "overwrite" => true)["error"]
    expect(save_err && save_err["code"] == -32602, "merge.save must protect '#{target}': #{save_err.inspect}")
    expect(ext_err && ext_err["code"] == -32602, "merge.extract must protect '#{target}': #{ext_err.inspect}")
    expect(File.read(target) == tags_xml, "#{target} content changed")
  end

  # ProjectSave allows re-saving onto the active .mtxcfg, while MediaOrAsset (extract) refuses overwriting it.
  c.result("merge.set", "key" => "additional-options", "value" => "")
  proj = File.join(tmp_dir, "active_project.mtxcfg")
  c.result("merge.save", "path" => proj)
  c.result("merge.save", "path" => proj)
  proj_bytes = File.binread(proj)
  ext_proj_err = c.call("merge.extract", "track" => sub["id"], "path" => proj, "overwrite" => true)["error"]
  expect(ext_proj_err && ext_proj_err["code"] == -32602, "merge.extract must refuse overwriting active project file: #{ext_proj_err.inspect}")
  expect(File.binread(proj) == proj_bytes, "active project bytes mutated on refused extract")
end

scenario "properties.uid serializes 64-bit unsigned TrackUID and FileUID as exact decimal strings and omits zero/absent" do |c, tmp_dir|
  wav = write_wav(File.join(tmp_dir, "tone.wav"), 4_800)
  att = File.join(tmp_dir, "note.txt")
  File.write(att, "hello\n")

  c.result("merge.addFiles", "paths" => [ wav ])
  wav_track = c.result("merge.state")["tracks"].find { |t| t["type"] == "audio" }
  expect(!wav_track["properties"].key?("uid"), "non-Matroska WAV must omit properties.uid: #{wav_track['properties'].inspect}")

  mkv = File.join(tmp_dir, "uids.mkv")
  out, st = Open3.capture2e(MKVMERGE, "-o", mkv, wav, wav, wav, "--attach-file", att)
  expect(st.success?, "mkvmerge failed: #{out}")

  id_json = JSON.parse(Open3.capture2(MKVMERGE, "-J", mkv).first)
  expected_track_uids = id_json["tracks"].map { |t| t.dig("properties", "uid").to_s }
  expected_att_uid = id_json["attachments"][0].dig("properties", "uid").to_s
  expect(expected_track_uids.all? { |u| u.match?(/\A[1-9]\d*\z/) } && expected_att_uid.match?(/\A[1-9]\d*\z/),
         "unexpected mkvmerge -J UIDs: #{id_json.inspect}")

  state = c.result("merge.new", "paths" => [ mkv ])
  audio_rows = state["tracks"].select { |t| t["type"] == "audio" }
  att_row = state["tracks"].find { |t| t["type"] == "attachment" }
  actual_track_uids = audio_rows.map { |t| t.dig("properties", "uid") }
  actual_att_uid = att_row.dig("properties", "uid")

  expect(actual_track_uids.all?(String) && actual_track_uids == expected_track_uids,
         "expected exact string TrackUIDs #{expected_track_uids.inspect}, got #{actual_track_uids.inspect}")
  expect(actual_att_uid.is_a?(String) && actual_att_uid == expected_att_uid,
         "expected exact string FileUID #{expected_att_uid.inspect}, got #{actual_att_uid.inspect}")

  # Verify high-bit 64-bit unsigned UIDs (including adjacent 17864318043110893863/17864318043110893864,
  # UINT64_MAX), small integer UID 123, and zero UID omission when opened from .mtxcfg.
  cfg_path = File.join(tmp_dir, "high_uids.mtxcfg")
  c.result("merge.save", "path" => cfg_path, "persistMetadata" => false)
  cfg_json = JSON.parse(File.read(cfg_path))
  cfg_tracks = cfg_json["input"]["files"]["0"]["tracks"]
  cfg_tracks["0"]["properties"]["uid"] = 17864318043110893863
  cfg_tracks["1"]["properties"]["uid"] = 18446744073709551615
  cfg_tracks["2"]["properties"]["uid"] = 0
  cfg_json["input"]["files"]["0"]["attachedFiles"]["0"]["properties"]["uid"] = 17864318043110893864
  File.write(cfg_path, JSON.pretty_generate(cfg_json))

  reopened = c.result("merge.open", "path" => cfg_path)
  reopened_audios = reopened["tracks"].select { |t| t["type"] == "audio" }
  reopened_att = reopened["tracks"].find { |t| t["type"] == "attachment" }
  expect(reopened_audios[0].dig("properties", "uid") == "17864318043110893863",
         "adjacent 64-bit TrackUID precision lost: #{reopened_audios[0]['properties'].inspect}")
  expect(reopened_audios[1].dig("properties", "uid") == "18446744073709551615",
         "UINT64_MAX TrackUID precision lost: #{reopened_audios[1]['properties'].inspect}")
  expect(!reopened_audios[2]["properties"].key?("uid"),
         "zero TrackUID should be omitted: #{reopened_audios[2]['properties'].inspect}")
  expect(reopened_att.dig("properties", "uid") == "17864318043110893864",
         "adjacent 64-bit attachment FileUID precision lost: #{reopened_att['properties'].inspect}")

  # Small UID must still serialize as a string, and saving .mtxcfg preserves integer storage.
  small_cfg = File.join(tmp_dir, "small_uid.mtxcfg")
  cfg_tracks["0"]["properties"]["uid"] = 123
  File.write(small_cfg, JSON.pretty_generate(cfg_json))
  reopened_small = c.result("merge.open", "path" => small_cfg)
  small_uid_val = reopened_small["tracks"].find { |t| t["type"] == "audio" }.dig("properties", "uid")
  expect(small_uid_val.is_a?(String) && small_uid_val == "123",
         "small TrackUID must also be decimal string '123', got #{small_uid_val.inspect}")

  resaved_cfg = File.join(tmp_dir, "resaved_small.mtxcfg")
  c.result("merge.save", "path" => resaved_cfg, "persistMetadata" => false)
  resaved_json = JSON.parse(File.read(resaved_cfg))
  resaved_u0 = resaved_json.dig("input", "files", "0", "tracks", "0", "properties", "uid")
  resaved_u1 = resaved_json.dig("input", "files", "0", "tracks", "1", "properties", "uid")
  expect(resaved_u0.is_a?(Integer) && resaved_u0 == 123 &&
         resaved_u1.is_a?(Integer) && resaved_u1 == 18446744073709551615,
         ".mtxcfg serialization should keep integer UIDs unchanged: #{[resaved_u0, resaved_u1].inspect}")
end

scenario "Matroska track-binding verification refuses swapped tracks across verifyTrack, mux, queue, and installEncodedTrack" do |c, tmp_dir|
  sine_wav = lambda do |path, freq_hz, rate: 48_000, frames: 9_600|
    pcm = (0...frames).map do |i|
      sample = (Math.sin(2.0 * Math::PI * freq_hz * i / rate) * 16_000).round
      [sample, sample]
    end.flatten.pack("s<*")
    write_wav(path, pcm, channels: 2, rate: rate)
  end
  # Uses top-level wav_pcm_bytes / assert_dominant_tone_wav helpers.

  wav_440 = sine_wav.call(File.join(tmp_dir, "tone440.wav"), 440.0)
  wav_880 = sine_wav.call(File.join(tmp_dir, "tone880.wav"), 880.0)

  src_mkv     = File.join(tmp_dir, "two_tones.mkv")
  orig_backup = File.join(tmp_dir, "orig_backup.mkv")
  swapped_mkv = File.join(tmp_dir, "swapped_tones.mkv")
  rep_mka     = File.join(tmp_dir, "replacement_440.mka")

  expect(system(MKVMERGE, "-q", "-o", src_mkv, wav_440, wav_880), "build two_tones.mkv")
  expect(system(MKVMERGE, "-q", "-o", swapped_mkv, wav_880, wav_440), "build swapped_tones.mkv")
  expect(system(MKVMERGE, "-q", "-o", rep_mka, wav_440), "build replacement_440.mka")
  File.binwrite(orig_backup, File.binread(src_mkv))

  # Non-Matroska verifyTrack succeeds; missing and non-regular tracks are refused.
  c.result("merge.new", "paths" => [ wav_440 ])
  wav_audio = c.result("merge.state")["tracks"].find { |t| t["type"] == "audio" }
  expect(c.result("merge.verifyTrack", "track" => wav_audio["id"])["ok"] == true,
         "expected merge.verifyTrack to return ok on non-Matroska file")
  expect(c.call("merge.verifyTrack", "track" => "no-such")["error"]["code"] == -32001,
         "expected UnknownObject for missing track")

  # Open two_tones.mkv and select only track 0 (440 Hz).
  state = c.result("merge.new", "paths" => [ src_mkv ])
  audios = state["tracks"].select { |t| t["type"] == "audio" }
  expect(audios.size == 2, "expected 2 audio tracks in #{src_mkv}")
  t0 = audios[0]
  t1 = audios[1]
  c.result("merge.setCopy", "tracks" => [ t1["id"] ], "copy" => false)
  expect(c.result("merge.verifyTrack", "track" => t0["id"])["ok"] == true,
         "expected matching track binding before swap")

  queued_out = File.join(tmp_dir, "queued_after_swap.mka")
  c.result("merge.set", "key" => "destination", "value" => queued_out)
  job = c.result("jobs.add", "description" => "Queued before swap", "startNow" => true)

  # Swap physical container on disk (same track layout, swapped audio & distinct UIDs).
  File.binwrite(src_mkv, File.binread(swapped_mkv))

  v_err = c.call("merge.verifyTrack", "track" => t0["id"])["error"]
  expect(v_err && v_err["code"] == -32602 && v_err["message"].include?("UID mismatch"),
         "expected verifyTrack UID mismatch after swap, got #{v_err.inspect}")

  fg_out = File.join(tmp_dir, "fg_after_swap.mka")
  c.result("merge.set", "key" => "destination", "value" => fg_out)
  run_err = c.call("merge.run")["error"]
  expect(run_err && run_err["code"] == -32602 && run_err["message"].include?("UID mismatch"),
         "expected merge.run UID mismatch after swap, got #{run_err.inspect}")
  expect(!File.exist?(fg_out), "swapped foreground mux should not write #{fg_out}")

  c.result("jobs.runPending")
  ran_job = c.result("jobs.list")["jobs"].find { |j| j["uuid"] == job["uuid"] }
  expect(ran_job["status"] == "failed", "expected queued job to fail after container swap: #{ran_job.inspect}")
  expect(!File.exist?(queued_out), "swapped queued mux should not write #{queued_out}")

  inst_err = c.call("merge.installEncodedTrack", "track" => t0["id"], "path" => rep_mka)["error"]
  expect(inst_err && inst_err["code"] == -32602 && inst_err["message"].include?("UID mismatch"),
         "expected installEncodedTrack refusal after swap, got #{inst_err.inspect}")

  # Restore matching source -> verifyTrack passes and mux preserves the 440 Hz tone.
  File.binwrite(src_mkv, File.binread(orig_backup))
  expect(c.result("merge.verifyTrack", "track" => t0["id"])["ok"] == true,
         "expected verifyTrack to pass after restoring original file")
  ok_out = File.join(tmp_dir, "ok_440.mka")
  c.result("merge.set", "key" => "destination", "value" => ok_out)
  c.result("merge.run")
  fin = c.wait_for_notification("merge.finished")["params"]
  expect(fin["status"] == "ok", "expected matching mux to succeed: #{fin.inspect}")

  extracted_wav = File.join(tmp_dir, "extracted_ok.wav")
  expect(system(MKVEXTRACT, "-q", ok_out, "tracks", "0:#{extracted_wav}"), "mkvextract muxed track failed")
  assert_dominant_tone_wav(File.binread(extracted_wav), 440.0, 880.0, "matched Matroska 440 Hz mux",
                           expected_pcm: wav_pcm_bytes(File.binread(wav_440)))
end

scenario "Matroska track-binding verification refuses voided TrackUID when saved UID is known and keeps legacy checks" do |c, tmp_dir|
  sine_wav = lambda do |path, freq_hz, rate: 48_000, frames: 48_000|
    pcm = (0...frames).map do |i|
      sample = (Math.sin(2.0 * Math::PI * freq_hz * i / rate) * 16_000).round
      [sample, sample]
    end.flatten.pack("s<*")
    write_wav(path, pcm, channels: 2, rate: rate)
  end

  wav_440 = sine_wav.call(File.join(tmp_dir, "orig_440.wav"), 440.0)
  wav_880 = sine_wav.call(File.join(tmp_dir, "repl_880.wav"), 880.0)

  orig_mka   = File.join(tmp_dir, "orig_440.mka")
  orig_bak   = File.join(tmp_dir, "orig_440_bak.mka")
  repl_mka   = File.join(tmp_dir, "repl_880.mka")
  voided_mka = File.join(tmp_dir, "voided_880.mka")
  sub_srt    = File.join(tmp_dir, "sub.srt")
  sub_mkv    = File.join(tmp_dir, "sub.mkv")

  expect(system(MKVMERGE, "-q", "-o", orig_mka, wav_440), "build orig_440.mka")
  expect(system(MKVMERGE, "-q", "-o", repl_mka, wav_880), "build repl_880.mka")
  File.write(sub_srt, "1\n00:00:00,000 --> 00:00:01,000\nLine\n\n")
  expect(system(MKVMERGE, "-q", "-o", sub_mkv, sub_srt), "build sub.mkv")
  File.binwrite(orig_bak, File.binread(orig_mka))

  # Replace TrackUID (EBML 0x73 0xC5 + size + big-endian UID bytes) with an equal-length EBML Void (0xEC).
  repl_info = JSON.parse(Open3.capture2(MKVMERGE, "-J", repl_mka).first)
  repl_uid = repl_info.dig("tracks", 0, "properties", "uid").to_i
  expect(repl_uid > 0, "expected positive TrackUID in #{repl_mka}: #{repl_info.inspect}")
  uid_bytes = [repl_uid].pack("Q>").sub(/\A\x00+/, "")
  uid_el = "\x73\xC5".b + [0x80 | uid_bytes.bytesize].pack("C") + uid_bytes
  void_len = uid_bytes.bytesize + 1
  void_el = "\xEC".b + [0x80 | void_len].pack("C") + ("\x00".b * void_len)
  expect(void_el.bytesize == uid_el.bytesize, "EBML Void length mismatch")

  raw_repl = File.binread(repl_mka)
  first_idx = raw_repl.index(uid_el)
  expect(first_idx && !raw_repl.index(uid_el, first_idx + 1),
         "expected unique TrackUID byte sequence in #{repl_mka}")
  raw_voided = raw_repl.dup
  raw_voided[first_idx, uid_el.bytesize] = void_el
  File.binwrite(voided_mka, raw_voided)

  voided_info = JSON.parse(Open3.capture2(MKVMERGE, "-J", voided_mka).first)
  expect(voided_info["tracks"].size == 1 &&
         voided_info.dig("tracks", 0, "id") == 0 &&
         voided_info.dig("tracks", 0, "type") == "audio" &&
         voided_info.dig("tracks", 0, "properties", "uid").nil?,
         "expected track 0 audio with missing UID in #{voided_mka}: #{voided_info.inspect}")

  # 1 & 2. Open orig_440.mka (known TrackUID), verify before replacement, and queue job.
  state = c.result("merge.new", "paths" => [ orig_mka ])
  t0 = state["tracks"].find { |t| t["type"] == "audio" }
  expect(t0 && t0.dig("properties", "uid").to_s.match?(/\A[1-9]\d*\z/),
         "expected nonzero string properties.uid on #{orig_mka}: #{t0.inspect}")
  expect(c.result("merge.verifyTrack", "track" => t0["id"])["ok"] == true,
         "expected matching track binding before voiding")

  queued_out = File.join(tmp_dir, "queued_voided.mka")
  c.result("merge.set", "key" => "destination", "value" => queued_out)
  job = c.result("jobs.add", "description" => "Queued before voided swap", "startNow" => true)

  sentinel_out = File.join(tmp_dir, "sentinel_existing.mka")
  sentinel_bytes = "KEEP SENTINEL BYTES\n".b
  File.binwrite(sentinel_out, sentinel_bytes)

  # 3. Replace orig_440.mka with voided_880.mka -> all entry points refuse on missing TrackUID.
  File.binwrite(orig_mka, File.binread(voided_mka))

  v_err = c.call("merge.verifyTrack", "track" => t0["id"])["error"]
  expect(v_err && v_err["code"] == -32602 && v_err["message"].include?("no longer has a track UID"),
         "expected verifyTrack refusal for voided TrackUID, got #{v_err.inspect}")

  c.result("merge.set", "key" => "destination", "value" => sentinel_out)
  run_err = c.call("merge.run", "overwrite" => true)["error"]
  expect(run_err && run_err["code"] == -32602 && run_err["message"].include?("no longer has a track UID"),
         "expected merge.run(overwrite: true) refusal for voided TrackUID, got #{run_err.inspect}")
  expect(File.binread(sentinel_out) == sentinel_bytes,
         "refused voided-UID merge.run mutated #{sentinel_out}")

  c.result("jobs.runPending")
  ran_job = c.result("jobs.list")["jobs"].find { |j| j["uuid"] == job["uuid"] }
  expect(ran_job["status"] == "failed",
         "expected queued job to fail on voided TrackUID: #{ran_job.inspect}")
  expect(!File.exist?(queued_out), "voided-UID queued job should not write #{queued_out}")

  inst_err = c.call("merge.installEncodedTrack", "track" => t0["id"], "path" => repl_mka)["error"]
  expect(inst_err && inst_err["code"] == -32602 && inst_err["message"].include?("no longer has a track UID"),
         "expected installEncodedTrack refusal for voided TrackUID, got #{inst_err.inspect}")

  # 4. Legacy project without saved TrackUID retains usable type/codec checks when source is replaced.
  File.binwrite(orig_mka, File.binread(orig_bak))
  c.result("merge.new", "paths" => [ orig_mka ])
  legacy_cfg = File.join(tmp_dir, "legacy_no_uid.mtxcfg")
  c.result("merge.save", "path" => legacy_cfg, "persistMetadata" => false)
  cfg_json = JSON.parse(File.read(legacy_cfg))
  cfg_json["input"]["files"]["0"]["tracks"]["0"]["properties"].delete("uid")
  File.write(legacy_cfg, JSON.pretty_generate(cfg_json))

  legacy_state = c.result("merge.open", "path" => legacy_cfg)
  legacy_t0 = legacy_state["tracks"].find { |t| t["type"] == "audio" }
  expect(!legacy_t0["properties"].key?("uid"), "expected omitted properties.uid on legacy project")

  File.binwrite(orig_mka, File.binread(voided_mka))
  expect(c.result("merge.verifyTrack", "track" => legacy_t0["id"])["ok"] == true,
         "expected legacy project without saved UID to allow matching type/codec when source lacks UID")
  legacy_out = File.join(tmp_dir, "legacy_ok.mka")
  c.result("merge.set", "key" => "destination", "value" => legacy_out)
  c.result("merge.run")
  legacy_fin = c.wait_for_notification("merge.finished")["params"]
  expect(["ok", "warnings"].include?(legacy_fin["status"]) && legacy_fin["errors"] == 0 && File.file?(legacy_out),
         "expected legacy project mux with matching type/codec to succeed: #{legacy_fin.inspect}")

  # Legacy project must still refuse same-type codec mismatches (Audio A_PCM/INT/LIT -> Audio A_PCM/FLOAT/IEEE).
  float_samples = ([0.0] * 4_800).pack("e*")
  float_wav     = File.join(tmp_dir, "float32.wav")
  File.binwrite(float_wav,
                [ "RIFF", 36 + float_samples.bytesize, "WAVEfmt ", 16, 3, 2, 48_000, 48_000 * 8, 8, 32, "data", float_samples.bytesize ]
                  .pack("a4Va8VvvVVvva4V") + float_samples)
  float_mka = File.join(tmp_dir, "float32.mka")
  expect(system(MKVMERGE, "-q", "-o", float_mka, float_wav), "mkvmerge float32.mka failed")

  File.binwrite(orig_mka, File.binread(float_mka))
  codec_err = c.call("merge.verifyTrack", "track" => legacy_t0["id"])["error"]
  expect(codec_err && codec_err["code"] == -32602 && codec_err["message"].include?("no longer matches the expected codec"),
         "expected legacy project to refuse same-type codec mismatch, got #{codec_err.inspect}")
  run_codec_err = c.call("merge.run")["error"]
  expect(run_codec_err && run_codec_err["code"] == -32602 && run_codec_err["message"].include?("no longer matches the expected codec"),
         "expected legacy project merge.run to refuse same-type codec mismatch, got #{run_codec_err.inspect}")

  # Legacy project must still refuse track type mismatches.
  File.binwrite(orig_mka, File.binread(sub_mkv))
  mismatch_err = c.call("merge.verifyTrack", "track" => legacy_t0["id"])["error"]
  expect(mismatch_err && mismatch_err["code"] == -32602 && mismatch_err["message"].include?("no longer a audio track"),
         "expected legacy project to refuse track type mismatch, got #{mismatch_err.inspect}")
  run_mismatch_err = c.call("merge.run")["error"]
  expect(run_mismatch_err && run_mismatch_err["code"] == -32602 && run_mismatch_err["message"].include?("no longer a audio track"),
         "expected legacy project merge.run to refuse track type mismatch, got #{run_mismatch_err.inspect}")

  # Restore matching source with known UID -> verifyTrack passes and mux delivers 440 Hz tone.
  File.binwrite(orig_mka, File.binread(orig_bak))
  known_state = c.result("merge.new", "paths" => [ orig_mka ])
  known_t0 = known_state["tracks"].find { |t| t["type"] == "audio" }
  expect(c.result("merge.verifyTrack", "track" => known_t0["id"])["ok"] == true,
         "expected verifyTrack to pass after restoring original file")
  ok_out = File.join(tmp_dir, "restored_440.mka")
  c.result("merge.set", "key" => "destination", "value" => ok_out)
  c.result("merge.run")
  fin = c.wait_for_notification("merge.finished")["params"]
  expect(fin["status"] == "ok", "expected restored 440 Hz mux to succeed: #{fin.inspect}")

  extracted_wav = File.join(tmp_dir, "restored_extracted.wav")
  expect(system(MKVEXTRACT, "-q", ok_out, "tracks", "0:#{extracted_wav}"), "mkvextract restored 440 Hz track failed")
  assert_dominant_tone_wav(File.binread(extracted_wav), 440.0, 880.0, "restored 440 Hz mux",
                           expected_pcm: wav_pcm_bytes(File.binread(wav_440)))
end

scenario "jobs.add resolves symlink parent traversals and spaced paths cleanly across runner CWD changes and rejects broken traversal" do |_c, tmp_dir|
  state_dir = File.join(tmp_dir, "state")
  dir_a = File.join(tmp_dir, "dir_a")
  dir_b = File.join(tmp_dir, "dir_b")
  real_dir = File.join(dir_a, "real")
  sub_dir = File.join(real_dir, "sub")
  FileUtils.mkdir_p([state_dir, sub_dir, dir_b])

  prefs = File.join(state_dir, "prefs.ini")
  env = { "MKVTOOLNIX_GUI_STATE_DIR" => state_dir, "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs }

  sine_wav = lambda do |path, freq_hz, rate: 48_000, frames: 9_600|
    pcm = (0...frames).map do |i|
      sample = (Math.sin(2.0 * Math::PI * freq_hz * i / rate) * 16_000).round
      [sample, sample]
    end.flatten.pack("s<*")
    write_wav(path, pcm, channels: 2, rate: rate)
  end
  # Uses top-level wav_pcm_bytes / assert_dominant_tone_wav helpers.

  w440 = sine_wav.call(File.join(tmp_dir, "w440.wav"), 440.0)
  w880 = sine_wav.call(File.join(tmp_dir, "w880.wav"), 880.0)
  real_tone = File.join(real_dir, "tone.mka")
  decoy_tone = File.join(dir_a, "tone.mka")
  lead_mka = File.join(dir_a, " leading.mka")
  expect(system(MKVMERGE, "-q", "-o", real_tone, w440), "build real/tone.mka")
  expect(system(MKVMERGE, "-q", "-o", decoy_tone, w880), "build decoy tone.mka")
  expect(system(MKVMERGE, "-q", "-o", lead_mka, w880), "build leading.mka")

  File.symlink(sub_dir, File.join(dir_a, "link"))
  File.symlink(File.join(dir_a, "nonexistent", "sub"), File.join(dir_a, "broken_link"))

  c_a = Client.new([CORE, "serve"], dir_a, env)
  job = nil
  begin
    c_a.result("core.hello", {})
    c_a.result("merge.new", "paths" => [ "link/../tone.mka" ])
    c_a.result("merge.addFiles", "paths" => [ " leading.mka" ])
    c_a.result("merge.set", "key" => "destination", "value" => " queued out.mka")
    job = c_a.result("jobs.add", "description" => "Symlink + leading space", "startNow" => true)

    # Broken symlink traversal in destination must be refused upfront without enqueueing a job.
    before_count = c_a.result("jobs.list")["jobs"].size
    c_a.result("merge.set", "key" => "destination", "value" => "broken_link/../bad.mka")
    bad = c_a.call("jobs.add", "description" => "Broken traversal", "startNow" => true)["error"]
    expect(bad && bad["code"] == -32602, "expected -32602 for broken traversal on jobs.add, got #{bad.inspect}")
    expect(c_a.result("jobs.list")["jobs"].size == before_count, "broken jobs.add mutated queue")
  ensure
    c_a.close
  end

  c_b = Client.new([CORE, "serve"], dir_b, env)
  begin
    c_b.result("core.hello", {})
    expect(c_b.result("jobs.runPending")["ran"] == 1, "expected 1 queued job to run from dir_b")
    ran = c_b.result("jobs.list")["jobs"].find { |j| j["uuid"] == job["uuid"] }
    expect(ran && ran["status"] == "ok", "expected queued job from dir_b to succeed, got #{ran.inspect}")
  ensure
    c_b.close
  end

  out_mka = File.join(dir_a, " queued out.mka")
  expect(File.exist?(out_mka), "expected queued output #{out_mka}")
  extracted0 = File.join(tmp_dir, "t0.wav")
  expect(system(MKVEXTRACT, "-q", out_mka, "tracks", "0:#{extracted0}"), "mkvextract track 0 failed")
  assert_dominant_tone_wav(File.binread(extracted0), 440.0, 880.0, "queued symlink 440 Hz mux")
end

scenario "differential output content covers equal-length duplicate attachments, subtitle extract parity, extract-original vs mux-edited chapters, and refused install state preservation" do |c, tmp_dir|
  att_a = File.join(tmp_dir, "dir_one", "dup.bin")
  att_b = File.join(tmp_dir, "dir_two", "dup.bin")
  FileUtils.mkdir_p([File.dirname(att_a), File.dirname(att_b)])
  bytes_a = "PAYLOAD_ALPHA_01".b
  bytes_b = "PAYLOAD_BETA__02".b
  expect(bytes_a.bytesize == bytes_b.bytesize, "equal length precondition")
  File.binwrite(att_a, bytes_a)
  File.binwrite(att_b, bytes_b)

  srt_in = File.join(tmp_dir, "cues.srt")
  srt_body = <<~SRT
    1
    00:00:00,100 --> 00:00:00,900
    First cue

    2
    00:00:01,200 --> 00:00:02,300
    Final cue preserved
  SRT
  File.write(srt_in, srt_body)
  orig_chap = write_chapters_xml(File.join(tmp_dir, "orig_ch.xml"), "OrigChap")
  edited_chap = write_chapters_xml(File.join(tmp_dir, "edited_ch.xml"), "EditedChap")
  w440 = write_wav(File.join(tmp_dir, "a440.wav"), ("\x10\0\x20\0".b * 2_400), channels: 2)

  bundle_mkv = File.join(tmp_dir, "bundle.mkv")
  twin_mkv = File.join(tmp_dir, "twin.mkv")
  expect(system(MKVMERGE, "-q", "-o", bundle_mkv,
                "--chapters", orig_chap,
                "--attach-file", att_a,
                "--attach-file", att_b,
                w440, srt_in),
         "build bundle.mkv")
  # Swapped tracks for installEncodedTrack refusal check (subtitle first -> Type/UID mismatch on track 0).
  expect(system(MKVMERGE, "-q", "-o", twin_mkv, srt_in, w440), "build twin.mkv")

  state = c.result("merge.new", "paths" => [ bundle_mkv ])
  atts = state["tracks"].select { |t| t["type"] == "attachment" }
  expect(atts.size == 2 && atts.all? { |a| a["name"] == "dup.bin" },
         "expected two duplicate-named attachments: #{atts.inspect}")
  out_a = File.join(tmp_dir, "ext_a.bin")
  out_b = File.join(tmp_dir, "ext_b.bin")
  [ [atts[0], bytes_a, out_a], [atts[1], bytes_b, out_b] ].each do |row, expected, dest|
    c.result("merge.extract", "track" => row["id"], "path" => dest)
    fin = c.wait_for_notification("merge.extractFinished")["params"]
    expect(fin["status"] == "ok" && File.binread(dest) == expected,
           "duplicate-named attachment #{row['id']} bytes wrong: #{fin.inspect}")
  end

  # merge.extract produces identical cues & timestamps including final cue.
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  out_new = File.join(tmp_dir, "sub_new.srt")
  c.result("merge.extract", "track" => sub["id"], "path" => out_new)
  expect(c.wait_for_notification("merge.extractFinished")["params"]["status"] == "ok", "merge.extract sub failed")
  sub_expected_path = File.join(tmp_dir, "sub_expected.srt")
  expect(system(MKVEXTRACT, "-q", bundle_mkv, "tracks", "1:#{sub_expected_path}"), "mkvextract baseline sub failed")
  sub_expected_text = File.read(sub_expected_path).gsub("\r\n", "\n").strip
  sub_new_text = File.read(out_new).gsub("\r\n", "\n").strip
  expect(sub_new_text == sub_expected_text &&
         sub_new_text.include?("Final cue preserved"),
         "subtitle parity / final cue check failed:\nnew=#{sub_new_text.inspect}\nexp=#{sub_expected_text.inspect}")

  # Extract original vs mux edited chapters.
  chap_row = state["tracks"].find { |t| t["type"] == "chapters" }
  c.result("merge.replaceMetadata", "track" => chap_row["id"], "path" => edited_chap)
  out_orig_ch = File.join(tmp_dir, "extracted_orig_ch.xml")
  c.result("merge.extract", "track" => chap_row["id"], "path" => out_orig_ch)
  expect(c.wait_for_notification("merge.extractFinished")["params"]["status"] == "ok", "extract chapters failed")
  expect(File.read(out_orig_ch).include?("OrigChap") && !File.read(out_orig_ch).include?("EditedChap"),
         "expected original embedded chapters on extract")

  muxed_ch_mkv = File.join(tmp_dir, "muxed_edited_ch.mkv")
  c.result("merge.set", "key" => "destination", "value" => muxed_ch_mkv)
  c.result("merge.run")
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "mux edited chapters failed")
  muxed_ch_xml = File.join(tmp_dir, "muxed_ch.xml")
  expect(system(MKVEXTRACT, "-q", muxed_ch_mkv, "chapters", muxed_ch_xml), "extract muxed chapters")
  expect(File.read(muxed_ch_xml).include?("EditedChap") && !File.read(muxed_ch_xml).include?("OrigChap"),
         "expected edited chapters in muxed output")

  # Refused installEncodedTrack preserves exact rows, copy flags, undo/redo flags, and directory entries.
  audio = state["tracks"].find { |t| t["type"] == "audio" }
  rep_mka = File.join(tmp_dir, "rep.mka")
  expect(system(MKVMERGE, "-q", "-o", rep_mka, w440), "build rep.mka")
  before_state = c.result("merge.state")
  before_entries = Dir.children(tmp_dir).sort
  File.binwrite(bundle_mkv, File.binread(twin_mkv))
  refused = c.call("merge.installEncodedTrack", "track" => audio["id"], "path" => rep_mka)["error"]
  expect(refused && refused["code"] == -32602, "expected mismatch refusal: #{refused.inspect}")
  after_state = c.result("merge.state")
  expect(after_state["tracks"].map { |t| [t["id"], t["type"], t["copy"], t["name"]] } ==
         before_state["tracks"].map { |t| [t["id"], t["type"], t["copy"], t["name"]] } &&
         after_state["undo"] == before_state["undo"] &&
         after_state["redo"] == before_state["redo"],
         "refused installEncodedTrack mutated state/copy/undo: #{after_state.inspect}")
  expect(Dir.children(tmp_dir).sort == before_entries, "refused installEncodedTrack left stray files")
end

scenario "merge.save is refused while a mux or extraction is running and succeeds once idle" do |c, tmp_dir|
  # 1. During active mux.
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #sleep 30
    #GUI#progress 100%
  SCRIPT
  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  c.result("merge.run")
  c.wait_for_notification("merge.progress") { |p| p["percent"] == 0 }

  during_mux = File.join(tmp_dir, "while_muxing.mtxcfg")
  mux_save_err = c.call("merge.save", "path" => during_mux)["error"]
  expect(mux_save_err && mux_save_err["code"] == -32602 && mux_save_err["message"].include?("mux is running"),
         "expected merge.save refusal while muxing, got #{mux_save_err.inspect}")
  expect(!File.exist?(during_mux), "merge.save wrote #{during_mux} while muxing")

  c.result("merge.abort")
  fin_mux = c.wait_for_notification("merge.finished")["params"]
  expect(fin_mux["status"] == "aborted", "expected mux abort: #{fin_mux.inspect}")
  c.result("merge.save", "path" => during_mux)
  expect(File.file?(during_mux), "merge.save did not succeed once mux aborted")

  # 2. During active subtitle extraction (remove fake mkvmerge so real mkvmerge identifies sub.mkv).
  FileUtils.rm_f(File.join(tmp_dir, "mkvmerge"))
  srt = File.join(tmp_dir, "sub.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nLine\n\n")
  src_mkv = File.join(tmp_dir, "sub.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv, srt), "build sub.mkv")

  fake_extract = File.join(tmp_dir, "mkvextract")
  File.write(fake_extract, "#!/bin/sh\necho '#GUI#progress 0%'\nsleep 30\n")
  File.chmod(0o755, fake_extract)

  state = c.result("merge.new", "paths" => [ src_mkv ])
  sub_id = state["tracks"].find { |t| t["type"] == "subtitles" }.fetch("id")
  c.result("merge.extract", "track" => sub_id, "path" => File.join(tmp_dir, "out.srt"))
  c.wait_for_notification("merge.extractProgress") { |p| p["percent"] == 0 }

  during_ext = File.join(tmp_dir, "while_extracting.mtxcfg")
  ext_save_err = c.call("merge.save", "path" => during_ext)["error"]
  expect(ext_save_err && ext_save_err["code"] == -32602 && ext_save_err["message"].include?("extraction is running"),
         "expected merge.save refusal while extracting, got #{ext_save_err.inspect}")
  expect(!File.exist?(during_ext), "merge.save wrote #{during_ext} while extracting")

  c.result("merge.abortExtract")
  fin_ext = c.wait_for_notification("merge.extractFinished")["params"]
  expect(fin_ext["status"] == "aborted", "expected extract abort: #{fin_ext.inspect}")
  c.result("merge.save", "path" => during_ext)
  expect(File.file?(during_ext), "merge.save did not succeed once extraction aborted")
end

scenario "in-flight Matroska track swap refuses finalize and leaves destination absent, then valid-touch control succeeds" do |c, tmp_dir|
  sine_wav = lambda do |path, freq_hz, frames:|
    rate = 48_000
    pcm = (0...frames).map do |i|
      sample = (Math.sin(2.0 * Math::PI * freq_hz * i / rate) * 16_000).round
      [sample, sample]
    end.flatten.pack("s<*")
    write_wav(path, pcm, channels: 2, rate: rate)
  end

  wav_440     = sine_wav.call(File.join(tmp_dir, "t440.wav"), 440.0, frames: 9_600)
  wav_880     = sine_wav.call(File.join(tmp_dir, "t880.wav"), 880.0, frames: 14_400)
  orig_mkv    = File.join(tmp_dir, "orig.mkv")
  swapped_mkv = File.join(tmp_dir, "swapped.mkv")
  expect(system(MKVMERGE, "-q", "-o", orig_mkv, wav_440, wav_880), "build orig.mkv")
  expect(system(MKVMERGE, "-q", "-o", swapped_mkv, wav_880, wav_440), "build swapped.mkv")
  orig_bytes = File.binread(orig_mkv)

  started1 = File.join(tmp_dir, "swap.started")
  release1 = File.join(tmp_dir, "swap.release")
  with_real_id_and_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #touch #{started1}
    #wait #{release1} 10
    #GUI#progress 100%
  SCRIPT

  state  = c.result("merge.new", "paths" => [ orig_mkv ])
  audios = state["tracks"].select { |t| t["type"] == "audio" }
  expect(audios.size == 2, "expected 2 audio tracks in orig.mkv")
  c.result("merge.setCopy", "tracks" => [ audios[1]["id"] ], "copy" => false)

  bad_out = File.join(tmp_dir, "inflight_swap.mka")
  c.result("merge.set", "key" => "destination", "value" => bad_out)
  c.result("merge.run")
  wait_for_file(started1)

  File.binwrite(orig_mkv, File.binread(swapped_mkv))
  File.write(release1, "")

  fin_bad = c.wait_for_notification("merge.finished")["params"]
  expect(fin_bad["status"] == "failed" && fin_bad["errors"] >= 1,
         "expected failed outcome after in-flight swap: #{fin_bad.inspect}")
  err_lines = c.notifications.select { |n| n["method"] == "merge.line" && n.dig("params", "kind") == "error" }
               .map { |n| n.dig("params", "text").to_s }
  expect(err_lines.any? { |line| line.include?("UID mismatch") },
         "expected UID mismatch error line, got #{err_lines.inspect}")
  expect(!File.exist?(bad_out), "in-flight swap must not write #{bad_out}")

  # Valid-touch control in the same session: restore original container, bump mtime during run -> succeeds.
  File.binwrite(orig_mkv, orig_bytes)
  started2 = File.join(tmp_dir, "touch.started")
  release2 = File.join(tmp_dir, "touch.release")
  with_real_id_and_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #touch #{started2}
    #wait #{release2} 10
    #GUI#progress 100%
  SCRIPT

  ok_out = File.join(tmp_dir, "inflight_touch_ok.mka")
  c.result("merge.set", "key" => "destination", "value" => ok_out)
  c.result("merge.run")
  wait_for_file(started2)

  future = Time.now + 3
  File.utime(future, future, orig_mkv)
  File.write(release2, "")

  fin_ok = c.wait_for_notification("merge.finished")["params"]
  expect(fin_ok["status"] == "ok" && File.exist?(ok_out),
         "valid-touch control in same session should succeed: #{fin_ok.inspect}")
end

scenario "paused active writer rejects colliding and non-colliding merge.save, and rejects approved job whose destination changed in flight" do |c, tmp_dir|
  started1 = File.join(tmp_dir, "active.started")
  release1 = File.join(tmp_dir, "active.release")
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #touch #{started1}
    #wait #{release1} 10
    #GUI#progress 100%
  SCRIPT

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  active_dest   = File.join(tmp_dir, "active_writer.mkv")
  non_colliding = File.join(tmp_dir, "keep_cfg.mtxcfg")
  File.write(non_colliding, "KEEP_CONFIG\n")
  c.result("merge.set", "key" => "destination", "value" => active_dest)
  c.result("merge.run")
  wait_for_file(started1)

  col_err = c.call("merge.save", "path" => active_dest)["error"]
  expect(col_err && col_err["code"] == -32602 && col_err["message"].include?("mux is running"),
         "expected colliding merge.save refusal while muxing, got #{col_err.inspect}")
  expect(!File.exist?(active_dest), "colliding merge.save wrote #{active_dest}")

  non_err = c.call("merge.save", "path" => non_colliding)["error"]
  expect(non_err && non_err["code"] == -32602 && non_err["message"].include?("mux is running"),
         "expected non-colliding merge.save refusal while muxing, got #{non_err.inspect}")
  expect(File.read(non_colliding) == "KEEP_CONFIG\n", "non-colliding merge.save overwrote #{non_colliding}")

  File.write(release1, "")
  fin1 = c.wait_for_notification("merge.finished")["params"]
  expect(fin1["status"] == "ok" && File.exist?(active_dest), "paused foreground mux failed: #{fin1.inspect}")

  # Approved job destination replaced by a concurrent writer in flight.
  approval_path = lambda do |path|
    abs = File.expand_path(path)
    RUBY_PLATFORM.include?("darwin") ? abs.unicode_normalize(:nfd).downcase : abs
  end
  file_identity = lambda do |path|
    st = File.lstat(path)
    "#{st.dev}:#{st.ino}:#{st.size}:#{st.mtime.tv_sec}:#{st.mtime.tv_nsec}|#{st.ctime.tv_sec}:#{st.ctime.tv_nsec}"
  end

  # Approved job destination replaced by a concurrent writer in flight:
  # verify pre-loop refusal plus BOTH post-precheck TOCTOU promotion guards
  # (pre-rename identity check and post-rename ctime-stripped backup check).
  [
    [ "before_publish", nil,                                       "already exists" ],
    [ "pre_check",      "MTXCORE_TEST_PUBLISH_GATE_PRE_CHECK",     "changed after overwrite was approved" ],
    [ "pre_backup",     "MTXCORE_TEST_PUBLISH_GATE_PRE_BACKUP",    "changed after overwrite was approved" ],
  ].each do |phase, gate_env, expected_error|
    job_dest = File.join(tmp_dir, "approved_job_dest_#{phase}.mkv")
    File.binwrite(job_dest, "ORIGINAL_APPROVED_DEST_#{phase}")
    c.result("merge.set", "key" => "destination", "value" => job_dest)
    before_jobs = Dir.glob(File.join(tmp_dir, "jobQueue", "*.mtxcfg"))
    job         = c.result("jobs.add", "description" => "In-flight dest check (#{phase})", "startNow" => true)
    job_file    = (Dir.glob(File.join(tmp_dir, "jobQueue", "*.mtxcfg")) - before_jobs).first
    expect(job_file && File.file?(job_file), "expected queued job file in #{tmp_dir}/jobQueue")
    job_data = JSON.parse(File.read(job_file))
    job_data["approvedOutputFiles"] = [
      { "path" => approval_path.call(job_dest), "identity" => file_identity.call(job_dest) }
    ]
    File.write(job_file, JSON.generate(job_data))

    started2 = File.join(tmp_dir, "job_#{phase}.started")
    release2 = File.join(tmp_dir, "job_#{phase}.release")
    with_fake_mux(tmp_dir, <<~SCRIPT)
      #exit 0
      #GUI#progress 0%
      #touch #{started2}
      #wait #{release2} 10
      #GUI#progress 100%
    SCRIPT

    extra_env = {}
    gate_ready = gate_release = nil
    if gate_env
      gate_ready   = File.join(tmp_dir, "gate_#{phase}.ready")
      gate_release = File.join(tmp_dir, "gate_#{phase}.release")
      extra_env[gate_env] = "#{gate_ready}|#{gate_release}"
    end

    replaced_payload = "CONCURRENT_WRITER_REPLACED_#{phase}_XYZ"
    c_job = start_client(tmp_dir, extra_env)
    begin
      run_thread = Thread.new { c_job.result("jobs.runPending") }
      wait_for_file(started2)
      if gate_env
        begin
          File.write(release2, "")
          wait_for_file(gate_ready)
          if phase == "pre_check" && !Gem.win_platform?
            st = File.lstat(job_dest)
            before = file_identity.call(job_dest)
            replaced_payload = "b" * st.size
            File.binwrite(job_dest, replaced_payload)
            File.utime(st.atime, st.mtime, job_dest)
            after = file_identity.call(job_dest)
            expect(before != after && before.split("|").first == after.split("|").first,
                   "fixture must change only ctime in the approval identity: before=#{before.inspect} after=#{after.inspect}")
          else
            File.binwrite(job_dest, replaced_payload)
          end
        ensure
          File.write(gate_release, "") if gate_release && !File.exist?(gate_release)
        end
      else
        File.binwrite(job_dest, replaced_payload)
        File.write(release2, "")
      end
      run_thread.value

      ran_job = c_job.result("jobs.list")["jobs"].find { |j| j["uuid"] == job["uuid"] }
      expect(ran_job && ran_job["status"] == "failed",
             "#{phase}: expected queued job to fail when approved destination changed in flight: #{ran_job.inspect}")
      persisted_errors = Array(JSON.parse(File.read(job_file))["errors"])
      expect(persisted_errors.any? { |e| e.include?(expected_error) },
             "#{phase}: expected error matching #{expected_error.inspect}, got #{persisted_errors.inspect}")
      expect(File.binread(job_dest) == replaced_payload,
             "#{phase}: publish overwrote concurrent writer replacement at #{job_dest}")
      expect(Dir.glob(File.join(tmp_dir, ".mkvtoolnix-core-*")).empty?,
             "#{phase}: working dir litter left after failed approved publish")
    ensure
      c_job.close
    end
  end
end

scenario "split-mux publish failure at index 1 rolls back cleanly for both fresh and existing destinations",
         { "MTXCORE_TEST_FAIL_PUBLISH_INDEX" => "1" } do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #split part-001.mkv part-002.mkv
    #GUI#progress 100%
  SCRIPT

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  c.result("merge.set", "key" => "split-mode", "value" => "size")
  c.result("merge.set", "key" => "split-options", "value" => "1M")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part.mkv"))

  part1 = File.join(tmp_dir, "part-001.mkv")
  part2 = File.join(tmp_dir, "part-002.mkv")

  # Fresh: index 0 promoted then rolled back when index 1 fails.
  c.result("merge.run")
  fin_fresh = c.wait_for_notification("merge.finished")["params"]
  expect(fin_fresh["status"] == "failed", "expected fresh split failure: #{fin_fresh.inspect}")
  expect(!File.exist?(part1) && !File.exist?(part2),
         "rollback failed to remove promoted fresh split outputs: p1=#{File.exist?(part1)}, p2=#{File.exist?(part2)}")
  expect(Dir.glob(File.join(tmp_dir, ".mkvtoolnix-core-*")).empty?,
         "working dir litter after fresh split failure")

  # Existing destinations: index 0 and index 1 originals restored intact.
  File.binwrite(part1, "OLD_PART_1")
  File.binwrite(part2, "OLD_PART_2")
  c.result("merge.run", "overwrite" => true)
  fin_over = c.wait_for_notification("merge.finished")["params"]
  expect(fin_over["status"] == "failed", "expected overwrite split failure: #{fin_over.inspect}")
  expect(File.binread(part1) == "OLD_PART_1" && File.binread(part2) == "OLD_PART_2",
         "rollback did not restore original split parts")
end

scenario "split-mux restore failure preserves backup path, INDEX=0 rolls back, and clean retry recovers",
         { "MTXCORE_TEST_FAIL_PUBLISH_INDEX" => "2", "MTXCORE_TEST_FAIL_RESTORE_INDEX" => "1" } do |c, tmp_dir|
  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #split part-001.mkv part-002.mkv part-003.mkv
    #GUI#progress 100%
  SCRIPT

  part1 = File.join(tmp_dir, "part-001.mkv")
  part2 = File.join(tmp_dir, "part-002.mkv")
  part3 = File.join(tmp_dir, "part-003.mkv")
  File.binwrite(part1, "KEEP_001_RESTORED")
  File.binwrite(part2, "KEEP_002_BACKUP")
  File.binwrite(part3, "KEEP_003_RESTORED")

  c.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
  c.result("merge.set", "key" => "split-mode", "value" => "size")
  c.result("merge.set", "key" => "split-options", "value" => "1M")
  c.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part.mkv"))
  c.result("merge.run", "overwrite" => true)

  fin_rest = c.wait_for_notification("merge.finished")["params"]
  expect(fin_rest["status"] == "failed", "expected restore-failure split mux to fail: #{fin_rest.inspect}")
  expect(File.binread(part3) == "KEEP_003_RESTORED" && !File.exist?(part2) && File.binread(part1) == "KEEP_001_RESTORED",
         "rollback stopped early or damaged adjacent parts: p1=#{File.binread(part1).inspect} p2=#{File.exist?(part2)} p3=#{File.binread(part3).inspect}")

  restore_line = c.notifications
                  .select { |n| n["method"] == "merge.line" }
                  .map { |n| n.dig("params", "text").to_s }
                  .find { |line| line.include?("The previous output could not be restored and is still available at:") }
  expect(restore_line, "expected backup path message on restore failure")
  backup_path = restore_line.split("still available at: ", 2).last.strip
  expect(File.file?(backup_path) && File.binread(backup_path) == "KEEP_002_BACKUP",
         "preserved backup missing or corrupted at #{backup_path.inspect}")
  expect(Dir.glob(File.join(tmp_dir, ".mkvtoolnix-core-backup-*")) == [ backup_path ],
         "unexpected backup files in #{tmp_dir}: #{Dir.glob(File.join(tmp_dir, '.mkvtoolnix-core-backup-*')).inspect}")
  FileUtils.rm_f(backup_path)
  FileUtils.rm_f(part3)

  with_fake_mux(tmp_dir, <<~SCRIPT)
    #exit 0
    #GUI#progress 0%
    #split part-001.mkv part-002.mkv
    #GUI#progress 100%
  SCRIPT

  # Index-0 publish failure keeps both existing files untouched.
  File.binwrite(part1, "KEEP_001_BACKUP")
  File.binwrite(part2, "KEEP_002_RESTORED")
  c_idx0 = start_client(tmp_dir, { "MTXCORE_TEST_FAIL_PUBLISH_INDEX" => "0" })
  begin
    c_idx0.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
    c_idx0.result("merge.set", "key" => "split-mode", "value" => "size")
    c_idx0.result("merge.set", "key" => "split-options", "value" => "1M")
    c_idx0.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part.mkv"))
    c_idx0.result("merge.run", "overwrite" => true)
    fin_idx0 = c_idx0.wait_for_notification("merge.finished")["params"]
    expect(fin_idx0["status"] == "failed", "expected index-0 publish failure: #{fin_idx0.inspect}")
    expect(File.binread(part1) == "KEEP_001_BACKUP" && File.binread(part2) == "KEEP_002_RESTORED",
           "index-0 publish failure did not preserve existing split parts")
  ensure
    c_idx0.close
  end

  # Recovery run with fault flags cleared publishes all split parts cleanly.
  c_ok = start_client(tmp_dir)
  begin
    c_ok.result("merge.open", "path" => fixture(tmp_dir, "input.mtxcfg"))
    c_ok.result("merge.set", "key" => "split-mode", "value" => "size")
    c_ok.result("merge.set", "key" => "split-options", "value" => "1M")
    c_ok.result("merge.set", "key" => "destination", "value" => File.join(tmp_dir, "part.mkv"))
    c_ok.result("merge.run", "overwrite" => true)
    fin_ok = c_ok.wait_for_notification("merge.finished")["params"]
    expect(fin_ok["status"] == "ok", "expected clean split recovery, got #{fin_ok.inspect}")
    expect(File.binread(part1) == "split part 0: part-001.mkv\n" &&
           File.binread(part2) == "split part 1: part-002.mkv\n",
           "recovered split parts have unexpected contents")
  ensure
    c_ok.close
  end
end

scenario "CLI roundtrip requires explicit outputs and protects adjacent source and sentinel files" do |_c, tmp_dir|
  proj   = File.join(tmp_dir, "x.mtxcfg")
  src_rt = File.join(tmp_dir, "x.mtxcfg.rt1")
  snt_rt = File.join(tmp_dir, "x.mtxcfg.rt2")
  sub_bytes = "1\n00:00:00,000 --> 00:00:01,000\nKeep adjacent subtitle\n\n"
  sentinel  = "UNRELATED SENTINEL BYTES\n"
  File.binwrite(src_rt, sub_bytes)
  File.binwrite(snt_rt, sentinel)

  _out, err_build, st_build = Open3.capture3(CORE, "build", proj, src_rt)
  expect(st_build.success?, "build x.mtxcfg failed: #{err_build}")

  # Old 1-arg invocation must refuse with exit code 2 and leave both .rt1/.rt2 untouched.
  _out, err_old, st_old = Open3.capture3(CORE, "roundtrip", proj)
  expect(st_old.exitstatus == 2 && err_old.include?("two output paths"),
         "expected exit 2 for 1-arg roundtrip, got status=#{st_old.exitstatus} err=#{err_old.inspect}")
  expect(File.binread(src_rt) == sub_bytes && File.binread(snt_rt) == sentinel,
         "1-arg roundtrip modified .rt1/.rt2 files")

  # Refuses overwriting a source file passed explicitly as out1.
  out2 = File.join(tmp_dir, "explicit2.mtxcfg")
  _out, err_src, st_src = Open3.capture3(CORE, "roundtrip", proj, src_rt, out2)
  expect(!st_src.success? && err_src.include?("overwrite a source file"),
         "expected overwrite refusal when out1 is source file: status=#{st_src.exitstatus} err=#{err_src.inspect}")
  expect(File.binread(src_rt) == sub_bytes && !File.exist?(out2),
         "refused roundtrip touched source or wrote out2")

  # Explicit safe scratch outputs succeed and produce identical serialized configs.
  out1 = File.join(tmp_dir, "explicit1.mtxcfg")
  stdout, err_ok, st_ok = Open3.capture3(CORE, "roundtrip", proj, out1, out2)
  expect(st_ok.success?, "explicit roundtrip failed: #{err_ok}")
  expect(stdout.lines.map(&:chomp) == [ out1, out2 ], "unexpected roundtrip stdout: #{stdout.inspect}")
  expect(File.binread(src_rt) == sub_bytes && File.binread(snt_rt) == sentinel,
         "explicit roundtrip touched .rt1/.rt2 files")
  norm_cfg = lambda do |obj|
    case obj
    when Hash  then obj.reject { |k, _| k == "objectID" || k == "trackOrder" }.transform_values { |v| norm_cfg.call(v) }
    when Array then obj.map { |v| norm_cfg.call(v) }
    else obj
    end
  end
  expect(File.file?(out1) && File.file?(out2) &&
         norm_cfg.call(JSON.parse(File.read(out1))) == norm_cfg.call(JSON.parse(File.read(out2))),
         "explicit roundtrip outputs differed or were missing")
end

scenario "CLI state is retired and CLI muxthis shares replacement-aware tag and chapter copy rules" do |c, tmp_dir|
  FileUtils.rm_f(File.join(tmp_dir, "mkvmerge"))
  srt = File.join(tmp_dir, "line.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nLine\n\n")
  orig_tags = File.join(tmp_dir, "orig_tags.xml")
  File.write(orig_tags, "<Tags><Tag><Targets/><Simple><Name>TITLE</Name><String>Original</String></Simple></Tag></Tags>\n")
  edited_tags = File.join(tmp_dir, "edited_tags.xml")
  File.write(edited_tags, "<Tags><Tag><Targets/><Simple><Name>TITLE</Name><String>Edited</String></Simple></Tag></Tags>\n")
  chap_src = File.join(tmp_dir, "chap.txt")
  File.write(chap_src, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=OrigChap\n")
  edited_chap = File.join(tmp_dir, "edited_chap.xml")
  write_chapters_xml(edited_chap, "EditedChap")

  src_mkv = File.join(tmp_dir, "src.mkv")
  expect(system(MKVMERGE, "-q", "-o", src_mkv, "--disable-track-statistics-tags",
                "--global-tags", orig_tags, "--chapters", chap_src, srt),
         "build src.mkv failed")

  state = c.result("merge.new", "paths" => [ src_mkv ])
  # Track positions in CLI resolved order: 0 = sub, 1 = chapters, 2 = global tags (trackId: nil, top-level tracks[2]).
  tags_row = state["tracks"].find { |t| t["type"] == "global-tags" }
  expect(tags_row, "missing global tags row")
  tags_idx = state["tracks"].index(tags_row)
  chap_row = state["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_row, "missing chapters row")
  chap_idx = state["tracks"].index(chap_row)

  c.result("merge.replaceMetadata", "track" => tags_row["id"], "path" => edited_tags)
  base_proj = File.join(tmp_dir, "base_edited_tags.mtxcfg")
  c.result("merge.save", "path" => base_proj, "persistMetadata" => true)

  # CLI `state` command is retired.
  _st_out, st_err, st_code = Open3.capture3(CORE, "state", base_proj)
  expect(!st_code.success? && st_err.include?("unknown command: state"),
         "expected CLI state to fail as unknown command, got status=#{st_code.exitstatus} err=#{st_err.inspect}")

  extract_titles = lambda do |mkv_path|
    xml_out, xml_status = Open3.capture2(MKVEXTRACT, "-q", mkv_path, "tags")
    expect(xml_status.success?, "mkvextract tags failed on #{mkv_path}")
    return [] if xml_out.strip.empty?
    doc = REXML::Document.new(xml_out)
    doc.elements.to_a("//Simple[Name='TITLE']/String").map(&:text)
  end

  # CLI `muxthis no` deactivates the replacement without duplicating or leaking `"Edited"`.
  no_proj = File.join(tmp_dir, "muxthis_no.mtxcfg")
  no_out, no_err, no_st = Open3.capture3(CORE, "muxthis", base_proj, no_proj, tags_idx.to_s, "no")
  expect(no_st.success? && no_out.strip == "applied no", "muxthis no failed: out=#{no_out.inspect} err=#{no_err.inspect}")
  c.result("merge.open", "path" => no_proj)
  no_mkv = File.join(tmp_dir, "mux_no.mkv")
  c.result("merge.set", "key" => "destination", "value" => no_mkv)
  c.result("merge.run")
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "mux after muxthis no failed")
  expect(extract_titles.call(no_mkv).empty?,
         "expected no TITLE tags after muxthis no, got #{extract_titles.call(no_mkv).inspect}")

  # CLI `muxthis yes` reactivates the replacement without re-enabling `"Original"`.
  yes_proj = File.join(tmp_dir, "muxthis_yes.mtxcfg")
  yes_out, yes_err, yes_st = Open3.capture3(CORE, "muxthis", no_proj, yes_proj, tags_idx.to_s, "yes")
  expect(yes_st.success? && yes_out.strip == "applied yes", "muxthis yes failed: out=#{yes_out.inspect} err=#{yes_err.inspect}")
  c.result("merge.open", "path" => yes_proj)
  yes_mkv = File.join(tmp_dir, "mux_yes.mkv")
  c.result("merge.set", "key" => "destination", "value" => yes_mkv)
  c.result("merge.run")
  expect(c.wait_for_notification("merge.finished")["params"]["status"] == "ok", "mux after muxthis yes failed")
  expect(extract_titles.call(yes_mkv) == [ "Edited" ],
         "expected [\"Edited\"] only after muxthis yes, got #{extract_titles.call(yes_mkv).inspect}")

  # CLI `muxthis yes` refuses reactivating parked edited embedded chapters when standalone chapters exist.
  standalone_chap = File.join(tmp_dir, "standalone_chap.xml")
  write_chapters_xml(standalone_chap, "StandaloneChap")
  state2 = c.result("merge.new", "paths" => [ src_mkv ])
  chap2 = state2["tracks"].find { |t| t["type"] == "chapters" }
  chap2_idx = state2["tracks"].index(chap2)
  c.result("merge.replaceMetadata", "track" => chap2["id"], "path" => edited_chap)
  c.result("merge.setCopy", "tracks" => [ chap2["id"] ], "copy" => false)
  c.result("merge.addFiles", "paths" => [ standalone_chap ])
  parked_proj = File.join(tmp_dir, "parked_chap_standalone.mtxcfg")
  c.result("merge.save", "path" => parked_proj, "persistMetadata" => true)

  bad_proj = File.join(tmp_dir, "bad_muxthis_chap.mtxcfg")
  _bo, bad_err, bad_st = Open3.capture3(CORE, "muxthis", parked_proj, bad_proj, chap2_idx.to_s, "yes")
  expect(!bad_st.success? && bad_err.include?("Remove external chapters first"),
         "expected muxthis yes to refuse parked chapter edit while standalone chapters active: err=#{bad_err.inspect}")
  expect(!File.exist?(bad_proj), "refused muxthis wrote #{bad_proj}")
end

scenario "moveCheckpoint drag returning to origin preserves previous edit boundary across tracks and files" do |c, tmp_dir|
  wav_a = write_wav(File.join(tmp_dir, "drag_a.wav"), 2_400)
  wav_b = write_wav(File.join(tmp_dir, "drag_b.wav"), 2_400)

  init = c.result("merge.new", "paths" => [ wav_a, wav_b ])
  orig_tracks = init["tracks"].map { |t| t["id"] }
  orig_files  = init["files"].map { |f| f["id"] }
  expect(orig_tracks.size == 2 && orig_files.size == 2, "expected 2 files and 2 tracks")

  # Track drag: set PREVIOUS title, then down -> up (origin) -> down using moveCheckpoint/afterMove.
  c.result("merge.set", "key" => "title", "value" => "PREVIOUS")
  t0 = orig_tracks[0]
  t1 = orig_tracks[1]

  blocked_up = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "up")
  expect(blocked_up["moved"] == false && !blocked_up.key?("moveCheckpoint"),
         "blocked move should omit moveCheckpoint: #{blocked_up.inspect}")
  expect(c.result("merge.state")["undo"]["label"] == "edit", "blocked move touched undo stack")

  r1 = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "down")
  expect(r1["moved"] == true && r1["undo"]["label"] == "reorder", "expected reorder step: #{r1['undo'].inspect}")
  expect(r1["tracks"].map { |t| t["id"] } == [ t1, t0 ], "track did not move down")
  cp1 = r1.fetch("moveCheckpoint")

  # Blocked move mid-drag keeps the earlier valid checkpoint intact.
  blocked_down = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "down", "afterMove" => cp1)
  expect(blocked_down["moved"] == false && !blocked_down.key?("moveCheckpoint"),
         "blocked mid-drag move should omit moveCheckpoint: #{blocked_down.inspect}")

  r2 = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "up", "afterMove" => cp1)
  expect(r2["moved"] == true && r2["tracks"].map { |t| t["id"] } == orig_tracks,
         "returning move should restore initial order")
  expect(r2["undo"]["label"] == "edit",
         "returning drag to origin should expose PREVIOUS title edit, got #{r2['undo'].inspect}")
  cp2 = r2.fetch("moveCheckpoint")

  r3 = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "down", "afterMove" => cp2)
  expect(r3["moved"] == true && r3["tracks"].map { |t| t["id"] } == [ t1, t0 ],
         "subsequent move did not move down")
  expect(r3["undo"]["label"] == "reorder",
         "new drag step after return-to-origin must not fold into PREVIOUS title edit: #{r3['undo'].inspect}")
  cp3 = r3.fetch("moveCheckpoint")

  # Undoing once restores track order while keeping PREVIOUS; second undo removes PREVIOUS.
  u1 = c.result("merge.undo")
  expect(u1["tracks"].map { |t| t["id"] } == orig_tracks && u1["global"]["title"] == "PREVIOUS",
         "first undo must restore track order and keep PREVIOUS: #{u1.inspect}")
  u2 = c.result("merge.undo")
  expect(u2["global"]["title"] == "", "second undo must remove PREVIOUS title: #{u2['global'].inspect}")

  # Stale checkpoint (cp3 after undo/edit) starts its own undo step rather than folding.
  c.result("merge.set", "key" => "title", "value" => "ANOTHER")
  stale_move = c.result("merge.moveTracks", "tracks" => [ t0 ], "direction" => "down", "afterMove" => cp3)
  expect(stale_move["moved"] == true && stale_move["undo"]["label"] == "reorder",
         "stale afterMove checkpoint must start a fresh undo step")
  after_stale_undo = c.result("merge.undo")
  expect(after_stale_undo["tracks"].map { |t| t["id"] } == orig_tracks && after_stale_undo["global"]["title"] == "ANOTHER",
         "undoing stale-checkpoint move folded into unrelated title edit")
  c.result("merge.undo")

  # File drag: same PREVIOUS -> down -> up (origin) -> down -> undo -> undo boundary check.
  c.result("merge.set", "key" => "title", "value" => "PREVIOUS")
  f0 = orig_files[0]
  f1 = orig_files[1]

  fr1 = c.result("merge.moveFiles", "files" => [ f0 ], "direction" => "down")
  expect(fr1["moved"] == true && fr1["undo"]["label"] == "moving a file",
         "expected moving a file label: #{fr1['undo'].inspect}")
  expect(fr1["files"].map { |f| f["id"] } == [ f1, f0 ], "file did not move down")
  fcp1 = fr1.fetch("moveCheckpoint")

  fr2 = c.result("merge.moveFiles", "files" => [ f0 ], "direction" => "up", "afterMove" => fcp1)
  expect(fr2["moved"] == true && fr2["files"].map { |f| f["id"] } == orig_files,
         "returning file drag should restore initial file order")
  expect(fr2["undo"]["label"] == "edit",
         "returning file drag to origin should expose PREVIOUS title edit: #{fr2['undo'].inspect}")
  fcp2 = fr2.fetch("moveCheckpoint")

  fr3 = c.result("merge.moveFiles", "files" => [ f0 ], "direction" => "down", "afterMove" => fcp2)
  expect(fr3["moved"] == true && fr3["files"].map { |f| f["id"] } == [ f1, f0 ],
         "subsequent file move did not move down")
  expect(fr3["undo"]["label"] == "moving a file",
         "new file drag step after return-to-origin must not fold into PREVIOUS: #{fr3['undo'].inspect}")

  fu1 = c.result("merge.undo")
  expect(fu1["files"].map { |f| f["id"] } == orig_files && fu1["global"]["title"] == "PREVIOUS",
         "first file undo must restore file order and keep PREVIOUS: #{fu1.inspect}")
  fu2 = c.result("merge.undo")
  expect(fu2["global"]["title"] == "", "second file undo must remove PREVIOUS title: #{fu2['global'].inspect}")
end

def with_isolated_profile(tmp_dir, subdir, ini_body)
  scratch = File.join(tmp_dir, subdir)
  FileUtils.mkdir_p(scratch)
  prefs = File.join(scratch, "prefs.ini")
  File.write(prefs, ini_body)
  client = Client.new(
    [ CORE, "serve" ],
    scratch,
    {
      "MKVTOOLNIX_GUI_CONFIG_FILE" => prefs,
      "MKVTOOLNIX_GUI_STATE_DIR"   => scratch,
      "MTXCORE_TEST_MODE"          => "1",
      "PATH"                       => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
    }
  )
  yield client
ensure
  client&.close
end

scenario "add preserves caller order for unrelated inputs even with sequence reconstruction enabled" do |c, tmp_dir|
  z = write_timed_srt(File.join(tmp_dir, "z.srt"), "line-z")
  a = write_timed_srt(File.join(tmp_dir, "a.srt"), "line-a")
  m = write_timed_srt(File.join(tmp_dir, "m.srt"), "line-m")

  state = c.result("merge.new", "paths" => [ z, a, m ])
  expect(state["files"].map { |f| File.basename(f["fileName"]) } == %w[ z.srt a.srt m.srt ],
         "unrelated inputs were reordered: #{state['files'].inspect}")
  expect(state["files"].none? { |f| f["appended"] }, "unrelated files unexpectedly appended")
  expect(state["global"]["destination"].end_with?("/z.mks"),
         "expected destination z.mks from caller first input, got #{state['global']['destination'].inspect}")

  dest = File.join(tmp_dir, "unrelated.mks")
  identified = run_mux_and_verify(c, dest)
  expect(identified["tracks"].size == 3, "expected 3 muxed subtitle tracks, got #{identified['tracks'].size}")

  extracted = [0, 1, 2].map do |tid|
    p = File.join(tmp_dir, "t#{tid}.srt")
    expect(system(MKVEXTRACT, dest, "tracks", "#{tid}:#{p}", out: File::NULL, err: File::NULL), "mkvextract #{tid}")
    File.read(p)
  end
  expect(extracted[0].include?("line-z") && extracted[1].include?("line-a") && extracted[2].include?("line-m"),
         "muxed track order did not follow caller order z, a, m: #{extracted.inspect}")
end

scenario "sequence group is ordered naturally and placed at earliest member slot" do |c, tmp_dir|
  p10   = write_timed_srt(File.join(tmp_dir, "part.10.srt"), "part-ten")
  notes = write_timed_srt(File.join(tmp_dir, "notes.srt"),   "just-notes")
  p9    = write_timed_srt(File.join(tmp_dir, "part.9.srt"),  "part-nine")

  s1 = c.result("merge.new", "paths" => [ p10, notes, p9 ])
  files1 = s1["files"]
  expect(files1.size == 3, "expected 3 file entries, got #{files1.size}")
  expect(File.basename(files1[0]["fileName"]) == "part.9.srt" && !files1[0]["appended"],
         "expected part.9.srt top-level at slot 0: #{files1.inspect}")
  expect(File.basename(files1[1]["fileName"]) == "part.10.srt" && files1[1]["appended"] && files1[1]["appendedTo"] == files1[0]["id"],
         "expected part.10.srt appended to part.9.srt: #{files1.inspect}")
  expect(File.basename(files1[2]["fileName"]) == "notes.srt" && !files1[2]["appended"],
         "expected notes.srt after the sequence group: #{files1.inspect}")
  expect(s1["global"]["destination"].end_with?("/part.9.mks"),
         "expected part.9.mks destination, got #{s1['global']['destination'].inspect}")

  dest = File.join(tmp_dir, "seq_first.mks")
  identified = run_mux_and_verify(c, dest)
  expect(identified["tracks"].size == 2, "expected 2 muxed tracks (joined seq + notes), got #{identified['tracks'].size}")
  t0_srt = File.join(tmp_dir, "seq0.srt")
  t1_srt = File.join(tmp_dir, "seq1.srt")
  expect(system(MKVEXTRACT, dest, "tracks", "0:#{t0_srt}", "1:#{t1_srt}", out: File::NULL, err: File::NULL), "mkvextract seq")
  t0_text = File.read(t0_srt)
  expect(t0_text.index("part-nine") && t0_text.index("part-ten") && t0_text.index("part-nine") < t0_text.index("part-ten"),
         "expected part-nine before part-ten in concatenated track 0: #{t0_text.inspect}")
  expect(File.read(t1_srt).include?("just-notes"), "expected track 1 to carry notes.srt")

  s2 = c.result("merge.new", "paths" => [ notes, p10, p9 ])
  files2 = s2["files"]
  expect(File.basename(files2[0]["fileName"]) == "notes.srt" && !files2[0]["appended"],
         "expected notes.srt first when opened before all sequence members: #{files2.inspect}")
  expect(File.basename(files2[1]["fileName"]) == "part.9.srt" && !files2[1]["appended"],
         "expected part.9.srt second: #{files2.inspect}")
  expect(File.basename(files2[2]["fileName"]) == "part.10.srt" && files2[2]["appended"] && files2[2]["appendedTo"] == files2[1]["id"],
         "expected part.10.srt appended to part.9.srt: #{files2.inspect}")
  expect(s2["global"]["destination"].end_with?("/notes.mks"),
         "expected notes.mks destination when notes.srt is earliest, got #{s2['global']['destination'].inspect}")
end

scenario "sequence reconstruction off, mixed dirs, ambiguous duplicates, and sort-by-type orthogonality" do |_c, tmp_dir|
  p10   = write_timed_srt(File.join(tmp_dir, "flat", "part.10.srt"), "ten")
  notes = write_timed_srt(File.join(tmp_dir, "flat", "notes.srt"),   "notes")
  p9    = write_timed_srt(File.join(tmp_dir, "flat", "part.9.srt"),  "nine")

  # 1. mergeReconstructSequencesWhenAdding=false preserves exact caller order with zero appends.
  with_isolated_profile(tmp_dir, "no_reconstruct", "[settings]\nmergeReconstructSequencesWhenAdding=false\n") do |client|
    state = client.result("merge.new", "paths" => [ p10, notes, p9 ])
    expect(state["files"].map { |f| File.basename(f["fileName"]) } == %w[ part.10.srt notes.srt part.9.srt ],
           "reconstruction=false should keep caller order: #{state['files'].inspect}")
    expect(state["files"].none? { |f| f["appended"] }, "reconstruction=false must not append")
    expect(state["global"]["destination"].end_with?("/part.10.mks"),
           "expected part.10.mks with reconstruction=false, got #{state['global']['destination'].inspect}")
  end

  # 2. Cross-directory files never auto-append, while same-directory pairs group independently and explicit append still works.
  dir_a = File.join(tmp_dir, "dir_a")
  dir_b = File.join(tmp_dir, "dir_b")
  a9  = write_timed_srt(File.join(dir_a, "part.9.srt"),  "a9")
  a10 = write_timed_srt(File.join(dir_a, "part.10.srt"), "a10")
  b9  = write_timed_srt(File.join(dir_b, "part.9.srt"),  "b9")
  b10 = write_timed_srt(File.join(dir_b, "part.10.srt"), "b10")

  with_isolated_profile(tmp_dir, "mixed_dirs", "[settings]\n") do |client|
    cross = client.result("merge.new", "paths" => [ a9, b10 ])
    expect(cross["files"].size == 2 && cross["files"].none? { |f| f["appended"] },
           "cross-directory files must not auto-join: #{cross['files'].inspect}")
    expect(cross["global"]["destination"] == File.join(dir_a, "part.9.mks"),
           "expected destination in dir_a/part.9.mks, got #{cross['global']['destination'].inspect}")

    # Explicit append across directories still joins cleanly.
    appended = client.result("merge.appendFiles", "target" => cross["files"][0]["id"], "paths" => [ b10 ])
    expect(appended["files"].any? { |f| f["fileName"] == b10 && f["appended"] && f["appendedTo"] == cross["files"][0]["id"] },
           "explicit cross-directory append failed: #{appended['files'].inspect}")

    both = client.result("merge.new", "paths" => [ a10, b9, a9, b10 ])
    expect(both["files"][0]["fileName"] == a9 && !both["files"][0]["appended"], "expected a9 first: #{both['files'].inspect}")
    expect(both["files"][1]["fileName"] == a10 && both["files"][1]["appended"] && both["files"][1]["appendedTo"] == both["files"][0]["id"],
           "expected a10 appended to a9: #{both['files'].inspect}")
    expect(both["files"][2]["fileName"] == b9 && !both["files"][2]["appended"], "expected b9 third: #{both['files'].inspect}")
    expect(both["files"][3]["fileName"] == b10 && both["files"][3]["appended"] && both["files"][3]["appendedTo"] == both["files"][2]["id"],
           "expected b10 appended to b9: #{both['files'].inspect}")

    # 3. Ambiguous padded/unpadded duplicate numbers and non-consecutive numbers stay separate in caller order.
    amb01 = write_timed_srt(File.join(tmp_dir, "amb", "part.01.srt"), "z1")
    amb1  = write_timed_srt(File.join(tmp_dir, "amb", "part.1.srt"),  "p1")
    amb02 = write_timed_srt(File.join(tmp_dir, "amb", "part.02.srt"), "z2")
    amb_state = client.result("merge.new", "paths" => [ amb01, amb1, amb02 ])
    expect(amb_state["files"].map { |f| File.basename(f["fileName"]) } == %w[ part.01.srt part.1.srt part.02.srt ],
           "ambiguous run altered caller order: #{amb_state['files'].inspect}")
    expect(amb_state["files"].none? { |f| f["appended"] }, "ambiguous duplicate number must not auto-append")

    ep9 = write_timed_srt(File.join(tmp_dir, "nonconsec", "ep9.srt"), "e9")
    ep1 = write_timed_srt(File.join(tmp_dir, "nonconsec", "ep1.srt"), "e1")
    ep5 = write_timed_srt(File.join(tmp_dir, "nonconsec", "ep5.srt"), "e5")
    nonconsec_state = client.result("merge.new", "paths" => [ ep9, ep1, ep5 ])
    expect(nonconsec_state["files"].map { |f| File.basename(f["fileName"]) } == %w[ ep9.srt ep1.srt ep5.srt ],
           "non-consecutive files were reordered: #{nonconsec_state['files'].inspect}")
    expect(nonconsec_state["files"].none? { |f| f["appended"] }, "non-consecutive numbers must not append")

    # 4. With sortByType=true (default), audio precedes subtitle sequence group at top level -> sound.mka.
    sound = write_wav(File.join(tmp_dir, "flat", "sound.wav"))
    sorted_state = client.result("merge.new", "paths" => [ p10, sound, p9 ])
    expect(sorted_state["files"].map { |f| File.basename(f["fileName"]) } == %w[ sound.wav part.9.srt part.10.srt ],
           "sortByType=true expected sound.wav before part.9+part.10: #{sorted_state['files'].inspect}")
    expect(sorted_state["files"][2]["appended"] && sorted_state["files"][2]["appendedTo"] == sorted_state["files"][1]["id"],
           "expected part.10.srt appended to part.9.srt: #{sorted_state['files'].inspect}")
    expect(sorted_state["global"]["destination"].end_with?("/sound.mka"),
           "expected sound.mka when audio sorts first, got #{sorted_state['global']['destination'].inspect}")
  end

  # 5. With sortByType=false, subtitle sequence group stays before sound.wav -> part.9.mka.
  with_isolated_profile(tmp_dir, "no_sort_by_type", "[settings]\nmergeSortFilesTracksByTypeWhenAdding=false\n") do |client|
    sound = File.join(tmp_dir, "flat", "sound.wav")
    unsorted_state = client.result("merge.new", "paths" => [ p10, sound, p9 ])
    expect(unsorted_state["files"].map { |f| File.basename(f["fileName"]) } == %w[ part.9.srt part.10.srt sound.wav ],
           "sortByType=false expected part.9+part.10 before sound.wav: #{unsorted_state['files'].inspect}")
    expect(unsorted_state["files"][1]["appended"] && unsorted_state["files"][1]["appendedTo"] == unsorted_state["files"][0]["id"],
           "expected part.10.srt appended to part.9.srt: #{unsorted_state['files'].inspect}")
    expect(unsorted_state["global"]["destination"].end_with?("/part.9.mka"),
           "expected part.9.mka when part.9 stays first, got #{unsorted_state['global']['destination'].inspect}")
  end
end

scenario "validate and mux refuse multiple tracks from the same input file appended to one output track" do |c, tmp_dir|
  w1 = write_wav(File.join(tmp_dir, "s1.wav"), 192_000)
  w2 = write_wav(File.join(tmp_dir, "s2.wav"), 192_000)
  parent_mka  = bare_mkv(tmp_dir, "parent.mka", 1)
  third_mka   = bare_mkv(tmp_dir, "third.mka", 1)
  child_mka   = File.join(tmp_dir, "child.mka")
  parent2_mka = File.join(tmp_dir, "parent2.mka")
  expect(system(MKVMERGE, "-q", "-o", child_mka, w1, w2, out: File::NULL, err: File::NULL), "build child.mka")
  expect(system(MKVMERGE, "-q", "-o", parent2_mka, w1, w2, out: File::NULL, err: File::NULL), "build parent2.mka")

  expect_rejected = ->(label, dest_path) do
    v = c.result("merge.validate")
    expect(v["ok"] == false && v["error"].to_s.include?("multiple tracks appended to the same output track"),
           "#{label}: expected merge.validate refusal, got #{v.inspect}")
    reply = c.call("merge.run", "overwrite" => true)
    err = reply["error"]
    expect(err && err["code"] == -32602 && err["message"].to_s.include?("multiple tracks appended to the same output track"),
           "#{label}: expected -32602 refusal on merge.run, got #{reply.inspect}")
    expect(!File.exist?(dest_path), "#{label}: refused merge.run wrote #{dest_path}")
  end

  # Case A: 1-track parent + 2-track child (both child tracks end up copied under the single output track).
  s1 = c.result("merge.new", "paths" => [ parent_mka ])
  parent_file_id  = s1["files"].first.fetch("id")
  parent_track_id = s1["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  out_bad = File.join(tmp_dir, "bad_repeat.mka")
  c.result("merge.set", "key" => "destination", "value" => out_bad)
  s2 = c.result("merge.appendFiles", "target" => parent_file_id, "paths" => [ child_mka ])
  child_tracks = s2["tracks"].select { |t| t["appended"] && t["type"] == "audio" }.map { |t| t["id"] }
  expect(child_tracks.size == 2, "expected 2 appended child audio tracks: #{s2['tracks'].inspect}")

  expect_rejected.call("Case A initial", out_bad)

  # Toggling parent copy off and back on still produces the invalid chain.
  c.result("merge.setCopy", "tracks" => [ parent_track_id ], "copy" => false)
  c.result("merge.setCopy", "tracks" => [ parent_track_id ], "copy" => true)
  expect_rejected.call("Case A after parent toggle", out_bad)

  # Case B: Append third.mka (1 track) and move it up once -> chain is child[0], third[0], child[1].
  s3 = c.result("merge.appendFiles", "target" => parent_file_id, "paths" => [ third_mka ])
  third_track_id = s3["tracks"].select { |t| t["appended"] && t["type"] == "audio" }.last.fetch("id")
  c.result("merge.moveTracks", "tracks" => [ third_track_id ], "direction" => "up")
  expect_rejected.call("Case B non-adjacent repeat", out_bad)

  # Control 1: Unchecking child[0] leaves parent + third[0] + child[1] -> valid ~3s single output track.
  c.result("merge.setCopy", "tracks" => [ child_tracks.first ], "copy" => false)
  v_ok1 = c.result("merge.validate")
  expect(v_ok1["ok"] == true, "Control 1 expected validate ok after unchecking duplicate, got #{v_ok1.inspect}")
  probed_3s = run_mux_and_verify(c, File.join(tmp_dir, "ctrl_3s.mka"))
  audio_3s = probed_3s["tracks"].select { |t| t["type"] == "audio" }
  dur_3s = probed_3s.dig("container", "properties", "duration")
  expect(audio_3s.size == 1 && dur_3s && (dur_3s - 3_000_000_000).abs <= 150_000_000,
         "Control 1 expected 1 audio track ~3s, got tracks=#{audio_3s.size} dur=#{dur_3s.inspect}")

  # Control 2: 2-track parent + 2-track child pairs 1:1 across output tracks -> valid ~2s 2-track mux.
  s_p2 = c.result("merge.new", "paths" => [ parent2_mka ])
  p2_id = s_p2["files"].first.fetch("id")
  c.result("merge.appendFiles", "target" => p2_id, "paths" => [ child_mka ])
  v_ok2 = c.result("merge.validate")
  expect(v_ok2["ok"] == true, "Control 2 expected validate ok for 2+2 pairing, got #{v_ok2.inspect}")
  probed_2s = run_mux_and_verify(c, File.join(tmp_dir, "ctrl_2s.mka"))
  audio_2s = probed_2s["tracks"].select { |t| t["type"] == "audio" }
  dur_2s = probed_2s.dig("container", "properties", "duration")
  expect(audio_2s.size == 2 && dur_2s && (dur_2s - 2_000_000_000).abs <= 150_000_000,
         "Control 2 expected 2 audio tracks ~2s, got tracks=#{audio_2s.size} dur=#{dur_2s.inspect}")
end

scenario "setTrack reports skipped properties on partially applied rows" do |c, tmp_dir|
  state = c.result("merge.open", "path" => fixture(tmp_dir, "appended.mtxcfg"))
  subtitle = state["tracks"].find { |t| t["type"] == "subtitles" && !t["appended"] }
  child    = state["tracks"].find { |t| t["appended"] }
  expect(subtitle && child, "fixture needs a subtitle track and an appended track")

  sub_out = c.result("merge.setTrack",
                     "tracks" => [ subtitle["id"] ],
                     "props"  => { "name" => "Signs", "defaultDuration" => "25p" })
  expect(sub_out["applied"] == [ { "id" => subtitle["id"], "name" => "Signs" } ],
         "expected only name applied on subtitle, got #{sub_out['applied'].inspect}")
  expect(sub_out["skipped"] == [ { "id" => subtitle["id"], "key" => "defaultDuration", "reason" => "type-mismatch" } ],
         "expected defaultDuration type-mismatch skip, got #{sub_out['skipped'].inspect}")

  app_out = c.result("merge.setTrack",
                     "tracks" => [ child["id"] ],
                     "props"  => { "name" => "Inherited", "delay" => "100" })
  expect(app_out["applied"] == [ { "id" => child["id"], "delay" => "100" } ],
         "expected only delay applied on appended track, got #{app_out['applied'].inspect}")
  expect(app_out["skipped"] == [ { "id" => child["id"], "key" => "name", "reason" => "appended" } ],
         "expected name appended skip, got #{app_out['skipped'].inspect}")
end

scenario "prefs.languages refuses non-positive limits" do |c, _tmp_dir|
  [ 0, -5 ].each do |bad_limit|
    reply = c.call("prefs.languages", "query" => "en", "limit" => bad_limit)
    err = reply["error"]
    expect(err && err["code"] == -32602,
           "expected -32602 for limit #{bad_limit}, got #{reply.inspect}")
  end
end

scenario "renaming an attachment to small_cover.png clears stale generated cover data" do |c, tmp_dir|
  wav    = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster = write_png(File.join(tmp_dir, "poster.png"), 200, 300, [ 40, 80, 120 ])
  custom = write_png(File.join(tmp_dir, "custom_thumb.png"), 120, 180, [ 160, 40, 40 ])

  c.result("merge.new", "paths" => [ wav ])
  added = c.result("merge.addAttachments", "paths" => [ custom ])
  other = added["tracks"].find { |t| t["type"] == "attachment" && t["name"] == "custom_thumb.png" }
  expect(other, "expected added external attachment")

  choices = [ { "path" => poster }, { "generate" => true }, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  expect(applied["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "precondition failed: expected generated cover row")
  expect(c.result("merge.coverArt")["slots"][1] == { "generate" => true },
         "precondition failed: expected slot 1 generate recipe")

  renamed = c.result("merge.setTrack", "tracks" => [ other["id"] ], "props" => { "name" => "small_cover.png" })
  expect(renamed["state"]["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "generated cover row survived renaming another attachment to small_cover.png")
  expect(c.result("merge.coverArt")["slots"][1] != { "generate" => true },
         "slot 1 still reports generate: true after manual small_cover.png rename")

  out = File.join(tmp_dir, "cover_renamed.mkv")
  probed = run_mux_and_verify(c, out)
  names = probed.fetch("attachments").map { |a| a.fetch("file_name") }.sort
  expect(names == %w[cover.png small_cover.png],
         "expected unique cover.png and small_cover.png after mux, got #{names.inspect}")
end

scenario "re-picking an unchecked external image in coverArt re-enables it without duplicating" do |c, tmp_dir|
  wav    = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster = write_png(File.join(tmp_dir, "ext_cover.png"), 120, 180, [ 20, 140, 60 ])

  c.result("merge.new", "paths" => [ wav ])
  added = c.result("merge.addAttachments", "paths" => [ poster ])
  ext = added["tracks"].find { |t| t["type"] == "attachment" && t["name"] == "ext_cover.png" }
  expect(ext, "expected added external attachment")

  c.result("merge.setCopy", "tracks" => [ ext["id"] ], "copy" => false)

  choices = [ { "path" => poster }, nil, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  atts = applied["tracks"].select { |t| t["type"] == "attachment" }
  expect(atts.size == 1, "expected existing external attachment reused without duplication, got #{atts.inspect}")
  expect(atts.first["id"] == ext["id"] && atts.first["copy"] == true,
         "expected existing external attachment re-enabled, got #{atts.first.inspect}")
  expect(atts.first["name"] == "cover.png",
         "expected reused external attachment renamed to cover.png, got #{atts.first.inspect}")
end

scenario "adding a literal small_cover.png attachment clears parent generated cover data" do |c, tmp_dir|
  wav    = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster = write_png(File.join(tmp_dir, "poster.png"), 200, 300, [ 40, 80, 120 ])
  small  = write_png(File.join(tmp_dir, "small_cover.png"), 120, 180, [ 180, 60, 20 ])

  c.result("merge.new", "paths" => [ wav ])
  choices = [ { "path" => poster }, { "generate" => true }, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  expect(applied["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "precondition failed: expected generated cover row")
  expect(c.result("merge.coverArt")["slots"][1] == { "generate" => true },
         "precondition failed: expected slot 1 generate recipe")

  added = c.result("merge.addAttachments", "paths" => [ small ])
  expect(added["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "generated cover row survived adding literal small_cover.png")
  expect(c.result("merge.coverArt")["slots"][1] != { "generate" => true },
         "slot 1 still reports generate: true after adding literal small_cover.png")

  out = File.join(tmp_dir, "cover_literal_small.mkv")
  probed = run_mux_and_verify(c, out)
  names = probed.fetch("attachments").map { |a| a.fetch("file_name") }.sort
  expect(names == %w[cover.png small_cover.png],
         "expected unique cover.png and small_cover.png after mux, got #{names.inspect}")
end

scenario "renaming an unchecked attachment to small_cover.png preserves generated cover until re-enabled" do |c, tmp_dir|
  wav    = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster = write_png(File.join(tmp_dir, "poster.png"), 200, 300, [ 40, 80, 120 ])
  custom = write_png(File.join(tmp_dir, "custom_thumb.png"), 120, 180, [ 160, 40, 40 ])

  c.result("merge.new", "paths" => [ wav ])
  added = c.result("merge.addAttachments", "paths" => [ custom ])
  other = added["tracks"].find { |t| t["type"] == "attachment" && t["name"] == "custom_thumb.png" }
  expect(other, "expected added external attachment")

  c.result("merge.setCopy", "tracks" => [ other["id"] ], "copy" => false)

  choices = [ { "path" => poster }, { "generate" => true }, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  expect(applied["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "precondition failed: expected generated cover row")

  renamed = c.result("merge.setTrack", "tracks" => [ other["id"] ], "props" => { "name" => "small_cover.png" })
  expect(renamed["state"]["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "renaming an unchecked attachment must preserve parent generated cover")
  expect(c.result("merge.coverArt")["slots"][1] == { "generate" => true },
         "slot 1 should remain generate: true while small_cover.png is unchecked")

  enabled = c.result("merge.setCopy", "tracks" => [ other["id"] ], "copy" => true)
  expect(enabled["state"]["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "generated cover row survived re-enabling small_cover.png")
  expect(c.result("merge.coverArt")["slots"][1] != { "generate" => true },
         "slot 1 still reports generate: true after re-enabling small_cover.png")

  undone = c.result("merge.undo")
  expect(undone["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "undo must restore parent generated cover")
  reverted = undone["tracks"].find { |t| t["id"] == other["id"] }
  expect(reverted && reverted["copy"] == false,
         "undo must restore small_cover.png copy: false, got #{reverted.inspect}")

  c.result("merge.redo")
  out = File.join(tmp_dir, "cover_reenabled_small.mkv")
  probed = run_mux_and_verify(c, out)
  names = probed.fetch("attachments").map { |a| a.fetch("file_name") }.sort
  expect(names == %w[cover.png small_cover.png],
         "expected unique cover.png and small_cover.png after mux, got #{names.inspect}")
end

scenario "merge.editTracks settles cover-art small_cover collisions after copy edits" do |c, tmp_dir|
  wav    = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster = write_png(File.join(tmp_dir, "poster.png"), 200, 300, [ 40, 80, 120 ])
  custom = write_png(File.join(tmp_dir, "custom.png"), 120, 180, [ 160, 40, 40 ])

  c.result("merge.new", "paths" => [ wav ])
  added = c.result("merge.addAttachments", "paths" => [ custom ])
  other = added["tracks"].find { |t| t["type"] == "attachment" && t["name"] == "custom.png" }
  expect(other, "expected added attachment")

  choices = [ { "path" => poster }, { "generate" => true }, nil, nil ]
  plan = c.result("merge.previewCoverArt", "choices" => choices)
  applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => plan)
  expect(applied["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "expected generated cover row")

  # 1. Rename + disable in one batch preserves parent generated cover.
  res = c.result("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => other["id"], "key" => "name", "value" => "small_cover.png" },
    { "kind" => "copy", "track" => other["id"], "copy" => false },
  ])
  expect(res["state"]["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "rename + disable in one batch must preserve generated cover")

  # 2. Re-enabling unchecked small_cover.png via editTracks clears parent generated cover.
  re = c.result("merge.editTracks", "edits" => [
    { "kind" => "copy", "track" => other["id"], "copy" => true },
  ])
  expect(re["state"]["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "re-enabling small_cover.png via editTracks must clear generated cover")
  undone = c.result("merge.undo")
  expect(undone["tracks"].any? { |t| t.dig("properties", "generatedCover") },
         "undo must restore generated cover")

  # 3. Rename + enable in one batch clears parent generated cover.
  c.result("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => other["id"], "key" => "name", "value" => "alt.png" },
  ])
  both = c.result("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => other["id"], "key" => "name", "value" => "small_cover.png" },
    { "kind" => "copy", "track" => other["id"], "copy" => true },
  ])
  expect(both["state"]["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "rename + enable in one batch must clear generated cover")
end

scenario "merge.applyCoverArt clears stale small_cover data on unchecked parent covers" do |c, tmp_dir|
  wav     = write_wav(File.join(tmp_dir, "base.wav"), 4_800)
  poster1 = write_png(File.join(tmp_dir, "poster1.png"), 200, 300, [ 40, 80, 120 ])
  poster2 = write_png(File.join(tmp_dir, "poster2.png"), 200, 300, [ 20, 120, 60 ])
  thumb   = write_png(File.join(tmp_dir, "thumb.png"), 120, 180, [ 180, 90, 20 ])

  c.result("merge.new", "paths" => [ wav ])
  c1 = [ { "path" => poster1 }, { "generate" => true }, nil, nil ]
  p1 = c.result("merge.previewCoverArt", "choices" => c1)
  s1 = c.result("merge.applyCoverArt", "choices" => c1, "preview" => p1)
  cov1 = s1["tracks"].find { |t| t["type"] == "attachment" && t["name"] == "cover.png" && !t.dig("properties", "generatedCover") }
  expect(cov1, "expected cover1")

  # Uncheck poster1, then apply poster2 with generated small cover.
  c.result("merge.setCopy", "tracks" => [ cov1["id"] ], "copy" => false)
  c2 = [ { "path" => poster2 }, { "generate" => true }, nil, nil ]
  p2 = c.result("merge.previewCoverArt", "choices" => c2)
  s2 = c.result("merge.applyCoverArt", "choices" => c2, "preview" => p2)
  gens2 = s2["tracks"].select { |t| t.dig("properties", "generatedCover") }
  expect(gens2.size == 1, "expected exactly 1 generated cover row after replacing unchecked parent, got #{gens2.inspect}")

  # Re-enabling cov1 must not produce duplicate generated small_cover rows.
  s3 = c.result("merge.setCopy", "tracks" => [ cov1["id"] ], "copy" => true)["state"]
  gens3 = s3["tracks"].select { |t| t.dig("properties", "generatedCover") }
  expect(gens3.size <= 1, "re-enabling cov1 created duplicate generated covers: #{gens3.inspect}")

  # Uncheck cov1 again and apply explicit slot-1 thumbnail; cov1's generated row must stay gone.
  cov2 = s3["tracks"].find { |t| t["type"] == "attachment" && t["id"] != cov1["id"] && t["name"] == "cover.png" && !t.dig("properties", "generatedCover") }
  c.result("merge.setCopy", "tracks" => [ cov2["id"] ], "copy" => false)
  c3 = [ { "path" => poster1 }, { "path" => thumb }, nil, nil ]
  p3 = c.result("merge.previewCoverArt", "choices" => c3)
  s4 = c.result("merge.applyCoverArt", "choices" => c3, "preview" => p3)
  expect(s4["tracks"].none? { |t| t.dig("properties", "generatedCover") },
         "explicit slot-1 thumbnail must clear stale unchecked generated covers: #{s4['tracks'].inspect}")
end

scenario "merge.editTracks reports key on skipped properties for partially applied rows" do |c, tmp_dir|
  srt = File.join(tmp_dir, "line.srt")
  File.write(srt, "1\n00:00:00,000 --> 00:00:01,000\nHi\n\n")
  state = c.result("merge.new", "paths" => [ srt ])
  sub = state["tracks"].find { |t| t["type"] == "subtitles" }
  expect(sub, "expected subtitle track")

  res1 = c.result("merge.editTracks", "edits" => [
    { "kind" => "property", "track" => sub["id"], "key" => "name", "value" => "Signs" },
    { "kind" => "property", "track" => sub["id"], "key" => "defaultDuration", "value" => "25p" },
  ])
  expect(res1["skipped"] == [ { "id" => sub["id"], "key" => "defaultDuration", "reason" => "type-mismatch" } ],
         "expected skipped entry with key on property+property partial apply, got #{res1['skipped'].inspect}")

  res2 = c.result("merge.editTracks", "edits" => [
    { "kind" => "copy", "track" => sub["id"], "copy" => true },
    { "kind" => "property", "track" => sub["id"], "key" => "defaultDuration", "value" => "25p" },
  ])
  expect(res2["skipped"] == [ { "id" => sub["id"], "key" => "defaultDuration", "reason" => "type-mismatch" } ],
         "expected skipped entry with key on copy+property partial apply, got #{res2['skipped'].inspect}")
end

scenario "Ogg Vorbis and Ogg Opus keep cover art and chapters when audio is deselected" do |c, tmp_dir|
  require "base64"
  ffmpeg = system("ffmpeg", "-version", out: File::NULL, err: File::NULL)
  raise SkipScenario, "ffmpeg is unavailable" unless ffmpeg

  wav = write_wav(File.join(tmp_dir, "stereo.wav"), 2 * 48_000 * 2, channels: 2, rate: 48_000)
  png = write_png(File.join(tmp_dir, "cover.png"), 12, 12, [ 40, 120, 200 ])
  png_bytes = File.binread(png)
  pic_b64 = Base64.strict_encode64([ 3, 9, "image/png", 0, "", 12, 12, 24, 0, png_bytes.bytesize, png_bytes ].pack("NNA*NA*NNNNNA*"))
  view_dir = File.join(tmp_dir, "view")
  FileUtils.mkdir_p(view_dir)
  replacement_cover = write_png(File.join(tmp_dir, "new_cover.png"), 24, 36, [ 200, 60, 40 ])

  %w[ogg opus].each do |ext|
    codec = ext == "ogg" ? "vorbis" : "libopus"
    extra = ext == "ogg" ? [ "-strict", "-2" ] : []
    src = File.join(tmp_dir, "tagged.#{ext}")
    _out, err, st = Open3.capture3("ffmpeg", "-v", "error", "-y", "-i", wav, "-c:a", codec, *extra,
                                   "-metadata:s:a:0", "METADATA_BLOCK_PICTURE=#{pic_b64}",
                                   "-metadata:s:a:0", "CHAPTER001=00:00:00.000",
                                   "-metadata:s:a:0", "CHAPTER001NAME=Intro",
                                   "-metadata:s:a:0", "CHAPTER002=00:00:00.500",
                                   "-metadata:s:a:0", "CHAPTER002NAME=Main",
                                   src)
    raise SkipScenario, "ffmpeg #{codec} failed: #{err}" unless st.success? && File.file?(src)

    id_json = JSON.parse(Open3.capture2(MKVMERGE, "-J", src).first)
    expect((id_json["attachments"] || []).size == 1 && (id_json["chapters"] || []).size == 1,
           "precondition failed for #{ext}: #{id_json.inspect}")

    state = c.result("merge.new", "paths" => [ src ])
    file_id = state["files"].first.fetch("id")
    audio = state["tracks"].find { |t| t["type"] == "audio" }
    att = state["tracks"].find { |t| t["type"] == "attachment" }
    chap = state["tracks"].find { |t| t["type"] == "chapters" }
    expect(audio && att && chap, "expected audio, attachment, and chapters rows for #{ext}: #{state['tracks'].inspect}")

    # viewAttachment succeeds on .ogg / .opus
    viewed = c.result("merge.viewAttachment", "track" => att["id"], "into" => view_dir)
    expect(File.binread(viewed["path"]) == png_bytes, "viewAttachment bytes mismatch for #{ext}")

    # merge.chaptersOf returns both chapters
    ch_res = c.result("merge.chaptersOf", "file" => file_id)
    expect(ch_res["chapters"].map { |ch| [ ch["at"], ch["name"] ] } == [ [ "00:00:00.000", "Intro" ], [ "00:00:00.500", "Main" ] ],
           "unexpected chaptersOf for #{ext}: #{ch_res.inspect}")

    # merge.extract succeeds for both attachment and chapters
    ext_att = File.join(tmp_dir, "extracted_#{ext}.png")
    c.result("merge.extract", "track" => att["id"], "path" => ext_att, "overwrite" => true)
    fin_att = c.wait_for_notification("merge.extractFinished")["params"]
    expect(fin_att["status"] == "ok" && File.binread(ext_att) == png_bytes,
           "attachment extract failed for #{ext}: #{fin_att.inspect}")

    ext_chap = File.join(tmp_dir, "extracted_#{ext}.xml")
    c.result("merge.extract", "track" => chap["id"], "path" => ext_chap, "overwrite" => true)
    fin_chap = c.wait_for_notification("merge.extractFinished")["params"]
    expect(%w[ok warnings].include?(fin_chap["status"]) && fin_chap["errors"] == 0 &&
           File.read(ext_chap).include?("Intro") && File.read(ext_chap).include?("Main"),
           "chapters extract failed for #{ext}: #{fin_chap.inspect}")

    # Mux with audio deselected preserves cover art and chapters (and omits audio)
    c.result("merge.setCopy", "tracks" => [ audio["id"] ], "copy" => false)
    out_mkv = File.join(tmp_dir, "no_audio_#{ext}.mkv")
    c.result("merge.set", "key" => "destination", "value" => out_mkv)
    c.result("merge.run", "overwrite" => true)
    fin_mux = c.wait_for_notification("merge.finished")["params"]
    expect(%w[ok warnings].include?(fin_mux["status"]) && fin_mux["errors"] == 0,
           "no-audio mux failed for #{ext}: #{fin_mux.inspect}")
    mux_json = JSON.parse(Open3.capture2(MKVMERGE, "-J", out_mkv).first)
    expect(mux_json["tracks"].none? { |t| t["type"] == "audio" } &&
           (mux_json["attachments"] || []).size == 1 &&
           (mux_json["chapters"] || []).size == 1,
           "no-audio mux dropped cover art or chapters for #{ext}: #{mux_json.inspect}")

    # applyCoverArt succeeds on .ogg / .opus
    choices = [ { "path" => replacement_cover }, nil, nil, nil ]
    preview = c.result("merge.previewCoverArt", "choices" => choices)
    applied = c.result("merge.applyCoverArt", "choices" => choices, "preview" => preview)
    expect(applied["tracks"].any? { |t| t["type"] == "attachment" && t["name"] == "cover.png" },
           "applyCoverArt failed on #{ext}: #{applied['tracks'].inspect}")
  end
end

scenario "installEncodedTrack preserves FLAC tags and clears overridden on origTags" do |c, tmp_dir|
  require_ffmpeg_flac(c)
  wav = write_wav(File.join(tmp_dir, "flac_src.wav"), 48_000, channels: 1, rate: 48_000)
  src_flac = File.join(tmp_dir, "song.flac")
  _o, err, st = Open3.capture3("ffmpeg", "-v", "error", "-y", "-i", wav,
                               "-metadata", "ARTIST=FLAC Band",
                               "-metadata", "ALBUM=Test Album",
                               "-metadata", "TITLE=Track One",
                               "-c:a", "flac", src_flac)
  raise SkipScenario, "ffmpeg flac failed: #{err}" unless st.success? && File.file?(src_flac)

  repl_mka = File.join(tmp_dir, "tagless_repl.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", repl_mka, wav), "repl_mka build failed")

  state = c.result("merge.new", "paths" => [ src_flac ])
  orig_audio = state["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  orig_tags = state["tracks"].find { |t| t["type"] == "tags" }
  expect(orig_tags && orig_tags["copy"] == true, "precondition: FLAC tags row missing: #{state['tracks'].inspect}")

  c.result("merge.installEncodedTrack", "track" => orig_audio, "path" => repl_mka)
  flac_out = File.join(tmp_dir, "flac_encoded.mka")
  xml_flac = mux_and_extract_tags(c, flac_out)
  expect(xml_flac.include?("FLAC Band") && xml_flac.include?("Test Album"),
         "installEncodedTrack dropped FLAC tags:\n#{xml_flac}")
  flac_probe = JSON.parse(Open3.capture2(MKVMERGE, "-J", flac_out).first)
  has_title = flac_probe.dig("container", "properties", "title") == "Track One" ||
              flac_probe["tracks"].any? { |t| t.dig("properties", "track_name") == "Track One" }
  expect(has_title, "installEncodedTrack dropped FLAC TITLE:\n#{flac_probe.inspect}")

  # Overridden Matroska origTags clears overridden on origTags when moving to replTags, and undo restores it.
  orig_xml = File.join(tmp_dir, "mka_orig.xml")
  edit_xml = File.join(tmp_dir, "mka_edit.xml")
  File.write(orig_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Orig</String></Simple></Tag></Tags>")
  File.write(edit_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>Edit</String></Simple></Tag></Tags>")
  src_mka = File.join(tmp_dir, "src_mka.mka")
  repl_tagged = File.join(tmp_dir, "repl_tagged.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", src_mka, "--tags", "0:#{orig_xml}", wav), "src_mka build failed")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", repl_tagged, "--tags", "0:#{orig_xml}", wav), "repl_tagged build failed")

  st2 = c.result("merge.new", "paths" => [ src_mka ])
  a2 = st2["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  t2 = st2["tracks"].find { |t| t["type"] == "tags" }.fetch("id")
  c.result("merge.replaceMetadata", "track" => t2, "path" => edit_xml)
  ins2 = c.result("merge.installEncodedTrack", "track" => a2, "path" => repl_tagged)
  orig_t_after = ins2["state"]["tracks"].find { |t| t["id"] == t2 }
  repl_file = ins2["state"]["tracks"].find { |t| t["id"] == ins2["track"] }.fetch("file")
  repl_t_after = ins2["state"]["tracks"].find { |t| t["type"] == "tags" && t["file"] == repl_file }
  expect(!orig_t_after["overridden"] && orig_t_after["copy"] == false,
         "origTags remained overridden after installEncodedTrack: #{orig_t_after.inspect}")
  expect(repl_t_after && repl_t_after["overridden"] == true && repl_t_after["copy"] == true,
         "replTags lost override: #{repl_t_after.inspect}")

  undone = c.result("merge.undo")
  expect(undone["tracks"].find { |t| t["id"] == t2 }["overridden"] == true,
         "undo did not restore origTags overridden state")
end

scenario "repeated merge.save reuses metadata dir without leaking orphans" do |c, tmp_dir|
  count_meta_dirs = lambda do |dir|
    Dir.children(dir).count { |name| name.start_with?("mkvtoolnix-metadata-") && File.directory?(File.join(dir, name)) }
  end

  # Case A: persistMetadata: true with edited chapters
  save_a = File.join(tmp_dir, "save_a")
  scratch = File.join(tmp_dir, "scratch")
  FileUtils.mkdir_p([ save_a, scratch ])
  chap_v1 = write_chapters_xml(File.join(scratch, "chap.xml"), "Chapter V1")
  src_mkv = bare_mkv(tmp_dir, "chap_src.mkv", 2, [ "--chapters", chap_v1 ])

  st = c.result("merge.new", "paths" => [ src_mkv ])
  chap_row = st["tracks"].find { |t| t["type"] == "chapters" }.fetch("id")
  c.result("merge.replaceMetadata", "track" => chap_row, "path" => chap_v1)

  proj_a = File.join(save_a, "a.mtxcfg")
  proj_b = File.join(save_a, "b.mtxcfg")
  3.times { c.result("merge.save", "path" => proj_a, "persistMetadata" => true) }
  c.result("merge.save", "path" => proj_b, "persistMetadata" => true)
  expect(count_meta_dirs.call(save_a) == 1,
         "expected 1 metadata dir after repeated saves + sibling save, got #{count_meta_dirs.call(save_a)}")

  # Editing live scratch file in place produces updated content on next save.
  write_chapters_xml(chap_v1, "Chapter V2")
  c.result("merge.save", "path" => proj_a, "persistMetadata" => true)
  re_v2 = c.result("merge.open", "path" => proj_a)
  chap_v2 = re_v2["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_v2 && File.read(chap_v2["replacement"]).include?("Chapter V2"),
         "in-place scratch edit was not copied on resave: #{chap_v2.inspect}")

  # Deleting published file triggers re-copy from live scratch on next save.
  c.result("merge.new", "paths" => [ src_mkv ])
  chap_row2 = c.result("merge.state")["tracks"].find { |t| t["type"] == "chapters" }.fetch("id")
  c.result("merge.replaceMetadata", "track" => chap_row2, "path" => chap_v1)
  save_rec = File.join(tmp_dir, "save_rec")
  FileUtils.mkdir_p(save_rec)
  proj_rec = File.join(save_rec, "rec.mtxcfg")
  c.result("merge.save", "path" => proj_rec, "persistMetadata" => true)
  published = JSON.parse(File.read(proj_rec)).dig("global", "chapters")
  expect(published && File.file?(published), "expected published chapter path in #{proj_rec}")
  File.delete(published)
  c.result("merge.save", "path" => proj_rec, "persistMetadata" => true)
  re_rec = c.result("merge.open", "path" => proj_rec)
  chap_rec = re_rec["tracks"].find { |t| t["type"] == "chapters" }
  expect(chap_rec && File.file?(chap_rec["replacement"]) && File.read(chap_rec["replacement"]).include?("Chapter V2"),
         "deleted published asset was not recovered on resave: #{chap_rec.inspect}")

  # Case B: persistMetadata: false after installEncodedTrack using m_scratchTagsDir
  save_b = File.join(tmp_dir, "save_b")
  FileUtils.mkdir_p(save_b)
  wav = write_wav(File.join(tmp_dir, "tag_wav.wav"), 48_000, channels: 1, rate: 48_000)
  tags_xml = File.join(tmp_dir, "src_tags.xml")
  File.write(tags_xml, "<Tags><Tag><Targets/><Simple><Name>ARTIST</Name><String>ScratchArtist</String></Simple></Tag></Tags>")
  tagged_mka = File.join(tmp_dir, "tagged_src.mka")
  repl_mka = File.join(tmp_dir, "repl_src.mka")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", tagged_mka, "--tags", "0:#{tags_xml}", wav), "tagged_mka failed")
  expect(system(MKVMERGE, "-q", "--disable-track-statistics-tags", "-o", repl_mka, wav), "repl_mka failed")

  st_b = c.result("merge.new", "paths" => [ tagged_mka ])
  a_b = st_b["tracks"].find { |t| t["type"] == "audio" }.fetch("id")
  c.result("merge.installEncodedTrack", "track" => a_b, "path" => repl_mka)
  proj_enc = File.join(save_b, "enc.mtxcfg")
  3.times { c.result("merge.save", "path" => proj_enc, "persistMetadata" => false) }
  expect(count_meta_dirs.call(save_b) == 1,
         "expected 1 metadata dir after repeated non-persist saves, got #{count_meta_dirs.call(save_b)}")
  re_enc = c.result("merge.open", "path" => proj_enc)
  re_audio = re_enc["tracks"].find { |t| t["type"] == "audio" && t["copy"] }
  expect(re_audio && File.file?(re_audio["tags"]) && File.read(re_audio["tags"]).include?("ScratchArtist"),
         "reopened project lost preserved scratch tags: #{re_audio.inspect}")
end

scenario "merge.chaptersOf bridges non-Matroska MP4 chapters and returns empty for plain MP4" do |c, tmp_dir|
  ffmpeg = system("ffmpeg", "-version", out: File::NULL, err: File::NULL)
  raise SkipScenario, "ffmpeg is unavailable" unless ffmpeg

  wav = write_wav(File.join(tmp_dir, "mp4_in.wav"), 2 * 48_000 * 2, channels: 1, rate: 48_000)
  meta = File.join(tmp_dir, "ffmeta.txt")
  File.write(meta, <<~META)
    ;FFMETADATA1
    [CHAPTER]
    TIMEBASE=1/1000
    START=0
    END=1000
    title=Opening
    [CHAPTER]
    TIMEBASE=1/1000
    START=1000
    END=2000
    title=Ending
  META

  chap_mp4 = File.join(tmp_dir, "chapters.mp4")
  plain_mp4 = File.join(tmp_dir, "plain.mp4")
  ok1 = system("ffmpeg", "-v", "error", "-y", "-i", wav, "-i", meta, "-map_metadata", "1", "-c:a", "aac", chap_mp4)
  ok2 = system("ffmpeg", "-v", "error", "-y", "-i", wav, "-c:a", "aac", plain_mp4)
  raise SkipScenario, "ffmpeg mp4 build failed" unless ok1 && ok2

  state = c.result("merge.new", "paths" => [ chap_mp4, plain_mp4 ])
  ids = state["files"].to_h { |f| [ File.basename(f["fileName"]), f["id"] ] }

  ch_res = c.result("merge.chaptersOf", "file" => ids["chapters.mp4"])
  expect(ch_res["chapters"].map { |ch| [ ch["at"], ch["name"] ] } == [ [ "00:00:00.000", "Opening" ], [ "00:00:01.000", "Ending" ] ],
         "unexpected MP4 chaptersOf: #{ch_res.inspect}")

  empty_res = c.result("merge.chaptersOf", "file" => ids["plain.mp4"])
  expect(empty_res["chapters"] == [] && empty_res["editions"] == 0,
         "expected empty chaptersOf for plain MP4, got #{empty_res.inspect}")
end

puts
puts "rpc: #{RESULTS[:passed]} passed, #{RESULTS[:skipped]} skipped, #{RESULTS[:failed]} failed"
exit(RESULTS[:failed].zero? ? 0 : 1)
