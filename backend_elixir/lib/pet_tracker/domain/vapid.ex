defmodule PetTracker.Domain.Vapid do
  @moduledoc """
  VAPID (RFC 8292) application server keys: the P-256 key pair that signs Web
  Push messages, read from `VAPID_PUBLIC_KEY` / `VAPID_PRIVATE_KEY`.

  Keys are unpadded base64url (padding is tolerated): the public key is the
  65-byte uncompressed point, the private key the 32-byte big-endian scalar.

  The application server signs a short-lived JWT with its private key
  (ES256) and sends it with every push message as
  `Authorization: vapid t=<jwt>, k=<public key>`. The browser received the
  same public key (`applicationServerKey`) when it subscribed, so the push
  service only accepts messages from this server for that subscription.

  A port of `backend/src/pet_tracker/domain/vapid.gleam`.
  """

  alias PetTracker.Domain.{P256, Url, Validation}

  @public_key_size 65
  @private_key_size 32
  @default_subject "mailto:alerts@pet-tracker.local"
  # How long a signed JWT stays valid: 12 hours, half of the 24-hour maximum
  # RFC 8292 allows push services to enforce.
  @jwt_ttl_seconds 43_200

  @type keypair :: %{public_key: binary(), private_key: binary()}

  @typedoc """
  The claims of a VAPID JWT: `aud` (the push service origin), `exp` (Unix
  seconds after which the token is invalid) and `sub` (a `mailto:` or
  `https:` contact for the push service operator).
  """
  @type claims :: %{audience: String.t(), expires_at: integer(), subject: String.t()}

  @spec default_subject() :: String.t()
  def default_subject, do: @default_subject

  @doc "How long a signed JWT stays valid, in seconds."
  @spec jwt_ttl_seconds() :: pos_integer()
  def jwt_ttl_seconds, do: @jwt_ttl_seconds

  @doc "A fresh random key pair."
  @spec generate() :: keypair()
  def generate do
    {public, private} = P256.generate_keypair()
    %{public_key: public, private_key: private}
  end

  @doc "Decode and check a configured key pair: sizes, encoding, and that they belong together."
  @spec from_env(String.t(), String.t()) :: {:ok, keypair()} | {:error, String.t()}
  def from_env(public_key, private_key) do
    with {:ok, public} <- decode_key(public_key, "VAPID_PUBLIC_KEY", @public_key_size),
         {:ok, private} <- decode_key(private_key, "VAPID_PRIVATE_KEY", @private_key_size) do
      case P256.public_from_private(private) do
        :error -> {:error, "VAPID_PRIVATE_KEY is not a valid P-256 private key"}
        {:ok, ^public} -> {:ok, %{public_key: public, private_key: private}}
        {:ok, _other} -> {:error, "VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY"}
      end
    end
  end

  defp decode_key(raw, name, size) do
    case base64url_decode(Validation.trim(raw)) do
      {:ok, bytes} when byte_size(bytes) == size ->
        {:ok, bytes}

      {:ok, bytes} ->
        {:error, "#{name} must decode to #{size} bytes, got #{byte_size(bytes)}"}

      :error ->
        {:error, name <> " must be base64url encoded"}
    end
  end

  @spec public_key_base64url(keypair()) :: String.t()
  def public_key_base64url(%{public_key: public}), do: base64url_encode(public)

  @spec private_key_base64url(keypair()) :: String.t()
  def private_key_base64url(%{private_key: private}), do: base64url_encode(private)

  @doc """
  The `mailto:` or `https://` contact sent to push services in every VAPID
  JWT (`VAPID_SUBJECT`).
  """
  @spec validate_subject(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def validate_subject(raw) do
    subject = Validation.trim(raw)

    valid =
      case subject do
        "mailto:" <> rest -> String.contains?(rest, "@")
        "https://" <> rest -> rest != ""
        _ -> false
      end

    if valid and not String.contains?(subject, " "),
      do: {:ok, subject},
      else: {:error, "VAPID_SUBJECT must be a mailto: address or an https:// URL, got: " <> raw}
  end

  # JWT -----------------------------------------------------------------------

  @doc """
  The `Authorization` header value for a push message to `endpoint_url`:
  `vapid t=<ES256 JWT>, k=<public key>`, with `aud` set to the endpoint's
  origin and `exp` to `now_unix_s + jwt_ttl_seconds()`.
  """
  @spec authorization_header(keypair(), String.t(), String.t(), integer()) ::
          {:ok, String.t()} | {:error, String.t()}
  def authorization_header(keypair, subject, endpoint_url, now_unix_s) do
    with {:ok, audience} <- audience(endpoint_url),
         {:ok, jwt} <-
           sign_jwt(keypair, %{
             audience: audience,
             expires_at: now_unix_s + @jwt_ttl_seconds,
             subject: subject
           }) do
      {:ok, "vapid t=" <> jwt <> ", k=" <> public_key_base64url(keypair)}
    end
  end

  @doc """
  The origin of a push endpoint, as RFC 6454 serialises it: lowercase
  scheme and host, and the port only when it is not the scheme's default.
  """
  @spec audience(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def audience(endpoint_url) do
    case Url.parse(endpoint_url) do
      {:ok, %{scheme: scheme, host: host, port: port}}
      when is_binary(scheme) and is_binary(host) and host != "" ->
        scheme = :string.lowercase(scheme)

        host =
          if :string.find(host, ":") != :nomatch,
            # An IPv6 literal keeps its brackets in an origin.
            do: "[" <> :string.lowercase(host) <> "]",
            else: :string.lowercase(host)

        port =
          case {scheme, port} do
            {"https", 443} -> ""
            {"http", 80} -> ""
            {_, nil} -> ""
            {_, port} -> ":" <> Integer.to_string(port)
          end

        if scheme in ["https", "http"],
          do: {:ok, scheme <> "://" <> host <> port},
          else: {:error, "push endpoint must be an http(s) URL"}

      _ ->
        {:error, "push endpoint must be an absolute http(s) URL"}
    end
  end

  @doc "Sign `claims` as a compact JWS with ES256."
  @spec sign_jwt(keypair(), claims()) :: {:ok, String.t()} | {:error, String.t()}
  def sign_jwt(%{private_key: private_key}, claims) do
    header = Jason.OrderedObject.new([{"typ", "JWT"}, {"alg", "ES256"}])

    payload =
      Jason.OrderedObject.new([
        {"aud", claims.audience},
        {"exp", claims.expires_at},
        {"sub", claims.subject}
      ])

    signing_input = segment(header) <> "." <> segment(payload)

    case P256.ecdsa_sign_raw(signing_input, private_key) do
      {:ok, signature} -> {:ok, signing_input <> "." <> base64url_encode(signature)}
      :error -> {:error, "could not sign the VAPID JWT"}
    end
  end

  @doc """
  Check a JWT's ES256 signature with `public_key` and return its claims.
  The expiry is not compared with the clock; callers decide.
  """
  @spec verify_jwt(String.t(), binary()) :: {:ok, claims()} | {:error, String.t()}
  def verify_jwt(jwt, public_key) do
    case :string.split(jwt, ".", :all) do
      [header, payload, signature] ->
        with {:ok, header_json} <- decode_segment(header, "header"),
             {:ok, alg} <- header_alg(header_json),
             :ok <- if(alg == "ES256", do: :ok, else: {:error, "JWT alg must be ES256"}),
             {:ok, signature} <- signature(signature),
             :ok <- check_signature(header <> "." <> payload, signature, public_key),
             {:ok, payload_json} <- decode_segment(payload, "payload") do
          claims(payload_json)
        end

      _ ->
        {:error, "JWT must have three segments"}
    end
  end

  @doc """
  Split an `Authorization: vapid t=<jwt>, k=<key>` value into the JWT and the
  decoded public key.
  """
  @spec parse_authorization(String.t()) :: {:ok, {String.t(), binary()}} | {:error, String.t()}
  def parse_authorization(header) do
    case Validation.trim(header) do
      "vapid " <> parameters ->
        pairs =
          parameters
          |> :string.split(",", :all)
          |> Enum.flat_map(fn part ->
            case :string.split(Validation.trim(part), "=") do
              [key, value] -> [{key, value}]
              _ -> []
            end
          end)

        case {List.keyfind(pairs, "t", 0), List.keyfind(pairs, "k", 0)} do
          {{_, jwt}, {_, key}} ->
            case base64url_decode(key) do
              {:ok, public_key} -> {:ok, {jwt, public_key}}
              :error -> {:error, "k is not base64url"}
            end

          _ ->
            {:error, "vapid authorization needs t and k"}
        end

      _ ->
        {:error, "authorization scheme must be vapid"}
    end
  end

  defp header_alg(header_json) do
    case Jason.decode(header_json) do
      {:ok, %{"alg" => alg}} when is_binary(alg) -> {:ok, alg}
      _ -> {:error, "JWT header has no alg"}
    end
  end

  defp signature(raw) do
    case base64url_decode(raw) do
      {:ok, signature} -> {:ok, signature}
      :error -> {:error, "JWT signature is not base64url"}
    end
  end

  defp check_signature(signing_input, signature, public_key) do
    if P256.ecdsa_verify_raw(signing_input, signature, public_key),
      do: :ok,
      else: {:error, "JWT signature does not verify"}
  end

  defp claims(payload_json) do
    case Jason.decode(payload_json) do
      {:ok, %{"aud" => aud, "exp" => exp, "sub" => sub}}
      when is_binary(aud) and is_integer(exp) and is_binary(sub) ->
        {:ok, %{audience: aud, expires_at: exp, subject: sub}}

      _ ->
        {:error, "JWT claims must include aud, exp and sub"}
    end
  end

  defp segment(value), do: value |> Jason.encode!() |> base64url_encode()

  # base64url, then UTF-8 text (`bit_array.to_string`).
  defp decode_segment(raw, name) do
    case base64url_decode(raw) do
      {:ok, text} ->
        if String.valid?(text),
          do: {:ok, text},
          else: {:error, "JWT " <> name <> " is not base64url JSON"}

      :error ->
        {:error, "JWT " <> name <> " is not base64url JSON"}
    end
  end

  # base64url -------------------------------------------------------------------

  @doc "Unpadded base64url."
  @spec base64url_encode(binary()) :: String.t()
  def base64url_encode(bytes), do: Base.url_encode64(bytes, padding: false)

  @doc """
  Decode base64url, with or without padding. Standard base64 characters
  (`+`, `/`) are rejected.
  """
  @spec base64url_decode(String.t()) :: {:ok, binary()} | :error
  def base64url_decode(text) do
    unpadded = strip_padding(text, 0)

    if String.match?(unpadded, ~r/\A[A-Za-z0-9_-]*\z/) and rem(byte_size(unpadded), 4) != 1,
      do: Base.url_decode64(unpadded, padding: false),
      else: :error
  end

  defp strip_padding(text, removed) when removed < 2 do
    if String.ends_with?(text, "="),
      do: strip_padding(binary_part(text, 0, byte_size(text) - 1), removed + 1),
      else: text
  end

  defp strip_padding(text, _removed), do: text
end
