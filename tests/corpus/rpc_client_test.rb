require "rbconfig"
require "tmpdir"
require_relative "rpc_client"
require_relative "process_helper"

def assert_error(type)
  yield
rescue type
  return
else
  raise "expected #{type}"
end

def fake_client(code, timeout: 0.8, shutdown_timeout: 1)
  Dir.mktmpdir("mtx-rpc-driver-") do |cwd|
    client = Client.new([RbConfig.ruby, "-rjson", "-e", code], cwd,
                        timeout: timeout, shutdown_timeout: shutdown_timeout)
    yield client
  ensure
    client.close if client
  end
end

["Content-Len", "Content-Length: 5\r\n\r\n{"].each do |partial|
  fake_client("STDOUT.sync = true; print #{partial.dump}; STDIN.read") do |client|
    assert_error(Client::Timeout) { client.read_message }
  end
  fake_client("print #{partial.dump}") do |client|
    begin
      client.read_message
    rescue Client::ProtocolError => error
      raise unless error.message == "truncated RPC frame"
    else
      raise "EOF turned a partial reply into a complete frame"
    end
  end
end

noisy_client = fake_client(<<~'CHILD') do |client|
  emit = ->(message) do
    payload = JSON.generate(message)
    STDOUT.write("Content-Length: #{payload.bytesize}\r\n\r\n#{payload}")
    STDOUT.flush
  end
  STDERR.write("x" * (512 * 1024) + "end of stderr")
  2.times do |index|
    length = STDIN.readline.split(":").last.to_i
    STDIN.readline
    request = JSON.parse(STDIN.read(length))
    emit.call({"method" => "progress", "params" => {"sequence" => index + 1}})
    emit.call({"id" => request["id"], "result" => true})
  end
  STDIN.read
CHILD
  2.times { raise "missing reply" unless client.result("test") }
  2.times do |index|
    value = client.wait_for_notification("progress").fetch("params").fetch("sequence")
    raise "notification was lost or returned twice: #{value}" unless value == index + 1
  end
  client
end
tail = noisy_client.stderr_tail
raise "stderr was not bounded or drained" unless tail.end_with?("end of stderr") && tail.bytesize <= Client::STDERR_TAIL_SIZE

assert_error(Client::ProtocolError) do
  fake_client("exit 7") { |_| }
end

fake_client("sleep 0.5", timeout: 0.1) do |client|
  assert_error(Client::Timeout) { client.write_raw("x" * (2 * 1024 * 1024)) }
end

assert_error(Client::Timeout) do
  fake_client("sleep 30", shutdown_timeout: 0.2) { |_| }
end

big_out, big_err, big_status = MtxTestProcess.capture_bounded(
  {}, RbConfig.ruby, "-e", 'STDOUT.write("o" * 200_000); STDERR.write("e" * 200_000)', timeout: 5
)
raise "capture_bounded failed on large pipes" unless big_status.success? && big_out.bytesize == 200_000 && big_err.bytesize == 200_000

Dir.mktmpdir("mtx-proc-timeout-") do |dir|
  pid_file = File.join(dir, "grandchild.pid")
  code = <<~'RUBY'
    pid_file = ARGV[0]
    grandchild = spawn(RbConfig.ruby, "-e", "sleep 30")
    File.write(pid_file, grandchild.to_s)
    Process.wait(grandchild)
  RUBY
  assert_error(MtxTestProcess::TimeoutError) do
    MtxTestProcess.capture_bounded({}, RbConfig.ruby, "-e", code, pid_file, timeout: 0.3)
  end
  deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + 2.0
  raise "grandchild pid file was not written" unless File.exist?(pid_file)
  grandchild_pid = Integer(File.read(pid_file).strip, 10)
  loop do
    begin
      Process.kill(0, grandchild_pid)
    rescue Errno::ESRCH
      break
    end
    raise "timed-out process group left grandchild #{grandchild_pid} alive" if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline
    sleep 0.02
  end
end

puts "rpc driver: partial frames, notification order, stderr, child exits and bounded capture passed"
