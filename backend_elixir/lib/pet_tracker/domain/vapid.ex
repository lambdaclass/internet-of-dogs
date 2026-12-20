defmodule PetTracker.Domain.Vapid do
  @moduledoc """
  VAPID (RFC 8292) application server keys: the P-256 key pair that signs Web
  Push messages, read from `VAPID_PUBLIC_KEY` / `VAPID_PRIVATE_KEY`.

  Keys are unpadded base64url (padding is tolerated): the public key is the
  65-byte uncompressed point, the private key the 32-byte big-endian scalar.
  Signing and delivery arrive with the delivery worker in a later PR; PR 1
  only validates the configuration exactly like the Gleam backend.
  """

  alias PetTracker.Domain.Validation

  @public_key_size 65
  @private_key_size 32
  @default_subject "mailto:alerts@pet-tracker.local"
  # Order of the P-256 base point: valid private scalars are 1..n-1.
  @p256_n 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551

  @type keypair :: %{public_key: binary(), private_key: binary()}

  @spec default_subject() :: String.t()
  def default_subject, do: @default_subject

  @doc "A fresh random key pair."
  @spec generate() :: keypair()
  def generate do
    {public, private} = :crypto.generate_key(:ecdh, :prime256v1)
    %{public_key: public, private_key: pad32(private)}
  end

  @doc "Decode and check a configured key pair: sizes, encoding, and that they belong together."
  @spec from_env(String.t(), String.t()) :: {:ok, keypair()} | {:error, String.t()}
  def from_env(public_key, private_key) do
    with {:ok, public} <- decode_key(public_key, "VAPID_PUBLIC_KEY", @public_key_size),
         {:ok, private} <- decode_key(private_key, "VAPID_PRIVATE_KEY", @private_key_size) do
      case public_from_private(private) do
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

  defp public_from_private(<<scalar::unsigned-big-256>> = private)
       when scalar >= 1 and scalar < @p256_n do
    case :crypto.generate_key(:ecdh, :prime256v1, private) do
      {<<4, _::binary-size(64)>> = public, _} -> {:ok, public}
      _ -> :error
    end
  rescue
    _ -> :error
  end

  defp public_from_private(_private), do: :error

  defp pad32(bytes) when byte_size(bytes) >= 32, do: bytes
  defp pad32(bytes), do: :binary.copy(<<0>>, 32 - byte_size(bytes)) <> bytes
end
