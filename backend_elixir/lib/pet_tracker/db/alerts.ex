defmodule PetTracker.DB.Alerts do
  @moduledoc """
  Alert rows. SQL identical to `backend/src/pet_tracker/db/alerts.gleam`.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.{Alert, Time}

  @columns "id::text, device_id::text, safe_zone_id::text, alert_type,\n  message, latitude, longitude, recorded_at, created_at, acknowledged_at"

  @typedoc "An alert to store. `safe_zone_id` is `nil` for battery alerts."
  @type new_alert :: %{
          device_id: String.t(),
          safe_zone_id: String.t() | nil,
          alert_type: Alert.alert_type(),
          message: String.t(),
          latitude: float(),
          longitude: float(),
          recorded_at: Time.t()
        }

  @spec insert(new_alert()) :: {:ok, Alert.t()} | {:error, DB.error()}
  def insert(new) do
    sql =
      "INSERT INTO alerts (device_id, safe_zone_id, alert_type, message, " <>
        "latitude, longitude, recorded_at) " <>
        "VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING " <> @columns

    params = [
      DB.uuid_param(new.device_id),
      DB.uuid_param(new.safe_zone_id),
      Alert.type_to_string(new.alert_type),
      new.message,
      new.latitude,
      new.longitude,
      DB.timestamp_param(new.recorded_at)
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  defp decode([
         id,
         device_id,
         safe_zone_id,
         alert_type,
         message,
         latitude,
         longitude,
         recorded_at,
         created_at,
         acknowledged_at
       ]) do
    {:ok, alert_type} = Alert.type_from_string(alert_type)

    %{
      id: id,
      device_id: device_id,
      safe_zone_id: safe_zone_id,
      alert_type: alert_type,
      message: message,
      latitude: latitude,
      longitude: longitude,
      recorded_at: DB.timestamp(recorded_at),
      created_at: DB.timestamp(created_at),
      acknowledged_at: DB.timestamp(acknowledged_at)
    }
  end
end
