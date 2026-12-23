defmodule InternetOfDogsWeb.AuthTest do
  @moduledoc """
  The same-origin check shared by cookie-authenticated writes and WebSocket
  handshakes, and the platform admin role check.
  """

  use ExUnit.Case, async: true

  import InternetOfDogsWeb.Auth, only: [same_origin?: 2]

  alias InternetOfDogsWeb.Auth

  test "non-browser clients are allowed" do
    assert same_origin?(nil, "localhost:8080")
    assert same_origin?(nil, nil)
  end

  test "same origin is allowed" do
    assert same_origin?("http://localhost:8080", "localhost:8080")
    assert same_origin?("http://LOCALHOST:8080", "localhost:8080")
    assert same_origin?("https://tracker.example.com", "tracker.example.com")
  end

  test "cross origin is rejected" do
    refute same_origin?("https://evil.example", "localhost:8080")
    # Same host, different port is a different origin.
    refute same_origin?("http://localhost:3000", "localhost:8080")
    # Sandboxed iframes and file:// pages send the opaque origin "null".
    refute same_origin?("null", "localhost:8080")
    refute same_origin?("http://localhost:8080", nil)
  end

  test "headers that are not UTF-8 are another origin, not a crash" do
    refute same_origin?(<<0xFF>>, "localhost:8080")
    refute same_origin?("http://localhost:8080" <> <<0xE2>>, "localhost:8080")
    refute same_origin?("http://localhost:8080", "localhost:8080" <> <<0xFF>>)
    refute same_origin?("http://localhost:8080", <<0xCC, 0x81, 0xFF>>)
  end

  # How the origin is split and compared: no default port, IPv6 brackets, host
  # case, and origins without a host.

  test "no default port is filled in" do
    # An origin that spells out its default port only matches a Host header
    # that does too, and vice versa.
    refute same_origin?("https://tracker.example.com:443", "tracker.example.com")
    refute same_origin?("https://tracker.example.com", "tracker.example.com:443")
    assert same_origin?("https://tracker.example.com:443", "tracker.example.com:443")
  end

  test "IPv6 literals keep their brackets" do
    assert same_origin?("http://[::1]:8080", "[::1]:8080")
    assert same_origin?("http://[::1]", "[::1]")
    refute same_origin?("http://[::1]:8080", "::1:8080")
  end

  test "the host header is compared case-insensitively" do
    assert same_origin?("http://localhost:8080", "LocalHost:8080")
  end

  test "origins without a host are rejected" do
    refute same_origin?("", "localhost:8080")
    refute same_origin?("localhost:8080", "localhost:8080")
    refute same_origin?("file:///index.html", "localhost:8080")
  end

  # Platform admins ------------------------------------------------------------
  # Unit tests run without PostgreSQL: requests that would look a session up
  # are covered by the router tests (401/403 before the lookup) and the
  # end-to-end checks (scripts/verify_admin.py); the role check itself is
  # `authorize_admin/2`.

  defp owner(role) do
    %{
      id: "a0000000-0000-4000-8000-00000000000a",
      email: "ana@example.com",
      display_name: "Ana",
      created_at: 0,
      community_handle: nil,
      role: role
    }
  end

  defp error_body(conn), do: Jason.decode!(conn.resp_body)

  test "admins pass the role check" do
    admin = owner(:admin)
    conn = Plug.Test.conn(:get, "/api/v1/admin/overview")
    assert Auth.authorize_admin(conn, admin) == {:ok, admin}
  end

  test "owners who are not admins get 403, not cacheable" do
    conn = Plug.Test.conn(:get, "/api/v1/admin/overview")
    assert {:halt, conn} = Auth.authorize_admin(conn, owner(:owner))
    assert conn.state == :sent
    assert conn.status == 403
    assert error_body(conn) == %{"error" => "Admin access required"}
    assert Plug.Conn.get_resp_header(conn, "cache-control") == ["no-store"]
    assert Plug.Conn.get_resp_header(conn, "www-authenticate") == []
  end

  test "require_admin answers 401 without a session, not cacheable" do
    for headers <- [
          [],
          [{"authorization", "Bearer ptk_" <> String.duplicate("a", 64)}],
          [{"authorization", "Bearer pts_short"}],
          [{"cookie", "pt_session=nope"}]
        ] do
      conn = %{Plug.Test.conn(:get, "/api/v1/admin/owners") | req_headers: headers}
      assert {:halt, conn} = Auth.require_admin(conn), inspect(headers)
      assert conn.status == 401
      assert error_body(conn) == %{"error" => "Authentication required"}
      assert Plug.Conn.get_resp_header(conn, "www-authenticate") == ["Bearer"]
      assert Plug.Conn.get_resp_header(conn, "cache-control") == ["no-store"]
    end
  end

  test "require_admin rejects cross-origin cookie writes before the lookup" do
    cookie = {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}

    for method <- ["POST", "PATCH", "DELETE"] do
      conn = %{
        Plug.Test.conn(method, "/api/v1/admin/owners/x/role")
        | req_headers: [cookie, {"origin", "https://evil.example"}, {"host", "localhost:8080"}]
      }

      assert {:halt, conn} = Auth.require_admin(conn), method
      assert conn.status == 403
      assert error_body(conn) == %{"error" => "Cross-origin request rejected"}
      assert Plug.Conn.get_resp_header(conn, "cache-control") == ["no-store"]
    end
  end
end
