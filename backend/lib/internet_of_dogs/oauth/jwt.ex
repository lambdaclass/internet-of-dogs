defmodule InternetOfDogs.OAuth.Jwt do
  @moduledoc """
  Verification of OpenID Connect `id_token`s signed with RS256, over OTP's
  `:public_key` (no JOSE library).

  Google and Apple both sign id_tokens with RSA keys (RS256) they publish as
  a JWK Set. `verify_id_token/3` checks, in order:

  1. the compact serialization: three unpadded base64url segments, the
     header and claims JSON objects;
  2. the header: `alg` must be exactly `RS256` (never `none`, never an HMAC
     or EC algorithm, so a public key can never be used as an HMAC secret)
     and `kid` must name a key of the set (`{:error, :unknown_kid}`
     otherwise, so the caller can refresh the set once: the provider
     rotated its keys);
  3. the RSASSA-PKCS1-v1_5 SHA-256 signature over `header.claims`;
  4. the claims: `iss` is one of the expected issuers, `aud` is the client
     id (a list must contain it and, with several audiences, `azp` must be
     the client id; `azp`, when present, must always be the client id),
     `exp` is in the future and `iat` not in the future (both with a clock
     skew allowance), `nonce` matches the sign-in's nonce (constant-time
     comparison) and `sub` is a non-empty string of at most 255 bytes.

  The result keeps only what sign-in needs: `sub`, the normalised `email`
  (trimmed and lowercased, `nil` when absent or not an email address),
  `email_verified` (`true` only for JSON `true` or the string `"true"`,
  which Apple sends) and the optional `name` (Google's profile name).
  """

  alias InternetOfDogs.Domain.{Owner, Validation}

  @min_rsa_bits 2048
  @max_subject_bytes 255

  @typedoc "A JWK as decoded from a provider's JWK Set (`{\"keys\": [...]}`)."
  @type jwk :: %{optional(String.t()) => term()}

  @typedoc """
  What an id_token must match: the accepted `issuers`, the `audience`
  (client id), the sign-in's `nonce`, the current time and the allowed
  clock skew, in seconds.
  """
  @type expected :: %{
          issuers: [String.t()],
          audience: String.t(),
          nonce: String.t(),
          now_unix_s: integer(),
          clock_skew_s: non_neg_integer()
        }

  @typedoc "The verified identity carried by an id_token."
  @type identity :: %{
          sub: String.t(),
          email: String.t() | nil,
          email_verified: boolean(),
          name: String.t() | nil
        }

  @type error ::
          :malformed
          | :unsupported_alg
          | :missing_kid
          | :unknown_kid
          | :invalid_key
          | :bad_signature
          | :wrong_issuer
          | :wrong_audience
          | :expired
          | :issued_in_future
          | :nonce_mismatch
          | :invalid_subject

  @doc """
  The `alg` and `kid` of a token's header, without verifying anything else.
  Only `RS256` tokens are accepted (`{:error, :unsupported_alg}`); a
  missing `kid` is `nil`.
  """
  @spec parse_unverified_header(String.t()) ::
          {:ok, %{alg: String.t(), kid: String.t() | nil}}
          | {:error, :malformed | :unsupported_alg}
  def parse_unverified_header(jwt) when is_binary(jwt) do
    with {:ok, {header, _claims, _signing_input, _signature}} <- split(jwt),
         do: check_header(header)
  end

  def parse_unverified_header(_jwt), do: {:error, :malformed}

  defp check_header(%{"alg" => "RS256"} = header) do
    case Map.get(header, "kid") do
      kid when is_binary(kid) or is_nil(kid) -> {:ok, %{alg: "RS256", kid: kid}}
      _ -> {:error, :malformed}
    end
  end

  defp check_header(_header), do: {:error, :unsupported_alg}

  @doc """
  The OTP RSA public key (`{:RSAPublicKey, n, e}`) of an RSA JWK. The
  modulus must be at least 2048 bits and the exponent odd and at least 3.
  Keys that declare another use (`use` other than `sig`) or algorithm
  (`alg` other than `RS256`) are refused.
  """
  @spec jwk_to_rsa_public_key(jwk()) ::
          {:ok, {:RSAPublicKey, pos_integer(), pos_integer()}} | :error
  def jwk_to_rsa_public_key(%{"kty" => "RSA", "n" => n, "e" => e} = jwk)
      when is_binary(n) and is_binary(e) do
    with true <- Map.get(jwk, "use", "sig") == "sig",
         true <- Map.get(jwk, "alg", "RS256") == "RS256",
         {:ok, n_bytes} <- base64url_decode(n),
         {:ok, e_bytes} <- base64url_decode(e),
         modulus = :binary.decode_unsigned(n_bytes),
         exponent = :binary.decode_unsigned(e_bytes),
         true <- modulus > 0 and bit_size_of(modulus) >= @min_rsa_bits,
         true <- exponent >= 3 and rem(exponent, 2) == 1 do
      {:ok, {:RSAPublicKey, modulus, exponent}}
    else
      _ -> :error
    end
  end

  def jwk_to_rsa_public_key(_jwk), do: :error

  # The bit length of a positive integer (its most significant byte may
  # have leading zero bits).
  defp bit_size_of(integer) do
    <<first, rest::binary>> = :binary.encode_unsigned(integer)
    byte_size(rest) * 8 + length(Integer.digits(first, 2))
  end

  @doc """
  Verify an id_token against a provider's keys and the expectations of the
  sign-in (see the module documentation). Never raises.
  """
  @spec verify_id_token(String.t(), [jwk()], expected()) :: {:ok, identity()} | {:error, error()}
  def verify_id_token(jwt, keys, expected) when is_binary(jwt) and is_list(keys) do
    with {:ok, {header, claims, signing_input, signature}} <- split(jwt),
         {:ok, %{kid: kid}} <- check_header(header),
         {:ok, public_key} <- find_key(keys, kid),
         :ok <- verify_signature(signing_input, signature, public_key),
         :ok <- check_claims(claims, expected) do
      {:ok, identity(claims)}
    end
  end

  def verify_id_token(_jwt, _keys, _expected), do: {:error, :malformed}

  defp split(jwt) do
    with [header_b64, claims_b64, signature_b64] <- String.split(jwt, "."),
         {:ok, header} <- decode_json_segment(header_b64),
         {:ok, claims} <- decode_json_segment(claims_b64),
         {:ok, signature} <- base64url_decode(signature_b64),
         true <- signature != "" do
      {:ok, {header, claims, header_b64 <> "." <> claims_b64, signature}}
    else
      _ -> {:error, :malformed}
    end
  end

  defp decode_json_segment(segment) do
    with {:ok, json} <- base64url_decode(segment),
         {:ok, %{} = object} <- Jason.decode(json) do
      {:ok, object}
    else
      _ -> :error
    end
  end

  defp find_key(_keys, nil), do: {:error, :missing_kid}

  defp find_key(keys, kid) do
    case Enum.find(keys, &(is_map(&1) and Map.get(&1, "kid") == kid)) do
      nil ->
        {:error, :unknown_kid}

      jwk ->
        case jwk_to_rsa_public_key(jwk) do
          {:ok, public_key} -> {:ok, public_key}
          :error -> {:error, :invalid_key}
        end
    end
  end

  defp verify_signature(signing_input, signature, public_key) do
    if :public_key.verify(signing_input, :sha256, signature, public_key),
      do: :ok,
      else: {:error, :bad_signature}
  catch
    _kind, _reason -> {:error, :bad_signature}
  end

  defp check_claims(claims, expected) do
    with :ok <- check_issuer(claims, expected),
         :ok <- check_audience(claims, expected),
         :ok <- check_times(claims, expected),
         :ok <- check_nonce(claims, expected) do
      check_subject(claims)
    end
  end

  defp check_issuer(%{"iss" => iss}, %{issuers: issuers}) when is_binary(iss),
    do: if(iss in issuers, do: :ok, else: {:error, :wrong_issuer})

  defp check_issuer(_claims, _expected), do: {:error, :wrong_issuer}

  defp check_audience(claims, %{audience: audience}) do
    azp = Map.get(claims, "azp")

    audience_ok =
      case Map.get(claims, "aud") do
        ^audience -> true
        [^audience] -> true
        [_, _ | _] = list -> audience in list and azp == audience
        _ -> false
      end

    if audience_ok and (is_nil(azp) or azp == audience),
      do: :ok,
      else: {:error, :wrong_audience}
  end

  defp check_times(claims, %{now_unix_s: now, clock_skew_s: skew}) do
    case {Map.get(claims, "exp"), Map.get(claims, "iat")} do
      {exp, iat} when is_number(exp) and is_number(iat) ->
        cond do
          exp + skew <= now -> {:error, :expired}
          iat - skew > now -> {:error, :issued_in_future}
          true -> :ok
        end

      {exp, _iat} when is_number(exp) ->
        {:error, :issued_in_future}

      _ ->
        {:error, :expired}
    end
  end

  defp check_nonce(%{"nonce" => nonce}, %{nonce: expected})
       when is_binary(nonce) and is_binary(expected) do
    if Plug.Crypto.secure_compare(nonce, expected), do: :ok, else: {:error, :nonce_mismatch}
  end

  defp check_nonce(_claims, _expected), do: {:error, :nonce_mismatch}

  defp check_subject(%{"sub" => sub})
       when is_binary(sub) and sub != "" and byte_size(sub) <= @max_subject_bytes,
       do: :ok

  defp check_subject(_claims), do: {:error, :invalid_subject}

  defp identity(claims) do
    %{
      sub: claims["sub"],
      email: normalize_email(Map.get(claims, "email")),
      email_verified: email_verified?(Map.get(claims, "email_verified")),
      name: normalize_name(Map.get(claims, "name"))
    }
  end

  @doc """
  The email of an id_token, trimmed and lowercased like `owners.email`
  stores it (`InternetOfDogs.Domain.Owner.normalize_email/1`), or `nil` when it
  is absent or not an email address.
  """
  @spec normalize_email(term()) :: String.t() | nil
  def normalize_email(email) when is_binary(email) do
    case Owner.validate_email(email) do
      {:ok, normalized} -> normalized
      {:error, _} -> nil
    end
  end

  def normalize_email(_email), do: nil

  @doc """
  Whether an id_token asserts a verified email: JSON `true`, or the string
  `"true"` (Apple sends the claim as a string). Anything else is `false`.
  """
  @spec email_verified?(term()) :: boolean()
  def email_verified?(true), do: true
  def email_verified?("true"), do: true
  def email_verified?(_value), do: false

  defp normalize_name(name) when is_binary(name) do
    case Validation.trim(name) do
      "" -> nil
      trimmed -> trimmed
    end
  end

  defp normalize_name(_name), do: nil

  @doc "Decode unpadded base64url (as JWTs and JWKs use); padded input is refused."
  @spec base64url_decode(String.t()) :: {:ok, binary()} | :error
  def base64url_decode(segment) when is_binary(segment) do
    if String.contains?(segment, "="),
      do: :error,
      else: Base.url_decode64(segment, padding: false)
  end
end
