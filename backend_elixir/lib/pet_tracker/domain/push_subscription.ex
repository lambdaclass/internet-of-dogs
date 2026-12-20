defmodule PetTracker.Domain.PushSubscription do
  @moduledoc """
  Browser Web Push subscriptions (`PushSubscription` in the Push API), a
  port of `backend/src/pet_tracker/domain/push_subscription.gleam`.

  A browser subscribes with the server's VAPID public key and hands the
  result to `POST /api/v1/push/subscriptions` in the shape
  `PushSubscription.toJSON()` produces:

      {"endpoint": "https://push.example.net/...",
       "expirationTime": null,
       "keys": {"p256dh": "<base64url>", "auth": "<base64url>"},
       "user_agent": "optional label"}

  `p256dh` is the browser's P-256 public key (65 bytes, uncompressed) and
  `auth` a 16-byte secret; both feed the RFC 8291 encryption of every
  message. They are stored as canonical unpadded base64url.
  """

  alias PetTracker.Domain.{Decode, P256, Time, Uuid, Validation, Vapid, WebPush, Webhook}

  @max_user_agent_length 512
  @auth_error "keys.auth must be a base64url-encoded 16-byte secret"

  @typedoc "A stored subscription. `p256dh` and `auth` are unpadded base64url."
  @type t :: %{
          id: Uuid.t(),
          owner_id: Uuid.t(),
          endpoint: String.t(),
          p256dh: String.t(),
          auth: String.t(),
          user_agent: String.t() | nil,
          created_at: Time.t()
        }

  @typedoc "A validated subscription, ready to store."
  @type new_subscription :: %{
          endpoint: String.t(),
          p256dh: String.t(),
          auth: String.t(),
          user_agent: String.t() | nil
        }

  @type request :: %{
          endpoint: String.t(),
          p256dh: String.t(),
          auth: String.t(),
          user_agent: String.t() | nil
        }

  def max_user_agent_length, do: @max_user_agent_length

  @doc """
  Decode `PushSubscription.toJSON()` plus an optional `user_agent`.
  `expirationTime` and any other field are ignored.
  """
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(json) do
    with {:ok, endpoint} <- Decode.field(json, "endpoint", &Decode.string/1),
         {:ok, p256dh} <- Decode.subfield(json, ["keys", "p256dh"], &Decode.string/1),
         {:ok, auth} <- Decode.subfield(json, ["keys", "auth"], &Decode.string/1),
         {:ok, user_agent} <- Decode.nullable_field(json, "user_agent", &Decode.string/1) do
      {:ok, %{endpoint: endpoint, p256dh: p256dh, auth: auth, user_agent: user_agent}}
    end
  end

  @spec validate(request(), boolean()) :: {:ok, new_subscription()} | {:error, String.t()}
  def validate(request, allow_insecure) do
    with {:ok, endpoint} <-
           Webhook.validate_url_field(request.endpoint, "endpoint", allow_insecure),
         {:ok, p256dh} <- validate_p256dh(request.p256dh),
         {:ok, auth} <- validate_auth(request.auth),
         {:ok, user_agent} <- validate_user_agent(request.user_agent) do
      {:ok,
       %{
         endpoint: endpoint,
         p256dh: Vapid.base64url_encode(p256dh),
         auth: Vapid.base64url_encode(auth),
         user_agent: user_agent
       }}
    end
  end

  @doc "The decoded `p256dh` key: a 65-byte uncompressed point on P-256."
  @spec validate_p256dh(String.t()) :: {:ok, binary()} | {:error, String.t()}
  def validate_p256dh(raw) do
    case Vapid.base64url_decode(Validation.trim(raw)) do
      {:ok, <<4, _::binary-size(64)>> = key} ->
        if P256.public_key_valid?(key),
          do: {:ok, key},
          else: {:error, "keys.p256dh is not a point on the P-256 curve"}

      _ ->
        {:error,
         "keys.p256dh must be a base64url-encoded uncompressed P-256 public key (65 bytes)"}
    end
  end

  @doc "The decoded `auth` secret: 16 bytes."
  @spec validate_auth(String.t()) :: {:ok, binary()} | {:error, String.t()}
  def validate_auth(raw) do
    auth_secret_size = WebPush.auth_secret_size()

    case Vapid.base64url_decode(Validation.trim(raw)) do
      {:ok, secret} when byte_size(secret) == auth_secret_size -> {:ok, secret}
      _ -> {:error, @auth_error}
    end
  end

  defp validate_user_agent(nil), do: {:ok, nil}

  defp validate_user_agent(raw) do
    case Validation.trim(raw) do
      "" ->
        {:ok, nil}

      user_agent ->
        if :string.length(user_agent) <= @max_user_agent_length,
          do: {:ok, user_agent},
          else: {:error, "user_agent must be at most #{@max_user_agent_length} characters"}
    end
  end

  @doc """
  A subscription as the API returns it: no keys (only the delivery worker
  needs them) and no owner.
  """
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(subscription) do
    Jason.OrderedObject.new([
      {"id", subscription.id},
      {"endpoint", subscription.endpoint},
      {"user_agent", subscription.user_agent},
      {"created_at", Time.to_rfc3339(subscription.created_at)}
    ])
  end
end
