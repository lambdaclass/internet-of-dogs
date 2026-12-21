defmodule InternetOfDogsWeb.PushController do
  @moduledoc """
  Push endpoints: the VAPID public key and the caller's browser Web Push
  subscriptions (ported from the original Gleam backend), and the caller's
  native mobile push tokens (Expo). Another owner's subscription or token
  answers `404`, exactly like one that does not exist.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.Context
  alias InternetOfDogs.DB.{MobilePushTokens, PushSubscriptions}
  alias InternetOfDogs.Domain.{MobilePushToken, PushSubscription}
  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, Responses}

  @doc """
  `GET /api/v1/push/vapid-public-key`: the `applicationServerKey` for
  `PushManager.subscribe`, or `503` when Web Push is disabled.
  """
  def vapid_public_key(conn, _params) do
    with {:ok, _owner} <- Auth.require_owner(conn) do
      case Context.get().vapid_public_key do
        nil -> web_push_disabled(conn)
        public_key -> Responses.json(conn, 200, %{"public_key" => public_key})
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/push/subscriptions`"
  def index(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn) do
      case PushSubscriptions.list_for_owner(owner.id) do
        {:ok, found} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"subscriptions", Enum.map(found, &PushSubscription.to_json/1)}
            ])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/push/subscriptions`: store a browser subscription, or update
  the keys of the caller's subscription with the same endpoint.
  """
  def create(conn, _params) do
    context = Context.get()

    with {:ok, owner} <- Auth.require_owner(conn),
         :ok <- require_web_push(conn, context),
         {:ok, conn, payload} <- JsonBody.read(conn, &PushSubscription.decode_request/1),
         {:ok, new} <-
           Guards.valid(
             conn,
             PushSubscription.validate(payload, context.allow_insecure_delivery_urls)
           ) do
      case PushSubscriptions.upsert(owner.id, new) do
        {:ok, stored} -> Responses.json(conn, 201, PushSubscription.to_json(stored))
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`DELETE /api/v1/push/subscriptions/:id`"
  def delete(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Subscription id") do
      case PushSubscriptions.delete(owner.id, id) do
        :ok -> Responses.no_content(conn)
        {:error, :not_found} -> Responses.not_found(conn, "Push subscription not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/push/mobile-tokens`"
  def index_mobile_tokens(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn) do
      case MobilePushTokens.list_for_owner(owner.id) do
        {:ok, found} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"tokens", Enum.map(found, &MobilePushToken.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/push/mobile-tokens`: store a mobile app's push token, or
  update the platform, provider and label of the caller's token with the
  same value. Unlike Web Push, it needs no server keys, so it is never
  `503`.
  """
  def create_mobile_token(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &MobilePushToken.decode_request/1),
         {:ok, new} <- Guards.valid(conn, MobilePushToken.validate(payload)) do
      case MobilePushTokens.upsert(owner.id, new) do
        {:ok, stored} -> Responses.json(conn, 201, MobilePushToken.to_json(stored))
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`DELETE /api/v1/push/mobile-tokens/:id`"
  def delete_mobile_token(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Token id") do
      case MobilePushTokens.delete(owner.id, id) do
        :ok -> Responses.no_content(conn)
        {:error, :not_found} -> Responses.not_found(conn, "Mobile push token not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  defp require_web_push(conn, %{vapid_public_key: nil}), do: {:halt, web_push_disabled(conn)}
  defp require_web_push(_conn, _context), do: :ok

  defp web_push_disabled(conn) do
    Responses.error(
      conn,
      503,
      "Web Push is not configured: set VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY"
    )
  end
end
