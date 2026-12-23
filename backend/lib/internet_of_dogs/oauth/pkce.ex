defmodule InternetOfDogs.OAuth.Pkce do
  @moduledoc """
  The per-sign-in secrets of the OpenID Connect authorization code flow, and
  the `return_to` allowlist.

  - `state` (sent to the provider and echoed back to the callback) binds a
    callback to the sign-in that started it. Only its SHA-256 digest is
    stored (`oauth_transactions.state_hash`) and put in the `pt_oauth_tx`
    cookie, like session tokens.
  - `nonce` goes into the authorization request and must come back inside
    the signed `id_token`, so an id_token minted for another sign-in is
    refused.
  - The PKCE code verifier (RFC 7636) stays on the server; the provider
    only sees its S256 challenge, so a stolen authorization code is useless
    without it.

  Each is 32 random bytes as unpadded base64url (43 characters, the
  unreserved alphabet RFC 7636 requires of a verifier).
  """

  @random_bytes 32
  @return_to_values ["/app", "/admin", "mobile"]

  @doc "A fresh `state`: 32 random bytes, unpadded base64url."
  @spec generate_state() :: String.t()
  def generate_state, do: random_token()

  @doc "A fresh id_token `nonce`: 32 random bytes, unpadded base64url."
  @spec generate_nonce() :: String.t()
  def generate_nonce, do: random_token()

  @doc "A fresh PKCE code verifier: 32 random bytes, unpadded base64url (43 characters)."
  @spec generate_verifier() :: String.t()
  def generate_verifier, do: random_token()

  @doc "The lowercase hex SHA-256 of a `state`, as stored and put in the `pt_oauth_tx` cookie."
  @spec hash_state(String.t()) :: String.t()
  def hash_state(state), do: Base.encode16(:crypto.hash(:sha256, state), case: :lower)

  @doc "The PKCE S256 code challenge of a verifier: `BASE64URL(SHA256(verifier))`, unpadded."
  @spec challenge_s256(String.t()) :: String.t()
  def challenge_s256(verifier),
    do: Base.url_encode64(:crypto.hash(:sha256, verifier), padding: false)

  @doc """
  Where a sign-in may return to: only `/app` (the dashboard), `/admin` (the
  admin console) and `mobile` (the mobile app, which gets a single-use
  code on `internetofdogs://auth/callback` instead of a session cookie:
  `InternetOfDogs.OAuth.MobileCode`). Anything else, absolute or
  protocol-relative URLs and other app schemes included, is refused, so the
  callback can never become an open redirect.

  A missing or empty value means `/app`. So does exactly `/`, where the
  dashboard used to be: a page loaded before the move still asks for it.
  It maps to the constant `/app` and is never stored or redirected to.
  """
  @spec validate_return_to(String.t() | nil) :: {:ok, String.t()} | :error
  def validate_return_to(nil), do: {:ok, "/app"}
  def validate_return_to(""), do: {:ok, "/app"}
  def validate_return_to("/"), do: {:ok, "/app"}
  def validate_return_to(value) when value in @return_to_values, do: {:ok, value}
  def validate_return_to(_value), do: :error

  @doc "Every allowed `return_to`."
  @spec return_to_values() :: [String.t()]
  def return_to_values, do: @return_to_values

  defp random_token,
    do: @random_bytes |> :crypto.strong_rand_bytes() |> Base.url_encode64(padding: false)
end
