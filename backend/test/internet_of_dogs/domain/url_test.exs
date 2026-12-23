defmodule InternetOfDogs.Domain.UrlTest do
  @moduledoc """
  `Url.parse/1`: how OTP's `uri_string:parse/1` splits a URL, with the scheme
  lowercased and absent components as `nil`, and ports of more than five
  digits, which OTP releases before 28.5 parse and later ones reject.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Url, Webhook}

  test "components, as uri_string:parse/1 splits them" do
    assert Url.parse("HTTPS://user:pw@Push.Example.com:8443/a/b?c=d#e") ==
             {:ok,
              %{
                scheme: "https",
                userinfo: "user:pw",
                host: "Push.Example.com",
                port: 8443,
                path: "/a/b",
                query: "c=d",
                fragment: "e"
              }}

    assert {:ok, %{host: "::1", port: nil, path: ""}} = Url.parse("http://[::1]")
    assert {:ok, %{host: "h", port: nil}} = Url.parse("https://h:/x")
    assert {:ok, %{scheme: nil, host: nil, path: "/relative"}} = Url.parse("/relative")
    assert Url.parse("https://[::1") == :error
    assert Url.parse("https://h:abc/") == :error
  end

  test "input that is not UTF-8 is an error, not a crash" do
    # An `Origin` header can carry any bytes, and `uri_string` raises on them.
    assert Url.parse(<<0xFF>>) == :error
    assert Url.parse("https://h" <> <<0xE2>> <> "/") == :error
    assert Url.parse(<<"https://h/", 0xCC, 0x81, 0xFF>>) == :error
  end

  test "ports of any length parse, as on OTP 28.4" do
    # OTP 28.5 made uri_string reject ports of more than five digits.
    assert {:ok, %{host: "h.example.com", port: 99_999_999_999_999_999_999, path: "/"}} =
             Url.parse("https://h.example.com:99999999999999999999/")

    assert {:ok, %{host: "h", port: 443, path: "/x", query: "q", fragment: "f"}} =
             Url.parse("https://h:000443/x?q#f")

    assert {:ok, %{userinfo: "u:1", host: "::1", port: 8080}} =
             Url.parse("http://u:1@[::1]:0008080")

    assert {:ok, %{scheme: nil, host: "h", port: 123_456}} = Url.parse("//h:123456")
    assert {:ok, %{host: "h", port: 0}} = Url.parse("https://h:000000")
    assert {:ok, %{host: "h", port: 65_536}} = Url.parse("https://h:65536/")

    # Other errors stay errors.
    assert Url.parse("https://h:123456x/") == :error
    assert Url.parse("https://[::1:123456/") == :error
  end

  test "webhook urls with long ports are judged by their value" do
    assert Webhook.validate_url("https://h.example.com:000443/hook", false) ==
             {:ok, "https://h.example.com:000443/hook"}

    assert Webhook.validate_url("https://h.example.com:99999999999999999999/", false) ==
             {:error, "url has an invalid port"}

    assert Webhook.validate_url("https://u@h.example.com:123456/", false) ==
             {:error, "url must not include credentials"}
  end
end
