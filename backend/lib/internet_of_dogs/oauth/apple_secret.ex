defmodule InternetOfDogs.OAuth.AppleSecret do
  @moduledoc """
  Sign in with Apple's `client_secret`: instead of a static secret, Apple
  expects a short-lived ES256 JWT signed with the private key of a "Sign in
  with Apple" key (the `.p8` file from the Apple Developer portal).

  - `decode_private_key/1` reads `APPLE_PRIVATE_KEY`: the PEM text itself
    (PKCS#8 `PRIVATE KEY`, as Apple ships it, or SEC1 `EC PRIVATE KEY`),
    the same text with its newlines written as literal `\\n` escapes (easy
    to put in a `.env` file), or the PEM base64-encoded on one line (easy
    to put in a CI secret). OTP's `:public_key` parses it; the key must be a
    P-256 (`prime256v1`) key.
  - `client_secret/2` builds and signs the JWT with
    `InternetOfDogs.Domain.P256.ecdsa_sign_raw/2` (the signer VAPID already
    uses), valid for five minutes: a fresh one is made for every token
    request, so it never needs to be stored.
  """

  alias InternetOfDogs.Domain.{P256, Validation}

  # secp256r1 / prime256v1 (RFC 5480).
  @p256_oid {1, 2, 840, 10045, 3, 1, 7}
  @ttl_seconds 300
  @default_audience "https://appleid.apple.com"

  @typedoc """
  What `client_secret/2` needs: the Services ID (`client_id`, the JWT
  `sub`), the Team ID (`iss`), the key's id (`kid`), its 32-byte private
  scalar and the provider's `issuer` (the `aud`).
  """
  @type config :: %{
          required(:client_id) => String.t(),
          required(:team_id) => String.t(),
          required(:key_id) => String.t(),
          required(:private_key) => <<_::256>>,
          optional(:issuer) => String.t(),
          optional(atom()) => term()
        }

  @doc "How long a client secret stays valid, in seconds."
  @spec ttl_seconds() :: pos_integer()
  def ttl_seconds, do: @ttl_seconds

  @doc """
  The 32-byte P-256 private scalar of a PEM private key, given as PEM text
  (real newlines or literal `\\n` escapes) or as base64-encoded PEM text.
  Fails, without raising, on anything else: other curves, RSA keys,
  encrypted or malformed PEM.
  """
  @spec decode_private_key(String.t()) :: {:ok, <<_::256>>} | :error
  def decode_private_key(raw) when is_binary(raw) do
    with {:ok, pem} <- pem_text(Validation.trim(raw)),
         {:ok, scalar} <- ec_scalar(pem),
         {:ok, _public} <- P256.public_from_private(scalar) do
      {:ok, scalar}
    else
      _ -> :error
    end
  end

  def decode_private_key(_raw), do: :error

  # PEM text as given, with `\n` escapes, or base64-wrapped.
  defp pem_text("-----BEGIN" <> _ = pem) do
    {:ok, pem |> String.replace("\\r\\n", "\n") |> String.replace("\\n", "\n")}
  end

  defp pem_text(raw) do
    compact = String.replace(raw, ~r/\s+/, "")

    with :error <- Base.decode64(compact),
         :error <- Base.decode64(compact, padding: false) do
      :error
    else
      {:ok, "-----BEGIN" <> _ = decoded} -> pem_text(Validation.trim(decoded))
      {:ok, _not_pem} -> :error
    end
  end

  # The first private key entry of the PEM, decoded and checked to be P-256.
  defp ec_scalar(pem) do
    entries =
      try do
        :public_key.pem_decode(pem)
      rescue
        _ -> []
      end

    case Enum.find(entries, &(elem(&1, 0) in [:PrivateKeyInfo, :ECPrivateKey])) do
      {_type, _der, :not_encrypted} = entry -> decode_entry(entry)
      _ -> :error
    end
  end

  defp decode_entry(entry) do
    case :public_key.pem_entry_decode(entry) do
      {:ECPrivateKey, _version, scalar, {:namedCurve, @p256_oid}, _public, _attributes}
      when byte_size(scalar) <= 32 ->
        {:ok, pad32(scalar)}

      {:ECPrivateKey, _version, scalar, {:namedCurve, @p256_oid}, _public}
      when byte_size(scalar) <= 32 ->
        {:ok, pad32(scalar)}

      _ ->
        :error
    end
  catch
    _kind, _reason -> :error
  end

  defp pad32(scalar), do: <<0::size((32 - byte_size(scalar)) * 8), scalar::binary>>

  @doc """
  A Sign in with Apple `client_secret`: an ES256 JWT with header
  `{"alg": "ES256", "kid": key_id}` and claims `iss` (Team ID), `iat`
  (`now_unix_s`), `exp` (five minutes later), `aud` (the provider issuer,
  `https://appleid.apple.com` unless overridden for tests) and `sub` (the
  Services ID).
  """
  @spec client_secret(config(), integer()) :: {:ok, String.t()} | :error
  def client_secret(config, now_unix_s) do
    header = Jason.OrderedObject.new([{"alg", "ES256"}, {"kid", config.key_id}])

    claims =
      Jason.OrderedObject.new([
        {"iss", config.team_id},
        {"iat", now_unix_s},
        {"exp", now_unix_s + @ttl_seconds},
        {"aud", Map.get(config, :issuer) || @default_audience},
        {"sub", config.client_id}
      ])

    signing_input = segment(header) <> "." <> segment(claims)

    case P256.ecdsa_sign_raw(signing_input, config.private_key) do
      {:ok, signature} -> {:ok, signing_input <> "." <> base64url(signature)}
      :error -> :error
    end
  end

  defp segment(object), do: object |> Jason.encode!() |> base64url()

  defp base64url(bytes), do: Base.url_encode64(bytes, padding: false)
end
