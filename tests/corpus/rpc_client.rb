require "io/wait"
require "json"
require "open3"

# A standalone client for the public protocol exercised by the Ruby corpus.
class Client
  class ProtocolError < StandardError; end
  class ConnectionClosed < ProtocolError; end
  class Timeout < ProtocolError; end

  READ_TIMEOUT = 20
  SHUTDOWN_TIMEOUT = 5
  MAXIMUM_MESSAGE = 64 * 1024 * 1024
  STDERR_TAIL_SIZE = 16 * 1024

  attr_reader :notifications, :stderr_tail

  def initialize(command, cwd, env = {}, timeout: READ_TIMEOUT, shutdown_timeout: SHUTDOWN_TIMEOUT)
    @process_group = !Gem.win_platform?
    options = { chdir: cwd }
    options[:pgroup] = true if @process_group
    @stdin, @stdout, @stderr, @process = Open3.popen3(env, *command, **options)
    @stdin.binmode
    @stdout.binmode
    @stderr.binmode
    @timeout = timeout
    @shutdown_timeout = shutdown_timeout
    @buffer = "".b
    @stderr_tail = "".b
    @notifications = []
    @next_id = 0
    @stderr_reader = Thread.new do
      loop do
        tail = @stderr_tail + @stderr.readpartial(4096)
        @stderr_tail = tail.byteslice(-STDERR_TAIL_SIZE, STDERR_TAIL_SIZE) || tail
      end
    rescue EOFError, IOError
      # The process exited or teardown closed the pipe.
    end
  end

  def read_message(deadline = deadline_for_request)
    remaining(deadline)
    headers = {}
    frame_started = false
    loop do
      line = read_line(deadline).strip
      frame_started = true
      break if line.empty?

      name, value = line.split(":", 2)
      raise ProtocolError, "invalid header #{line.inspect}" unless value

      headers[name.strip.downcase] = value.strip
    end

    length = Integer(headers.fetch("content-length"), 10)
    raise ProtocolError, "invalid Content-Length #{length}" unless length.between?(0, MAXIMUM_MESSAGE)

    fill(deadline) while @buffer.bytesize < length
    message = JSON.parse(@buffer.slice!(0, length))
    raise ProtocolError, "expected an RPC object" unless message.is_a?(Hash)

    message
  rescue ConnectionClosed
    raise ProtocolError, "truncated RPC frame" if frame_started || !@buffer.empty?

    raise
  rescue ArgumentError, KeyError, JSON::ParserError => error
    raise ProtocolError, "invalid RPC frame: #{error.message}"
  end

  def notify(method, params = {})
    write({ "jsonrpc" => "2.0", "method" => method, "params" => params })
  end

  def call(method, params = {})
    deadline = deadline_for_request
    id = (@next_id += 1)
    write({ "jsonrpc" => "2.0", "id" => id, "method" => method, "params" => params }, deadline)

    loop do
      message = read_message(deadline)
      if message.key?("id")
        raise ProtocolError, "reply id #{message['id'].inspect} for request #{id}" unless message["id"] == id

        return message
      end

      queue_notification(message)
    end
  end

  def wait_for_notification(method)
    deadline = deadline_for_request
    matching = ->(message) { message["method"] == method && (!block_given? || yield(message["params"])) }
    index = @notifications.index(&matching)
    return @notifications.delete_at(index) if index

    loop do
      message = read_message(deadline)
      raise ProtocolError, "unexpected reply while waiting for #{method}: #{message.inspect}" if message.key?("id")
      return message if matching.call(message)

      queue_notification(message)
    end
  end

  def result(method, params = {})
    reply = call(method, params)
    raise ProtocolError, "#{method} failed: #{reply['error'].inspect}" if reply["error"]
    raise ProtocolError, "#{method} reply omitted result" unless reply.key?("result")

    reply["result"]
  end

  def write(message, deadline = deadline_for_request)
    payload = JSON.generate(message)
    write_raw("Content-Length: #{payload.bytesize}\r\n\r\n#{payload}", deadline)
  end

  def write_raw(bytes, deadline = deadline_for_request)
    offset = 0
    while offset < bytes.bytesize
      remaining(deadline)
      written = @stdin.write_nonblock(bytes.byteslice(offset..), exception: false)
      if written == :wait_writable
        raise Timeout, "timed out writing to the server" unless @stdin.wait_writable(remaining(deadline))
      else
        offset += written
      end
    end
  end

  def close
    @stdin.close unless @stdin.closed?
    unless @process.join(@shutdown_timeout)
      begin
        Process.kill("KILL", @process_group ? -@process.pid : @process.pid)
      rescue Errno::ESRCH
        # It exited just after the deadline.
      end
      @process.join(@shutdown_timeout)
      raise Timeout, "the server did not exit within #{@shutdown_timeout}s after stdin closed"
    end

    status = @process.value
    raise ProtocolError, "server exited unsuccessfully (#{status})" unless status.success?
  ensure
    @stdout.close
    @stderr_reader.join(@shutdown_timeout)
    @stderr.close
  end

  private

  def deadline_for_request
    Process.clock_gettime(Process::CLOCK_MONOTONIC) + @timeout
  end

  def remaining(deadline)
    seconds = deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC)
    raise Timeout, "the RPC deadline expired" unless seconds.positive?

    seconds
  end

  def fill(deadline)
    loop do
      remaining(deadline)
      chunk = @stdout.read_nonblock(4096, exception: false)
      case chunk
      when :wait_readable
        raise Timeout, "the server stopped answering" unless @stdout.wait_readable(remaining(deadline))
      when nil
        raise ConnectionClosed, "the server closed the connection"
      else
        @buffer << chunk
        return
      end
    end
  end

  def read_line(deadline)
    until (newline = @buffer.index("\n"))
      fill(deadline)
    end
    @buffer.slice!(0, newline + 1)
  end

  def queue_notification(message)
    raise ProtocolError, "a notification with no method: #{message.inspect}" unless message["method"]

    @notifications << message
  end
end
