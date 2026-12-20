defmodule PetTrackerWeb.AuthTest do
  @moduledoc """
  The same-origin check shared by cookie-authenticated writes and WebSocket
  handshakes, ported from the original Gleam backend's WebSocket tests.
  """

  use ExUnit.Case, async: true

  import PetTrackerWeb.Auth, only: [same_origin?: 2]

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

  # Beyond the Gleam tests: the details of Gleam's `uri.parse` that the port
  # keeps.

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
end
