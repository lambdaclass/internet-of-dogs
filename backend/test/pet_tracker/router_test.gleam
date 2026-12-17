//// Route table checks that need no database: every dashboard route rejects
//// requests without a valid owner session before touching the database,
//// and the public routes stay public.

import gleam/dynamic/decode
import gleam/erlang/process
import gleam/http.{type Method, Delete, Get, Patch, Post, Put}
import gleam/http/response
import gleam/json
import gleam/list
import gleam/option.{Some}
import gleam/string
import pet_tracker/router
import pet_tracker/web
import pog
import wisp
import wisp/simulate

const device = "0f8fad5b-d9cb-469f-a165-70867728950e"

const other = "7c9e6679-7425-40de-944b-e07fc1f90ae7"

/// No database pool, PubSub actor or delivery worker runs under these
/// names, so any request that reached the database would fail with 500
/// instead of 401.
fn context() -> web.Context {
  web.Context(
    db: pog.named_connection(process.new_name("router_test_db")),
    pubsub: process.named_subject(process.new_name("router_test_pubsub")),
    static_dir: "priv/static",
    secret_key_base: "router-test-secret-key-base-0123456789abcdef",
    demo_mode: False,
    cookie_secure: False,
    delivery_worker: process.named_subject(process.new_name(
      "router_test_delivery_worker",
    )),
    vapid_public_key: Some("router-test-vapid-public-key"),
    allow_insecure_delivery_urls: False,
    delivery_max_attempts: 5,
  )
}

/// Every route that requires an owner session.
fn owner_routes() -> List(#(Method, String)) {
  let base = "/api/v1/devices/" <> device
  [
    #(Get, "/api/v1/devices"),
    #(Post, "/api/v1/devices"),
    #(Get, base),
    #(Delete, base),
    #(Get, base <> "/safe-zones"),
    #(Post, base <> "/safe-zones"),
    #(Patch, base <> "/safe-zones/" <> other),
    #(Delete, base <> "/safe-zones/" <> other),
    #(Get, base <> "/config"),
    #(Patch, base <> "/config"),
    #(Patch, base <> "/sharing"),
    #(Post, base <> "/lost"),
    #(Delete, base <> "/lost"),
    #(Post, base <> "/rotate-token"),
    #(Get, base <> "/latest"),
    #(Get, base <> "/history"),
    #(Get, base <> "/alerts"),
    #(Post, base <> "/alerts/" <> other <> "/ack"),
    // A malformed id is not even validated before authentication.
    #(Get, "/api/v1/devices/not-a-uuid"),
    #(Get, "/api/v1/community/pets"),
    #(Get, "/api/v1/community/pets?limit=nope"),
    #(Post, "/api/v1/auth/logout"),
    #(Get, "/api/v1/auth/me"),
    #(Patch, "/api/v1/auth/me"),
    ..delivery_routes()
  ]
}

/// The alert delivery routes (Web Push, webhooks, deliveries).
fn delivery_routes() -> List(#(Method, String)) {
  list.append(delivery_write_routes(), [
    #(Get, "/api/v1/push/vapid-public-key"),
    #(Get, "/api/v1/push/subscriptions"),
    #(Get, "/api/v1/webhooks"),
    #(Get, "/api/v1/deliveries"),
    // Query parameters are not validated before authentication.
    #(Get, "/api/v1/deliveries?status=nope&limit=0"),
  ])
}

/// The state changing alert delivery routes.
fn delivery_write_routes() -> List(#(Method, String)) {
  [
    #(Post, "/api/v1/push/subscriptions"),
    #(Delete, "/api/v1/push/subscriptions/" <> other),
    #(Post, "/api/v1/webhooks"),
    #(Patch, "/api/v1/webhooks/" <> other),
    #(Delete, "/api/v1/webhooks/" <> other),
    #(Post, "/api/v1/webhooks/" <> other <> "/rotate-secret"),
    // Malformed ids are not validated before authentication either.
    #(Delete, "/api/v1/push/subscriptions/not-a-uuid"),
    #(Patch, "/api/v1/webhooks/not-a-uuid"),
  ]
}

fn send(
  method: Method,
  path: String,
  headers: List(#(String, String)),
) -> wisp.Response {
  let request =
    list.fold(headers, simulate.request(method, path), fn(request, header) {
      simulate.header(request, header.0, header.1)
    })
  let request = case method {
    Post | Patch ->
      request
      |> simulate.string_body("{}")
      |> simulate.header("content-type", "application/json")
    _ -> request
  }
  router.handle_request(request, context())
}

fn error_message(response: wisp.Response) -> String {
  let assert Ok(message) =
    json.parse(
      simulate.read_body(response),
      decode.at(["error"], decode.string),
    )
  message
}

fn assert_unauthorized(
  method: Method,
  path: String,
  headers: List(#(String, String)),
) -> Nil {
  let label = http.method_to_string(method) <> " " <> path
  let response = send(method, path, headers)
  assert response.status == 401 as label
  assert error_message(response) == "Authentication required" as label
  assert response.get_header(response, "www-authenticate") == Ok("Bearer")
    as label
}

pub fn owner_routes_require_a_session_test() {
  list.each(owner_routes(), fn(route) {
    assert_unauthorized(route.0, route.1, [])
  })
}

pub fn collar_tokens_are_not_owner_sessions_test() {
  let collar = "ptk_" <> string.repeat("a", 64)
  list.each(owner_routes(), fn(route) {
    assert_unauthorized(route.0, route.1, [
      #("authorization", "Bearer " <> collar),
    ])
    assert_unauthorized(route.0, route.1, [#("x-device-token", collar)])
    assert_unauthorized(route.0, route.1, [#("cookie", "pt_session=" <> collar)])
  })
}

pub fn malformed_session_tokens_are_rejected_test() {
  ["pts_", "pts_" <> string.repeat("a", 63), "pts_" <> string.repeat("Z", 64)]
  |> list.each(fn(token) {
    assert_unauthorized(Get, "/api/v1/devices", [
      #("authorization", "Bearer " <> token),
    ])
    assert_unauthorized(Get, "/api/v1/devices", [
      #("cookie", "pt_session=" <> token),
    ])
  })
}

pub fn cookie_sessions_reject_cross_origin_writes_test() {
  // Checked before the session is looked up, so no database is needed.
  let cookie = #("cookie", "pt_session=pts_" <> string.repeat("a", 64))
  let response =
    send(Delete, "/api/v1/devices/" <> device, [
      cookie,
      #("origin", "https://evil.example"),
    ])
  assert response.status == 403
  assert error_message(response) == "Cross-origin request rejected"

  let response =
    send(Post, "/api/v1/auth/logout", [cookie, #("origin", "null")])
  assert response.status == 403

  // The new state-changing routes get the same protection.
  [
    #(Patch, "/api/v1/auth/me"),
    #(Post, "/api/v1/devices/" <> device <> "/lost"),
    #(Delete, "/api/v1/devices/" <> device <> "/lost"),
  ]
  |> list.each(fn(route) {
    let response =
      send(route.0, route.1, [cookie, #("origin", "https://evil.example")])
    assert response.status == 403 as route.1
    assert error_message(response) == "Cross-origin request rejected" as route.1
  })
}

pub fn public_routes_need_no_session_test() {
  // Collar telemetry keeps its own authentication: a malformed body is
  // rejected as such, not with an owner 401.
  assert send(Post, "/api/v1/telemetry", []).status == 400
  assert send(Post, "/api/v1/telemetry/batch", []).status == 400
  // Registration and login validate before touching the database.
  let response = send(Post, "/api/v1/auth/register", [])
  assert response.status == 400
  assert error_message(response) == "Missing required field: email"
  // A password outside the length rules can never match an account.
  let request =
    simulate.request(Post, "/api/v1/auth/login")
    |> simulate.string_body(
      "{\"email\":\"ana@example.com\",\"password\":\"x\"}",
    )
    |> simulate.header("content-type", "application/json")
  let response = router.handle_request(request, context())
  assert response.status == 401
  assert error_message(response) == "Invalid email or password"
  // The live map stays public.
  assert send(Get, "/", []).status == 200
}

pub fn new_routes_answer_405_for_other_methods_test() {
  [
    #(Get, "/api/v1/auth/register", "POST"),
    #(Get, "/api/v1/auth/login", "POST"),
    #(Get, "/api/v1/auth/logout", "POST"),
    #(Post, "/api/v1/auth/me", "GET, PATCH"),
    #(Put, "/api/v1/auth/me", "GET, PATCH"),
    #(Post, "/api/v1/auth/demo-accounts", "GET"),
    #(Delete, "/api/v1/auth/demo-accounts", "GET"),
    #(Post, "/api/v1/community/pets", "GET"),
    #(Put, "/api/v1/devices/" <> device <> "/sharing", "PATCH"),
    #(Get, "/api/v1/devices/" <> device <> "/lost", "DELETE, POST"),
    #(Patch, "/api/v1/devices/" <> device <> "/lost", "DELETE, POST"),
  ]
  |> list.each(fn(route) {
    let #(method, path, allow) = route
    let response = send(method, path, [])
    assert response.status == 405 as path
    assert response.get_header(response, "allow") == Ok(allow) as path
  })
}

pub fn demo_accounts_are_hidden_outside_demo_mode_test() {
  // `demo_mode` is off in `context()`, and no database runs: a 404 (rather
  // than a 500) shows the handler never queried it. Neither a session nor
  // HEAD changes that.
  let response = send(Get, "/api/v1/auth/demo-accounts", [])
  assert response.status == 404
  assert error_message(response) == "Not found"
  let cookie = #("cookie", "pt_session=pts_" <> string.repeat("a", 64))
  assert send(Get, "/api/v1/auth/demo-accounts", [cookie]).status == 404
  assert send(http.Head, "/api/v1/auth/demo-accounts", []).status == 404
}

pub fn demo_accounts_rejects_other_methods_test() {
  let response = send(Post, "/api/v1/auth/demo-accounts", [])
  assert response.status == 405
  assert response.get_header(response, "allow") == Ok("GET")
  assert error_message(response) == "Method not allowed"
}

pub fn delivery_routes_reject_cross_origin_cookie_writes_test() {
  // Checked before the session is looked up, so no database is needed.
  let cookie = #("cookie", "pt_session=pts_" <> string.repeat("a", 64))
  list.each(delivery_write_routes(), fn(route) {
    let #(method, path) = route
    let label = http.method_to_string(method) <> " " <> path
    let response =
      send(method, path, [cookie, #("origin", "https://evil.example")])
    assert response.status == 403 as label
    assert error_message(response) == "Cross-origin request rejected" as label
  })
}

pub fn delivery_routes_answer_405_for_other_methods_test() {
  let webhook = "/api/v1/webhooks/" <> other
  let subscription = "/api/v1/push/subscriptions/" <> other
  [
    #("/api/v1/push/vapid-public-key", [Post, Put, Patch, Delete], "GET"),
    #("/api/v1/push/subscriptions", [Put, Patch, Delete], "GET, POST"),
    #(subscription, [Get, Post, Put, Patch], "DELETE"),
    #("/api/v1/webhooks", [Put, Patch, Delete], "GET, POST"),
    #(webhook, [Get, Post, Put], "DELETE, PATCH"),
    #(webhook <> "/rotate-secret", [Get, Put, Patch, Delete], "POST"),
    #("/api/v1/deliveries", [Post, Put, Patch, Delete], "GET"),
  ]
  |> list.each(fn(route) {
    let #(path, methods, allow) = route
    list.each(methods, fn(method) {
      let label = http.method_to_string(method) <> " " <> path
      let response = send(method, path, [])
      assert response.status == 405 as label
      assert response.get_header(response, "allow") == Ok(allow) as label
      assert error_message(response) == "Method not allowed" as label
    })
  })
}
