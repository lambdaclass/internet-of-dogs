defmodule PetTracker.Domain.WebPush do
  @moduledoc """
  Web Push message encryption (RFC 8291) with the `aes128gcm` content coding
  (RFC 8188), a port of `backend/src/pet_tracker/domain/web_push.gleam`.

  Every message gets a fresh application server key pair and a random
  16-byte salt. The shared secret is the ECDH of that key with the
  subscription's `p256dh` key, mixed with the subscription's `auth` secret:

      PRK_key = HMAC-SHA-256(auth_secret, ecdh_secret)
      IKM     = HMAC-SHA-256(PRK_key, "WebPush: info" || 0x00 || ua_public || as_public || 0x01)
      PRK     = HMAC-SHA-256(salt, IKM)
      CEK     = HMAC-SHA-256(PRK, "Content-Encoding: aes128gcm" || 0x00 || 0x01)[0..16]
      NONCE   = HMAC-SHA-256(PRK, "Content-Encoding: nonce" || 0x00 || 0x01)[0..12]

  The payload is sent as a single record: `payload || 0x02` encrypted with
  AES-128-GCM, framed as
  `salt (16) || rs (4, = 4096) || idlen (1, = 65) || as_public (65) || ciphertext || tag (16)`.
  """

  alias PetTracker.Domain.{P256, Uuid}

  @record_size 4096
  @header_size 86
  @max_payload_size 3993
  @auth_secret_size 16
  @salt_size 16
  @tag_size 16

  @typedoc "The secrets derived for one message (RFC 8291, section 3.4)."
  @type keys :: %{ikm: binary(), prk: binary(), cek: binary(), nonce: binary()}

  @doc """
  The record size advertised in the header. The whole message is a single
  record no larger than this.
  """
  def record_size, do: @record_size

  @doc "Bytes of the `aes128gcm` header: salt, rs, idlen and the 65-byte key."
  def header_size, do: @header_size

  @doc """
  Largest payload RFC 8291 lets a push service accept: 4096 bytes of body
  minus the header, the padding delimiter and the authentication tag.
  """
  def max_payload_size, do: @max_payload_size

  @doc "Bytes of the subscription's `auth` secret."
  def auth_secret_size, do: @auth_secret_size

  @doc """
  Encrypt `payload` for a subscription, with a fresh ephemeral key pair and
  salt. `subscriber_public` is the decoded `p256dh` key and
  `subscriber_auth` the decoded `auth` secret.
  """
  @spec encrypt(binary(), binary(), binary()) :: {:ok, binary()} | {:error, String.t()}
  def encrypt(payload, subscriber_public, subscriber_auth) do
    {as_public, as_private} = P256.generate_keypair()

    encrypt_with_ephemeral(
      payload,
      subscriber_public,
      subscriber_auth,
      as_public,
      as_private,
      :crypto.strong_rand_bytes(@salt_size)
    )
  end

  @doc """
  `encrypt/3` with a given application server key pair and salt, which makes
  the output deterministic (RFC 8291, Appendix A). Never reuse a key pair or
  salt for real messages.
  """
  @spec encrypt_with_ephemeral(binary(), binary(), binary(), binary(), binary(), binary()) ::
          {:ok, binary()} | {:error, String.t()}
  def encrypt_with_ephemeral(
        payload,
        subscriber_public,
        subscriber_auth,
        as_public,
        as_private,
        salt
      ) do
    with :ok <- check_size(payload, @max_payload_size, "payload"),
         :ok <- check_auth(subscriber_auth),
         :ok <- check_salt(salt),
         {:ok, ecdh_secret} <-
           ecdh(subscriber_public, as_private, "subscriber key is not a valid P-256 public key") do
      keys = derive_keys(ecdh_secret, subscriber_auth, subscriber_public, as_public, salt)
      # A single, final record: the 0x02 delimiter and no padding.
      {ciphertext, tag} =
        P256.aes_128_gcm_encrypt(keys.cek, keys.nonce, <<payload::binary, 2>>, "")

      {:ok,
       <<salt::binary, @record_size::size(32), 65::size(8), as_public::binary, ciphertext::binary,
         tag::binary>>}
    end
  end

  @doc """
  Decrypt a message encrypted for the subscription whose key pair is
  `subscriber_private` / `subscriber_public` and whose auth secret is
  `subscriber_auth`. This is what a browser does; the backend only uses it in
  tests, to prove messages really decrypt.
  """
  @spec decrypt(binary(), binary(), binary(), binary()) :: {:ok, binary()} | {:error, String.t()}
  def decrypt(body, subscriber_private, subscriber_public, subscriber_auth) do
    with :ok <- check_auth(subscriber_auth) do
      case body do
        <<salt::binary-size(16), rs::size(32), 65::size(8), key_and_record::binary>> ->
          decrypt_record(
            salt,
            rs,
            key_and_record,
            subscriber_private,
            subscriber_public,
            subscriber_auth
          )

        _ ->
          {:error, "body is not an aes128gcm message with a 65-byte key id"}
      end
    end
  end

  defp decrypt_record(
         salt,
         rs,
         key_and_record,
         subscriber_private,
         subscriber_public,
         subscriber_auth
       ) do
    idlen = 65
    record_length = byte_size(key_and_record) - idlen

    with {:ok, as_public, record} <- split_header(key_and_record, idlen),
         :ok <-
           if(record_length > @tag_size and record_length <= rs,
             do: :ok,
             else: {:error, "the message must be one record of at most rs bytes"}
           ),
         ciphertext = binary_part(record, 0, record_length - @tag_size),
         tag = binary_part(record, record_length - @tag_size, @tag_size),
         {:ok, ecdh_secret} <-
           ecdh(as_public, subscriber_private, "sender key is not a valid P-256 public key"),
         keys = derive_keys(ecdh_secret, subscriber_auth, subscriber_public, as_public, salt),
         {:ok, plaintext} <- decrypt_aead(keys, ciphertext, tag) do
      strip_padding(plaintext, byte_size(plaintext) - 1)
    end
  end

  defp split_header(key_and_record, idlen) when byte_size(key_and_record) >= idlen do
    <<as_public::binary-size(^idlen), record::binary>> = key_and_record
    {:ok, as_public, record}
  end

  defp split_header(_key_and_record, _idlen), do: {:error, "truncated header"}

  defp decrypt_aead(keys, ciphertext, tag) do
    case P256.aes_128_gcm_decrypt(keys.cek, keys.nonce, ciphertext, "", tag) do
      {:ok, plaintext} -> {:ok, plaintext}
      :error -> {:error, "authentication failed"}
    end
  end

  @doc "Derive the IKM, PRK, content encryption key and nonce."
  @spec derive_keys(binary(), binary(), binary(), binary(), binary()) :: keys()
  def derive_keys(ecdh_secret, auth_secret, ua_public, as_public, salt) do
    prk_key = hkdf_extract(auth_secret, ecdh_secret)
    key_info = <<"WebPush: info", 0, ua_public::binary, as_public::binary>>
    ikm = hkdf_expand(prk_key, key_info, 32)
    prk = hkdf_extract(salt, ikm)

    %{
      ikm: ikm,
      prk: prk,
      cek: hkdf_expand(prk, <<"Content-Encoding: aes128gcm", 0>>, 16),
      nonce: hkdf_expand(prk, <<"Content-Encoding: nonce", 0>>, 12)
    }
  end

  @doc """
  The RFC 8030 `Topic` of an alert's push message: the alert id's 32
  lowercase hex digits. A push service keeps at most one undelivered message
  per topic, so retries of the same alert replace each other while the
  browser is offline instead of piling up.
  """
  @spec push_topic(Uuid.t()) :: String.t()
  def push_topic(alert_id), do: String.replace(alert_id, "-", "")

  # HKDF (RFC 5869) with SHA-256, for outputs of at most 32 bytes ---------------

  defp hkdf_extract(salt, ikm), do: :crypto.mac(:hmac, :sha256, salt, ikm)

  defp hkdf_expand(prk, info, length) do
    block = :crypto.mac(:hmac, :sha256, prk, <<info::binary, 1>>)
    binary_part(block, 0, length)
  end

  # Internals ------------------------------------------------------------------

  defp ecdh(public, private, message) do
    case P256.ecdh(public, private) do
      {:ok, secret} -> {:ok, secret}
      :error -> {:error, message}
    end
  end

  defp check_size(value, max, name) do
    if byte_size(value) <= max,
      do: :ok,
      else: {:error, name <> " must be at most " <> Integer.to_string(max) <> " bytes"}
  end

  defp check_auth(auth) when byte_size(auth) == @auth_secret_size, do: :ok
  defp check_auth(_auth), do: {:error, "auth secret must be 16 bytes"}

  defp check_salt(salt) when byte_size(salt) == @salt_size, do: :ok
  defp check_salt(_salt), do: {:error, "salt must be 16 bytes"}

  # Drop the zero padding after the record delimiter. The last non-zero byte
  # must be 0x02, the delimiter of the final record.
  defp strip_padding(_record, index) when index < 0, do: {:error, "record has no delimiter"}

  defp strip_padding(record, index) do
    case :binary.at(record, index) do
      0 -> strip_padding(record, index - 1)
      2 -> {:ok, binary_part(record, 0, index)}
      _ -> {:error, "record must end with the final record delimiter 0x02"}
    end
  end
end
