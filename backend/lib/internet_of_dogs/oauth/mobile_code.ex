defmodule InternetOfDogs.OAuth.MobileCode do
  @moduledoc """
  The single-use code that hands a finished Google or Apple sign-in over to
  the mobile app (migration `012_mobile_oauth_handoff`).

  A sign-in started with `return_to=mobile` does not end with the
  `pt_session` cookie, which the app cannot read from the system browser.
  Its callback redirects to `internetofdogs://auth/callback?code=ptm_...`
  instead (`callback_url/1`), and the app trades the code for a session
  token with `POST /api/v1/auth/oauth/mobile-exchange`. A failed mobile
  sign-in redirects to `internetofdogs://auth/callback?auth_error=<code>`
  (`error_url/1`).

  Codes look like session tokens: `ptm_` followed by 64 lowercase hex
  digits (256 random bits). Only their SHA-256 digest is stored
  (`oauth_mobile_codes.code_hash`), for `ttl_seconds/0`.

  Any Android app can declare the `internetofdogs` scheme and receive the
  redirect, so the code alone must not be enough. The app starts its sign-in
  with an S256 `code_challenge`, stored with the transaction and then with
  the code (migration `018_mobile_oauth_pkce`), and exchanges the code with
  the matching `code_verifier`, which never left its memory
  (`InternetOfDogs.OAuth.Pkce.verify_code_verifier/2`). Apps from before
  that send no challenge, and their codes need no verifier.

  The `state` of a mobile sign-in starts with `mobile.` (`mark_state/1`;
  `.` is not in the base64url alphabet of web states). A callback whose
  transaction cannot be found (a replayed, expired or forged state) then
  still reports its `auth_error` to the app rather than to the web
  dashboard, which the app's browser session would otherwise show. The
  marker only ever selects that fixed error URL: whether a sign-in is
  mobile, and so whether it gets a code, comes from its stored
  transaction.
  """

  alias InternetOfDogs.Domain.Decode

  @typedoc "The body of an exchange: the code, and the PKCE verifier if the app sent one."
  @type exchange :: %{code: String.t(), code_verifier: String.t() | nil}

  @prefix "ptm_"
  @token_bytes 32
  @ttl_seconds 120
  @callback_url "internetofdogs://auth/callback"
  @state_prefix "mobile."

  @doc "The `return_to` value that marks a mobile sign-in."
  @spec return_to() :: String.t()
  def return_to, do: "mobile"

  @doc "The app's redirect URI (scheme `internetofdogs`)."
  @spec callback_url() :: String.t()
  def callback_url, do: @callback_url

  @doc "How long a code can be exchanged, in seconds."
  @spec ttl_seconds() :: pos_integer()
  def ttl_seconds, do: @ttl_seconds

  @doc "A new random code: `ptm_` followed by 64 lowercase hex digits."
  @spec generate() :: String.t()
  def generate,
    do: @prefix <> Base.encode16(:crypto.strong_rand_bytes(@token_bytes), case: :lower)

  @doc "The lowercase hex SHA-256 digest stored in `oauth_mobile_codes.code_hash`."
  @spec hash(String.t()) :: String.t()
  def hash(code), do: Base.encode16(:crypto.hash(:sha256, code), case: :lower)

  @doc """
  Whether `code` could be a code: `ptm_` and exactly 64 lowercase hex
  digits. Anything else is refused without a database lookup.
  """
  @spec well_formed?(term()) :: boolean()
  def well_formed?(@prefix <> digits) when byte_size(digits) == 64,
    do: digits |> :binary.bin_to_list() |> Enum.all?(&(&1 in ?0..?9 or &1 in ?a..?f))

  def well_formed?(_code), do: false

  @doc """
  Decode the body of `POST /api/v1/auth/oauth/mobile-exchange`: a JSON
  object with a string `code` and, optionally, a string `code_verifier`
  (absent or `null` is `nil`; whether the code needs one is only known once
  it is looked up). Other keys are ignored.
  """
  @spec decode_exchange(term()) :: Decode.result(exchange())
  def decode_exchange(data) do
    with {:ok, code} <- Decode.field(data, "code", &Decode.string/1),
         {:ok, code_verifier} <- Decode.nullable_field(data, "code_verifier", &Decode.string/1) do
      {:ok, %{code: code, code_verifier: code_verifier}}
    end
  end

  @doc "Mark the `state` of a mobile sign-in (`mobile.` prefix)."
  @spec mark_state(String.t()) :: String.t()
  def mark_state(state), do: @state_prefix <> state

  @doc "Whether a callback's `state` was marked by `mark_state/1`."
  @spec marked_state?(term()) :: boolean()
  def marked_state?(@state_prefix <> _rest), do: true
  def marked_state?(_state), do: false

  @doc "Where a successful mobile sign-in redirects: the callback with the code."
  @spec callback_url(String.t()) :: String.t()
  def callback_url(code), do: @callback_url <> "?code=" <> URI.encode_www_form(code)

  @doc "Where a failed mobile sign-in redirects: the callback with its `auth_error` code."
  @spec error_url(String.t()) :: String.t()
  def error_url(error_code),
    do: @callback_url <> "?auth_error=" <> URI.encode_www_form(error_code)
end
