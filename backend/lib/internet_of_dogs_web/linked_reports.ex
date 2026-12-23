defmodule InternetOfDogsWeb.LinkedReports do
  @moduledoc """
  Keeps Lost & Found reports in step with the collar they are linked to:
  when a pet's lost report is cleared, by its owner or by an admin, its
  community reports are over too.
  """

  require Logger

  alias InternetOfDogs.DB.CommunityReports
  alias InternetOfDogs.Events

  @doc """
  Mark the active reports about a device as reunited and tell the public
  feed. The lost report itself is already cleared, so a failure here is
  logged and does not fail the request; the owner can still resolve the
  report by hand.
  """
  @spec resolve(String.t()) :: :ok
  def resolve(device_id) do
    case CommunityReports.resolve_for_device(device_id) do
      {:ok, ids} ->
        Enum.each(ids, &Events.publish({:community_report_resolved, &1, :reunited}))

      {:error, reason} ->
        Logger.error("Could not resolve linked community reports: " <> inspect(reason))
    end
  end
end
