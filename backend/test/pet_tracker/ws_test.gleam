import pet_tracker/ws

pub fn non_browser_clients_are_allowed_test() {
  assert ws.is_same_origin(origin: Error(Nil), host: Ok("localhost:8080"))
  assert ws.is_same_origin(origin: Error(Nil), host: Error(Nil))
}

pub fn same_origin_is_allowed_test() {
  assert ws.is_same_origin(
    origin: Ok("http://localhost:8080"),
    host: Ok("localhost:8080"),
  )
  assert ws.is_same_origin(
    origin: Ok("http://LOCALHOST:8080"),
    host: Ok("localhost:8080"),
  )
  assert ws.is_same_origin(
    origin: Ok("https://tracker.example.com"),
    host: Ok("tracker.example.com"),
  )
}

pub fn cross_origin_is_rejected_test() {
  assert !ws.is_same_origin(
    origin: Ok("https://evil.example"),
    host: Ok("localhost:8080"),
  )
  // Same host, different port is a different origin.
  assert !ws.is_same_origin(
    origin: Ok("http://localhost:3000"),
    host: Ok("localhost:8080"),
  )
  // Sandboxed iframes and file:// pages send the opaque origin "null".
  assert !ws.is_same_origin(origin: Ok("null"), host: Ok("localhost:8080"))
  assert !ws.is_same_origin(
    origin: Ok("http://localhost:8080"),
    host: Error(Nil),
  )
}
