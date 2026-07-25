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

  def golden_file = File.join(@dir, "expected.argv")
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

def run_case(kase, bin, opts)
  Dir.mktmpdir("mtx-corpus-") do |tmp_dir|
    config = File.join(tmp_dir, "input.mtxcfg")
    File.write(config, expand(File.read(File.join(kase.dir, "input.mtxcfg")), kase.dir, tmp_dir))

    env = {
      # Hermeticity: the configuration file and every QStandardPaths location
      # must live inside this run, or cases contaminate each other.
      "MKVTOOLNIX_GUI_CONFIG_FILE" => File.join(CORPUS_DIR, "profiles", kase.profile),
      "MTXCORE_TEST_MODE"          => "1",
      "HOME"                       => tmp_dir,
    }

    cmd = [ bin, "argv", config ]
    puts "  $ #{cmd.join(' ')}" if opts[:verbose]

    stdout, stderr, status = Open3.capture3(env, *cmd)

    unless status.success?
      return [ :error, "exit status #{status.exitstatus}\n#{stderr.lines.reject { |l| l =~ /^(Cache::|FileIdentifier::|language derivation|potential matches|derived language|testing for|saveTextToFile)/ }.join}" ]
    end

    actual = normalise(stdout, kase.dir, tmp_dir)

    if !kase.golden? || opts[:update]
      return [ :missing, actual ] if !kase.golden? && !opts[:create] && !opts[:update]

      File.write(kase.golden_file, actual)
      return [ kase.golden? ? :updated : :created, nil ]
    end

    return [ :pass, nil ] if actual == kase.golden

    [ :fail, unified_diff(kase.golden, actual) ]
  end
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
