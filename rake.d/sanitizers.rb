require "etc"
require "fileutils"
require "json"
require "open3"
require "set"
require "tmpdir"

module Mtx
  module Sanitizers
    WORKTREE_ROOT = File.join(".cache", "sanitizers")
    STATE_FILE    = ".mtx-sanitizer-sync.json"

    MODES = {
      "asan" => {
        label: "ASan + UBSan",
        config: {
          "USE_ADDRSAN" => "yes",
          "USE_UBSAN"   => "yes",
          "USE_TSAN"    => "no",
        },
        env: lambda do |is_macos|
          asan_opts  = is_macos ? "detect_leaks=0:halt_on_error=1:symbolize=1" : "halt_on_error=1:symbolize=1"
          ubsan_opts = "print_stacktrace=1:halt_on_error=1"
          env = {
            "ASAN_OPTIONS"  => merge_sanitizer_opts(asan_opts, ENV["ASAN_OPTIONS"]),
            "UBSAN_OPTIONS" => merge_sanitizer_opts(ubsan_opts, ENV["UBSAN_OPTIONS"]),
          }
          env["MallocNanoZone"] = "0" if is_macos
          env
        end,
      },
      "tsan" => {
        label: "TSan",
        config: {
          "USE_ADDRSAN" => "no",
          "USE_UBSAN"   => "no",
          "USE_TSAN"    => "yes",
        },
        env: lambda do |is_macos|
          tsan_opts = "halt_on_error=1:second_deadlock_stack=1:atexit_sleep_ms=0"
          env = {
            "TSAN_OPTIONS" => merge_sanitizer_opts(tsan_opts, ENV["TSAN_OPTIONS"]),
          }
          env["MallocNanoZone"] = "0" if is_macos
          env
        end,
      },
    }.freeze

    def self.merge_sanitizer_opts(defaults, user_opts)
      return defaults if user_opts.nil? || user_opts.empty?

      "#{defaults}:#{user_opts}"
    end

    def self.run_mode(mode_name)
      fail "Already running inside a sanitizer worktree" if ENV["MTX_SANITIZER_WORKTREE"] == "1"

      spec = MODES[mode_name]
      fail "Unknown sanitizer mode: #{mode_name}" unless spec

      root   = $source_dir
      wt_dir = File.join(root, WORKTREE_ROOT, mode_name)

      puts "==> [#{spec[:label]}] Preparing worktree at #{WORKTREE_ROOT}/#{mode_name}"
      ensure_worktree(root, wt_dir)
      sync_submodules(root, wt_dir)
      sync_working_tree(root, wt_dir)
      sync_build_config(root, wt_dir, spec[:config])

      tasks = (ENV["SANITIZER_TASKS"] || "tests:fork").split
      jobs  = (ENV["SANITIZER_JOBS"] || Etc.nprocessors.to_s).to_i
      jobs  = 1 if jobs < 1

      is_macos = !$building_for[:macos].nil?
      env      = spec[:env].call(is_macos).merge("MTX_SANITIZER_WORKTREE" => "1")

      with_macos_test_home(is_macos, env) do |run_env|
        tasks.each do |task_name|
          puts "==> [#{spec[:label]}] Running rake -j#{jobs} #{task_name}"
          ok = Dir.chdir(wt_dir) do
            system(run_env, "rake", "-j#{jobs}", task_name)
          end
          fail "[#{spec[:label]}] rake #{task_name} failed" unless ok
        end

        run_fuzz =
          if ENV.key?("SANITIZER_FUZZ") && !ENV["SANITIZER_FUZZ"].empty?
            ENV["SANITIZER_FUZZ"] != "0"
          else
            ENV["SANITIZER_TASKS"].nil? || ENV["SANITIZER_TASKS"].empty?
          end
        run_rust_fuzzers(root, wt_dir, mode_name, spec, run_env) if run_fuzz
      end
    end

    def self.run_rust_fuzzers(root, wt_dir, mode_name, spec, run_env)
      unless system("cargo", "--version", out: File::NULL, err: File::NULL)
        fail "[#{spec[:label]}] cargo not found on PATH with SANITIZER_FUZZ=1" if ENV["SANITIZER_FUZZ"] == "1"

        warn "==> [#{spec[:label]}] Skipping Rust C++-driving fuzzers (cargo not found on PATH)"
        return
      end

      core_bin    = File.join(wt_dir, "src", "mkvtoolnix-core", "mkvtoolnix-core")
      harness_bin = File.join(wt_dir, "src", "model-harness", "model-harness")
      merge_bin   = File.join(wt_dir, "src", "mkvmerge")
      [core_bin, harness_bin, merge_bin].each do |bin|
        fail "[#{spec[:label]}] expected sanitizer binary missing: #{bin}" unless File.executable?(bin)
      end

      fuzz_cases = ENV["PROPTEST_CASES"]
      fuzz_cases = ENV["SANITIZER_FUZZ_CASES"] if fuzz_cases.nil? || fuzz_cases.empty?
      fuzz_cases = (mode_name == "tsan" ? "8" : "12") if fuzz_cases.nil? || fuzz_cases.empty?

      fuzz_env = run_env.merge(
        "MTXCORE_BIN"      => core_bin,
        "MTXHARNESS_BIN"   => harness_bin,
        "MKVMERGE_BIN"     => merge_bin,
        "MTX_STRICT_TESTS" => "1",
        "PROPTEST_CASES"   => fuzz_cases,
      )

      puts "==> [#{spec[:label]}] Running Rust C++-driving fuzzers & stress suites (PROPTEST_CASES=#{fuzz_cases})"
      ok = Dir.chdir(root) do
        system(fuzz_env,
               "cargo", "test", "-p", "mtx-tui",
               "--test", "core_fuzzer",
               "--test", "qt_differential_fuzzer",
               "--test", "core_measure_stress",
               "--", "--include-ignored") &&
          system(fuzz_env,
                 "cargo", "test", "-p", "mtx-tui",
                 "--test", "tui_fuzzer",
                 "tui_stage_live_core_invariants",
                 "--", "--include-ignored")
      end
      fail "[#{spec[:label]}] Rust C++-driving fuzzers failed" unless ok
    end

    def self.clean
      root     = $source_dir
      base_dir = File.join(root, WORKTREE_ROOT)

      MODES.each_key do |mode_name|
        wt_dir = File.join(base_dir, mode_name)
        next unless File.exist?(wt_dir)

        puts "==> Removing sanitizer worktree #{WORKTREE_ROOT}/#{mode_name}"
        system("git", "-C", root, "worktree", "remove", "--force", wt_dir)
        FileUtils.rm_rf(wt_dir) if File.exist?(wt_dir)
      end

      system("git", "-C", root, "worktree", "prune")
      FileUtils.rm_rf(base_dir) if File.exist?(base_dir)
      puts "==> Sanitizer worktrees cleaned."
    end

    def self.with_macos_test_home(is_macos, env)
      if is_macos && ENV["CFFIXED_USER_HOME"].to_s.empty?
        Dir.mktmpdir(".qttest-mkvtoolnix-san-") do |qt_home|
          yield env.merge("CFFIXED_USER_HOME" => qt_home)
        end
      else
        yield env
      end
    end

    def self.git_capture(dir, *args)
      out, err, status = Open3.capture3("git", "-C", dir, *args)
      fail "git #{args.join(' ')} failed in #{dir}: #{err.strip}" unless status.success?

      out
    end

    def self.git_run(dir, *args)
      out, err, status = Open3.capture3("git", "-C", dir, *args)
      fail "git #{args.join(' ')} failed in #{dir}: #{(err + out).strip}" unless status.success?
    end

    def self.git_ok?(dir, *args)
      _out, _err, status = Open3.capture3("git", "-C", dir, *args)
      status.success?
    end

    def self.submodule_paths(root)
      return [] unless File.exist?(File.join(root, ".gitmodules"))

      out = git_capture(root, "config", "--file", ".gitmodules", "--get-regexp", "^submodule\\..*\\.path$")
      out.lines.map { |line| line.strip.split(/\s+/, 2)[1] }.compact
    end

    def self.ensure_worktree(root, wt_dir)
      if File.exist?(File.join(wt_dir, ".git")) && git_ok?(wt_dir, "rev-parse", "--is-inside-work-tree")
        return
      end

      FileUtils.rm_rf(wt_dir) if File.exist?(wt_dir)
      git_run(root, "worktree", "prune")
      FileUtils.mkdir_p(File.dirname(wt_dir))
      git_run(root, "worktree", "add", "--quiet", "--detach", wt_dir, "HEAD")
    end

    def self.sync_submodules(root, wt_dir)
      submodule_paths(root).each do |subpath|
        src_sub = File.join(root, subpath)
        dst_sub = File.join(wt_dir, subpath)

        fail "Submodule #{subpath} is not initialized in main checkout" unless File.exist?(File.join(src_sub, ".git"))

        target_sha = git_capture(src_sub, "rev-parse", "HEAD").strip

        if File.exist?(File.join(dst_sub, ".git")) && git_ok?(dst_sub, "rev-parse", "HEAD")
          current_sha = git_capture(dst_sub, "rev-parse", "HEAD").strip
          next if current_sha == target_sha

          git_run(dst_sub, "fetch", "--quiet", src_sub, target_sha)
          git_run(dst_sub, "checkout", "--quiet", "--detach", "--force", target_sha)
        else
          FileUtils.rm_rf(dst_sub) if File.exist?(dst_sub)
          FileUtils.mkdir_p(File.dirname(dst_sub))
          git_run(root, "clone", "--quiet", "--shared", "--no-checkout", src_sub, dst_sub)
          git_run(dst_sub, "checkout", "--quiet", "--detach", target_sha)
        end
      end
    end

    def self.sync_working_tree(root, wt_dir)
      submods    = submodule_paths(root).to_set
      state_path = File.join(wt_dir, STATE_FILE)
      prev_state = File.exist?(state_path) ? JSON.parse(File.read(state_path)) : {}
      prev_head  = prev_state["head"] || git_capture(wt_dir, "rev-parse", "HEAD").strip
      prev_dirty = Array(prev_state["dirty_paths"]).to_set
      cur_head   = git_capture(root, "rev-parse", "HEAD").strip

      tracked_dirty = git_capture(root, "diff", "--name-only", "--no-renames", "-z", "HEAD").split("\0")
      untracked     = git_capture(root, "ls-files", "-z", "--others", "--exclude-standard").split("\0")
      cur_dirty     = (tracked_dirty + untracked).reject { |p| p.empty? || submod_path?(p, submods) }.to_set

      candidates = Set.new
      candidates.merge(prev_dirty)
      candidates.merge(cur_dirty)

      if prev_head && prev_head != cur_head
        if git_ok?(root, "cat-file", "-e", "#{prev_head}^{commit}")
          committed_diff = git_capture(root, "diff", "--name-only", "--no-renames", "-z", prev_head, cur_head).split("\0")
          candidates.merge(committed_diff)
        else
          # Previous HEAD was pruned/rebased away: compare all tracked files.
          all_tracked = git_capture(root, "ls-files", "-z").split("\0")
          candidates.merge(all_tracked)
        end
      end

      updated = 0
      removed = 0

      candidates.each do |rel_path|
        next if rel_path.empty? || submod_path?(rel_path, submods)

        src = File.join(root, rel_path)
        dst = File.join(wt_dir, rel_path)

        if !File.exist?(src) && !File.symlink?(src)
          if File.exist?(dst) || File.symlink?(dst)
            FileUtils.rm_f(dst)
            removed += 1
          end
        elsif File.symlink?(src)
          target = File.readlink(src)
          if !File.symlink?(dst) || File.readlink(dst) != target
            FileUtils.mkdir_p(File.dirname(dst))
            FileUtils.rm_f(dst)
            File.symlink(target, dst)
            updated += 1
          end
        elsif File.file?(src)
          if copy_if_changed(src, dst)
            updated += 1
          end
        end
      end

      if prev_head != cur_head
        git_run(wt_dir, "update-ref", "--no-deref", "HEAD", cur_head)
        git_run(wt_dir, "read-tree", cur_head)
      end

      new_state = JSON.pretty_generate({
        "head"        => cur_head,
        "dirty_paths" => cur_dirty.to_a.sort,
      }) + "\n"
      write_if_changed(state_path, new_state)

      if updated > 0 || removed > 0
        puts "    synced #{updated} updated, #{removed} removed file(s) from working tree"
      end
    end

    def self.submod_path?(rel_path, submods)
      submods.any? { |s| rel_path == s || rel_path.start_with?("#{s}/") }
    end

    def self.copy_if_changed(src, dst)
      src_stat = File.stat(src)
      if File.file?(dst) && !File.symlink?(dst)
        dst_stat = File.stat(dst)
        if src_stat.size == dst_stat.size &&
           (src_stat.mode & 0o111) == (dst_stat.mode & 0o111) &&
           FileUtils.compare_file(src, dst)
          return false
        end
      end

      FileUtils.mkdir_p(File.dirname(dst))
      FileUtils.rm_f(dst) if File.symlink?(dst)
      FileUtils.cp(src, dst)
      File.chmod(src_stat.mode & 0o777, dst)
      true
    end

    def self.write_if_changed(path, content)
      return false if File.file?(path) && File.binread(path) == content

      FileUtils.mkdir_p(File.dirname(path))
      File.binwrite(path, content)
      true
    end

    def self.sync_build_config(root, wt_dir, overrides)
      %w[build-config config.h].each do |fname|
        src = File.join(root, fname)
        fail "#{fname} not found in main checkout; run ./configure first" unless File.exist?(src)

        copy_if_changed(src, File.join(wt_dir, fname))
      end

      base_local = File.join(root, "build-config.local")
      lines      = []
      lines << File.read(base_local).rstrip if File.exist?(base_local)

      extra_cflags = c(:EXTRA_CFLAGS).to_s.strip
      extra_cflags = extra_cflags.empty? ? "-g1" : "#{extra_cflags} -g1" unless /(?:^|\s)-g/.match?(extra_cflags)

      lines << "# Managed by rake.d/sanitizers.rb"
      overrides.each { |k, v| lines << "#{k} = #{v}" }
      lines << "OPTIMIZATION_LEVEL = 1"
      lines << "EXTRA_CFLAGS = #{extra_cflags}"

      local_path   = File.join(wt_dir, "build-config.local")
      existed      = File.exist?(local_path)
      if write_if_changed(local_path, lines.join("\n") + "\n") && existed
        puts "    build-config.local changed; cleaning stale sanitizer build artifacts"
        Dir.chdir(wt_dir) { system("rake", "clean") }
      end
    end
  end
end
