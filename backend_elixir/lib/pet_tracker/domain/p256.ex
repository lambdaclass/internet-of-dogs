defmodule PetTracker.Domain.P256 do
  @moduledoc """
  NIST P-256 (secp256r1) primitives for Web Push over OTP's built-in
  `:crypto` application (no third-party NIFs): a port of
  `backend/src/pet_tracker/domain/p256.gleam` and the P-256 and AES-GCM half
  of `backend/src/pet_tracker_crypto_ffi.erl`.

  Keys use the encodings of the Web Push specifications: a public key is the
  65-byte uncompressed point `<<4, x::binary-32, y::binary-32>>` (RFC 8291
  `p256dh`, RFC 8292 `k`), a private key the 32-byte big-endian scalar, and
  an ES256 signature the 64-byte `R || S` of RFC 7515 (section 3.4) rather
  than the ASN.1 DER `SEQUENCE { r INTEGER, s INTEGER }` OpenSSL produces.

  Functions that can fail return `{:ok, value}` or `:error` (Gleam's
  `Result(_, Nil)`); malformed input never raises.
  """

  # Order of the P-256 base point: valid private scalars are 1..N-1.
  @n 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551

  @public_key_size 65
  @private_key_size 32
  @signature_size 64

  @doc "Byte length of an uncompressed public point."
  def public_key_size, do: @public_key_size

  @doc "Byte length of a private scalar."
  def private_key_size, do: @private_key_size

  @doc "Byte length of an ES256 signature (`R || S`)."
  def signature_size, do: @signature_size

  @doc "A fresh random key pair: `{public_key, private_key}`."
  @spec generate_keypair() :: {binary(), binary()}
  def generate_keypair do
    {public, private} = :crypto.generate_key(:ecdh, :prime256v1)
    {public, pad32(private)}
  end

  @doc """
  The public point of a private scalar. Fails unless `private_key` is 32
  bytes encoding a scalar between 1 and the curve order minus 1.
  """
  @spec public_from_private(binary()) :: {:ok, binary()} | :error
  def public_from_private(private_key) do
    if valid_private?(private_key) do
      try do
        case :crypto.generate_key(:ecdh, :prime256v1, private_key) do
          {<<4, _::binary-size(64)>> = public, _} -> {:ok, public}
          _ -> :error
        end
      catch
        _, _ -> :error
      end
    else
      :error
    end
  end

  @doc """
  Whether `public_key` is a 65-byte uncompressed point on P-256. OpenSSL
  rejects points off the curve when deriving a shared secret, so derive one
  with a throwaway key.
  """
  @spec public_key_valid?(binary()) :: boolean()
  def public_key_valid?(<<4, _::binary-size(64)>> = public_key) do
    {_, private} = :crypto.generate_key(:ecdh, :prime256v1)
    match?({:ok, _}, ecdh(public_key, pad32(private)))
  end

  def public_key_valid?(_public_key), do: false

  @doc "ES256 (ECDSA P-256 with SHA-256) over `message`, as the 64-byte `R || S`."
  @spec ecdsa_sign_raw(binary(), binary()) :: {:ok, binary()} | :error
  def ecdsa_sign_raw(message, private_key) do
    if valid_private?(private_key) do
      try do
        :ecdsa |> :crypto.sign(:sha256, message, [private_key, :prime256v1]) |> der_to_raw()
      catch
        _, _ -> :error
      end
    else
      :error
    end
  end

  @doc "Verify a 64-byte `R || S` ES256 signature. Malformed input is `false`."
  @spec ecdsa_verify_raw(binary(), binary(), binary()) :: boolean()
  def ecdsa_verify_raw(
        message,
        <<r::binary-size(32), s::binary-size(32)>>,
        <<4, _::binary-size(64)>> = public_key
      ) do
    :crypto.verify(:ecdsa, :sha256, message, raw_to_der(r, s), [public_key, :prime256v1])
  catch
    _, _ -> false
  end

  def ecdsa_verify_raw(_message, _signature, _public_key), do: false

  @doc """
  ECDH: the 32-byte shared secret (the big-endian X coordinate of
  `private_key * peer_public_key`). Fails for points off the curve.
  """
  @spec ecdh(binary(), binary()) :: {:ok, binary()} | :error
  def ecdh(<<4, _::binary-size(64)>> = peer_public_key, private_key) do
    if valid_private?(private_key) do
      try do
        case :crypto.compute_key(:ecdh, peer_public_key, private_key, :prime256v1) do
          shared when is_binary(shared) and byte_size(shared) <= 32 -> {:ok, pad32(shared)}
          _ -> :error
        end
      catch
        _, _ -> :error
      end
    else
      :error
    end
  end

  def ecdh(_peer_public_key, _private_key), do: :error

  @doc "AES-128-GCM with a 16-byte tag: `{ciphertext, tag}`."
  @spec aes_128_gcm_encrypt(binary(), binary(), binary(), binary()) :: {binary(), binary()}
  def aes_128_gcm_encrypt(key, iv, plaintext, aad),
    do: :crypto.crypto_one_time_aead(:aes_128_gcm, key, iv, plaintext, aad, 16, true)

  @doc """
  The plaintext, or `:error` when the tag does not authenticate the
  ciphertext (or the key, IV or tag has the wrong size).
  """
  @spec aes_128_gcm_decrypt(binary(), binary(), binary(), binary(), binary()) ::
          {:ok, binary()} | :error
  def aes_128_gcm_decrypt(key, iv, ciphertext, aad, tag) do
    case :crypto.crypto_one_time_aead(:aes_128_gcm, key, iv, ciphertext, aad, tag, false) do
      plaintext when is_binary(plaintext) -> {:ok, plaintext}
      _ -> :error
    end
  catch
    _, _ -> :error
  end

  # Internals -------------------------------------------------------------------

  defp valid_private?(<<scalar::unsigned-big-256>>), do: scalar >= 1 and scalar < @n
  defp valid_private?(_private_key), do: false

  defp pad32(bytes) when byte_size(bytes) >= 32, do: bytes
  defp pad32(bytes), do: <<0::size((32 - byte_size(bytes)) * 8), bytes::binary>>

  # DER `SEQUENCE { INTEGER r, INTEGER s }` -> `R || S`. A P-256 signature is
  # at most 72 bytes, so every length fits in one byte (short form).
  defp der_to_raw(<<0x30, length, body::binary-size(length)>>) do
    with <<0x02, r_length, r::binary-size(r_length), 0x02, s_length, s::binary-size(s_length)>> <-
           body,
         {:ok, r32} <- der_integer_to_32(r),
         {:ok, s32} <- der_integer_to_32(s) do
      {:ok, r32 <> s32}
    else
      _ -> :error
    end
  end

  defp der_to_raw(_der), do: :error

  # A DER INTEGER is minimal two's complement: it gains a leading zero byte
  # when the high bit is set and drops leading zero bytes otherwise.
  defp der_integer_to_32(bytes) do
    stripped = strip_leading_zeros(bytes)
    if byte_size(stripped) <= 32, do: {:ok, pad32(stripped)}, else: :error
  end

  defp raw_to_der(r, s) do
    r_int = der_integer(r)
    s_int = der_integer(s)

    body =
      <<0x02, byte_size(r_int), r_int::binary, 0x02, byte_size(s_int), s_int::binary>>

    <<0x30, byte_size(body), body::binary>>
  end

  defp der_integer(bytes) do
    case strip_leading_zeros(bytes) do
      <<>> -> <<0>>
      <<high, _::binary>> = stripped when high >= 0x80 -> <<0, stripped::binary>>
      stripped -> stripped
    end
  end

  defp strip_leading_zeros(<<0, rest::binary>>), do: strip_leading_zeros(rest)
  defp strip_leading_zeros(bytes), do: bytes
end
