defmodule PetTracker.Domain.PolygonTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/polygon_test.gleam`.
  Every Gleam test is ported. Gleam's `==` is `===` here, so `0.0` and `-0.0`
  differ like they do in the Gleam assertions.

  The randomized property test that exercises `Polygon.contains?/3` (240
  trials of a seeded LCG over concave and antimeridian rings) lives in the
  Gleam `geofence_test.gleam`, so it is ported in `geofence_test.exs`.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.Polygon

  # Fixtures --------------------------------------------------------------------

  # Close a ring by repeating its first vertex.
  defp ring(points) do
    [first | _] = vertices = Enum.map(points, fn {lat, lng} -> %{lat: lat, lng: lng} end)
    vertices ++ [first]
  end

  defp vertex(lat, lng), do: %{lat: lat, lng: lng}

  defp square, do: ring([{0.0, 0.0}, {0.0, 1.0}, {1.0, 1.0}, {1.0, 0.0}])

  # An L around Buenos Aires: a 4 x 1.5 bottom arm and a 1.5 x 4 left arm
  # (units of 0.001 degrees). The notch is lat 1.5..4, lng 1.5..4.
  defp l_shape do
    lat = fn units -> -34.6 + units * 0.001 end
    lng = fn units -> -58.38 + units * 0.001 end

    ring([
      {lat.(0.0), lng.(0.0)},
      {lat.(0.0), lng.(4.0)},
      {lat.(1.5), lng.(4.0)},
      {lat.(1.5), lng.(1.5)},
      {lat.(4.0), lng.(1.5)},
      {lat.(4.0), lng.(0.0)}
    ])
  end

  # A U: a 5 x 1.5 base with two 1.5 wide arms. The notch is lat 1.5..4,
  # lng 1.5..3.5.
  defp u_shape do
    lat = fn units -> -34.6 + units * 0.001 end
    lng = fn units -> -58.38 + units * 0.001 end

    ring([
      {lat.(0.0), lng.(0.0)},
      {lat.(0.0), lng.(5.0)},
      {lat.(4.0), lng.(5.0)},
      {lat.(4.0), lng.(3.5)},
      {lat.(1.5), lng.(3.5)},
      {lat.(1.5), lng.(1.5)},
      {lat.(4.0), lng.(1.5)},
      {lat.(4.0), lng.(0.0)}
    ])
  end

  # A rectangle around Fiji from 179.9 to -179.9 (0.2 degrees across 180).
  defp fiji do
    ring([{-17.0, 179.9}, {-17.0, -179.9}, {-16.8, -179.9}, {-16.8, 179.9}])
  end

  # A concave L across the antimeridian: the bottom arm runs from 179.8 to
  # -179.8 and the notch (lat -16.85..-16.6, lng 179.95..-179.8) contains 180.
  defp fiji_l do
    ring([
      {-17.0, 179.8},
      {-17.0, -179.8},
      {-16.85, -179.8},
      {-16.85, 179.95},
      {-16.6, 179.95},
      {-16.6, 179.8}
    ])
  end

  defp valid(vertices) do
    assert {:ok, validated} = Polygon.validate(vertices)
    validated
  end

  defp error(vertices) do
    assert {:error, message} = Polygon.validate(vertices)
    message
  end

  # `int.range(from: 0, to: count, with: [], run: ...)`: points on a convex
  # parabola arc, newest first.
  defp arc(count) do
    Enum.reduce(0..(count - 1)//1, [], fn i, points ->
      x = i * 0.001
      [{x * x, x} | points]
    end)
  end

  # Valid rings -----------------------------------------------------------------

  test "valid rings in both orientations" do
    Enum.each([square(), l_shape(), u_shape(), fiji(), fiji_l()], fn vertices ->
      assert Polygon.vertices(valid(vertices)) === vertices
      reversed = Enum.reverse(vertices)
      assert Polygon.vertices(valid(reversed)) === reversed
    end)
  end

  test "accepts the maximum number of vertices" do
    # 255 distinct points on a convex parabola arc, plus the closing vertex.
    vertices = ring(Enum.reverse(arc(255)))
    assert length(vertices) === Polygon.max_vertices()
    assert {:ok, _} = Polygon.validate(vertices)
  end

  test "accepts rings touching the antimeridian" do
    # Vertices on 180 without crossing it, from either side.
    assert {:ok, _} =
             Polygon.validate(ring([{0.0, 179.0}, {0.0, 180.0}, {1.0, 180.0}, {1.0, 179.0}]))

    assert {:ok, _} =
             Polygon.validate(ring([{0.0, -180.0}, {0.0, -179.0}, {1.0, -179.0}, {1.0, -180.0}]))
  end

  # Invalid rings ---------------------------------------------------------------

  test "rejects too few or too many entries" do
    too_few =
      "vertices must have at least 4 entries: 3 distinct vertices and the first one repeated at the end to close the ring"

    assert error([]) === too_few
    assert error(ring([{0.0, 0.0}, {1.0, 1.0}])) === too_few
    # Three distinct vertices, but the ring is not closed.
    assert error([vertex(0.0, 0.0), vertex(0.0, 1.0), vertex(1.0, 1.0)]) === too_few

    assert error(ring(arc(256))) === "vertices must have at most 256 entries"
  end

  test "rejects unclosed rings" do
    assert error([vertex(0.0, 0.0), vertex(0.0, 1.0), vertex(1.0, 1.0), vertex(1.0, 0.0)]) ===
             "vertices must form a closed ring: the last vertex must repeat the first one"
  end

  test "rejects out of range coordinates" do
    assert error(ring([{0.0, 0.0}, {91.0, 1.0}, {1.0, 1.0}])) ===
             "vertices[1].lat must be between -90.0 and 90.0"

    assert error(ring([{0.0, 0.0}, {1.0, 1.0}, {1.0, -180.5}])) ===
             "vertices[2].lng must be between -180.0 and 180.0"
  end

  test "rejects repeated vertices" do
    assert error(ring([{0.0, 0.0}, {0.0, 1.0}, {0.0, 1.0}, {1.0, 1.0}])) ===
             "vertices[2] repeats the previous vertex"

    # The open ring's last vertex repeating the first one is a zero-length
    # closing edge.
    assert error(ring([{0.0, 0.0}, {0.0, 1.0}, {1.0, 1.0}, {0.0, 0.0}])) ===
             "vertices[4] repeats the previous vertex"

    # Figure 8 pinched at (1, 1): two triangles sharing a vertex.
    assert error(
             ring([
               {0.0, 0.0},
               {0.0, 1.0},
               {1.0, 1.0},
               {2.0, 1.0},
               {2.0, 2.0},
               {1.0, 1.0},
               {1.0, 0.0}
             ])
           ) ===
             "vertices[5] repeats vertices[2]: a ring may only meet itself at its closing vertex"
  end

  test "rejects self intersecting rings" do
    # An asymmetric bowtie: (0,0)-(2,2) crosses (2,0)-(0,1).
    assert error(ring([{0.0, 0.0}, {2.0, 2.0}, {2.0, 0.0}, {0.0, 1.0}])) ===
             "polygon must not self-intersect: the edge from vertices[0] to vertices[1] crosses the edge from vertices[2] to vertices[3]"

    # A symmetric bowtie has zero signed area, but is still reported as
    # self-intersecting.
    assert error(ring([{0.0, 0.0}, {1.0, 1.0}, {1.0, 0.0}, {0.0, 1.0}])) ===
             "polygon must not self-intersect: the edge from vertices[0] to vertices[1] crosses the edge from vertices[2] to vertices[3]"
  end

  test "rejects touching and overlapping edges" do
    # T-junction: vertices[4] = (0, 2) lies on the edge from (0, 0) to (0, 4).
    assert error(
             ring([
               {0.0, 0.0},
               {0.0, 4.0},
               {2.0, 4.0},
               {2.0, 2.0},
               {0.0, 2.0},
               {1.0, -1.0}
             ])
           ) ===
             "polygon must not self-intersect: the edge from vertices[0] to vertices[1] touches the edge from vertices[3] to vertices[4]"

    # The edge from (0, 2) to (0, 1) runs along the edge from (0, 0) to
    # (0, 3); the first conflict found is (0, 2) touching it.
    assert error(
             ring([
               {0.0, 0.0},
               {0.0, 3.0},
               {1.0, 3.0},
               {1.0, 2.0},
               {0.0, 2.0},
               {0.0, 1.0},
               {-1.0, 1.0}
             ])
           ) ===
             "polygon must not self-intersect: the edge from vertices[0] to vertices[1] touches the edge from vertices[3] to vertices[4]"

    # A spike: the ring goes out to (0, 2) and straight back to (0, 1).
    assert error(ring([{0.0, 0.0}, {0.0, 2.0}, {0.0, 1.0}, {1.0, 1.0}, {1.0, 0.0}])) ===
             "polygon must not self-intersect: the ring folds back on itself at vertices[1]"
  end

  test "rejects zero area rings" do
    message =
      "polygon must enclose a non-zero area: its vertices are collinear or nearly so"

    assert error(ring([{0.0, 0.0}, {1.0, 1.0}, {2.0, 2.0}])) === message
    # A sliver far below the 1e-12 square degree threshold.
    assert error(ring([{0.0, 0.0}, {0.0, 1.0}, {1.0e-13, 0.5}])) === message
  end

  test "rejects rings spanning 180 degrees" do
    message = "polygon must span less than 180 degrees of longitude"
    # Exactly 180 degrees wide, without crossing the antimeridian.
    assert error(ring([{0.0, -100.0}, {0.0, 80.0}, {10.0, 80.0}])) === message
    # Across the antimeridian, 181 degrees wide once shifted.
    assert error(ring([{0.0, 0.0}, {0.0, 179.0}, {1.0, -179.0}, {1.0, 0.0}])) === message
    # Around a pole: every edge is short, but the ring wraps the Earth.
    assert error(ring([{80.0, 0.0}, {80.0, 100.0}, {80.0, -160.0}, {80.0, -60.0}])) === message
  end

  # Antimeridian ----------------------------------------------------------------

  test "crosses antimeridian" do
    assert Polygon.crosses_antimeridian?(fiji())
    assert Polygon.crosses_antimeridian?(Enum.reverse(fiji_l()))
    refute Polygon.crosses_antimeridian?(l_shape())
    refute Polygon.crosses_antimeridian?(ring([{0.0, 179.0}, {0.0, 180.0}, {1.0, 180.0}]))
  end

  # Point in polygon ------------------------------------------------------------

  test "contains square" do
    square = valid(square())
    assert Polygon.contains?(square, 0.5, 0.5)
    refute Polygon.contains?(square, 1.5, 0.5)
    refute Polygon.contains?(square, 0.5, -0.0001)
    # The boundary counts as inside: vertices and edges.
    assert Polygon.contains?(square, 0.0, 0.0)
    assert Polygon.contains?(square, 1.0, 0.25)
    assert Polygon.contains?(square, 0.75, 1.0)

    # Rays through vertices are counted once.
    diamond = valid(ring([{0.0, 1.0}, {1.0, 2.0}, {2.0, 1.0}, {1.0, 0.0}]))
    assert Polygon.contains?(diamond, 1.0, 0.5)
    refute Polygon.contains?(diamond, 2.0, 0.5)
    refute Polygon.contains?(diamond, 0.0, 1.5)
  end

  test "contains concave shapes" do
    Enum.each([l_shape(), Enum.reverse(l_shape())], fn vertices ->
      l = valid(vertices)
      assert Polygon.contains?(l, -34.5993, -58.377)
      assert Polygon.contains?(l, -34.597, -58.3793)
      # The notch, and the center of the bounding box, are outside.
      refute Polygon.contains?(l, -34.597, -58.377)
      refute Polygon.contains?(l, -34.598, -58.378)
      # The inner corner of the notch is on the boundary.
      assert Polygon.contains?(l, -34.6 + 1.5 * 0.001, -58.38 + 1.5 * 0.001)
    end)

    u = valid(u_shape())
    assert Polygon.contains?(u, -34.5993, -58.3775)
    assert Polygon.contains?(u, -34.597, -58.3793)
    assert Polygon.contains?(u, -34.597, -58.3757)
    refute Polygon.contains?(u, -34.597, -58.3775)
  end

  test "contains across the antimeridian" do
    Enum.each([fiji(), Enum.reverse(fiji())], fn vertices ->
      fiji = valid(vertices)
      assert Polygon.contains?(fiji, -16.9, 179.95)
      assert Polygon.contains?(fiji, -16.9, -179.95)
      # 180 and -180 are the same meridian.
      assert Polygon.contains?(fiji, -16.9, 180.0)
      assert Polygon.contains?(fiji, -16.9, -180.0)
      refute Polygon.contains?(fiji, -16.9, 179.5)
      refute Polygon.contains?(fiji, -16.9, -179.5)
      refute Polygon.contains?(fiji, -16.9, 0.0)
      refute Polygon.contains?(fiji, -17.5, 179.95)
    end)

    Enum.each([fiji_l(), Enum.reverse(fiji_l())], fn vertices ->
      l = valid(vertices)
      # Both ends of the bottom arm, and the left arm.
      assert Polygon.contains?(l, -16.95, 179.85)
      assert Polygon.contains?(l, -16.95, -179.85)
      assert Polygon.contains?(l, -16.7, 179.9)
      # The notch contains 180 and is outside.
      refute Polygon.contains?(l, -16.7, 180.0)
      refute Polygon.contains?(l, -16.7, -179.9)
    end)

    # A ring touching 180 from the west contains points on -180.
    east = valid(ring([{0.0, 179.0}, {0.0, 180.0}, {1.0, 180.0}, {1.0, 179.0}]))
    assert Polygon.contains?(east, 0.5, -180.0)
    refute Polygon.contains?(east, 0.5, -179.5)
  end

  # Encoding --------------------------------------------------------------------

  test "to_wkt" do
    assert Polygon.to_wkt(square()) ===
             "POLYGON((0.0 0.0, 1.0 0.0, 1.0 1.0, 0.0 1.0, 0.0 0.0))"

    assert Polygon.to_wkt(fiji()) ===
             "POLYGON((179.9 -17.0, -179.9 -17.0, -179.9 -16.8, 179.9 -16.8, 179.9 -17.0))"
  end

  test "normalize_longitude" do
    assert Polygon.normalize_longitude(180.1) === 180.1 - 360.0
    assert Polygon.normalize_longitude(-180.5) === -180.5 + 360.0
    assert Polygon.normalize_longitude(180.0) === 180.0
    assert Polygon.normalize_longitude(-58.38) === -58.38
  end
end
