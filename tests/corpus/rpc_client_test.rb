require "rbconfig"
require "tmpdir"
require_relative "rpc_client"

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

puts "rpc driver: partial frames, notification order, stderr and child exits passed"
