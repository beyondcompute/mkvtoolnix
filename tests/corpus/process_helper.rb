# frozen_string_literal: true

require "open3"

# Bounded subprocess capture with process-group teardown on timeout or unwind.
module MtxTestProcess
  class TimeoutError < StandardError; end

  def self.capture_bounded(env, *cmd, timeout: 60, chdir: nil)
    run_env = env || {}

    use_pgroup = !Gem.win_platform?
    opts = {}
    opts[:pgroup] = true if use_pgroup
    opts[:chdir] = chdir if chdir

    stdin = stdout = stderr = wait_thr = nil
    out_thread = err_thread = nil
    out = +"".b
    err = +"".b

    stdin, stdout, stderr, wait_thr = Open3.popen3(run_env, *cmd, **opts)
    stdin.close
    stdout.binmode
    stderr.binmode

    out_thread = Thread.new { out = stdout.read.to_s }
    err_thread = Thread.new { err = stderr.read.to_s }

    if wait_thr.join(timeout).nil?
      terminate_group(wait_thr, use_pgroup)
      out_thread.join(1)
      err_thread.join(1)
      raise TimeoutError, "command timed out after #{timeout}s: #{cmd.join(' ')}"
    end

    out_thread.join(1)
    err_thread.join(1)
    [ out, err, wait_thr.value ]
  ensure
    if wait_thr&.alive?
      kill_signal(wait_thr.pid, "KILL", use_pgroup)
      wait_thr.join(2)
    end
    [ stdin, stdout, stderr ].each do |io|
      io.close if io && !io.closed?
    end
    out_thread&.join(1)
    err_thread&.join(1)
  end

  def self.terminate_group(wait_thr, use_pgroup)
    kill_signal(wait_thr.pid, "TERM", use_pgroup)
    return if wait_thr.join(1)

    kill_signal(wait_thr.pid, "KILL", use_pgroup)
    wait_thr.join(2)
  end

  def self.kill_signal(pid, signal, use_pgroup)
    Process.kill(signal, use_pgroup ? -pid : pid)
  rescue Errno::ESRCH, Errno::EINVAL
    # Already exited or unsupported signal target.
  end
  private_class_method :terminate_group, :kill_signal
end
