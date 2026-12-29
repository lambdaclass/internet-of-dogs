defmodule InternetOfDogs.Domain.DeviceToken do
  @moduledoc """
  Per-device collar tokens.

  A token is `ptk_` followed by 64 lowercase hex digits (32 random bytes). It
  is returned exactly once when a device is registered or its token rotated;
  only its SHA-256 digest is stored (`devices.token_hash`). The collar presents
  it on every telemetry upload as `Authorization: Bearer <token>` or
  `X-Device-Token: <token>`.
  """

  @prefix "ptk_"
  @token_bytes 32

  @type verdict :: :authorized | :missing_token | :invalid_token

  @doc "A new random token: `ptk_` followed by 64 lowercase hex digits."
  @spec generate() :: String.t()
  def generate,
    do: @prefix <> Base.encode16(:crypto.strong_rand_bytes(@token_bytes), case: :lower)

  @doc "The lowercase hex SHA-256 digest stored in `devices.token_hash`."
  @spec hash(String.t()) :: String.t()
  def hash(token), do: Base.encode16(digest(token), case: :lower)

  @doc """
  Decide whether a request may upload telemetry for a device.

  A device without a stored digest (registered before collar tokens existed)
  has no token to present, so its uploads are always `:missing_token`,
  whatever the request carries, until its owner rotates the token. Digests
  are compared in constant time.
  """
  @spec authorize(String.t() | nil, String.t() | nil) :: verdict()
  def authorize(nil, _provided), do: :missing_token
  def authorize(_expected_hash, nil), do: :missing_token

  def authorize(expected_hash, token) do
    case Base.decode16(expected_hash, case: :mixed) do
      {:ok, expected} ->
        if Plug.Crypto.secure_compare(digest(token), expected),
          do: :authorized,
          else: :invalid_token

      # A malformed stored digest can never match.
      :error ->
        :invalid_token
    end
  end

  @doc """
  Extract the collar token from request headers (lowercase names, as in
  `conn.req_headers`).

  `Authorization: Bearer <token>` (scheme matched case-insensitively) takes
  precedence over `X-Device-Token: <token>`. Tokens are trimmed; blank values
  count as absent.
  """
  @spec from_headers([{String.t(), String.t()}]) :: String.t() | nil
  def from_headers(headers) do
    bearer =
      case List.keyfind(headers, "authorization", 0) do
        {_, value} -> bearer_token(value)
        nil -> nil
      end

    case {bearer, List.keyfind(headers, "x-device-token", 0)} do
      {token, _} when is_binary(token) -> token
      {nil, {_, value}} -> non_blank(value)
      {nil, nil} -> nil
    end
  end

  # Header values are raw bytes that anyone can send, so these work on
  # bytes and never raise.
  defp bearer_token(value) do
    with <<scheme::binary-size(7), rest::binary>> <- String.trim_leading(value),
         "bearer " <- String.downcase(scheme, :ascii) do
      non_blank(rest)
    else
      _ -> nil
    end
  end

  defp non_blank(value) do
    case String.trim(value) do
      "" -> nil
      token -> token
    end
  end

  defp digest(token), do: :crypto.hash(:sha256, token)
end
