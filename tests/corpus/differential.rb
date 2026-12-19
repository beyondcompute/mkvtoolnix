#!/usr/bin/env ruby

# Differential check: mkvtoolnix-core against the real Qt item models.
#
# Core::addFilesAndTracks() and Core::removeFiles() are hand-written mirrors of
# operations that live inside SourceFileModel and TrackModel. Corpus seams A and
# B characterise behaviour that already existed; seam C could not, because there
# was nothing headless to characterise. Its goldens therefore record what the
# mirror does, and if the mirror misread the models the corpus enshrines the
# misreading.
#
# This script runs both implementations over the same inputs and compares the
# configurations they produce. It is the check that makes the duplication safe:
# this fork keeps its own copy of the models' logic deliberately, so that
# upstream's files stay untouched and rebases stay cheap, and the price of that
# choice is a test that notices when the two drift apart.
#
# Run it after every rebase onto upstream. If it fails, upstream changed
# behaviour inside the models and the change needs porting into Core::.
#
#   rake apps:core apps:harness && ruby tests/corpus/differential.rb
#
# Expected difference: destination and destinationAuto. Those come from
# Tab::setOutputFileNameMaybe(), which is Tab's, not the models'. The harness
# drives models only; mkvtoolnix-core also applies that policy.

require "fileutils"
require "json"
require "open3"
require "tmpdir"

CORPUS_DIR = File.dirname(File.absolute_path(__FILE__))
ROOT_DIR   = File.absolute_path(File.join(CORPUS_DIR, "..", ".."))

CORE    = ENV["MTXCORE_BIN"]    || File.join(ROOT_DIR, "src", "mkvtoolnix-core", "mkvtoolnix-core")
HARNESS = ENV["MTXHARNESS_BIN"] || File.join(ROOT_DIR, "src", "model-harness",   "model-harness")

# Set by Tab rather than by the models, so the harness legitimately lacks them.
require_relative "normalise"
require_relative "process_helper"

# Profiles are inputs, and the settings file is written to -- jobQueue/order
# lands in whatever MKVTOOLNIX_GUI_CONFIG_FILE names -- so each run gets a copy
# rather than being pointed at the checked-in file.
def profile_copy(profile, tmp_dir)
  destination = File.join(tmp_dir, "profile.ini")
  FileUtils.cp(File.join(CORPUS_DIR, "profiles", profile), destination)
  destination
end

def run(bin, tmp_dir, *argv)
  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => profile_copy("default.ini", tmp_dir),
    "MKVTOOLNIX_GUI_STATE_DIR"   => File.join(tmp_dir, "state"),
    "MTXCORE_TEST_MODE"          => "1",
    # HOME is deliberately NOT overridden. Qt builds its test-mode paths from
    # the home directory, so pointing HOME elsewhere puts the identification
    # cache back in the user's real one -- the opposite of what setting it
    # looks like it does. This suite did override it, and had been writing into
    # ~/Library/Caches/bunkus.org/mkvtoolnix-gui for as long as it existed. The
    # core now refuses to start when the relocation did not take.
  }
  _, stderr, status = MtxTestProcess.capture_bounded(env, bin, *argv, timeout: 60)
  abort "#{File.basename(bin)} #{argv.first} failed:\n#{stderr}" unless status.success?
end

def normalise(path, tmp_dir)
  JSON.pretty_generate(tokenise_ids(JSON.parse(File.read(path).gsub(tmp_dir, "${TMP}")), drop_keys: TAB_ONLY_KEYS))
end

# Drop-legality scenarios compare a verdict rather than a configuration. The
# core prints "allowed: <reason>" and the harness a bare "allowed"/"denied", so
# only the first word is comparable -- the reason is the core's own addition,
# for front-ends to show.
def verdict(bin, tmp_dir, config, target, tracks)
  env = {
    "MKVTOOLNIX_GUI_CONFIG_FILE" => profile_copy("default.ini", tmp_dir),
    "MKVTOOLNIX_GUI_STATE_DIR"   => File.join(tmp_dir, "state"),
    "MTXCORE_TEST_MODE"          => "1",
    # HOME is deliberately NOT overridden. Qt builds its test-mode paths from
    # the home directory, so pointing HOME elsewhere puts the identification
    # cache back in the user's real one -- the opposite of what setting it
    # looks like it does. This suite did override it, and had been writing into
    # ~/Library/Caches/bunkus.org/mkvtoolnix-gui for as long as it existed. The
    # core now refuses to start when the relocation did not take.
  }
  stdout, stderr, status = MtxTestProcess.capture_bounded(env, bin, "candrop", config, target, *tracks, timeout: 60)
  abort "#{File.basename(bin)} candrop failed:\n#{stderr}" unless status.success?

  stdout.strip.split(":").first
end

# Runs one implementation through the scenario and returns the final state.
# ops is a list like [[ "remove", 0 ], [ "move", "up", 1 ]].
def produce(bin, tmp_dir, tag, inputs, ops)
  # An operation can name one of the generated files with ${INPUTn}. Those are
  # deliberately left out of the initial build: appending a file that is
  # already in the configuration would be a different scenario entirely.
  referenced = ops.flat_map { |op| op[1..].map(&:to_s) }
                  .filter_map { |arg| arg[/\A\$\{INPUT(\d+)\}\z/, 1]&.to_i }
                  .uniq
  build_inputs = inputs.reject.with_index { |_, index| referenced.include?(index) }

  current = File.join(tmp_dir, "#{tag}-0.mtxcfg")
  run(bin, tmp_dir, "build", current, *build_inputs)

  ops.each_with_index do |op, idx|
    nxt  = File.join(tmp_dir, "#{tag}-#{idx + 1}.mtxcfg")
    args = op[1..].map { |arg| arg.to_s[/\A\$\{INPUT(\d+)\}\z/, 1] ? inputs[$1.to_i] : arg.to_s }
    run(bin, tmp_dir, op.first.to_s, current, nxt, *args)
    current = nxt
  end

  normalise(current, tmp_dir)
end

# Media is generated rather than checked in: a WAV of silence, SRT files, and
# deterministic multi-track Matroska files with video, audio, chapters, tags, and
# embedded attachments are enough, and both binaries only ever see them through
# "mkvmerge --identify".
def make_inputs(dir, names)
  names.map do |name|
    path = File.join(dir, name)

    if name.end_with?(".wav")
      # 0.1 s of silence, 48 kHz stereo.
      data = "\x00\x00\x00\x00" * 4800
      File.binwrite(path, "RIFF" + [36 + data.size].pack("V") + "WAVEfmt " +
                          [16, 1, 2, 48000, 192000, 4, 16].pack("VvvVVvv") +
                          "data" + [data.size].pack("V") + data)
    elsif name.end_with?(".mkv")
      video = File.join(CORPUS_DIR, "fixtures", "bitdepth-avc-8.h264")
      base = File.basename(name, ".mkv")
      wav_path = File.join(dir, "#{base}-audio.wav")
      data = "\x00\x00\x00\x00" * 4800
      File.binwrite(wav_path, "RIFF" + [36 + data.size].pack("V") + "WAVEfmt " +
                              [16, 1, 2, 48000, 192000, 4, 16].pack("VvvVVvv") +
                              "data" + [data.size].pack("V") + data)

      chap_path = File.join(dir, "#{base}-chapters.txt")
      File.write(chap_path, "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Intro\nCHAPTER02=00:00:01.000\nCHAPTER02NAME=Part 1\n")

      tags_path = File.join(dir, "#{base}-tags.xml")
      File.write(tags_path, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE Tags SYSTEM \"matroskatags.dtd\">\n<Tags><Tag><Simple><Name>TITLE</Name><String>Fixture</String></Simple></Tag></Tags>\n")

      att_path = File.join(dir, "#{base}-attachment.txt")
      File.write(att_path, "deterministic embedded attachment\n")

      mkvmerge = ENV["MKVMERGE_BIN"] || File.join(ROOT_DIR, "src", "mkvmerge")
      cmd = [
        mkvmerge, "-q",
        "-o", path,
        video, wav_path,
        "--chapters", chap_path,
        "--global-tags", tags_path,
        "--attach-file", att_path,
        "--attachment-name", "attachment.txt",
        "--attachment-mime-type", "text/plain"
      ]
      _, stderr, status = MtxTestProcess.capture_bounded({}, *cmd, timeout: 60)
      abort("failed to build #{path}:\n#{stderr}") unless status.success?
    else
      File.write(path, "1\n00:00:01,000 --> 00:00:04,000\nText\n\n")
    end

    path
  end
end

SCENARIOS = [
  # Multi-track Matroska fixtures with video, audio, chapters, tags, and attachments
  [ "add multi-track Matroska file alongside audio and subtitles", %w{Multi.mkv Show.eng.wav Show.ger.srt} ],
  [ "multi-track Matroska file with remove",                       %w{Multi.mkv Show.eng.wav Show.ger.srt}, [ %w{remove 1} ] ],
  [ "multi-track Matroska file with track move",                   %w{Multi.mkv Show.eng.wav},              [ %w{movetracks down 0} ] ],
  [ "append multi-track Matroska files",                           %w{Multi.mkv Other.mkv},                 [ %w{append 0 ${INPUT1}} ] ],

  [ "add two files of different types", %w{Show.eng.wav Show.ger.srt} ],
  [ "same two, reversed",               %w{Show.ger.srt Show.eng.wav} ],
  [ "numeric sequence",                 %w{Clip.001.wav Clip.002.wav Clip.003.wav} ],
  [ "sequence plus an unrelated file",  %w{Clip.001.wav Clip.002.wav Other.ger.srt} ],
  [ "not a sequence",                   %w{Alpha.wav Beta.wav} ],

  # Discriminating case. Sequence reconstruction natural-sorts the batch by file
  # name before anything else, so most inputs are ordered identically whether or
  # not sorting by type also happens. Here the two disagree: alphabetically the
  # subtitles come first, by type the audio does. Without a case like this the
  # comparison passes even with sort-by-type disabled outright -- verified by
  # doing exactly that.
  [ "name order opposes type order",    %w{A.ger.srt B.eng.wav} ],

  # Removal. Its corpus goldens record only what the mirror does, so this is
  # the only thing checking the cascade against the models that define it.
  [ "remove one of two files",          %w{Show.eng.wav Show.ger.srt},          [ %w{remove 0} ] ],
  [ "remove the other one",             %w{Show.eng.wav Show.ger.srt},          [ %w{remove 1} ] ],
  [ "remove a file with appends",       %w{Clip.001.wav Clip.002.wav Clip.003.wav}, [ %w{remove 0} ] ],
  [ "remove alongside a sequence",      %w{Clip.001.wav Clip.002.wav Other.ger.srt}, [ %w{remove 1} ] ],

  # Moving. The selection can mix levels, entries at a boundary must stay put,
  # and an appended file that runs off the end of its parent migrates to the
  # adjacent one -- so the interesting cases are the edges, not the middles.
  [ "move a file up",                   %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move up 2} ] ],
  [ "move a file down",                 %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move down 0} ] ],
  [ "move the first file up (blocked)", %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move up 0} ] ],
  [ "move the last file down (blocked)",%w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move down 2} ] ],
  [ "move two files up",                %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move up 1 2} ] ],
  [ "move two files up from the top",   %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move up 0 1} ] ],
  [ "move all files down",              %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move down 0 1 2} ] ],
  [ "move a sequence parent down",      %w{Clip.001.wav Clip.002.wav Zed.ger.srt}, [ %w{move down 0} ] ],
  [ "move then remove",                 %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{move down 0}, %w{remove 0} ] ],

  # Track reordering. This is what becomes --track-order, and it is a separate
  # implementation from file moving: the bands are a track's position among its
  # parent's appended tracks, and migration between parents is restricted to
  # parents of the same type.
  [ "move a track up",                   %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks up 2} ] ],
  [ "move a track down",                 %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks down 0} ] ],
  [ "move the first track up (blocked)", %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks up 0} ] ],
  [ "move the last track down (blocked)",%w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks down 2} ] ],
  [ "move two tracks up",                %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks up 1 2} ] ],
  [ "move two tracks up from the top",   %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks up 0 1} ] ],
  [ "move all tracks down",              %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks down 0 1 2} ] ],
  [ "move tracks listed high-to-low",    %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks up 2 1} ] ],
  [ "move a track then a file",          %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{movetracks down 0}, %w{move up 2} ] ],

  # Appending. mkvmerge concatenates an appended file onto its target instead
  # of muxing them side by side, and the tree it produces -- m_appendedTo,
  # m_appendedFiles, m_appendedTracks -- is what the serialiser has to round
  # trip. The target is resolved to a top-level file, so the last case checks
  # that appending "to" an appended file lands on its parent rather than
  # building a second level the format cannot represent.
  [ "append one file to another",       %w{A.eng.wav B.eng.wav},                [ %w{append 0 ${INPUT1}} ] ],
  [ "append two files at once",         %w{A.eng.wav B.eng.wav C.eng.wav},      [ %w{append 0 ${INPUT1} ${INPUT2}} ] ],
  [ "append to the second file",        %w{A.ger.srt B.eng.wav C.eng.wav},      [ %w{append 1 ${INPUT2}} ] ],
  [ "append then move the parent",      %w{A.eng.wav B.eng.wav},                [ %w{append 0 ${INPUT1}}, %w{move down 0} ] ],
  [ "append then remove the parent",    %w{A.eng.wav B.eng.wav},                [ %w{append 0 ${INPUT1}}, %w{remove 0} ] ],

  # Appending *to* an appended file must land on its parent: there is only one
  # level of appending, and a second would be a tree the serialiser cannot
  # represent. 0.0 addresses the file already appended to file 0.
  [ "append to an appended file lands on its parent",
    %w{A.eng.wav B.eng.wav C.eng.wav}, [ %w{append 0 ${INPUT1}}, %w{append 0.0 ${INPUT2}} ] ],

  # Cross-parent migration. An appended track pushed off the end of its parent's
  # list moves to the adjacent parent -- but only to one of the same type. Two
  # sequences give two top-level tracks that each own an appended one, which is
  # the only shape where that path runs at all; without it the type restriction
  # is unreachable and a test cannot see whether it exists.
  [ "appended audio track up, into the parent above",
    %w{Clip.001.wav Clip.002.wav Song.001.wav Song.002.wav}, [ %w{movetracks up 1.0} ] ],
  [ "appended audio track down, into the parent below",
    %w{Clip.001.wav Clip.002.wav Song.001.wav Song.002.wav}, [ %w{movetracks down 0.0} ] ],

  # The type restriction itself: a subtitle track cannot migrate into an audio
  # parent, so it stays where it is.
  [ "appended subtitle track cannot migrate into an audio parent",
    %w{Clip.001.wav Clip.002.wav Sub.001.srt Sub.002.srt}, [ %w{movetracks up 1.0} ] ],
  [ "appended track within its own parent",
    %w{Clip.001.wav Clip.002.wav Clip.003.wav}, [ %w{movetracks down 0.0} ] ],

  # Selection order. sortSourceFiles() reorders the selection before moving, so
  # a descending selection is the only thing that notices whether it happened.
  [ "move two files up, listed high-to-low", %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{move up 2 1} ] ],
  [ "move all down, listed high-to-low",     %w{A.ger.srt B.eng.wav C.eng.wav}, [ %w{move down 2 1 0} ] ],

  # Appended files, addressed as parent.appended. These are the only scenarios
  # that reach the cross-parent migration path -- an appended file moved off the
  # end of its parent's band lands on the adjacent parent.
  [ "move an appended file up",              %w{Clip.001.wav Clip.002.wav Clip.003.wav Zed.ger.srt}, [ %w{move up 0.1} ] ],
  [ "move an appended file down",            %w{Clip.001.wav Clip.002.wav Clip.003.wav Zed.ger.srt}, [ %w{move down 0.0} ] ],
  # For a migration to happen there must be an adjacent parent to land on, so
  # the sequence needs a plain file beside it on the correct side.
  [ "appended file up, migrates to previous parent", %w{Aaa.wav Clip.001.wav Clip.002.wav}, [ %w{move up 1.0} ] ],
  [ "appended file down, migrates to next parent",   %w{Clip.001.wav Clip.002.wav Zzz.wav}, [ %w{move down 0.0} ] ],

  # Two sequences, so the parent being migrated onto already has an appended
  # file. Where the arrival lands then matters -- with an empty target the
  # computed position is zero either way, and a broken calculation looks
  # correct.
  [ "appended file migrates onto a parent that has appends",
    %w{A.001.wav A.002.wav B.001.wav B.002.wav}, [ %w{move up 1.0} ] ],
  [ "remove an appended file",               %w{Clip.001.wav Clip.002.wav Clip.003.wav}, [ %w{remove 0.0} ] ],

  # Mixed top-level + appended selection moving down exercises sortTracks()'s
  # stable_partition (top-level band must move before appended band even after
  # reversing for downward order).
  [ "move mixed appended and top-level tracks down",
    %w{A.001.wav A.002.wav B.wav C.wav}, [ %w{movetracks down 0.0 1} ] ],
]

# Drop legality. Target "root" means "make these top-level"; "N.M" is the Mth
# track appended to top-level track N.
DROP_INPUTS = %w{A.001.wav A.002.wav A.003.wav B.001.wav B.002.wav C.001.srt C.002.srt}.freeze

DROP_SCENARIOS = [
  [ "top-level track to the root",            "root", %w{0}     ],
  [ "appended track to the root",             "root", %w{0.0}   ],
  [ "appended track onto its own parent",     "0",    %w{0.0}   ],
  [ "appended track onto another audio track","1",    %w{0.0}   ],
  [ "appended track onto a subtitle track",   "2",    %w{0.0}   ],
  [ "two top-level tracks to the root",       "root", %w{0 1}   ],
  [ "top-level track onto another track",     "0",    %w{0}     ],
  [ "mixed appended and top-level",           "root", %w{0 0.0} ],
  [ "onto an appended track",                 "0.0",  %w{1}     ],
  [ "subtitle track to the root",             "root", %w{2}     ],
  [ "two appended tracks from same parent onto audio",       "1", %w{0.0 0.1} ],
  [ "two appended tracks from different parents onto audio", "0", %w{0.0 1.0} ],
  [ "two appended tracks of different parents and types onto audio", "0", %w{0.0 2.0} ],
]

[ CORE, HARNESS ].each do |bin|
  next if File.executable?(bin)

  abort "differential: #{bin} is not executable.\nBuild with \"rake apps:core apps:harness\"."
end

puts "differential: #{SCENARIOS.size} scenario(s), mkvtoolnix-core vs the real Qt item models"

failed = 0

SCENARIOS.each do |description, names, remove|
  remove ||= []

  Dir.mktmpdir("mtx-diff-") do |tmp_dir|
    inputs = make_inputs(tmp_dir, names)
    models = produce(HARNESS, tmp_dir, "models", inputs, remove)
    core   = produce(CORE,    tmp_dir, "core",   inputs, remove)

    if models == core
      puts "  ok       #{description}"
      next
    end

    failed += 1
    puts "  DIFFERS  #{description}"

    Dir.mktmpdir do |d|
      File.write("#{d}/models", models)
      File.write("#{d}/core",   core)
      puts `diff -u --label MODELS --label CORE #{d}/models #{d}/core`.lines.map { |l| "             #{l}" }.join
    end
  end
end

puts
puts "differential: job files written by the core, read back by the GUI's own loader"

Dir.mktmpdir("mtx-job-") do |tmp_dir|
  inputs = make_inputs(tmp_dir, %w{Show.eng.wav Show.ger.srt})
  config = File.join(tmp_dir, "job.mtxcfg")
  run(CORE, tmp_dir, "build", config, *inputs)
  run(CORE, tmp_dir, "queue-add", config, "start")

  queued = Dir.glob(File.join(tmp_dir, "state", "jobQueue", "*.mtxcfg"))

  if queued.empty?
    failed += 1
    puts "  DIFFERS  the core wrote no job file"
  end

  queued.each do |job_file|
    env = {
      "MKVTOOLNIX_GUI_CONFIG_FILE" => profile_copy("default.ini", tmp_dir),
      "MKVTOOLNIX_GUI_STATE_DIR"   => File.join(tmp_dir, "state"),
      "MTXCORE_TEST_MODE"          => "1",
    }
    stdout, stderr, status = MtxTestProcess.capture_bounded(env, HARNESS, "loadjob", job_file, timeout: 60)
    verdict = stdout.lines.grep(/^(loaded|rejected)\b/).first.to_s.strip

    if status.success? && verdict.match?(/\Aloaded\b.*\bstatus=1\b/)
      puts "  ok       #{File.basename(job_file)[0, 10]}… accepted by Job::loadJob (#{verdict[/status=\d+/]})"
    else
      failed += 1
      puts "  DIFFERS  #{File.basename(job_file)} -> #{verdict.empty? ? 'no verdict' : verdict}"
      puts "             loader #{status}\n#{stderr}" unless status.success?
    end
  end
end

puts
puts "differential: #{DROP_SCENARIOS.size} drop-legality scenario(s)"

Dir.mktmpdir("mtx-drop-") do |tmp_dir|
  inputs = make_inputs(tmp_dir, DROP_INPUTS)
  config = File.join(tmp_dir, "drop.mtxcfg")
  run(CORE, tmp_dir, "build", config, *inputs)

  DROP_SCENARIOS.each do |description, target, tracks|
    models = verdict(HARNESS, tmp_dir, config, target, tracks)
    core   = verdict(CORE,    tmp_dir, config, target, tracks)

    if models == core
      puts "  ok       #{description} -> #{core}"
      next
    end

    failed += 1
    puts "  DIFFERS  #{description}: models=#{models} core=#{core}"
  end
end

puts
puts failed.zero? ? "differential: all scenarios agree" : "differential: #{failed} scenario(s) differ"
exit(failed.zero? ? 0 : 1)
