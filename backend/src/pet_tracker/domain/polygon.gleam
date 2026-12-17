//// Polygon safe zone rings: validation, antimeridian handling, WKT, and a
//// planar point-in-polygon test.
////
//// A ring is a list of vertices whose last entry repeats the first one. It
//// is validated in planar longitude/latitude coordinates. A ring crosses the
//// antimeridian when one of its edges joins longitudes more than 180 degrees
//// apart: on the sphere that edge takes the short way across ±180. Such a
//// ring is validated after shifting every negative longitude by +360, which
//// turns it into one compact shape around 180 (the same shift PostGIS
//// `ST_ShiftLongitude` applies).
////
//// Floats are only ever compared with `<.`, `>.`, `<=.` and `>=.`: on
//// OTP 27+ `==` distinguishes `0.0` from `-0.0`, and an orientation test can
//// yield either.

import gleam/bool
import gleam/dynamic/decode.{type Decoder}
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/list
import gleam/result
import gleam/string
import pet_tracker/domain/validation

/// At least 3 distinct vertices plus the closing vertex.
pub const min_vertices = 4

/// Upper bound on the number of entries, closing vertex included.
pub const max_vertices = 256

/// Smallest accepted shoelace area, in square degrees.
pub const min_area = 1.0e-12

/// Maximum longitude span (exclusive), in degrees. A wider ring is ambiguous
/// on a sphere: it could mean either hemisphere.
pub const max_longitude_span = 180.0

pub type Vertex {
  Vertex(lat: Float, lng: Float)
}

/// A validated ring.
pub opaque type Polygon {
  Polygon(
    /// The ring as submitted, closing vertex included.
    vertices: List(Vertex),
    /// The same ring in planar coordinates: `x` is the longitude, shifted to
    /// 0..360 when the ring crosses the antimeridian, and `y` the latitude.
    points: List(Point),
    min_x: Float,
    max_x: Float,
  )
}

type Point {
  Point(x: Float, y: Float)
}

type Edge {
  Edge(index: Int, a: Point, b: Point)
}

type Intersection {
  Disjoint
  /// The edges cross at a point inside both of them.
  Crossing
  /// The edges touch (an endpoint on the other edge) or overlap.
  Touching
}

/// Validate a ring:
///
/// - between `min_vertices` and `max_vertices` entries, each with a latitude
///   in [-90, 90] and a longitude in [-180, 180];
/// - closed: the last vertex repeats the first one;
/// - less than `max_longitude_span` degrees of longitude wide;
/// - no vertex repeated, apart from the closing one (no zero-length edges,
///   no figure-8 pinched at a shared vertex);
/// - simple: no two edges cross, touch, or overlap, except that consecutive
///   edges share their common vertex;
/// - a shoelace area above `min_area` (no collinear rings or slivers).
///
/// Crossings are checked before the area so that a symmetric bowtie, whose
/// signed lobes cancel out, is reported as self-intersecting.
pub fn validate(vertices: List(Vertex)) -> Result(Polygon, String) {
  let count = list.length(vertices)
  use <- bool.guard(
    count < min_vertices,
    Error(
      "vertices must have at least 4 entries: 3 distinct vertices and the first one repeated at the end to close the ring",
    ),
  )
  use <- bool.guard(
    count > max_vertices,
    Error(
      "vertices must have at most " <> int.to_string(max_vertices) <> " entries",
    ),
  )
  use _ <- result.try(check_ranges(vertices))
  use _ <- result.try(check_closed(vertices))
  let points = planar(vertices)
  let #(min_x, max_x) = x_range(points)
  use <- bool.guard(
    max_x -. min_x >=. max_longitude_span,
    Error("polygon must span less than 180 degrees of longitude"),
  )
  use _ <- result.try(check_repeats(points))
  use _ <- result.try(check_edges(points, proper_only: True))
  use _ <- result.try(check_area(points))
  use _ <- result.try(check_edges(points, proper_only: False))
  Ok(Polygon(vertices:, points:, min_x:, max_x:))
}

/// The validated ring, closing vertex included.
pub fn vertices(polygon: Polygon) -> List(Vertex) {
  polygon.vertices
}

/// Whether a closed ring has an edge across the antimeridian, i.e. one whose
/// longitudes are more than 180 degrees apart.
pub fn crosses_antimeridian(vertices: List(Vertex)) -> Bool {
  list.window_by_2(vertices)
  |> list.any(fn(pair) {
    let #(a, b) = pair
    float.absolute_value(b.lng -. a.lng) >. 180.0
  })
}

/// Whether a point lies inside the polygon or on its boundary.
///
/// Edges are straight lines in (shifted) longitude/latitude, so near an
/// edge the answer can differ by a few centimetres from PostGIS, whose
/// geography edges are great-circle arcs.
pub fn contains(polygon: Polygon, lat lat: Float, lng lng: Float) -> Bool {
  // The ring is less than 180 degrees wide, so at most one of these lies
  // within its longitude range.
  let candidate =
    list.find([lng, lng +. 360.0, lng -. 360.0], fn(x) {
      x >=. polygon.min_x && x <=. polygon.max_x
    })
  case candidate {
    Error(Nil) -> False
    Ok(x) -> {
      let point = Point(x:, y: lat)
      let edges = list.window_by_2(polygon.points)
      list.any(edges, fn(edge) { on_edge(edge.0, edge.1, point) })
      || list.count(edges, fn(edge) { crosses_ray(edge.0, edge.1, point) }) % 2
      == 1
    }
  }
}

/// The ring as WKT, `POLYGON((lng lat, ...))`, in submitted coordinates.
/// `float.to_string` prints the shortest representation that reads back as
/// the same float, and PostGIS accepts its exponent notation.
pub fn to_wkt(vertices: List(Vertex)) -> String {
  let coordinates =
    vertices
    |> list.map(fn(vertex) {
      float.to_string(vertex.lng) <> " " <> float.to_string(vertex.lat)
    })
    |> string.join(", ")
  "POLYGON((" <> coordinates <> "))"
}

/// Bring a longitude back into [-180, 180], e.g. one read from a shifted
/// geometry.
pub fn normalize_longitude(lng: Float) -> Float {
  case lng >. 180.0, lng <. -180.0 {
    True, _ -> lng -. 360.0
    _, True -> lng +. 360.0
    False, False -> lng
  }
}

pub fn vertex_decoder() -> Decoder(Vertex) {
  use lat <- decode.field("lat", validation.number_decoder())
  use lng <- decode.field("lng", validation.number_decoder())
  decode.success(Vertex(lat:, lng:))
}

pub fn vertex_to_json(vertex: Vertex) -> Json {
  json.object([
    #("lat", json.float(vertex.lat)),
    #("lng", json.float(vertex.lng)),
  ])
}

// Validation steps ------------------------------------------------------------

fn field(index: Int) -> String {
  "vertices[" <> int.to_string(index) <> "]"
}

fn check_ranges(vertices: List(Vertex)) -> Result(Nil, String) {
  vertices
  |> list.index_map(fn(vertex, index) { #(index, vertex) })
  |> list.try_each(fn(entry) {
    let #(index, vertex) = entry
    use _ <- result.try(validation.latitude(vertex.lat, field(index) <> ".lat"))
    validation.longitude(vertex.lng, field(index) <> ".lng")
  })
}

fn check_closed(vertices: List(Vertex)) -> Result(Nil, String) {
  let closed = case list.first(vertices), list.last(vertices) {
    Ok(first), Ok(last) ->
      same(first.lat, last.lat) && same(first.lng, last.lng)
    _, _ -> False
  }
  case closed {
    True -> Ok(Nil)
    False ->
      Error(
        "vertices must form a closed ring: the last vertex must repeat the first one",
      )
  }
}

fn planar(vertices: List(Vertex)) -> List(Point) {
  let shift = crosses_antimeridian(vertices)
  list.map(vertices, fn(vertex) {
    case shift && vertex.lng <. 0.0 {
      True -> Point(x: vertex.lng +. 360.0, y: vertex.lat)
      False -> Point(x: vertex.lng, y: vertex.lat)
    }
  })
}

fn x_range(points: List(Point)) -> #(Float, Float) {
  case points {
    [] -> #(0.0, 0.0)
    [first, ..rest] ->
      list.fold(rest, #(first.x, first.x), fn(range, point) {
        #(float.min(range.0, point.x), float.max(range.1, point.x))
      })
  }
}

/// Repeats are found in planar coordinates, where longitudes -180 and 180
/// of a ring across the antimeridian coincide like they do on the sphere.
fn check_repeats(points: List(Point)) -> Result(Nil, String) {
  let indexed = list.index_map(points, fn(point, index) { #(index, point) })
  use _ <- result.try(
    list.window_by_2(indexed)
    |> list.try_each(fn(pair) {
      let #(#(_, previous), #(index, point)) = pair
      case same_point(previous, point) {
        True -> Error(field(index) <> " repeats the previous vertex")
        False -> Ok(Nil)
      }
    }),
  )
  // The open ring: every vertex but the closing one.
  find_repeat(list.take(indexed, list.length(indexed) - 1))
}

fn find_repeat(entries: List(#(Int, Point))) -> Result(Nil, String) {
  case entries {
    [] -> Ok(Nil)
    [#(index, point), ..rest] ->
      case list.find(rest, fn(entry) { same_point(entry.1, point) }) {
        Ok(#(repeat, _)) ->
          Error(
            field(repeat)
            <> " repeats "
            <> field(index)
            <> ": a ring may only meet itself at its closing vertex",
          )
        Error(Nil) -> find_repeat(rest)
      }
  }
}

fn check_area(points: List(Point)) -> Result(Nil, String) {
  case float.absolute_value(signed_area(points)) >. min_area {
    True -> Ok(Nil)
    False ->
      Error(
        "polygon must enclose a non-zero area: its vertices are collinear or nearly so",
      )
  }
}

/// Shoelace formula, relative to the first vertex to limit rounding when
/// shifted longitudes are close to 180 or 360.
fn signed_area(points: List(Point)) -> Float {
  case points {
    [] -> 0.0
    [origin, ..] -> {
      let twice =
        list.window_by_2(points)
        |> list.fold(0.0, fn(sum, pair) {
          let #(a, b) = pair
          sum
          +. { a.x -. origin.x }
          *. { b.y -. origin.y }
          -. { b.x -. origin.x }
          *. { a.y -. origin.y }
        })
      twice /. 2.0
    }
  }
}

/// With `proper_only`, only report edges that cross each other; otherwise
/// also report touching or overlapping edges and rings that fold back onto
/// themselves at a vertex.
fn check_edges(points: List(Point), proper_only proper_only: Bool) {
  let edges =
    list.window_by_2(points)
    |> list.index_map(fn(pair, index) { Edge(index:, a: pair.0, b: pair.1) })
  check_edge_pairs(edges, list.length(edges) - 1, proper_only)
}

fn check_edge_pairs(
  edges: List(Edge),
  last: Int,
  proper_only: Bool,
) -> Result(Nil, String) {
  case edges {
    [] -> Ok(Nil)
    [edge, ..rest] -> {
      use _ <- result.try(
        list.try_each(rest, check_pair(edge, _, last, proper_only)),
      )
      check_edge_pairs(rest, last, proper_only)
    }
  }
}

/// `edge` comes before `other` in the ring. Consecutive edges (including
/// the last and the first) share a vertex, so they only conflict when they
/// overlap.
fn check_pair(
  edge: Edge,
  other: Edge,
  last: Int,
  proper_only: Bool,
) -> Result(Nil, String) {
  case other.index == edge.index + 1, edge.index == 0 && other.index == last {
    True, _ if proper_only -> Ok(Nil)
    _, True if proper_only -> Ok(Nil)
    True, _ -> check_fold(edge.a, edge.b, other.b, other.index)
    _, True -> check_fold(other.a, edge.a, edge.b, 0)
    False, False ->
      case classify(edge.a, edge.b, other.a, other.b), proper_only {
        Disjoint, _ | Touching, True -> Ok(Nil)
        Crossing, _ -> Error(edge_message(edge, other, "crosses"))
        Touching, False -> Error(edge_message(edge, other, "touches"))
      }
  }
}

/// Consecutive edges `previous -> shared -> next` overlap when the ring
/// turns back by 180 degrees at `shared`.
fn check_fold(
  previous: Point,
  shared: Point,
  next: Point,
  index: Int,
) -> Result(Nil, String) {
  let collinear = sign(orientation(previous, shared, next)) == 0
  let backwards =
    { shared.x -. previous.x }
    *. { next.x -. shared.x }
    +. { shared.y -. previous.y }
    *. { next.y -. shared.y }
    <. 0.0
  case collinear && backwards {
    True ->
      Error(
        "polygon must not self-intersect: the ring folds back on itself at "
        <> field(index),
      )
    False -> Ok(Nil)
  }
}

fn edge_message(edge: Edge, other: Edge, verb: String) -> String {
  "polygon must not self-intersect: the edge from "
  <> field(edge.index)
  <> " to "
  <> field(edge.index + 1)
  <> " "
  <> verb
  <> " the edge from "
  <> field(other.index)
  <> " to "
  <> field(other.index + 1)
}

// Planar geometry -------------------------------------------------------------

fn classify(p1: Point, p2: Point, p3: Point, p4: Point) -> Intersection {
  let d1 = sign(orientation(p3, p4, p1))
  let d2 = sign(orientation(p3, p4, p2))
  let d3 = sign(orientation(p1, p2, p3))
  let d4 = sign(orientation(p1, p2, p4))
  case d1 * d2 < 0 && d3 * d4 < 0 {
    True -> Crossing
    False -> {
      let touching =
        { d1 == 0 && within(p3, p4, p1) }
        || { d2 == 0 && within(p3, p4, p2) }
        || { d3 == 0 && within(p1, p2, p3) }
        || { d4 == 0 && within(p1, p2, p4) }
      case touching {
        True -> Touching
        False -> Disjoint
      }
    }
  }
}

/// Twice the signed area of the triangle `a b c`: positive when `c` is to
/// the left of `a -> b`, zero when the three points are collinear.
fn orientation(a: Point, b: Point, c: Point) -> Float {
  { b.x -. a.x } *. { c.y -. a.y } -. { b.y -. a.y } *. { c.x -. a.x }
}

fn sign(value: Float) -> Int {
  case value >. 0.0, value <. 0.0 {
    True, _ -> 1
    _, True -> -1
    False, False -> 0
  }
}

/// Whether `p`, known to be collinear with `a` and `b`, lies on the segment.
fn within(a: Point, b: Point, p: Point) -> Bool {
  p.x >=. float.min(a.x, b.x)
  && p.x <=. float.max(a.x, b.x)
  && p.y >=. float.min(a.y, b.y)
  && p.y <=. float.max(a.y, b.y)
}

fn on_edge(a: Point, b: Point, p: Point) -> Bool {
  sign(orientation(a, b, p)) == 0 && within(a, b, p)
}

/// Whether the edge crosses the ray from `p` towards +x (half-open in y, so
/// a vertex on the ray is counted once).
fn crosses_ray(a: Point, b: Point, p: Point) -> Bool {
  case { a.y >. p.y } != { b.y >. p.y } {
    False -> False
    True -> p.x <. a.x +. { p.y -. a.y } *. { b.x -. a.x } /. { b.y -. a.y }
  }
}

fn same(a: Float, b: Float) -> Bool {
  a <=. b && a >=. b
}

fn same_point(a: Point, b: Point) -> Bool {
  same(a.x, b.x) && same(a.y, b.y)
}
