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

  Header values arrive as raw bytes and anyone can send them, so everything
  here works on bytes and never raises: a header with bytes that are not
  UTF-8 is one that carries no session token.
  """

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

  @doc "Whether `token` is `pts_` followed by exactly 64 lowercase hex digits."
  @spec well_formed?(term()) :: boolean()
  def well_formed?(@prefix <> digits) when byte_size(digits) == 64, do: lower_hex?(digits)
  def well_formed?(_token), do: false

  defp lower_hex?(<<digit, rest::binary>>) when digit in ?0..?9 or digit in ?a..?f,
    do: lower_hex?(rest)

  defp lower_hex?(rest), do: rest == <<>>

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

  # `Bearer <token>`: the scheme in any case, the token trimmed and well
  # formed.
  defp bearer_token(value) do
    with <<scheme::binary-size(7), rest::binary>> <- String.trim_leading(value),
         "bearer " <- String.downcase(scheme, :ascii),
         token = String.trim(rest),
         true <- well_formed?(token) do
      token
    else
      _ -> nil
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
  Parse a `Cookie` header value into `{name, value}` pairs: split on `;`
  and `,`, split each trimmed pair at its first `=`, trim the name and
  value, and drop pairs with no `=`, an empty name, or a name or value that
  contains a space, tab, carriage return, line feed or form feed. Pairs keep
  their order and names may repeat.
  """
  @spec parse_cookies(binary()) :: [{binary(), binary()}]
  def parse_cookies(cookie_string) do
    cookie_string
    |> :binary.split([";", ","], [:global])
    |> Enum.flat_map(fn pair ->
      case :binary.split(String.trim(pair), "=") do
        ["", _value] -> []
        [name, value] -> cookie_pair(String.trim(name), String.trim(value))
        [_no_equals] -> []
      end
    end)
  end

  defp cookie_pair(name, value) do
    if cookie_token?(name) and cookie_token?(value), do: [{name, value}], else: []
  end

  defp cookie_token?(token), do: not String.contains?(token, [" ", "\t", "\r", "\n", "\f"])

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
