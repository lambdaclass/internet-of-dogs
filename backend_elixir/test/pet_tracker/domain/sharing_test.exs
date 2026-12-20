defmodule PetTracker.Domain.SharingTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/sharing_test.gleam`.

  Not ported: `patch_accepts_any_non_empty_subset_test` and
  `patch_rejects_invalid_bodies_test`, because `sharing.patch_decoder` /
  `sharing.validate_patch` (`PATCH /api/v1/devices/:id/sharing`) are not part
  of the port yet.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.Sharing

  test "visibility strings" do
    assert Sharing.visibility_to_string(:community) === "community"
    assert Sharing.visibility_to_string(:private) === "private"
    assert Sharing.visibility_to_string(:lost_only) === "lost_only"
    assert Sharing.visibility_from_string("lost_only") === {:ok, :lost_only}

    assert Sharing.visibility_from_string("public") ===
             {:error, "map_visibility must be one of: community, private, lost_only"}
  end
end
