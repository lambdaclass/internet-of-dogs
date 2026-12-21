defmodule InternetOfDogs.DB.MobilePushTokens do
  @moduledoc """
  Owner mobile push tokens (see `InternetOfDogs.Domain.MobilePushToken`). Every
  query is scoped to the owner, so another owner's token behaves exactly
  like one that does not exist (`:not_found`), as in
  `InternetOfDogs.DB.PushSubscriptions`.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.MobilePushToken

  @columns "id::text, owner_id::text, platform, provider, token, device_label,\n  created_at, updated_at"

  @doc """
  Store a token. Registering the same token again (the app starting up, or
  switching the label) updates its platform, provider and label, bumps
  `updated_at` and keeps its id.
  """
  @spec upsert(String.t(), MobilePushToken.new_token()) ::
          {:ok, MobilePushToken.t()} | {:error, DB.error()}
  def upsert(owner_id, new) do
    sql =
      "INSERT INTO mobile_push_tokens (owner_id, platform, provider, token, device_label)\n" <>
        "     VALUES ($1, $2, $3, $4, $5)\n" <>
        "     ON CONFLICT (owner_id, token) DO UPDATE\n" <>
        "       SET platform = EXCLUDED.platform,\n" <>
        "           provider = EXCLUDED.provider,\n" <>
        "           device_label = EXCLUDED.device_label,\n" <>
        "           updated_at = NOW()\n" <>
        "     RETURNING " <> @columns

    params = [
      DB.uuid_param(owner_id),
      MobilePushToken.platform_to_string(new.platform),
      MobilePushToken.provider_to_string(new.provider),
      new.token,
      new.device_label
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc "An owner's tokens, oldest first."
  @spec list_for_owner(String.t()) :: {:ok, [MobilePushToken.t()]} | {:error, DB.error()}
  def list_for_owner(owner_id) do
    sql =
      "SELECT " <>
        @columns <> " FROM mobile_push_tokens WHERE owner_id = $1 ORDER BY created_at, id"

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), &decode/1)
  end

  @spec delete(String.t(), String.t()) :: :ok | {:error, DB.error()}
  def delete(owner_id, id) do
    sql = "DELETE FROM mobile_push_tokens WHERE id = $1 AND owner_id = $2"
    DB.affected_some(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id)]))
  end

  defp decode([id, owner_id, platform, provider, token, device_label, created_at, updated_at]) do
    {:ok, platform} = MobilePushToken.platform_from_string(platform)
    {:ok, provider} = MobilePushToken.provider_from_string(provider)

    %{
      id: id,
      owner_id: owner_id,
      platform: platform,
      provider: provider,
      token: token,
      device_label: device_label,
      created_at: DB.timestamp(created_at),
      updated_at: DB.timestamp(updated_at)
    }
  end
end
