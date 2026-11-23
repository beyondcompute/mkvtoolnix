module Mtx::SourceTests
  def self.collect_header_files
    ui_file_names        = FileList["src/**/*.ui"]
    ui_header_file_names = ui_file_names.collect { |file_name| file_name.ext 'h' }.to_a
    header_file_names    = FileList["src/**/*.h"].to_a.sort.reject do |file_name|
      # Produced by the build from the current version rather than maintained
      # as source. It may be present in an incremental tree, but there is
      # nothing in the repository for this test to enforce on it.
      File.expand_path(file_name) == File.expand_path($version_header_name)
    end

    header_file_names - ui_header_file_names
  end

  def self.expected_guard_name file_name
    "MTX_" + file_name.
      gsub(%r{.*src/}, '').
      gsub(%r{[/.]}, '_').
      upcase
  end

  def self.test_include_guard_for_file file_name, lines
    # The tree migrated to the simpler, compiler-supported form years ago.
    # Keep validating legacy guards for headers that still use one, but do not
    # report a correct `#pragma once` as an unprotected header.
    return true if lines.any? { |line| %r{^#pragma once\s*$}.match?(line) }

    guard_line_idx = (0...lines.size).select { |idx| %r{^#ifndef +MTX_}.match(lines[idx]) }[0]

    if !guard_line_idx
      puts "#{file_name}:1: error: no #pragma once or include guard found"
      return false
    end

    ok            = true
    guard_line    = lines[guard_line_idx].chomp
    guard_name    = guard_line.gsub(%r{^#ifndef +}, '').gsub(%r{ .*}, '')
    expected_name = self.expected_guard_name file_name

    if guard_name != expected_name
      puts "#{file_name}:#{guard_line_idx + 1}: error: wrong guard name: #{guard_name}; should be: #{expected_name}"
      ok = false
    end

    guard_def_line    = lines[guard_line_idx + 1].chomp
    expected_def_line = "#define #{expected_name}"

    if guard_def_line != expected_def_line
      puts "#{file_name}:#{guard_line_idx + 2}: error: guard definition line wrong or not found; should be: #{expected_def_line}"
      ok = false
    end

    guard_end_line  = lines.last
    expected_end_re = "^\\#endif \\s+ // \\s+ #{expected_name} $"

    if !%r(#{expected_end_re})x.match(guard_end_line)
      puts "#{file_name}:#{lines.size}: error: guard end line wrong or not found; should match RE: #{expected_end_re}"
      ok = false
    end

    ok
  end

  def self.test_include_guards
    file_names = self.collect_header_files
    content    = read_files file_names
    ok         = true

    file_names.each do |file_name|
      if !self.test_include_guard_for_file(file_name, content[file_name])
        ok = false
      end
    end

    exit 1 if !ok
  end

  UPSTREAM_TEST_TASKS = %w[tests:products tests:unit tests:run_unit].freeze

  # Enforce two-way sync between fork `tests:*` Rake tasks and `justfile`
  # so new Rake suites cannot silently miss the repertoire and renamed tasks
  # cannot leave dead `just` recipes behind.
  def self.test_justfile_repertoire
    justfile_path = File.join($source_dir, "justfile")
    if !File.exist?(justfile_path)
      puts "#{justfile_path}: error: justfile is missing"
      exit 1
    end

    justfile = File.read(justfile_path)
    ok       = true

    fork_test_tasks = Rake::Task.tasks
      .map(&:name)
      .select { |name| name.start_with?("tests:") }
      .reject { |name| UPSTREAM_TEST_TASKS.include?(name) }
      .sort

    fork_test_tasks.each do |task_name|
      next if justfile.match?(%r{\brake\s+[^\n#]*\b#{Regexp.escape(task_name)}\b})

      puts "justfile: error: fork Rake task '#{task_name}' is not exposed in justfile"
      ok = false
    end

    justfile.each_line.with_index(1) do |line, lineno|
      stripped = line.sub(%r{#.*$}, "")
      stripped.scan(%r{\brake\s+([^&\n;|]+)}) do |(args)|
        args.split.each do |token|
          next if token.start_with?("-", "{")
          next if Rake::Task.task_defined?(token)

          puts "justfile:#{lineno}: error: references unknown Rake task '#{token}'"
          ok = false
        end
      end
    end

    exit 1 if !ok
  end
end
