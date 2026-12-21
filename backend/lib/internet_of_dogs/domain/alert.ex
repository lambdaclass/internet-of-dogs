defmodule InternetOfDogs.Domain.Alert do
  @moduledoc """
  Alerts raised when a device crosses a safe zone boundary or its battery runs
  low.
  """

  alias InternetOfDogs.Domain.{Time, Validation}

  @type alert_type :: :exited_safe_zone | :entered_safe_zone | :low_battery | :critical_battery

  @typedoc """
  How far the point that raised a safe zone alert was from the zone: from a
  circle's center, or from a polygon (0 inside it).
  """
  @type zone_distance :: {:from_center, float()} | {:from_boundary, float()}

  @type t :: %{
          id: String.t(),
          device_id: String.t(),
          safe_zone_id: String.t() | nil,
          alert_type: alert_type(),
          message: String.t(),
          latitude: float(),
          longitude: float(),
          recorded_at: Time.t(),
          created_at: Time.t(),
          acknowledged_at: Time.t() | nil
        }

  @doc "The value stored in the `alerts.alert_type` column."
  @spec type_to_string(alert_type()) :: String.t()
  def type_to_string(:exited_safe_zone), do: "exited_safe_zone"
  def type_to_string(:entered_safe_zone), do: "entered_safe_zone"
  def type_to_string(:low_battery), do: "low_battery"
  def type_to_string(:critical_battery), do: "critical_battery"

  @spec type_from_string(String.t()) :: {:ok, alert_type()} | :error
  def type_from_string("exited_safe_zone"), do: {:ok, :exited_safe_zone}
  def type_from_string("entered_safe_zone"), do: {:ok, :entered_safe_zone}
  def type_from_string("low_battery"), do: {:ok, :low_battery}
  def type_from_string("critical_battery"), do: {:ok, :critical_battery}
  def type_from_string(_), do: :error

  @doc """
  The human-readable message stored with a safe zone alert: "entered" for
  `:entered_safe_zone`, "left" otherwise, followed by the distance from a
  circle's center, the distance outside a polygon when it left, or "inside
  the boundary" when it entered a polygon. Battery alert messages are built
  by `InternetOfDogs.Domain.Battery.alert_message/3`.
  """
  @spec message(alert_type(), String.t(), String.t(), zone_distance()) :: String.t()
  def message(alert_type, device_name, zone_name, distance) do
    entered = alert_type == :entered_safe_zone
    action = if entered, do: " entered safe zone '", else: " left safe zone '"

    position =
      case {distance, entered} do
        {{:from_center, metres}, _} -> metres_text(metres) <> " from center"
        {{:from_boundary, _}, true} -> "inside the boundary"
        {{:from_boundary, metres}, false} -> metres_text(metres) <> " outside the boundary"
      end

    device_name <> action <> zone_name <> "' (" <> position <> ")"
  end

  defp metres_text(metres),
    do: Validation.float_to_string(Validation.to_precision(metres, 1)) <> " m"

  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(alert) do
    Jason.OrderedObject.new([
      {"id", alert.id},
      {"device_id", alert.device_id},
      {"safe_zone_id", alert.safe_zone_id},
      {"alert_type", type_to_string(alert.alert_type)},
      {"message", alert.message},
      {"latitude", alert.latitude},
      {"longitude", alert.longitude},
      {"recorded_at", Time.to_rfc3339(alert.recorded_at)},
      {"created_at", Time.to_rfc3339(alert.created_at)},
      {"acknowledged_at", nullable_time(alert.acknowledged_at)}
    ])
  end

  defp nullable_time(nil), do: nil
  defp nullable_time(timestamp), do: Time.to_rfc3339(timestamp)
end
