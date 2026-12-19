#!/usr/bin/env ruby
# frozen_string_literal: true

# Checks what `mkvmerge --identify` reports about a track's bit depth.
#
# The rest of the corpus fakes identification on purpose -- `fake-mkvmerge`
# serves canned JSON so that a scenario about the *core* cannot fail because a
# demuxer changed. This suite is the opposite: it runs the real mkvmerge,
# because the thing under test is the identification itself.
#
# Why the fixtures are checked in when everything else here is generated: a WAV
# or an SRT can be written from ten lines of Ruby, and an H.264 bitstream cannot
# be written without an encoder. Each is a single 16x16 frame, under 4 KB.

require "json"
require "fileutils"
require "tmpdir"
require_relative "process_helper"

CORPUS_DIR = File.dirname(File.absolute_path(__FILE__))
ROOT       = File.expand_path("../..", CORPUS_DIR)
MKVMERGE   = File.join(ROOT, "src", "mkvmerge")

$failures = 0

def expect(condition, message)
  raise message unless condition
end

def scenario(name)
  Dir.mktmpdir("mtx-identification-") do |tmp_dir|
    yield tmp_dir
    puts "  ok       #{name}"
  end
rescue StandardError => e
  puts "  FAIL     #{name}"
  puts "           #{e.message}"
  $failures += 1
end

def fixture(name)
  path = File.join(CORPUS_DIR, "fixtures", name)
  raise "no fixture named #{name}" unless File.exist?(path)
  path
end

def identify(path)
  output, _, status = MtxTestProcess.capture_bounded({}, MKVMERGE, "-J", path, timeout: 30)
  raise "mkvmerge could not identify #{File.basename(path)}" unless status.success?
  JSON.parse(output)
end

# The property under test, or nil when it is absent -- which is a meaningful
# answer rather than a missing one. See the "absent" scenario below.
def bit_depth_of(path, track = 0)
  identify(path)["tracks"][track]["properties"]["video_bit_depth"]
end

# Remuxed with mkvmerge rather than checked in, so the Matroska path is exercised
# against a file this tree produced.
def remux(tmp_dir, source, name)
  target = File.join(tmp_dir, name)
  _, _, status = MtxTestProcess.capture_bounded({}, MKVMERGE, "-q", "-o", target, source, timeout: 30)
  raise("mkvmerge could not remux #{File.basename(source)}") unless status.success?
  target
end

abort "identification: mkvmerge is not built (rake apps:mkvmerge)" unless File.executable?(MKVMERGE)

# ---------------------------------------------------------------------------

scenario "an elementary stream reports the bit depth its SPS carries" do |_tmp_dir|
  expect(bit_depth_of(fixture("bitdepth-avc-8.h264")) == 8, "expected 8 bit for the high profile stream")
  expect(bit_depth_of(fixture("bitdepth-avc-10.h264")) == 10, "expected 10 bit for the high10 profile stream")
  expect(bit_depth_of(fixture("bitdepth-hevc-10.hevc")) == 10, "expected 10 bit for the HEVC stream")
end

scenario "the bit depth survives being put in a Matroska file" do |tmp_dir|
  # The case the change exists for. Matroska has somewhere to record this --
  # Colour/BitsPerChannel -- but few muxers write it, so identifying a track out
  # of a container has to read the SPS out of the codec private data instead.
  { "bitdepth-avc-8.h264"    => 8,
    "bitdepth-avc-10.h264"   => 10,
    "bitdepth-hevc-10.hevc"  => 10 }.each do |name, expected|
    remuxed = remux(tmp_dir, fixture(name), "#{File.basename(name, '.*')}.mkv")
    actual  = bit_depth_of(remuxed)
    expect(actual == expected, "#{name} in Matroska: expected #{expected}, got #{actual.inspect}")
  end
end

scenario "the bit depth survives being put in an MP4 file" do |_tmp_dir|
  # A separate reader with its own identification path, and its own way of
  # storing the configuration record.
  expect(bit_depth_of(fixture("bitdepth-avc-10.mp4")) == 10, "expected 10 bit for AVC in MP4")
  expect(bit_depth_of(fixture("bitdepth-hevc-10.mp4")) == 10, "expected 10 bit for HEVC in MP4")
end

scenario "HEVC needs its VPS parsed before the SPS means anything" do |tmp_dir|
  # Guards a specific mistake rather than a general rule. mtx::hevc::parse_sps
  # takes the VPS list and, given an empty one, returns a zeroed sps_info_t
  # instead of an error -- which reads as a bit depth of exactly 8. A 10 bit
  # HEVC stream is the only input that tells the two apart, so an 8 bit case
  # here would pass against the bug.
  remuxed = remux(tmp_dir, fixture("bitdepth-hevc-10.hevc"), "hevc.mkv")
  expect(bit_depth_of(remuxed) == 10, "10 bit HEVC read as 8: the VPS list was not parsed first")
end

scenario "a track with no bit depth in its bitstream reports none" do |tmp_dir|
  # Absent, not assumed. AC-3 and friends have no PCM word length in the
  # bitstream at all, and reporting a plausible 8 or 16 would be inventing one.
  wav = File.join(tmp_dir, "silence.wav")
  File.binwrite(wav, [ "RIFF", 36 + 19200, "WAVEfmt ", 16, 1, 2, 48_000, 192_000, 4, 16, "data", 19_200 ]
                       .pack("a4Va8VvvVVvva4V") + ("\0" * 19_200))

  properties = identify(wav)["tracks"][0]["properties"]
  expect(!properties.key?("video_bit_depth"), "an audio track reported #{properties['video_bit_depth'].inspect}")
end

def validate_schema_keys(value, schema_node, path)
  return unless schema_node.is_a?(Hash)

  case value
  when Hash
    if schema_node["additionalProperties"] == false
      allowed  = (schema_node["properties"] || {}).keys
      patterns = (schema_node["patternProperties"] || {}).keys.map { |re| Regexp.new(re) }
      unlisted = value.keys.reject { |k| allowed.include?(k) || patterns.any? { |re| re.match?(k) } }
      expect(unlisted.empty?, "#{path}: unlisted key(s) #{unlisted.inspect} violate additionalProperties: false")
    end

    props    = schema_node["properties"] || {}
    patterns = (schema_node["patternProperties"] || {}).transform_keys { |re| Regexp.new(re) }
    value.each do |key, child|
      child_schema = props[key] || patterns.find { |re, _| re.match?(key) }&.last
      validate_schema_keys(child, child_schema, "#{path}.#{key}") if child_schema
    end
  when Array
    item_schema = schema_node["items"]
    return unless item_schema.is_a?(Hash)

    value.each_with_index { |elem, idx| validate_schema_keys(elem, item_schema, "#{path}[#{idx}]") }
  end
end

scenario "the schema is versioned in step with the properties it describes" do |tmp_dir|
  # The mistake this catches: adding a property and forgetting the schema. Every
  # track property block is `additionalProperties: false`, so an unlisted key
  # makes mkvmerge's own output invalid against its own published schema.
  version = File.read(File.join(ROOT, "src", "merge", "id_result.h"))[/ID_JSON_FORMAT_VERSION\s*=\s*(\d+)/, 1]
  expect(version, "could not read ID_JSON_FORMAT_VERSION")

  schema_path = File.join(ROOT, "doc", "json-schema", "mkvmerge-identification-output-schema-v#{version}.json")
  expect(File.exist?(schema_path), "no schema file for format version #{version}")

  schema     = JSON.parse(File.read(schema_path))
  properties = schema["properties"]["tracks"]["items"]["properties"]["properties"]["properties"]
  expect(properties.key?("video_bit_depth"), "the schema for v#{version} does not describe video_bit_depth")

  wav = File.join(tmp_dir, "schema-audio.wav")
  File.binwrite(wav, [ "RIFF", 36 + 4800, "WAVEfmt ", 16, 1, 2, 48_000, 192_000, 4, 16, "data", 4_800 ]
                       .pack("a4Va8VvvVVvva4V") + ("\0" * 4_800))
  mkv = remux(tmp_dir, fixture("bitdepth-avc-10.h264"), "schema-avc-10.mkv")

  samples = [
    fixture("bitdepth-avc-8.h264"),
    fixture("bitdepth-avc-10.h264"),
    fixture("bitdepth-hevc-10.hevc"),
    fixture("bitdepth-avc-10.mp4"),
    fixture("bitdepth-hevc-10.mp4"),
    mkv,
    wav,
  ]
  samples.each do |sample|
    identified = identify(sample)
    reported   = identified["identification_format_version"]
    expect(reported == version.to_i, "#{File.basename(sample)}: mkvmerge reports format version #{reported}, header says #{version}")
    validate_schema_keys(identified, schema, File.basename(sample))
  end
end

# ---------------------------------------------------------------------------

if $failures.zero?
  puts "identification: bit depth is reported wherever the bitstream carries it"
else
  puts "identification: #{$failures} scenario(s) failed"
  exit 1
end
