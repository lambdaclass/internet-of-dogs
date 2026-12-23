defmodule InternetOfDogsWeb.ClientIpTest do
  @moduledoc "Tests for `InternetOfDogsWeb.ClientIp`."

  use ExUnit.Case, async: true

  alias InternetOfDogsWeb.ClientIp

  @peer {10, 0, 0, 1}

  defp conn(forwarded, peer \\ @peer) do
    headers = Enum.map(forwarded, &{"x-forwarded-for", &1})
    %{Plug.Test.conn(:get, "/") | remote_ip: peer, req_headers: headers}
  end

  test "without a proxy the header is ignored: a client cannot pick its address" do
    assert ClientIp.key(conn(["203.0.113.9"]), 0) == @peer
  end

  test "behind proxies, the entry the outermost one wrote counts" do
    assert ClientIp.key(conn(["203.0.113.9"]), 1) == {203, 0, 113, 9}
    # Whatever the client sent comes before it.
    assert ClientIp.key(conn(["1.1.1.1, 203.0.113.9"]), 1) == {203, 0, 113, 9}
    assert ClientIp.key(conn(["1.1.1.1", "203.0.113.9"]), 1) == {203, 0, 113, 9}
    assert ClientIp.key(conn(["1.1.1.1, 203.0.113.9, 10.0.0.2"]), 2) == {203, 0, 113, 9}
  end

  test "a missing or malformed entry falls back to the peer" do
    for forwarded <- [[], [""], ["unknown"], ["203.0.113.9:4711"], [<<0xFF, 0xFE>>], ["1.2.3"]] do
      assert ClientIp.key(conn(forwarded), 1) == @peer, inspect(forwarded)
    end

    assert ClientIp.key(conn(["203.0.113.9"]), 2) == @peer
  end

  test "IPv6 addresses count by /64, IPv4-mapped ones as IPv4" do
    a = ClientIp.key(conn(["2001:db8:1:2:aaaa::1"]), 1)
    assert a == ClientIp.key(conn(["2001:db8:1:2:bbbb::2"]), 1)
    assert a == {0x2001, 0xDB8, 1, 2, 0, 0, 0, 0}
    refute a == ClientIp.key(conn(["2001:db8:1:3::1"]), 1)

    assert ClientIp.key(conn([], {0, 0, 0, 0, 0, 0xFFFF, 0xCB00, 0x7109}), 0) ==
             {203, 0, 113, 9}
  end
end
