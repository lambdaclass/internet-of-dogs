defmodule InternetOfDogs.Domain.SessionToken do
  @moduledoc """
  Owner session tokens, ported from the original Gleam backend.

  Every sign-in (Google and Apple, the `DEMO_MODE` demo login and the
  `DEV_AUTH_ENABLED` development session) generates a random token, returns
  it in the `pt_session` cookie (and, except for the OAuth redirects, in the
  body), and stores only its SHA-256 digest (`owner_sessions.token_hash`).
  Dashboard requests present it as `Authorization: Bearer pts_...` or
  through the cookie.

  Session tokens start with `pts_`, collar tokens with `ptk_`. Only
  well-formed `pts_` tokens are ever looked up, so a collar token can never
  authenticate an owner.

  String handling goes through the same Erlang `string` functions as
  `gleam/string` (grapheme-aware `string:split/2,3`, `string:find/2`,
  `string:slice/3`, `string:trim/2`), so headers are split, trimmed and
  matched exactly as in the original Gleam backend.
  """

  alias InternetOfDogs.Domain.Validation

  @prefix "pts_"
  @cookie_name "pt_session"
  # Session lifetime: 7 days.
  @ttl_seconds 604_800
  # Random bytes per token: 256 bits of entropy.
  @token_bytes 32

  @typedoc """
  Where a request carried its session token: `Authorization: Bearer pts_...`
  (`:bearer`) or `Cookie: pt_session=pts_...` (`:cookie`), which browsers
  send automatically.
  """
  @type source :: :bearer | :cookie

  @typedoc "A session token and where the request carried it."
  @type credential :: {String.t(), source()}

  @spec prefix() :: String.t()
  def prefix, do: @prefix

  @doc "Name of the session cookie."
  @spec cookie_name() :: String.t()
  def cookie_name, do: @cookie_name

  @doc "Session lifetime: 7 days."
  @spec ttl_seconds() :: pos_integer()
  def ttl_seconds, do: @ttl_seconds

  @doc "A new random token: `pts_` followed by 64 lowercase hex digits."
  @spec generate() :: String.t()
  def generate,
    do: @prefix <> Base.encode16(:crypto.strong_rand_bytes(@token_bytes), case: :lower)

  @doc "The lowercase hex SHA-256 digest stored in `owner_sessions.token_hash`."
  @spec hash(String.t()) :: String.t()
  def hash(token), do: Base.encode16(:crypto.hash(:sha256, token), case: :lower)

  @doc """
  Whether `token` is `pts_` followed by exactly 64 lowercase hex digits.

  As in Gleam, the 64 bytes after the prefix are split into graphemes with
  `string:next_grapheme/1` (Gleam's `string.to_graphemes`), which stops at
  the first invalid UTF-8 sequence, so anything from such a sequence on is
  not checked (right after a multi-code-point grapheme it raises instead,
  also as in Gleam). Only tokens with invalid UTF-8 are affected.
  """
  @spec well_formed?(String.t()) :: boolean()
  def well_formed?(@prefix <> digits) when byte_size(digits) == 64,
    do: digits |> graphemes() |> Enum.all?(&hex_digit?/1)

  def well_formed?(_token), do: false

  # `gleam_stdlib:string_pop_grapheme/1`, including its conversion of a
  # non-binary rest (which fails on invalid UTF-8 just as it does in Gleam).
  defp graphemes(string) do
    case :string.next_grapheme(string) do
      [grapheme | rest] when is_binary(rest) -> [grapheme | graphemes(rest)]
      [grapheme | rest] -> [grapheme | graphemes(:unicode.characters_to_binary(rest))]
      _ -> []
    end
  end

  defp hex_digit?(char) when char in ?0..?9 or char in ?a..?f, do: true
  defp hex_digit?(_grapheme), do: false

  @doc """
  Extract a well-formed session token from request headers (lowercase
  names, as in `conn.req_headers`; names may repeat).

  An `Authorization: Bearer` token (scheme matched case-insensitively,
  token trimmed) takes precedence over the `pt_session` cookie: the first
  `authorization` header that carries a well-formed bearer token wins, then
  the first well-formed `pt_session` cookie across every `cookie` header.
  Anything that is not a well-formed `pts_` token, including collar `ptk_`
  tokens, is ignored.
  """
  @spec from_headers([{String.t(), String.t()}]) :: credential() | nil
  def from_headers(headers) do
    bearer =
      Enum.find_value(headers, fn
        {"authorization", value} -> bearer_token(value)
        _ -> nil
      end)

    case bearer do
      nil ->
        case cookie_token(headers) do
          nil -> nil
          token -> {token, :cookie}
        end

      token ->
        {token, :bearer}
    end
  end

  # The first 7 graphemes, lowercased, must be "bearer "; the rest, trimmed,
  # must be well formed (Gleam's `string.slice` and `string.drop_start`).
  defp bearer_token(value) do
    value = :string.trim(value, :leading)

    scheme =
      case :string.slice(value, 0, 7) do
        slice when is_binary(slice) -> slice
        chardata -> :unicode.characters_to_binary(chardata)
      end

    if :string.lowercase(scheme) == "bearer " do
      token =
        value
        |> binary_part(byte_size(scheme), byte_size(value) - byte_size(scheme))
        |> Validation.trim()

      if well_formed?(token), do: token
    end
  end

  defp cookie_token(headers) do
    headers
    |> Enum.flat_map(fn
      {"cookie", value} -> parse_cookies(value)
      _ -> []
    end)
    |> Enum.find_value(fn
      {@cookie_name, token} -> if well_formed?(token), do: token
      _ -> nil
    end)
  end

  @doc """
  Parse a `Cookie` header value into `{name, value}` pairs, exactly like
  `gleam/http/cookie.parse` (gleam_http 4.5.0): split on `;` and then on
  `,`, split each trimmed pair at its first `=`, trim the name and value,
  and drop pairs with no `=`, an empty name, or a name or value that
  contains a space, tab, carriage return, line feed or form feed. Pairs keep
  their order and names may repeat.
  """
  @spec parse_cookies(String.t()) :: [{String.t(), String.t()}]
  def parse_cookies(cookie_string) do
    cookie_string
    |> :string.split(";", :all)
    |> Enum.flat_map(&:string.split(&1, ",", :all))
    |> Enum.flat_map(fn pair ->
      case :string.split(Validation.trim(pair), "=") do
        ["", _value] -> []
        [key, value] -> cookie_pair(Validation.trim(key), value)
        _no_equals -> []
      end
    end)
  end

  defp cookie_pair(key, value) do
    with true <- cookie_token?(key),
         value = Validation.trim(value),
         true <- cookie_token?(value) do
      [{key, value}]
    else
      false -> []
    end
  end

  # `string.contains` is `string:find/2`, which matches whole graphemes.
  defp cookie_token?(token),
    do: Enum.all?([" ", "\t", "\r", "\n", "\f"], &(:string.find(token, &1) == :nomatch))

  @doc """
  The `Set-Cookie` value that stores a session token in the browser.
  `HttpOnly` keeps it away from page scripts, and `SameSite=Lax` keeps it
  off cross-site subrequests and form posts. `secure` adds `Secure`.
  """
  @spec set_cookie(String.t(), boolean()) :: String.t()
  def set_cookie(token, secure), do: cookie_header(token, @ttl_seconds, secure)

  @doc "The `Set-Cookie` value that deletes the session cookie."
  @spec clear_cookie(boolean()) :: String.t()
  def clear_cookie(secure), do: cookie_header("", 0, secure)

  defp cookie_header(value, max_age, secure) do
    base =
      @cookie_name <>
        "=" <> value <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age=" <> Integer.to_string(max_age)

    if secure, do: base <> "; Secure", else: base
  end
end
