import gleam/int
import gleam/list
import pet_tracker/domain/polygon.{type Vertex, Vertex}

// Fixtures ---------------------------------------------------------------------

/// Close a ring by repeating its first vertex.
fn ring(points: List(#(Float, Float))) -> List(Vertex) {
  let vertices =
    list.map(points, fn(point) { Vertex(lat: point.0, lng: point.1) })
  let assert [first, ..] = vertices
  list.append(vertices, [first])
}

fn square() -> List(Vertex) {
  ring([#(0.0, 0.0), #(0.0, 1.0), #(1.0, 1.0), #(1.0, 0.0)])
}

/// An L around Buenos Aires: a 4 x 1.5 bottom arm and a 1.5 x 4 left arm
/// (units of 0.001 degrees). The notch is lat 1.5..4, lng 1.5..4.
fn l_shape() -> List(Vertex) {
  let lat = fn(units) { -34.6 +. units *. 0.001 }
  let lng = fn(units) { -58.38 +. units *. 0.001 }
  ring([
    #(lat(0.0), lng(0.0)),
    #(lat(0.0), lng(4.0)),
    #(lat(1.5), lng(4.0)),
    #(lat(1.5), lng(1.5)),
    #(lat(4.0), lng(1.5)),
    #(lat(4.0), lng(0.0)),
  ])
}

/// A U: a 5 x 1.5 base with two 1.5 wide arms. The notch is lat 1.5..4,
/// lng 1.5..3.5.
fn u_shape() -> List(Vertex) {
  let lat = fn(units) { -34.6 +. units *. 0.001 }
  let lng = fn(units) { -58.38 +. units *. 0.001 }
  ring([
    #(lat(0.0), lng(0.0)),
    #(lat(0.0), lng(5.0)),
    #(lat(4.0), lng(5.0)),
    #(lat(4.0), lng(3.5)),
    #(lat(1.5), lng(3.5)),
    #(lat(1.5), lng(1.5)),
    #(lat(4.0), lng(1.5)),
    #(lat(4.0), lng(0.0)),
  ])
}

/// A rectangle around Fiji from 179.9 to -179.9 (0.2 degrees across 180).
fn fiji() -> List(Vertex) {
  ring([
    #(-17.0, 179.9),
    #(-17.0, -179.9),
    #(-16.8, -179.9),
    #(-16.8, 179.9),
  ])
}

/// A concave L across the antimeridian: the bottom arm runs from 179.8 to
/// -179.8 and the notch (lat -16.85..-16.6, lng 179.95..-179.8) contains 180.
fn fiji_l() -> List(Vertex) {
  ring([
    #(-17.0, 179.8),
    #(-17.0, -179.8),
    #(-16.85, -179.8),
    #(-16.85, 179.95),
    #(-16.6, 179.95),
    #(-16.6, 179.8),
  ])
}

fn valid(vertices: List(Vertex)) -> polygon.Polygon {
  let assert Ok(validated) = polygon.validate(vertices)
  validated
}

fn error(vertices: List(Vertex)) -> String {
  let assert Error(message) = polygon.validate(vertices)
  message
}

// Valid rings ------------------------------------------------------------------

pub fn valid_rings_in_both_orientations_test() {
  [square(), l_shape(), u_shape(), fiji(), fiji_l()]
  |> list.each(fn(vertices) {
    assert polygon.vertices(valid(vertices)) == vertices
    let reversed = list.reverse(vertices)
    assert polygon.vertices(valid(reversed)) == reversed
  })
}

pub fn accepts_the_maximum_number_of_vertices_test() {
  // 255 distinct points on a convex parabola arc, plus the closing vertex.
  let arc =
    int.range(from: 0, to: 255, with: [], run: fn(points, i) {
      let x = int.to_float(i) *. 0.001
      [#(x *. x, x), ..points]
    })
  let vertices = ring(list.reverse(arc))
  assert list.length(vertices) == polygon.max_vertices
  let assert Ok(_) = polygon.validate(vertices)
}

pub fn accepts_rings_touching_the_antimeridian_test() {
  // Vertices on 180 without crossing it, from either side.
  let assert Ok(_) =
    polygon.validate(
      ring([#(0.0, 179.0), #(0.0, 180.0), #(1.0, 180.0), #(1.0, 179.0)]),
    )
  let assert Ok(_) =
    polygon.validate(
      ring([#(0.0, -180.0), #(0.0, -179.0), #(1.0, -179.0), #(1.0, -180.0)]),
    )
}

// Invalid rings ----------------------------------------------------------------

pub fn rejects_too_few_or_too_many_entries_test() {
  let too_few =
    "vertices must have at least 4 entries: 3 distinct vertices and the first one repeated at the end to close the ring"
  assert error([]) == too_few
  assert error(ring([#(0.0, 0.0), #(1.0, 1.0)])) == too_few
  // Three distinct vertices, but the ring is not closed.
  assert error([Vertex(0.0, 0.0), Vertex(0.0, 1.0), Vertex(1.0, 1.0)])
    == too_few

  let arc =
    int.range(from: 0, to: 256, with: [], run: fn(points, i) {
      let x = int.to_float(i) *. 0.001
      [#(x *. x, x), ..points]
    })
  assert error(ring(arc)) == "vertices must have at most 256 entries"
}

pub fn rejects_unclosed_rings_test() {
  assert error([
      Vertex(0.0, 0.0),
      Vertex(0.0, 1.0),
      Vertex(1.0, 1.0),
      Vertex(1.0, 0.0),
    ])
    == "vertices must form a closed ring: the last vertex must repeat the first one"
}

pub fn rejects_out_of_range_coordinates_test() {
  assert error(ring([#(0.0, 0.0), #(91.0, 1.0), #(1.0, 1.0)]))
    == "vertices[1].lat must be between -90.0 and 90.0"
  assert error(ring([#(0.0, 0.0), #(1.0, 1.0), #(1.0, -180.5)]))
    == "vertices[2].lng must be between -180.0 and 180.0"
}

pub fn rejects_repeated_vertices_test() {
  assert error(ring([#(0.0, 0.0), #(0.0, 1.0), #(0.0, 1.0), #(1.0, 1.0)]))
    == "vertices[2] repeats the previous vertex"
  // The open ring's last vertex repeating the first one is a zero-length
  // closing edge.
  assert error(ring([#(0.0, 0.0), #(0.0, 1.0), #(1.0, 1.0), #(0.0, 0.0)]))
    == "vertices[4] repeats the previous vertex"
  // Figure 8 pinched at (1, 1): two triangles sharing a vertex.
  assert error(
      ring([
        #(0.0, 0.0),
        #(0.0, 1.0),
        #(1.0, 1.0),
        #(2.0, 1.0),
        #(2.0, 2.0),
        #(1.0, 1.0),
        #(1.0, 0.0),
      ]),
    )
    == "vertices[5] repeats vertices[2]: a ring may only meet itself at its closing vertex"
}

pub fn rejects_self_intersecting_rings_test() {
  // An asymmetric bowtie: (0,0)-(2,2) crosses (2,0)-(0,1).
  assert error(ring([#(0.0, 0.0), #(2.0, 2.0), #(2.0, 0.0), #(0.0, 1.0)]))
    == "polygon must not self-intersect: the edge from vertices[0] to vertices[1] crosses the edge from vertices[2] to vertices[3]"
  // A symmetric bowtie has zero signed area, but is still reported as
  // self-intersecting.
  assert error(ring([#(0.0, 0.0), #(1.0, 1.0), #(1.0, 0.0), #(0.0, 1.0)]))
    == "polygon must not self-intersect: the edge from vertices[0] to vertices[1] crosses the edge from vertices[2] to vertices[3]"
}

pub fn rejects_touching_and_overlapping_edges_test() {
  // T-junction: vertices[4] = (0, 2) lies on the edge from (0, 0) to (0, 4).
  assert error(
      ring([
        #(0.0, 0.0),
        #(0.0, 4.0),
        #(2.0, 4.0),
        #(2.0, 2.0),
        #(0.0, 2.0),
        #(1.0, -1.0),
      ]),
    )
    == "polygon must not self-intersect: the edge from vertices[0] to vertices[1] touches the edge from vertices[3] to vertices[4]"
  // The edge from (0, 2) to (0, 1) runs along the edge from (0, 0) to
  // (0, 3); the first conflict found is (0, 2) touching it.
  assert error(
      ring([
        #(0.0, 0.0),
        #(0.0, 3.0),
        #(1.0, 3.0),
        #(1.0, 2.0),
        #(0.0, 2.0),
        #(0.0, 1.0),
        #(-1.0, 1.0),
      ]),
    )
    == "polygon must not self-intersect: the edge from vertices[0] to vertices[1] touches the edge from vertices[3] to vertices[4]"
  // A spike: the ring goes out to (0, 2) and straight back to (0, 1).
  assert error(
      ring([#(0.0, 0.0), #(0.0, 2.0), #(0.0, 1.0), #(1.0, 1.0), #(1.0, 0.0)]),
    )
    == "polygon must not self-intersect: the ring folds back on itself at vertices[1]"
}

pub fn rejects_zero_area_rings_test() {
  let message =
    "polygon must enclose a non-zero area: its vertices are collinear or nearly so"
  assert error(ring([#(0.0, 0.0), #(1.0, 1.0), #(2.0, 2.0)])) == message
  // A sliver far below the 1e-12 square degree threshold.
  assert error(ring([#(0.0, 0.0), #(0.0, 1.0), #(1.0e-13, 0.5)])) == message
}

pub fn rejects_rings_spanning_180_degrees_test() {
  let message = "polygon must span less than 180 degrees of longitude"
  // Exactly 180 degrees wide, without crossing the antimeridian.
  assert error(ring([#(0.0, -100.0), #(0.0, 80.0), #(10.0, 80.0)])) == message
  // Across the antimeridian, 181 degrees wide once shifted.
  assert error(ring([#(0.0, 0.0), #(0.0, 179.0), #(1.0, -179.0), #(1.0, 0.0)]))
    == message
  // Around a pole: every edge is short, but the ring wraps the Earth.
  assert error(
      ring([#(80.0, 0.0), #(80.0, 100.0), #(80.0, -160.0), #(80.0, -60.0)]),
    )
    == message
}

// Antimeridian -----------------------------------------------------------------

pub fn crosses_antimeridian_test() {
  assert polygon.crosses_antimeridian(fiji())
  assert polygon.crosses_antimeridian(list.reverse(fiji_l()))
  assert !polygon.crosses_antimeridian(l_shape())
  assert !polygon.crosses_antimeridian(
    ring([#(0.0, 179.0), #(0.0, 180.0), #(1.0, 180.0)]),
  )
}

// Point in polygon -------------------------------------------------------------

pub fn contains_square_test() {
  let square = valid(square())
  assert polygon.contains(square, lat: 0.5, lng: 0.5)
  assert !polygon.contains(square, lat: 1.5, lng: 0.5)
  assert !polygon.contains(square, lat: 0.5, lng: -0.0001)
  // The boundary counts as inside: vertices and edges.
  assert polygon.contains(square, lat: 0.0, lng: 0.0)
  assert polygon.contains(square, lat: 1.0, lng: 0.25)
  assert polygon.contains(square, lat: 0.75, lng: 1.0)

  // Rays through vertices are counted once.
  let diamond =
    valid(ring([#(0.0, 1.0), #(1.0, 2.0), #(2.0, 1.0), #(1.0, 0.0)]))
  assert polygon.contains(diamond, lat: 1.0, lng: 0.5)
  assert !polygon.contains(diamond, lat: 2.0, lng: 0.5)
  assert !polygon.contains(diamond, lat: 0.0, lng: 1.5)
}

pub fn contains_concave_shapes_test() {
  [l_shape(), list.reverse(l_shape())]
  |> list.each(fn(vertices) {
    let l = valid(vertices)
    assert polygon.contains(l, lat: -34.5993, lng: -58.377)
    assert polygon.contains(l, lat: -34.597, lng: -58.3793)
    // The notch, and the center of the bounding box, are outside.
    assert !polygon.contains(l, lat: -34.597, lng: -58.377)
    assert !polygon.contains(l, lat: -34.598, lng: -58.378)
    // The inner corner of the notch is on the boundary.
    assert polygon.contains(
      l,
      lat: -34.6 +. 1.5 *. 0.001,
      lng: -58.38 +. 1.5 *. 0.001,
    )
  })
  let u = valid(u_shape())
  assert polygon.contains(u, lat: -34.5993, lng: -58.3775)
  assert polygon.contains(u, lat: -34.597, lng: -58.3793)
  assert polygon.contains(u, lat: -34.597, lng: -58.3757)
  assert !polygon.contains(u, lat: -34.597, lng: -58.3775)
}

pub fn contains_across_the_antimeridian_test() {
  [fiji(), list.reverse(fiji())]
  |> list.each(fn(vertices) {
    let fiji = valid(vertices)
    assert polygon.contains(fiji, lat: -16.9, lng: 179.95)
    assert polygon.contains(fiji, lat: -16.9, lng: -179.95)
    // 180 and -180 are the same meridian.
    assert polygon.contains(fiji, lat: -16.9, lng: 180.0)
    assert polygon.contains(fiji, lat: -16.9, lng: -180.0)
    assert !polygon.contains(fiji, lat: -16.9, lng: 179.5)
    assert !polygon.contains(fiji, lat: -16.9, lng: -179.5)
    assert !polygon.contains(fiji, lat: -16.9, lng: 0.0)
    assert !polygon.contains(fiji, lat: -17.5, lng: 179.95)
  })
  [fiji_l(), list.reverse(fiji_l())]
  |> list.each(fn(vertices) {
    let l = valid(vertices)
    // Both ends of the bottom arm, and the left arm.
    assert polygon.contains(l, lat: -16.95, lng: 179.85)
    assert polygon.contains(l, lat: -16.95, lng: -179.85)
    assert polygon.contains(l, lat: -16.7, lng: 179.9)
    // The notch contains 180 and is outside.
    assert !polygon.contains(l, lat: -16.7, lng: 180.0)
    assert !polygon.contains(l, lat: -16.7, lng: -179.9)
  })
  // A ring touching 180 from the west contains points on -180.
  let east =
    valid(ring([#(0.0, 179.0), #(0.0, 180.0), #(1.0, 180.0), #(1.0, 179.0)]))
  assert polygon.contains(east, lat: 0.5, lng: -180.0)
  assert !polygon.contains(east, lat: 0.5, lng: -179.5)
}

// Encoding ---------------------------------------------------------------------

pub fn to_wkt_test() {
  assert polygon.to_wkt(square())
    == "POLYGON((0.0 0.0, 1.0 0.0, 1.0 1.0, 0.0 1.0, 0.0 0.0))"
  assert polygon.to_wkt(fiji())
    == "POLYGON((179.9 -17.0, -179.9 -17.0, -179.9 -16.8, 179.9 -16.8, 179.9 -17.0))"
}

pub fn normalize_longitude_test() {
  assert polygon.normalize_longitude(180.1) == 180.1 -. 360.0
  assert polygon.normalize_longitude(-180.5) == -180.5 +. 360.0
  assert polygon.normalize_longitude(180.0) == 180.0
  assert polygon.normalize_longitude(-58.38) == -58.38
}
