defmodule InternetOfDogs.Domain.Url do
  @moduledoc """
  `gleam/uri.parse` as the original Gleam backend ran it on Erlang
  (gleam_stdlib 1.3.1, `gleam_stdlib:uri_parse/1`): OTP's
  `uri_string:parse/1`, with the scheme lowercased and absent components as
  `nil`.

  Webhook URL validation, the VAPID `aud` claim and the same-origin check
  depend on exactly how this parser splits a URL (an IPv6 host comes back
  without its brackets, an empty port is no port, `user@` is userinfo), so
  this module calls the same OTP function instead of Elixir's `URI`.

  One difference between OTP releases is undone here: since OTP 28.5,
  `uri_string` rejects a port of more than five digits, while the Gleam
  image's OTP 28.4 parses any run of digits (`https://h:000443/` is port
  443, `https://h:9999999/` an out-of-range port). Such a URL is parsed
  again with a placeholder port, and the real value put back.
  """

  @type t :: %{
          scheme: String.t() | nil,
          userinfo: String.t() | nil,
          host: String.t() | nil,
          port: non_neg_integer() | nil,
          path: String.t(),
          query: String.t() | nil,
          fragment: String.t() | nil
        }

  @doc """
  Parse a URI reference, or `:error` when `uri_string` rejects it or the
  input is not UTF-8 (an `Origin` header can carry any bytes, and
  `uri_string` raises on them).
  """
  @spec parse(binary()) :: {:ok, t()} | :error
  def parse(string) when is_binary(string) do
    with true <- String.valid?(string),
         %{} = parsed <- uri_string_parse(string) do
      {:ok,
       %{
         scheme: optional_lowercase(parsed, :scheme),
         userinfo: optional(parsed, :userinfo),
         host: optional(parsed, :host),
         port: port(parsed),
         path: Map.get(parsed, :path, ""),
         query: optional(parsed, :query),
         fragment: optional(parsed, :fragment)
       }}
    else
      _ -> :error
    end
  end

  defp uri_string_parse(string) do
    case :uri_string.parse(string) do
      {:error, _reason, _term} -> long_port(string)
      parsed -> parsed
    end
  end

  # The authority of `scheme://authority...` or `//authority...`, and in it
  # a port of six digits or more after the last colon. A userinfo or IPv6
  # colon is never followed by digits only up to the end of the authority.
  @authority ~r|\A((?:[A-Za-z][A-Za-z0-9+.-]*:)?//)([^/?#]*)(.*)\z|s
  @long_port ~r|\A(.*:)([0-9]{6,})\z|s

  defp long_port(string) do
    with [_, prefix, authority, rest] <- Regex.run(@authority, string),
         [_, head, digits] <- Regex.run(@long_port, authority),
         # Only the port changes, so everything else parses as before.
         %{port: 0} = parsed <- :uri_string.parse(prefix <> head <> "0" <> rest) do
      %{parsed | port: String.to_integer(digits)}
    else
      _ -> :error
    end
  end

  defp port(parsed) do
    case Map.fetch(parsed, :port) do
      {:ok, :undefined} -> nil
      {:ok, port} -> port
      :error -> nil
    end
  end

  defp optional(parsed, key), do: Map.get(parsed, key)

  defp optional_lowercase(parsed, key) do
    case Map.fetch(parsed, key) do
      {:ok, value} -> :string.lowercase(value)
      :error -> nil
    end
  end
end
