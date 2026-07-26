#!/usr/bin/env ruby

# Cross-front-end behavioural corpus.
#
# Each case feeds a fixed input to a "core" implementation and compares its
# output against a recorded golden file. The driver knows nothing about C++:
# any binary implementing the same command-line contract can be tested with it,
# which is the point -- a Rust or Go re-implementation is checked against the
# same corpus as the reference implementation.
#
#   MTXCORE_BIN=src/mkvtoolnix-core/mkvtoolnix-core ruby tests/corpus/run.rb
#   MTXCORE_BIN=../mtx-tui/target/debug/mtxcore      ruby tests/corpus/run.rb
#
# Options:
#   --create           record goldens for cases that have none
#   --update           overwrite existing goldens (review the diff!)
#   --only PATTERN     run only cases whose name matches PATTERN
#   --verbose          show the command and full diffs
#
# See README.md for the file layout and the normalisation contract.

require "fileutils"
require "json"
require "open3"
require "tmpdir"

CORPUS_DIR = File.dirname(File.absolute_path(__FILE__))
ROOT_DIR   = File.absolute_path(File.join(CORPUS_DIR, "..", ".."))

class Case
  attr_reader :dir, :name, :meta

  def initialize(dir)
    @dir  = dir
    @name = dir.sub("#{CORPUS_DIR}/cases/", "")
    @meta = JSON.parse(File.read(File.join(dir, "case.json")))
  end

  def seam    = @meta["seam"]
  def profile = @meta["profile"] || "default.ini"
  def inputs  = @meta["inputs"] || []
  def remove  = @meta["remove"]  || []
  def muxthis   = @meta["muxthis"]
  def preflight = @meta["preflight"]
  def attach    = @meta["attach"]
  def script    = @meta["script"]

  # A case may assert that its input is *refused* rather than loaded. The
  # golden is then the diagnostic, not a result. Negative cases are part of the
  # cross-frontend contract: an implementation that quietly accepts a corrupt
  # configuration is wrong in a way no positive case can detect.
  def rejects? = @meta["rejects"] == true

  GOLDEN_NAMES = {
    "a-argv"      => "expected.argv",
    "a-roundtrip" => "expected.mtxcfg",
    "c-structure" => "expected.mtxcfg",
    "d-jobs"      => "expected.log",
    "b-defaults"  => "expected.mtxcfg",
  }.freeze

  def golden_file = File.join(@dir, rejects? ? "expected.error" : GOLDEN_NAMES.fetch(seam))
  def golden?     = File.exist?(golden_file)
  def golden      = File.read(golden_file)
end

# Placeholders keep goldens independent of where the repository lives and of
# the temporary directory a run happens to get.
def expand(text, case_dir, tmp_dir)
  text.gsub("${CASE_DIR}", case_dir).gsub("${TMP}", tmp_dir)
end

def normalise(text, case_dir, tmp_dir)
  text
    .gsub(tmp_dir,  "${TMP}")
    .gsub(case_dir, "${CASE_DIR}")
    .gsub(File::ALT_SEPARATOR || "\\", "/")
end

# objectID and trackOrder hold raw pointer values cast to qulonglong
# (merge/mux_config.cpp:519-521), so they differ between runs of the same
# binary on the same input and must be tokenised before comparison.
#
# Done structurally rather than with regexes over the serialised text: the
# values move around as soon as the JSON is pretty-printed, and a normaliser
# that silently stops matching would let real differences through.
#
# The tokens must preserve *identity*, not merely hide the numbers. Replacing
# every id with the same placeholder would make trackOrder read as
# ["<id>", "<id>", ...], and a reordering -- which is exactly the kind of
# regression worth catching -- would compare equal. So each distinct pointer
# gets a stable token assigned in document order, and trackOrder is rewritten
# through the same table.
#
# The full set of pointer-valued fields, taken from the four
# reinterpret_cast<qulonglong> sites rather than discovered one at a time:
#
#   objectID       file  (source_file.cpp:175)  track (track.cpp:380)   integer
#   appendedTo     file  (source_file.cpp:180)  track (track.cpp:381)   integer, 0 = none
#   trackOrder     MuxConfig (mux_config.cpp:522)                       array of integers
#   appendedTracks track (track.cpp:378)                                array of *strings*
#
SCALAR_ID_KEYS = %w{objectID appendedTo}.freeze
LIST_ID_KEYS   = %w{trackOrder appendedTracks}.freeze

def tokenise_ids(node)
  ids = {}

  # First pass: number the objects in the order they are defined, so tokens are
  # stable and identity-preserving.
  collect = lambda do |n|
    case n
    when Hash  then n.each { |key, value| key == "objectID" ? (ids[value] ||= "<obj#{ids.size}>") : collect.call(value) }
    when Array then n.each { |value| collect.call(value) }
    end
  end
  collect.call(node)

  # A null pointer serialises as 0 and means "none"; it is not an identity.
  token = lambda { |value| value.to_i.zero? ? value : ids.fetch(value.to_i, "<unknown>") }

  rewrite = lambda do |n|
    case n
    when Hash
      n.each_with_object({}) do |(key, value), out|
        out[key] =
          if    SCALAR_ID_KEYS.include?(key) then token.call(value)
          elsif LIST_ID_KEYS.include?(key)   then Array(value).map { |v| token.call(v) }
          else                                    rewrite.call(value)
          end
      end
    when Array then n.map { |value| rewrite.call(value) }
    else n
    end
  end

  rewrite.call(node)
end

NOISE = /^(Cache::|FileIdentifier::|language derivation|potential matches|derived language|testing for|saveTextToFile|mkvmerge identification|profiling:)/

# The settings file is written to, not merely read: anything the core changes --
# jobQueue/order in particular -- lands in whatever MKVTOOLNIX_GUI_CONFIG_FILE
# names. Pointing it at the checked-in profile would let a run mutate its own
# input, so each run gets a copy.
def profile_copy(profile, tmp_dir)
  destination = File.join(tmp_dir, "profile.ini")
  FileUtils.cp(File.join(CORPUS_DIR, "profiles", profile), destination)
  destination
end

def base_env(kase, tmp_dir)
  {
    # Hermeticity: the configuration file and every QStandardPaths location
    # must live inside this run, or cases contaminate each other.
    "MKVTOOLNIX_GUI_CONFIG_FILE" => profile_copy(kase.profile, tmp_dir),
    # Not the same thing, and both are needed. CONFIG_FILE relocates the
    # settings file; STATE_DIR relocates Settings::iniFileLocation(), which is
    # what the job queue directory is derived from. Setting only the first lets
    # a queue write into the developer's real MKVToolNix directory.
    "MKVTOOLNIX_GUI_STATE_DIR"   => File.join(tmp_dir, "state"),
    "MTXCORE_TEST_MODE"          => "1",
    "HOME"                       => tmp_dir,
  }
end

# Seam A: a saved configuration in, a mkvmerge command line out.
def run_argv(kase, bin, tmp_dir, opts)
  config = File.join(tmp_dir, "input.mtxcfg")
  File.write(config, expand(File.read(File.join(kase.dir, "input.mtxcfg")), kase.dir, tmp_dir))

  [ base_env(kase, tmp_dir), [ bin, "argv", config ] ]
end

# Seam B: canned identification output plus preferences in, the state that
# Track::setDefaults*() produces out.
#
# Identification is made hermetic by beating the real mkvmerge to the punch:
# Settings::exeWithPath() checks "mkvmerge" relative to the working directory
# before it checks <applicationDirPath>/../mkvmerge, so a fake dropped into the
# run's working directory wins. It then returns that bare relative name, which
# QProcess resolves through PATH -- hence both cwd and PATH below.
def run_defaults(kase, bin, tmp_dir, opts)
  fake = File.join(tmp_dir, "mkvmerge")
  FileUtils.cp(File.join(CORPUS_DIR, "fake-mkvmerge"), fake)
  FileUtils.chmod(0o755, fake)

  inputs = kase.inputs.map do |name|
    path = File.join(tmp_dir, name)
    FileUtils.touch(path)     # never read; the fake answers for it
    path
  end

  env = base_env(kase, tmp_dir).merge(
    "MTXCORE_FAKE_CASE_DIR" => kase.dir,
    "PATH"                  => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
  )

  [ env, [ bin, "build", File.join(tmp_dir, "out.mtxcfg"), *inputs ], chdir: tmp_dir ]
end

# Seam A': serialisation must be a fixed point. load -> save -> load -> save
# has to produce identical output, which characterises MuxConfig::save/load and
# the version migrations in fixOlderVersions() without needing a separate
# expectation for each.
def run_roundtrip(kase, bin, tmp_dir, opts)
  config = File.join(tmp_dir, "input.mtxcfg")
  File.write(config, expand(File.read(File.join(kase.dir, "input.mtxcfg")), kase.dir, tmp_dir))

  [ base_env(kase, tmp_dir), [ bin, "roundtrip", config ] ]
end

# Seam C: structure operations. These cannot be characterisation tests -- there
# was no headless implementation to characterise, so the behaviour had to be
# written first, from the Qt models. The goldens therefore record what the new
# code does, and their value is regression detection plus a differential check
# against seam A.
def run_structure(kase, bin, tmp_dir, opts)
  config = File.join(tmp_dir, "input.mtxcfg")
  File.write(config, expand(File.read(File.join(kase.dir, "input.mtxcfg")), kase.dir, tmp_dir))

  if kase.attach
    # The file to attach lives in the case directory, so the golden records a
    # ${CASE_DIR} path and stays portable.
    return [ base_env(kase, tmp_dir),
             [ bin, "attach", config, File.join(tmp_dir, "out.mtxcfg"), File.join(kase.dir, kase.attach) ] ]
  end

  return [ base_env(kase, tmp_dir), [ bin, "preflight", config, File.join(tmp_dir, "out.mtxcfg") ] ] if kase.preflight

  return [ base_env(kase, tmp_dir), [ bin, "muxthis", config, File.join(tmp_dir, "out.mtxcfg"), *kase.muxthis ] ] if kase.muxthis

  [ base_env(kase, tmp_dir), [ bin, "remove", config, File.join(tmp_dir, "out.mtxcfg"), *kase.remove.map(&:to_s) ] ]
end

# Seam D: the mux run itself -- the #GUI# line protocol and the exit-code
# mapping. Both are mkvmerge's contract with its front-ends, so the fake stands
# in for it entirely: provoking a real warning needs a file that causes one, and
# a real exit code of 2 needs a genuine failure, neither of which is a stable
# fixture.
def run_jobs(kase, bin, tmp_dir, opts)
  fake = File.join(tmp_dir, "mkvmerge")
  FileUtils.cp(File.join(CORPUS_DIR, "fake-mkvmerge"), fake)
  FileUtils.chmod(0o755, fake)

  config = File.join(tmp_dir, "input.mtxcfg")
  File.write(config, expand(File.read(File.join(kase.dir, "input.mtxcfg")), kase.dir, tmp_dir))

  env = base_env(kase, tmp_dir).merge(
    "MTXCORE_FAKE_CASE_DIR"   => kase.dir,
    "MTXCORE_FAKE_MUX_SCRIPT" => File.join(kase.dir, kase.script),
    "PATH"                    => "#{tmp_dir}#{File::PATH_SEPARATOR}#{ENV['PATH']}",
  )

  [ env, [ bin, "run", config ], chdir: tmp_dir ]
end

def run_case(kase, bin, opts)
  Dir.mktmpdir("mtx-corpus-") do |tmp_dir|
    env, cmd, spawn_opts =
      case kase.seam
      when "a-argv"      then run_argv(kase, bin, tmp_dir, opts)
      when "a-roundtrip" then run_roundtrip(kase, bin, tmp_dir, opts)
      when "b-defaults"  then run_defaults(kase, bin, tmp_dir, opts)
      when "c-structure" then run_structure(kase, bin, tmp_dir, opts)
      when "d-jobs"      then run_jobs(kase, bin, tmp_dir, opts)
      else return [ :error, "unknown seam #{kase.seam.inspect}" ]
      end

    puts "  $ #{cmd.join(' ')}" if opts[:verbose]

    stdout, stderr, status = Open3.capture3(env, *cmd, **(spawn_opts || {}))

    if kase.rejects?
      if status.success?
        return [ :fail, "expected the configuration to be rejected, but it loaded" ]
      end

      actual = normalise(stderr.lines.reject { |l| l =~ NOISE }.join, kase.dir, tmp_dir)
      return record_or_compare(kase, actual, opts)
    end

    # A failing mux is a legitimate outcome for seam D, not a broken case.
    unless status.success? || (kase.seam == "d-jobs")
      return [ :error, "exit status #{status.exitstatus}\n#{stderr.lines.reject { |l| l =~ NOISE }.join}" ]
    end

    if kase.seam == "a-roundtrip"
      first, second = stdout.lines.map(&:chomp)
      one, two      = [ first, second ].map { |f| JSON.pretty_generate(tokenise_ids(JSON.parse(File.read(f)))) }

      return [ :fail, "save/load is not a fixed point:\n" + unified_diff(one << "\n", two << "\n") ] if one != two
    end

    raw =
      case kase.seam
      when "b-defaults", "c-structure" then File.read(File.join(tmp_dir, "out.mtxcfg"))
      when "d-jobs"                    then stdout
      when "a-roundtrip" then File.read(stdout.lines.last.chomp)
      else                    stdout
      end

    # A .mtxcfg is a single line of JSON. Left as-is, any difference renders as
    # one unreadable multi-kilobyte line, which defeats the point of reviewing
    # goldens. Pretty-print so diffs are line-oriented.
    raw = JSON.pretty_generate(tokenise_ids(JSON.parse(raw))) << "\n" if %w{b-defaults a-roundtrip c-structure}.include?(kase.seam)

    record_or_compare(kase, normalise(raw, kase.dir, tmp_dir), opts)
  end
end

def record_or_compare(kase, actual, opts)
  if !kase.golden? || opts[:update]
    return [ :missing, actual ] if !kase.golden? && !opts[:create] && !opts[:update]

    File.write(kase.golden_file, actual)
    return [ kase.golden? ? :updated : :created, nil ]
  end

  return [ :pass, nil ] if actual == kase.golden

  [ :fail, unified_diff(kase.golden, actual) ]
end

def unified_diff(expected, actual)
  Dir.mktmpdir do |d|
    File.write("#{d}/expected", expected)
    File.write("#{d}/actual",   actual)
    `diff -u --label expected --label actual #{d}/expected #{d}/actual`
  end
end

opts = {
  create:  ARGV.include?("--create"),
  update:  ARGV.include?("--update"),
  verbose: ARGV.include?("--verbose"),
}
only = ARGV.each_cons(2).find { |a, _| a == "--only" }&.last

bin = ENV["MTXCORE_BIN"] || File.join(ROOT_DIR, "src", "mkvtoolnix-core", "mkvtoolnix-core")

unless File.executable?(bin)
  abort "corpus: #{bin} is not executable.\n" \
        "Build it with \"rake apps:core\", or set MTXCORE_BIN to another implementation."
end

cases = Dir.glob("#{CORPUS_DIR}/cases/**/case.json").sort.map { |f| Case.new(File.dirname(f)) }
cases = cases.select { |c| c.name.include?(only) } if only

abort "corpus: no cases found" if cases.empty?

puts "corpus: #{cases.size} case(s) against #{bin.sub("#{ROOT_DIR}/", '')}"

counts = Hash.new(0)

cases.each do |kase|
  result, detail = run_case(kase, bin, opts)
  counts[result] += 1

  case result
  when :pass    then puts "  ok       #{kase.name}"
  when :created then puts "  created  #{kase.name}"
  when :updated then puts "  updated  #{kase.name}"
  when :missing
    puts "  MISSING  #{kase.name}  (no golden; re-run with --create)"
    puts detail.lines.map { |l| "             #{l}" }.join if opts[:verbose]
  else
    puts "  #{result.to_s.upcase.ljust(8)} #{kase.name}"
    puts detail.to_s.lines.map { |l| "             #{l}" }.join
  end
end

puts
summary = counts.map { |k, v| "#{v} #{k}" }.join(", ")
failed  = counts[:fail] + counts[:error] + counts[:missing]

if failed.zero?
  puts "corpus: #{summary}"
  exit 0
end

puts "corpus: #{summary}"
exit 1
