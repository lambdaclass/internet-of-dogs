defmodule PetTracker.Domain.Sharing do
  @moduledoc """
  Community map visibility of a device (`devices.map_visibility`).
  """

  @type visibility :: :community | :private | :lost_only

  @spec visibility_to_string(visibility()) :: String.t()
  def visibility_to_string(:community), do: "community"
  def visibility_to_string(:private), do: "private"
  def visibility_to_string(:lost_only), do: "lost_only"

  @spec visibility_from_string(term()) :: {:ok, visibility()} | {:error, String.t()}
  def visibility_from_string("community"), do: {:ok, :community}
  def visibility_from_string("private"), do: {:ok, :private}
  def visibility_from_string("lost_only"), do: {:ok, :lost_only}

  def visibility_from_string(_),
    do: {:error, "map_visibility must be one of: community, private, lost_only"}
end
