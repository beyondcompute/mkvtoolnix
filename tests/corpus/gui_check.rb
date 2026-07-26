#!/usr/bin/env ruby
#
# Compare the Tab policy rules in mkvtoolnix-core against the real Qt GUI.
#
#   ./tests/corpus/gui_check.rb tests/corpus/gui-check-runs/tab-policy
#
# This is the one check that cannot be automated. The rules in tab_policy.cpp
# live in Merge::Tab, above the item models, so the differential harness -- which
# drives the models -- cannot reach them. Everything else about them is pinned
# only against our own output. See doc/frontend-decoupling/testing.md section 2.1.
#
# The procedure a human must perform first is in GUI-CHECK.md, next to this file.
# It produces a handful of .mtxcfg files saved from mkvtoolnix-gui. This script
# replays the equivalent core operation on the *same input configuration* and
# diffs, so each check isolates one rule rather than re-testing the add path.

require "json"
require "fileutils"
require "open3"
require "tmpdir"
require_relative "normalise"

MAKE_KIT = ARGV.delete("--make-kit")
# Absolute: the core is spawned with chdir into a scratch directory, so a
# relative kit path would resolve against the wrong place and the inputs would
# simply not be found.
KIT      = File.expand_path(ARGV[0] || abort("usage: gui_check.rb [--make-kit] <kit-directory>"))
SAVED    = File.join(KIT, "saved")
ROOT_DIR = File.expand_path("../..", __dir__)
CORE     = ENV["MTXCORE_BIN"] || File.join(ROOT_DIR, "src", "mkvtoolnix-core", "mkvtoolnix-core")
MKVMERGE = File.join(ROOT_DIR, "src", "mkvmerge")

# Build the input files the manual procedure needs. Audio and subtitles only:
# every rule under test is indifferent to video, and this keeps the whole kit
# under 100 KB and buildable from nothing but mkvmerge itself.
def make_kit
  abort "gui_check: #{MKVMERGE} is not executable (rake)" unless File.executable?(MKVMERGE)

  FileUtils.mkdir_p(SAVED)
  wav = File.join(KIT, "tone.wav")
  srt = File.join(KIT, "subs.srt")

  samples = 4_000
  data    = ("\x00\x00" * samples).b
  header  = "RIFF".b + [ 36 + data.bytesize ].pack("V") + "WAVEfmt ".b +
            [ 16, 1, 1, 8_000, 16_000, 2, 16 ].pack("VvvVVvv") +
            "data".b + [ data.bytesize ].pack("V")
  File.binwrite(wav, header + data)
  File.write(srt, "1\n00:00:00,000 --> 00:00:02,000\nhello\n\n" \
                  "2\n00:00:02,000 --> 00:00:04,000\nworld\n\n")

  builds = {
    "Titled.mkv"   => [ "--title", "The Movie", wav, srt ],
    "Part.1.mkv"   => [ wav, srt ],
    "Part.2.mkv"   => [ wav, srt ],
    "NoFlags.mkv"  => [ "--track-enabled-flag", "0:0", wav, "--track-enabled-flag", "0:0", srt ],
  }
  builds.each do |name, argv|
    _, err, status = Open3.capture3(MKVMERGE, "-o", File.join(KIT, name), *argv)
    abort "gui_check: building #{name} failed: #{err}" unless status.success?
  end

  font = [ "/System/Library/Fonts/Supplemental/Arial.ttf", "/Library/Fonts/Arial.ttf",
           "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf" ].find { |f| File.exist?(f) }
  abort "gui_check: no system font found; copy any .ttf to #{KIT}/TestFont.ttf" unless font
  FileUtils.cp(font, File.join(KIT, "TestFont.ttf"))

  [ wav, srt ].each { |f| FileUtils.rm_f(f) }
  puts "kit built in #{KIT}"
  puts "now follow tests/corpus/GUI-CHECK.md, then re-run without --make-kit"
end

if MAKE_KIT
  make_kit
  exit 0
end

abort "gui_check: #{CORE} is not executable (rake apps:core)" unless File.executable?(CORE)
abort "gui_check: #{SAVED} does not exist -- do the GUI steps in GUI-CHECK.md first" unless Dir.exist?(SAVED)

# A saved configuration is evidence only for the mkvtoolnix version whose GUI
# wrote it. After a rebase, any field upstream deliberately changed will differ
# with nothing actually wrong -- adopting 100.0 changed the guessed MIME type of
# a .ttf, and this check reported it as a divergence when both sides were right
# for their own version. Recording which GUI produced the evidence lets the
# report say which kind of difference it is looking at.
EVIDENCE_VERSION = begin
  file = File.join(SAVED, "UPSTREAM-VERSION")
  File.exist?(file) ? File.read(file).strip : nil
end

TREE_VERSION = begin
  base = `git merge-base HEAD origin/main 2>/dev/null`.strip
  base.empty? ? nil : `git describe --tags #{base} 2>/dev/null`.strip.sub(/\Arelease-/, "").sub(/-\d+-g[0-9a-f]+\z/, "")
end

STALE_EVIDENCE = EVIDENCE_VERSION && TREE_VERSION && !TREE_VERSION.empty? &&
                 !TREE_VERSION.start_with?(EVIDENCE_VERSION.split(".").first(2).join("."))

# The GUI writes absolute paths and so does the core, but not necessarily with
# the kit in the same place: a configuration saved from the GUI records wherever
# the kit was that day, and the kit may since have been moved into the
# repository. Matching on the current KIT alone made the comparison depend on
# that, which is not what is under test -- and it showed up as a destination
# whose *name* agreed and whose directory did not.
#
# So each document is asked where its own kit is: the directory holding a file
# the kit is known to contain. That covers derived paths too, such as a
# destination computed next to the inputs.
KIT_FILES = %w{Titled.mkv Part.1.mkv Part.2.mkv NoFlags.mkv TestFont.ttf}.freeze

def canonical(path, tmp_dir)
  raw = File.read(path)

  own_kit = KIT_FILES.filter_map { |name| raw[%r{"([^"]*)/#{Regexp.escape(name)}"}, 1] }.first
  raw = raw.gsub(own_kit, "${KIT}") if own_kit
  raw = raw.gsub(KIT, "${KIT}").gsub(tmp_dir, "${TMP}")

  JSON.pretty_generate(tokenise_ids(JSON.parse(raw)))
end

# Address a track by the file it belongs to and its type, rather than by a bare
# index. The index depends on how many other files happen to be in the tab, and
# the procedure does not insist on a tab containing only the files it names --
# the first run of this check had Titled.mkv sitting in the same tab, which
# moved the track under test from index 0 to index 1.
TRACK_TYPES = { "audio" => 0, "video" => 1, "subtitles" => 2 }.freeze

def track_index(config_path, basename, type_name)
  config = JSON.parse(File.read(config_path))
  input  = config["input"]
  owner  = {}

  input["files"].each do |key, file|
    next if key == "numberOfEntries"

    (file["tracks"] || {}).each do |tkey, track|
      owner[track["objectID"]] = [ File.basename(file["fileName"]), track["type"] ] unless tkey == "numberOfEntries"
    end
  end

  wanted = [ basename, TRACK_TYPES.fetch(type_name) ]
  index  = input["trackOrder"].index { |object_id| owner[object_id] == wanted }
  abort "gui_check: no #{type_name} track of #{basename} in #{File.basename(config_path)}" unless index

  index.to_s
end

def run(tmp_dir, *argv)
  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(tmp_dir, "prefs.ini"),
    "MKVTOOLNIX_GUI_STATE_DIR"   => tmp_dir,
    "MTXCORE_TEST_MODE"          => "1",
  }
  out, err, status = Open3.capture3(env, CORE, *argv, chdir: tmp_dir)
  abort "gui_check: core failed: #{err}" unless status.success?
  out
end

def diff(expected, actual)
  Dir.mktmpdir do |d|
    File.write("#{d}/gui", expected)
    File.write("#{d}/core", actual)
    `diff -u --label "GUI" --label "core" #{d}/gui #{d}/core`
  end
end

# Each check: a saved GUI configuration, the core operation that should produce
# it, and the input configuration to apply that operation to.
CHECKS = [
  [ "title from the container",
    "01-title.mtxcfg", nil,
    ->(t) { run(t, "build", "#{t}/out.mtxcfg", File.join(KIT, "Titled.mkv")) } ],

  [ "copy-this-track propagates to appended tracks",
    "03-untick.mtxcfg", "02-append-before.mtxcfg",
    ->(t) { run(t, "muxthis", "#{t}/in.mtxcfg", "#{t}/out.mtxcfg",
                track_index("#{t}/in.mtxcfg", "Part.1.mkv", "audio"), "no") } ],

  [ "attachment MIME type and name",
    "04-attach.mtxcfg", "03-untick.mtxcfg",
    ->(t) { run(t, "attach", "#{t}/in.mtxcfg", "#{t}/out.mtxcfg", File.join(KIT, "TestFont.ttf"), "force") } ],

  [ "at least one track enabled per type",
    "06-queued.mtxcfg", "05-flags-before.mtxcfg",
    ->(t) { run(t, "preflight", "#{t}/in.mtxcfg", "#{t}/out.mtxcfg") } ],

  # The other half of the setMuxThis invariant. Step 2 only shows that
  # unticking a parent drags its children down; this shows that a child cannot
  # be raised while the parent is down. Sabotaging that guard left every other
  # check green.
  [ "an appended track cannot be included while its parent is excluded",
    "08-tick-appended.mtxcfg", "03-untick.mtxcfg",
    ->(t) { run(t, "muxthis", "#{t}/in.mtxcfg", "#{t}/out.mtxcfg",
                "#{track_index("#{t}/in.mtxcfg", "Part.1.mkv", "audio")}.0", "yes") } ],
].freeze

agree = differ = skipped = 0

CHECKS.each do |description, gui_name, input_name, operation|
  gui_file = File.join(SAVED, gui_name)

  unless File.exist?(gui_file)
    puts "  SKIP     #{description}"
    puts "             #{gui_name} not saved yet"
    skipped += 1
    next
  end

  Dir.mktmpdir("mtx-gui-check-") do |tmp_dir|
    FileUtils.cp(File.join(SAVED, input_name), "#{tmp_dir}/in.mtxcfg") if input_name
    operation.call(tmp_dir)

    expected = canonical(gui_file, tmp_dir)
    actual   = canonical("#{tmp_dir}/out.mtxcfg", tmp_dir)

    if expected == actual
      puts "  ok       #{description}"
      agree += 1
    else
      puts "  DIFFERS  #{description}"
      if STALE_EVIDENCE
        puts "             note: this evidence came from a #{EVIDENCE_VERSION} GUI and the tree is #{TREE_VERSION}."
        puts "             Check upstream's log before suspecting the port; re-run GUI-CHECK.md to refresh."
      end
      puts diff(expected, actual).lines.map { |l| "             #{l}" }.join
      differ += 1
    end
  end
end

puts
puts "evidence from mkvtoolnix-gui #{EVIDENCE_VERSION}, tree at #{TREE_VERSION}" if STALE_EVIDENCE
summary = [ "#{agree} agree" ]
summary << "#{differ} differ" if differ > 0
summary << "#{skipped} not yet saved" if skipped > 0
puts "gui-check: #{summary.join(', ')}"
exit(differ.zero? ? 0 : 1)
