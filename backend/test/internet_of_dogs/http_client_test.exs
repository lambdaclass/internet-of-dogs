defmodule InternetOfDogs.HttpClientTest do
  @moduledoc """
  `InternetOfDogs.HttpClient` through OTP's real `:httpc`, against a raw
  `:gen_tcp` server on 127.0.0.1: what goes on the wire, what comes back,
  and the delivery policy (no redirects, no cookies, transport errors and
  timeouts as readable errors). The original Gleam backend had no unit
  test for its HTTP client; these pin the behaviour documented in
  `InternetOfDogs.HttpClient`.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.HttpClient

  # A server that answers one connection per response, then closes it.
  # Every request is sent to the test process as
  # `{:request, request_line, headers, body}` (header names lowercased).
  defp serve(responses) do
    {:ok, listen} =
      :gen_tcp.listen(0, [:binary, active: false, packet: :raw, ip: {127, 0, 0, 1}])

    {:ok, port} = :inet.port(listen)
    test = self()

    spawn_link(fn ->
      Enum.each(responses, &answer(listen, test, &1))
      :gen_tcp.close(listen)
    end)

    port
  end

  defp answer(listen, test, response) do
    with {:ok, socket} <- :gen_tcp.accept(listen, 5000) do
      # `:close` hangs up without reading (for clients that do not speak
      # HTTP); otherwise the request is read and reported first.
      with true <- response != :close,
           {:ok, {request_line, headers, body}} <- read_request(socket) do
        send(test, {:request, request_line, headers, body})

        case response do
          :hang -> Process.sleep(1000)
          raw -> :gen_tcp.send(socket, raw)
        end
      end

      :gen_tcp.close(socket)
    end
  end

  defp read_request(socket, buffer \\ "") do
    case :binary.split(buffer, "\r\n\r\n") do
      [head, rest] ->
        [request_line | header_lines] = String.split(head, "\r\n")

        headers =
          for line <- header_lines do
            [name, value] = String.split(line, ":", parts: 2)
            {String.downcase(name), String.trim(value)}
          end

        length =
          case List.keyfind(headers, "content-length", 0) do
            {_, value} -> String.to_integer(value)
            nil -> 0
          end

        with {:ok, body} <- read_body(socket, rest, length),
             do: {:ok, {request_line, headers, body}}

      [_incomplete] ->
        with {:ok, data} <- :gen_tcp.recv(socket, 0, 5000),
             do: read_request(socket, buffer <> data)
    end
  end

  defp read_body(_socket, body, length) when byte_size(body) >= length, do: {:ok, body}

  defp read_body(socket, body, length) do
    with {:ok, data} <- :gen_tcp.recv(socket, 0, 5000),
         do: read_body(socket, body <> data, length)
  end

  defp response(status_line, headers, body \\ "") do
    header_lines =
      Enum.map_join(
        headers ++ [{"Content-Length", byte_size(body)}, {"Connection", "close"}],
        fn {name, value} -> "#{name}: #{value}\r\n" end
      )

    "HTTP/1.1 " <> status_line <> "\r\n" <> header_lines <> "\r\n" <> body
  end

  defp request(port, path \\ "/hook") do
    %{
      url: "http://127.0.0.1:#{port}#{path}",
      headers: [{"x-internet-of-dogs-event", "alert"}, {"idempotency-key", "abc"}],
      content_type: "application/json",
      body: ~s({"event":"alert"})
    }
  end

  test "posts the body and headers, and returns status, lowercase headers and body" do
    port =
      serve([response("201 Created", [{"Retry-After", "5"}, {"X-Custom", "Mixed Case"}], "ok")])

    assert {:ok, response} = HttpClient.send(request(port), 5000)
    assert response.status == 201
    assert response.body == "ok"
    assert HttpClient.header(response, "retry-after") == {:ok, "5"}
    assert HttpClient.header(response, "x-custom") == {:ok, "Mixed Case"}
    assert HttpClient.header(response, "X-Custom") == :error
    assert HttpClient.body_excerpt(response) == "ok"

    assert_receive {:request, "POST /hook HTTP/1.1", headers, ~s({"event":"alert"})}
    assert {"content-type", "application/json"} in headers
    assert {"x-internet-of-dogs-event", "alert"} in headers
    assert {"idempotency-key", "abc"} in headers
  end

  test "redirects are returned, never followed" do
    port =
      serve([
        response("302 Found", [{"Location", "http://127.0.0.1:1/internal"}]),
        response("200 OK", [])
      ])

    assert {:ok, %{status: 302}} = HttpClient.send(request(port), 5000)
    assert_receive {:request, "POST /hook HTTP/1.1", _, _}
    refute_receive {:request, _, _, _}, 200
  end

  test "a 503 with Retry-After is returned as it is and never resent" do
    # Left to itself, httpc waits out a short Retry-After and sends the
    # request again, and reports a long one as a timeout.
    for retry_after <- ["0", "3600"] do
      busy = response("503 Service Unavailable", [{"Retry-After", retry_after}], "busy")
      port = serve([busy, response("200 OK", [])])

      assert {:ok, response} = HttpClient.send(request(port), 1000)
      assert response.status == 503
      assert HttpClient.header(response, "retry-after") == {:ok, retry_after}
      assert_receive {:request, "POST /hook HTTP/1.1", _, _}
      refute_receive {:request, _, _, _}, 300
    end
  end

  test "receivers cannot set cookies on later deliveries" do
    cookie = [{"Set-Cookie", "session=abc; Path=/"}]
    port = serve([response("200 OK", cookie), response("200 OK", [])])

    assert {:ok, %{status: 200}} = HttpClient.send(request(port), 5000)
    assert {:ok, %{status: 200}} = HttpClient.send(request(port), 5000)
    assert_receive {:request, _, _, _}
    assert_receive {:request, _, second_headers, _}
    refute List.keymember?(second_headers, "cookie", 0)
  end

  test "transport failures are readable errors" do
    # Nothing listens on a port the OS just handed out and took back.
    {:ok, listen} = :gen_tcp.listen(0, ip: {127, 0, 0, 1})
    {:ok, port} = :inet.port(listen)
    :gen_tcp.close(listen)

    assert {:error, message} = HttpClient.send(request(port), 5000)
    assert message =~ "econnrefused"
  end

  test "a receiver that never answers times out" do
    port = serve([:hang])
    assert {:error, message} = HttpClient.send(request(port), 200)
    assert message =~ "timeout"
  end

  test "a malformed URL is an error, not a crash" do
    assert {:error, _} = HttpClient.send(%{request(1) | url: "http://"}, 1000)
  end

  test "HTTPS to a peer that does not speak TLS fails without going out unverified" do
    port = serve([:close])

    assert {:error, _} =
             HttpClient.send(%{request(port) | url: "https://127.0.0.1:#{port}/"}, 2000)
  end

  test "body excerpts are trimmed, at most 200 characters, and empty for binary bodies" do
    assert HttpClient.body_excerpt(%{status: 500, headers: [], body: "  oops \n"}) == "oops"

    assert HttpClient.body_excerpt(%{status: 500, headers: [], body: String.duplicate("é", 300)}) ==
             String.duplicate("é", 200)

    assert HttpClient.body_excerpt(%{status: 500, headers: [], body: <<0xFF, 0xFE>>}) == ""
  end
end
