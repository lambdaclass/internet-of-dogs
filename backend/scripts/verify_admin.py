#!/usr/bin/env python3
"""End-to-end check of the platform admin API (/api/v1/admin/*).

Run it against a stack started with ADMIN_EMAILS listing --admin-email, the
development sign-in on (every account here is created and signed in to
through POST /api/v1/auth/dev-session) and, to see dead letters within
seconds, short delivery retry settings:

    DEV_AUTH_ENABLED=true ADMIN_EMAILS=ci-admin@example.com DELIVERY_RETRY_BASE_MS=150 \\
        DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3 \\
        docker compose up --build -d --wait
    python3 scripts/verify_admin.py --base-url http://localhost:8080 \\
        --admin-email ci-admin@example.com --receiver-host host.docker.internal

The API reaches the fake webhook receiver started here on the Docker host as
host.docker.internal (see scripts/verify_deliveries.py, whose receiver this
reuses); use --receiver-host 127.0.0.1 for an API running on this machine.

1. Access control. Every admin route answers 401 (www-authenticate: Bearer)
   without a session and with a collar token; 403 "Admin access required"
   for an owner who is not an admin (bearer and cookie); 403 "Cross-origin
   request rejected" for cookie-authenticated writes from another origin
   (and those change nothing); 405 with the right allow header for other
   methods. Every admin response, errors included, is cache-control:
   no-store. Admins get no extra visibility on the owner routes.
2. Bootstrap. POST /api/v1/auth/dev-session with "role": "admin" in the
   body still creates a plain owner, and signing in to it again the same way
   does not promote it; --admin-email (listed in ADMIN_EMAILS) is created as
   an admin. A re-run signs in to the existing admin account instead.
3. Fixtures, tagged with a random run id so they can be searched apart from
   other data: Owner Alpha with four collars (Luna: fresh fixes, a safe
   zone exit alert, reported lost; Milo: never seen; Rocky: a fix 2 h old,
   stale; Toby: a fix 6 h old with 5 % battery, offline and critical),
   Owner Bravo with a webhook on the fake receiver and Kira (low battery:
   one alert whose webhook delivery the receiver fails until it is dead
   lettered), Owner Charlie (two sessions) and a Watcher without pets.
4. Reads. /overview totals add up and match the listings' totals; /owners
   search (email, display name), role filter, counts and paging;
   /owners/:id; /devices search (hardware id, pet name, owner email and
   name; ILIKE wildcards are escaped; case-insensitive), the status,
   battery_tier, lost_only and owner_id filters, exact totals with
   limit/offset, and the lost-first ordering; /devices/:id (telemetry,
   config, safe zones, alerts, deliveries); /deliveries filters. The
   operational status of every fixture is the same in the listing (SQL),
   the detail (Elixir) and the rule recomputed here. No response carries a
   password hash, token, token digest, webhook secret or push key. Invalid
   query parameters are 400. Cell towers: two more collars report three
   made-up cells that share a cell id; /cells groups them by (rat, mcc, mnc,
   tac, cell_id) with the band, eNodeB, radio statistics and the
   RSRP-weighted centroid and spread recomputed here, filters (q, rat,
   device_id) and pages them, and /cells/:rat/:mcc/:mnc/:tac/:cell_id lists
   the collars and the newest observations with their fixes.
5. Support actions. Demoting the only admin is 409 "Cannot remove the last
   admin account"; bodies are validated. Bravo, once promoted, can read
   /overview, and after being demoted gets 403 again. Two admins demoting
   each other at once leave exactly one admin. Revoking Charlie's sessions
   ends both of them at once (401 on /auth/me), and a new development
   session works again. Clearing Luna's lost report
   as an admin puts her back in normal mode, reaches Alpha's live feed
   (device_updated, config_updated) and removes her from the Watcher's
   community map (community_pet_removed); doing it again changes nothing.
   Retrying Kira's dead-lettered delivery, once the receiver accepts it,
   delivers it exactly once; retrying it again is 409.
6. Audit log. Every action above left exactly the expected entries, with
   the admin as actor and the right target and metadata; no-op actions
   left none.
7. Admin console. GET /admin (and HEAD) serves the console page as
   text/html; charset=utf-8 with its Content-Security-Policy and the
   /static/admin.js module, without a session (the page holds no data);
   other methods are 405 with allow: GET; /static/admin.js,
   /static/admin-api.js and /static/admin.css are served with their types.

The anti-lockout check needs --admin-email to be the only admin when the
script starts. Uses only the Python 3 standard library (3.9+) and the
sibling simulate_collar.py and verify_deliveries.py. Exits 0 when every
check passes and 1 on the first failure.
"""

import argparse
import json
import math
import os
import secrets
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import simulate_collar  # noqa: E402
import verify_deliveries  # noqa: E402
from simulate_collar import CheckFailed, check, open_listener  # noqa: E402

ADMIN = "/api/v1/admin"
DEV_SESSION = "/api/v1/auth/dev-session"
ZONE_CENTER = (-34.6037, -58.3816)
ZONE_RADIUS_M = 100.0
# About 450 m north of the zone centre.
OUTSIDE_ZONE = (-34.5997, -58.3816)

# Where the collars that report cells are: the open South Atlantic. Their
# cells are made up too (MCC 999 is reserved for private networks).
CELLS_ORIGIN = (-40.0, -30.0)
CELLS_MCC = 999

# The operational status rule (lib/internet_of_dogs/domain/admin.ex).
ONLINE_FACTOR, ONLINE_FLOOR_S = 2, 600
STALE_FACTOR, STALE_FLOOR_S = 6, 3600

# Keys and value prefixes that must never appear in an admin response.
SECRET_KEYS = {
    "password",
    "password_hash",
    "token_hash",
    "secret",
    "auth",
    "p256dh",
    "keys",
    "device_token",
    "session_token",
}
SECRET_PREFIXES = ("pts_", "ptk_", "whsec_", "$pbkdf2")

ALL_ACTIONS = ("owner_role_changed", "owner_sessions_revoked", "device_lost_cleared", "delivery_retried")

# The admin console page and the static assets it loads.
CONSOLE = "/admin"
CONSOLE_ASSETS = {
    "/static/admin.js": "text/javascript; charset=utf-8",
    "/static/admin-api.js": "text/javascript; charset=utf-8",
    "/static/admin.css": "text/css; charset=utf-8",
}


def log(message):
    print(message, flush=True)


def step(message):
    log(f"==> {message}")


def ok(message):
    log(f"    ok  {message}")


def iso(epoch_s):
    return datetime.fromtimestamp(epoch_s, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_ts(value):
    """(whole seconds since the epoch, nanoseconds) of an API timestamp:
    comparable, unlike the strings, whose fraction digits vary."""
    base, _, fraction = value.rstrip("Z").partition(".")
    parsed = datetime.strptime(base, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    return int(parsed.timestamp()), int((fraction + "000000000")[:9])


def newest_first(rows):
    keys = [parse_ts(row["created_at"]) for row in rows]
    return keys == sorted(keys, reverse=True)


def expected_status(last_location, config, now_s):
    """The operational status rule, recomputed independently of the API."""
    if last_location is None:
        return "never_seen"
    mode = config["tracking_mode"]
    if mode == "live":
        effective = config["live_interval_s"]
    elif mode == "eco":
        effective = config["eco_interval_s"]
    else:
        effective = max(config["normal_interval_s"], config["stationary_max_interval_s"])
    age = max(0, math.floor(now_s) - parse_ts(last_location["recorded_at"])[0])
    if age <= max(ONLINE_FACTOR * effective, ONLINE_FLOOR_S):
        return "online"
    if age <= max(STALE_FACTOR * effective, STALE_FLOOR_S):
        return "stale"
    return "offline"


# HTTP client -------------------------------------------------------------------------


def decode(raw):
    if not raw:
        return None
    try:
        return json.loads(raw)
    except ValueError:
        return raw.decode("utf-8", "replace")


class Client:
    """JSON client. With a token, requests carry Authorization: Bearer. Every
    response under /api/v1/admin must be cache-control: no-store."""

    def __init__(self, base_url, token=None, label="anonymous"):
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.label = label
        self.last_headers = {}

    def as_token(self, token, label):
        return Client(self.base_url, token, label)

    def request(self, method, path, body=None, query=None, headers=None, raw=None, content_type=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        all_headers = {"Accept": "application/json"}
        if self.token:
            all_headers["Authorization"] = f"Bearer {self.token}"
        data = None
        if raw is not None:
            data = raw
            all_headers["Content-Type"] = content_type
        elif body is not None:
            data = json.dumps(body).encode("utf-8")
            all_headers["Content-Type"] = "application/json"
        all_headers.update(headers or {})
        req = urllib.request.Request(url, data=data, method=method, headers=all_headers)
        try:
            with urllib.request.urlopen(req, timeout=15) as response:
                status, response_headers, payload = response.status, response.headers, response.read()
        except urllib.error.HTTPError as error:
            status, response_headers, payload = error.code, error.headers, error.read()
        except (urllib.error.URLError, OSError) as error:
            raise CheckFailed(f"{method} {url} failed: {getattr(error, 'reason', error)}") from error
        self.last_headers = {name.lower(): value for name, value in response_headers.items()}
        if path.startswith(ADMIN):
            check(
                self.last_headers.get("cache-control") == "no-store",
                f"{method} {path} ({self.label}) -> {status} without cache-control: no-store: {self.last_headers}",
            )
        return status, decode(payload)

    def expect(self, status, method, path, **kwargs):
        actual, payload = self.request(method, path, **kwargs)
        check(actual == status, f"{method} {path} ({self.label}): expected HTTP {status}, got {actual}: {payload}")
        return payload

    def expect_error(self, status, method, path, message, **kwargs):
        payload = self.expect(status, method, path, **kwargs)
        check(
            isinstance(payload, dict) and payload.get("error") == message,
            f"{method} {path} ({self.label}): expected error {message!r}, got {payload}",
        )
        return payload


def scan_secrets(payload, where, secret_values):
    """No secret key, value or well-known secret prefix anywhere in a payload."""

    def walk(node, path):
        if isinstance(node, dict):
            for key, value in node.items():
                check(key not in SECRET_KEYS, f"{where}: secret field {path}.{key}")
                walk(value, f"{path}.{key}")
        elif isinstance(node, list):
            for index, value in enumerate(node):
                walk(value, f"{path}[{index}]")
        elif isinstance(node, str):
            check(not node.startswith(SECRET_PREFIXES), f"{where}: {path} looks like a secret: {node[:12]}...")
            for secret in secret_values:
                check(secret not in node, f"{where}: {path} leaks a secret")

    walk(payload, "$")


# Fixtures ------------------------------------------------------------------------------


class Owner:
    def __init__(self, label, email, display_name, client, owner):
        self.label = label
        self.email = email
        self.display_name = display_name
        self.api = client
        self.owner = owner
        self.id = owner["id"]
        self.token = client.token
        self.tokens = [client.token]


class Run:
    def __init__(self, args, receiver):
        self.args = args
        self.base_url = args.base_url.rstrip("/")
        self.anon = Client(self.base_url)
        self.receiver = receiver
        self.run_id = secrets.token_hex(4)
        self.tag = f"vadm{self.run_id}"
        # Every token, digest and secret seen: none may appear in an admin response.
        self.secret_values = []
        self.devices = {}  # name -> device JSON (owner view, without token)
        self.audit_before = {}

    def email(self, label):
        return f"{self.tag}-{label}@example.com"

    def remember(self, *values):
        self.secret_values.extend(value for value in values if value)


def dev_session(run, email, display_name=None, extra_body=None):
    """POST /api/v1/auth/dev-session (no Origin header: a script, not a
    browser) and return the 200 payload. The account is created on first use
    and left untouched afterwards; a 404 means DEV_AUTH_ENABLED is off."""
    body = {"email": email}
    if display_name is not None:
        body["display_name"] = display_name
    body.update(extra_body or {})
    status, payload = run.anon.request("POST", DEV_SESSION, body=body)
    check(
        status != 404,
        f"POST {DEV_SESSION} returned 404: development sign-in is off. Start the API with "
        "DEV_AUTH_ENABLED=true (development and CI only; production refuses it).",
    )
    check(status == 200, f"POST {DEV_SESSION} ({email}): expected HTTP 200, got {status}: {payload}")
    check(
        payload["owner"]["email"] == email and payload["session_token"].startswith("pts_"),
        f"POST {DEV_SESSION} ({email}): unexpected payload: {payload}",
    )
    check(
        run.anon.last_headers.get("cache-control") == "no-store",
        f"POST {DEV_SESSION} must not be cacheable: {run.anon.last_headers}",
    )
    run.remember(payload["session_token"])
    return payload


def sign_in(run, label, display_name, extra_body=None):
    """A fresh owner (a unique, run-tagged email) through the development sign-in."""
    email = run.email(label)
    payload = dev_session(run, email, display_name, extra_body)
    owner = payload["owner"]
    check(
        owner["display_name"] == display_name and owner["community_handle"] is None,
        f"unexpected new owner {email}: {owner}",
    )
    token = payload["session_token"]
    return Owner(label, email, display_name, run.anon.as_token(token, label), owner)


def admin_session(run):
    """Sign in to --admin-email (created as an admin by the ADMIN_EMAILS
    bootstrap on the first run, signed in to on a re-run)."""
    args = run.args
    payload = dev_session(run, args.admin_email, "CI Admin")
    owner = payload["owner"]
    check(
        owner.get("role") == "admin",
        f"{args.admin_email} must be an admin (is it listed in ADMIN_EMAILS?): {owner}",
    )
    token = payload["session_token"]
    client = run.anon.as_token(token, "admin")
    me = client.expect(200, "GET", "/api/v1/auth/me")["owner"]
    check(me["role"] == "admin", f"/auth/me must report the admin role: {me}")
    ok(f"{args.admin_email} signed in through POST {DEV_SESSION}: role=admin (ADMIN_EMAILS bootstrap)")
    return Owner("admin", args.admin_email, owner["display_name"], client, owner)


def create_device(run, owner, name):
    created = owner.api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{name} {run.run_id}", "hardware_id": f"{run.tag}-{name.lower()}"},
    )
    token = created.pop("device_token")
    run.remember(token)
    created["token"] = token
    created["owner"] = owner
    run.devices[name] = created
    return created


def upload(run, device, latitude, longitude, recorded_at, battery_pct):
    return run.anon.expect(
        201,
        "POST",
        "/api/v1/telemetry",
        body={
            "device_id": device["id"],
            "latitude": latitude,
            "longitude": longitude,
            "recorded_at": iso(recorded_at),
            "battery_pct": battery_pct,
            "accuracy_m": 5.0,
        },
        headers={"Authorization": f"Bearer {device['token']}"},
    )


def setup_fixtures(run, alpha, bravo, receiver_endpoint):
    step("Create the fixtures: 5 collars, a safe zone, alerts, a lost report and a failing webhook")
    now = int(time.time())

    luna = create_device(run, alpha, "Luna")
    zone = alpha.api.expect(
        201,
        "POST",
        f"/api/v1/devices/{luna['id']}/safe-zones",
        body={"name": "Home", "center_lat": ZONE_CENTER[0], "center_lng": ZONE_CENTER[1], "radius_m": ZONE_RADIUS_M},
    )
    run.zone = zone
    upload(run, luna, ZONE_CENTER[0], ZONE_CENTER[1], now - 20, 80)
    exited = upload(run, luna, OUTSIDE_ZONE[0], OUTSIDE_ZONE[1], now - 10, 80)
    types = [alert["alert_type"] for alert in exited.get("alerts_triggered", [])]
    check(types == ["exited_safe_zone"], f"Luna's second fix must raise exited_safe_zone, got {types}")
    run.luna_newest = now - 10

    milo = create_device(run, alpha, "Milo")  # never uploads
    rocky = create_device(run, alpha, "Rocky")
    upload(run, rocky, -34.61, -58.39, now - 7200, 60)
    toby = create_device(run, alpha, "Toby")
    upload(run, toby, -34.62, -58.40, now - 6 * 3600, 5)

    webhook = bravo.api.expect(
        201,
        "POST",
        "/api/v1/webhooks",
        body={"name": "admin check", "url": run.receiver.url(receiver_endpoint)},
    )
    receiver_endpoint.secret = webhook["secret"]
    run.remember(webhook["secret"])
    run.webhook = webhook
    kira = create_device(run, bravo, "Kira")
    result = upload(run, kira, -34.58, -58.42, now - 5, 15)
    alerts = result.get("alerts_triggered", [])
    check(
        len(alerts) == 1 and alerts[0]["alert_type"] == "low_battery",
        f"Kira's fix must raise one low_battery alert, got {alerts}",
    )
    run.kira_alert_id = alerts[0]["id"]

    lost = alpha.api.expect(200, "POST", f"/api/v1/devices/{luna['id']}/lost", body={"ttl_hours": 24})
    check(
        lost["is_lost"] is True and lost["config"]["tracking_mode"] == "live",
        f"reporting Luna lost must switch her to live: {lost}",
    )
    run.devices["Luna"].update({"is_lost": True, "config": lost["config"]})
    ok(f"Alpha: Luna (lost, live), Milo (never seen), Rocky (2 h old), Toby (6 h old, 5 %); Bravo: Kira (15 %)")
    ok(f"Kira's low_battery alert {run.kira_alert_id} goes to a webhook that answers 500")
    return luna, milo, rocky, toby, kira


# Checks ----------------------------------------------------------------------------------


def admin_routes(owner_id, device_id, delivery_id):
    """(method, path, allow, body) for the admin routes (the community reports
    ones are checked by verify_community_reports.py)."""
    return [
        ("GET", f"{ADMIN}/overview", "GET", None),
        ("GET", f"{ADMIN}/owners", "GET", None),
        ("GET", f"{ADMIN}/owners/{owner_id}", "GET", None),
        ("PATCH", f"{ADMIN}/owners/{owner_id}/role", "PATCH", {"role": "admin"}),
        ("POST", f"{ADMIN}/owners/{owner_id}/revoke-sessions", "POST", None),
        ("GET", f"{ADMIN}/devices", "GET", None),
        ("GET", f"{ADMIN}/devices/{device_id}", "GET", None),
        ("GET", f"{ADMIN}/devices/{device_id}/cells", "GET", None),
        ("DELETE", f"{ADMIN}/devices/{device_id}/lost", "DELETE", None),
        ("GET", f"{ADMIN}/cells", "GET", None),
        ("GET", f"{ADMIN}/cells/lte_cat_m/{CELLS_MCC}/901/4660/1000001", "GET", None),
        ("GET", f"{ADMIN}/deliveries", "GET", None),
        ("POST", f"{ADMIN}/deliveries/{delivery_id}/retry", "POST", None),
        ("GET", f"{ADMIN}/audit-logs", "GET", None),
    ]


def check_unauthenticated(run, routes):
    step("Every admin route requires a session (401) and is not cacheable")
    collar = "ptk_" + "a" * 64
    for method, path, _allow, body in routes:
        for client, headers in (
            (run.anon, None),
            (run.anon.as_token(collar, "collar token"), None),
            (run.anon, {"Cookie": f"pt_session={collar}"}),
            (run.anon.as_token("pts_" + "b" * 64, "unknown session"), None),
        ):
            client.expect_error(401, method, path, "Authentication required", body=body, headers=headers)
            check(client.last_headers.get("www-authenticate") == "Bearer", f"{method} {path}: missing www-authenticate")
    ok(f"{len(routes)} routes x (none, collar bearer, collar cookie, unknown session) -> 401 + www-authenticate: Bearer")


def check_forbidden(run, routes, owner):
    step(f"An owner who is not an admin gets 403 everywhere ({owner.label})")
    cookie = {"Cookie": f"pt_session={owner.token}"}
    for method, path, _allow, body in routes:
        owner.api.expect_error(403, method, path, "Admin access required", body=body)
        if method == "GET":
            run.anon.expect_error(403, method, path, "Admin access required", headers=cookie)
        else:
            # A same-origin cookie write passes the origin check and still
            # needs the admin role.
            run.anon.expect_error(
                403, method, path, "Admin access required", body=body, headers={**cookie, "Origin": run.base_url}
            )
    ok(f"{len(routes)} routes -> 403 Admin access required (bearer and cookie)")


def check_cross_origin(run, routes, admin, alpha):
    step("Cookie-authenticated admin writes from another origin are rejected and change nothing")
    cookie = {"Cookie": f"pt_session={admin.token}"}
    for method, path, _allow, body in routes:
        if method == "GET":
            continue
        for origin in ("https://evil.example", "null"):
            run.anon.expect_error(
                403, method, path, "Cross-origin request rejected", body=body, headers={**cookie, "Origin": origin}
            )
    # The rejected PATCH did not promote Alpha.
    me = alpha.api.expect(200, "GET", "/api/v1/auth/me")["owner"]
    check(me["role"] == "owner", f"a rejected cross-origin PATCH changed Alpha's role: {me}")
    ok("PATCH/POST/DELETE with the admin's cookie and a foreign Origin -> 403; Alpha is still an owner")


def check_methods(admin, routes):
    step("Admin routes answer 405 with their allow header")
    count = 0
    for _method, path, allow, _body in routes:
        for method in ("GET", "POST", "PUT", "PATCH", "DELETE"):
            if method == allow:
                continue
            admin.api.expect_error(405, method, path, "Method not allowed", body={} if method in ("POST", "PATCH", "PUT") else None)
            check(admin.api.last_headers.get("allow") == allow, f"{method} {path}: allow {admin.api.last_headers}")
            count += 1
    admin.api.expect_error(404, "GET", f"{ADMIN}/nope", "Not found")
    ok(f"{count} method/route pairs -> 405 + allow; unknown admin paths -> 404 (all no-store)")


def check_owner_routes_unchanged(admin, luna):
    step("Admins get no extra visibility on the owner routes")
    devices = admin.api.expect(200, "GET", "/api/v1/devices")["devices"]
    check(all(device["id"] != luna["id"] for device in devices), "GET /api/v1/devices listed another owner's pet")
    admin.api.expect_error(404, "GET", f"/api/v1/devices/{luna['id']}", "Device not found")
    admin.api.expect_error(404, "DELETE", f"/api/v1/devices/{luna['id']}/lost", "Device not found")
    ok("GET /api/v1/devices lists only the admin's own; another owner's device is 404 there")


def check_admin_console(run):
    step("GET /admin serves the admin console page and its assets")
    anon = run.anon
    page = anon.expect(200, "GET", CONSOLE)
    content_type = anon.last_headers.get("content-type")
    check(content_type == "text/html; charset=utf-8", f"GET {CONSOLE}: content-type {content_type!r}")
    check(isinstance(page, str), f"GET {CONSOLE}: expected an HTML page, got {type(page).__name__}")
    for needle in ("<html", 'http-equiv="Content-Security-Policy"', "object-src 'none'", 'src="/static/admin.js"'):
        check(needle in page, f"GET {CONSOLE}: the page does not contain {needle!r}")
    check(anon.last_headers.get("etag"), f"GET {CONSOLE}: no etag header: {anon.last_headers}")
    head = anon.expect(200, "HEAD", CONSOLE)
    check(not head, f"HEAD {CONSOLE}: expected no body, got {head!r}")
    for method in ("POST", "PUT", "PATCH", "DELETE"):
        anon.expect_error(405, method, CONSOLE, "Method not allowed", body={} if method != "DELETE" else None)
        check(anon.last_headers.get("allow") == "GET", f"{method} {CONSOLE}: allow {anon.last_headers.get('allow')!r}")
    for path, expected_type in CONSOLE_ASSETS.items():
        body = anon.expect(200, "GET", path)
        content_type = anon.last_headers.get("content-type")
        check(content_type == expected_type, f"GET {path}: content-type {content_type!r}, expected {expected_type!r}")
        check(body, f"GET {path}: empty body")
    ok(
        f"GET/HEAD {CONSOLE} -> 200 text/html with its CSP and /static/admin.js; other methods -> 405 allow: GET; "
        f"{', '.join(CONSOLE_ASSETS)} -> 200"
    )


def list_all(client, path, key, query):
    """Every row of a listing, page by page, checking total/limit/offset."""
    rows, offset, total = [], 0, None
    while True:
        page = client.expect(200, "GET", path, query={**query, "limit": 200, "offset": offset})
        check(page["limit"] == 200 and page["offset"] == offset, f"{path}: page echoes {page['limit']}/{page['offset']}")
        if total is None:
            total = page["total"]
        rows.extend(page[key])
        offset += 200
        if offset >= page["total"]:
            break
    return rows, total


def check_overview(run, admin):
    step("GET /admin/overview: totals add up and match the listings")
    attempts = 5
    for attempt in range(attempts):
        overview = admin.api.expect(200, "GET", f"{ADMIN}/overview")
        scan_secrets(overview, "overview", run.secret_values)
        by_status = overview["devices_by_status"]
        by_tier = overview["devices_by_battery_tier"]
        check(list(by_status) == ["online", "stale", "offline", "never_seen"], f"status keys: {list(by_status)}")
        check(sum(by_status.values()) == overview["devices_total"], f"statuses do not add up: {overview}")
        check(sum(by_tier.values()) == overview["devices_total"], f"battery tiers do not add up: {overview}")
        check(overview["admins_total"] >= 1 and overview["owners_total"] >= 5, f"owner totals: {overview}")
        check(overview["devices_lost_total"] >= 1 and overview["alerts_unacknowledged_total"] >= 3, f"{overview}")
        check(overview["active_sessions_total"] >= 5, f"active sessions: {overview}")
        # Statuses age and the delivery worker runs: retry if a total moved.
        listed = {
            "owners_total": admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"limit": 1})["total"],
            "admins_total": admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"role": "admin", "limit": 1})["total"],
            "devices_total": admin.api.expect(200, "GET", f"{ADMIN}/devices", query={"limit": 1})["total"],
            "devices_lost_total": admin.api.expect(
                200, "GET", f"{ADMIN}/devices", query={"lost_only": "true", "limit": 1}
            )["total"],
            "deliveries_pending_total": admin.api.expect(
                200, "GET", f"{ADMIN}/deliveries", query={"status": "pending", "limit": 1}
            )["total"],
            "deliveries_dead_letter_total": admin.api.expect(
                200, "GET", f"{ADMIN}/deliveries", query={"status": "dead_letter", "limit": 1}
            )["total"],
        }
        for status in by_status:
            listed[status] = admin.api.expect(
                200, "GET", f"{ADMIN}/devices", query={"status": status, "limit": 1}
            )["total"]
        for tier in by_tier:
            listed[tier] = admin.api.expect(
                200, "GET", f"{ADMIN}/devices", query={"battery_tier": tier, "limit": 1}
            )["total"]
        expected = {key: overview[key] for key in listed if key in overview}
        expected.update(by_status)
        expected.update(by_tier)
        if listed == expected:
            break
        if attempt == attempts - 1:
            raise CheckFailed(f"overview totals differ from the listings: overview {expected}, listings {listed}")
        time.sleep(0.5)
    ok(
        f"{overview['owners_total']} owners ({overview['admins_total']} admin), {overview['devices_total']} devices "
        f"{by_status}, {overview['devices_lost_total']} lost; every total matches its filtered listing"
    )
    return overview


def check_owner_listing(run, admin, alpha, bravo, charlie, watcher):
    step("GET /admin/owners: search, role filter, counts, paging")
    ours = {alpha.id: alpha, bravo.id: bravo, charlie.id: charlie, watcher.id: watcher}
    page = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": run.tag})
    scan_secrets(page, "owners", run.secret_values)
    check(page["total"] == 4 and {row["id"] for row in page["owners"]} == set(ours), f"q={run.tag}: {page}")
    check(newest_first(page["owners"]), f"owners must be newest first: {[r['created_at'] for r in page['owners']]}")
    upper = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": run.tag.upper()})
    check(upper["total"] == 4, f"owner search must be case-insensitive: {upper['total']}")
    by_name = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": f"bravo {run.run_id}"})["owners"]
    check([row["id"] for row in by_name] == [bravo.id], f"display name search: {by_name}")
    wildcard = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": "_" + run.tag[1:]})
    check(wildcard["total"] == 0, f"'_' must match only itself: {wildcard['total']}")
    check(
        admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": run.tag, "role": "admin"})["total"] == 0,
        "the fixture owners are not admins",
    )
    paged = []
    for offset in (0, 2, 4):
        chunk = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": run.tag, "limit": 2, "offset": offset})
        check(chunk["total"] == 4, f"paged total: {chunk}")
        paged.extend(row["id"] for row in chunk["owners"])
    check(paged == [row["id"] for row in page["owners"]], f"pages must partition the listing: {paged}")

    rows = {row["id"]: row for row in page["owners"]}
    a = rows[alpha.id]
    check(
        a["email"] == alpha.email
        and a["role"] == "owner"
        and a["device_count"] == 4
        and a["lost_device_count"] == 1
        and a["unacknowledged_alerts_count"] >= 2
        and a["active_session_count"] == 1
        and a["last_seen_at"] == iso(run.luna_newest),
        f"unexpected Alpha summary: {a}",
    )
    check(rows[watcher.id]["device_count"] == 0 and rows[watcher.id]["last_seen_at"] is None, f"{rows[watcher.id]}")
    check(rows[charlie.id]["active_session_count"] == 2, f"Charlie has two sessions: {rows[charlie.id]}")
    admins, _total = list_all(admin.api, f"{ADMIN}/owners", "owners", {"role": "admin"})
    check(all(row["role"] == "admin" for row in admins), "role=admin listed an owner")
    ok("search by email/display name (case-insensitive, wildcards escaped), role filter, counts, 2-row pages")

    step("GET /admin/owners/:id")
    detail = admin.api.expect(200, "GET", f"{ADMIN}/owners/{alpha.id}")
    scan_secrets(detail, "owner detail", run.secret_values)
    check(
        detail["id"] == alpha.id
        and len(detail["devices"]) == 4
        and detail["device_count"] == 4
        and detail["webhooks_count"] == 0
        and detail["push_subscriptions_count"] == 0
        and detail["latest_session_expires_at"] is not None
        # Created through the development sign-in: no Google or Apple identity linked.
        and detail["identities"] == [],
        f"unexpected Alpha detail: {detail}",
    )
    names = {device["name"] for device in detail["devices"]}
    check(names == {f"{name} {run.run_id}" for name in ("Luna", "Milo", "Rocky", "Toby")}, f"Alpha's pets: {names}")
    b = admin.api.expect(200, "GET", f"{ADMIN}/owners/{bravo.id}")
    scan_secrets(b, "owner detail", run.secret_values)
    check(b["webhooks_count"] == 1 and b["active_webhooks_count"] == 1 and len(b["devices"]) == 1, f"Bravo: {b}")
    admin.api.expect_error(404, "GET", f"{ADMIN}/owners/{'0' * 8}-0000-4000-8000-{'0' * 12}", "Owner not found")
    admin.api.expect_error(400, "GET", f"{ADMIN}/owners/not-a-uuid", "Owner id must be a valid UUID")
    ok(
        "Alpha: 4 pets, no webhooks, no linked identities; Bravo: 1 webhook (counted, never shown); "
        "unknown -> 404, malformed -> 400"
    )


def check_device_listing(run, admin, alpha, bravo):
    step("GET /admin/devices: search, filters, exact totals with paging, lost first")
    names = {name: device["id"] for name, device in run.devices.items()}
    tagged = admin.api.expect(200, "GET", f"{ADMIN}/devices", query={"q": run.tag})
    scan_secrets(tagged, "devices", run.secret_values)
    check(tagged["total"] == 5 and {row["id"] for row in tagged["devices"]} == set(names.values()), f"{tagged}")
    rows = {row["id"]: row for row in tagged["devices"]}
    check(tagged["devices"][0]["id"] == names["Luna"], "the lost pet must come first")
    # Then newest fix first, never-seen collars last.
    rest = [row["name"].split()[0] for row in tagged["devices"][1:]]
    check(rest == ["Kira", "Rocky", "Toby", "Milo"], f"device order: {rest}")

    def ids(query):
        page = admin.api.expect(200, "GET", f"{ADMIN}/devices", query={"q": run.tag, **query})
        check(page["total"] == len(page["devices"]), f"{query}: total {page['total']} for {len(page['devices'])} rows")
        return {row["id"] for row in page["devices"]}

    expectations = [
        ({"status": "online"}, {"Luna", "Kira"}),
        ({"status": "stale"}, {"Rocky"}),
        ({"status": "offline"}, {"Toby"}),
        ({"status": "never_seen"}, {"Milo"}),
        ({"battery_tier": "low"}, {"Kira"}),
        ({"battery_tier": "critical"}, {"Toby"}),
        ({"battery_tier": "normal"}, {"Luna", "Rocky", "Milo"}),
        ({"lost_only": "true"}, {"Luna"}),
        ({"lost_only": "false"}, set(names)),
        ({"owner_id": bravo.id}, {"Kira"}),
        ({"owner_id": alpha.id, "status": "online"}, {"Luna"}),
    ]
    for query, expected in expectations:
        got = ids(query)
        check(got == {names[name] for name in expected}, f"{query}: expected {sorted(expected)}, got {got}")
    # Other search fields, all case-insensitive.
    for q, expected in (
        (f"LUNA {run.run_id}", {"Luna"}),
        (f"{run.tag}-bravo", {"Kira"}),
        (f"Alpha {run.run_id}".upper(), {"Luna", "Milo", "Rocky", "Toby"}),
        (f"{run.tag}-TOBY", {"Toby"}),
        (f"{run.tag}%", set()),
        ("_" + run.tag[1:], set()),
    ):
        page = admin.api.expect(200, "GET", f"{ADMIN}/devices", query={"q": q})
        got = {row["id"] for row in page["devices"]}
        check(got == {names[name] for name in expected}, f"q={q!r}: expected {sorted(expected)}, got {got}")
    paged = []
    for offset in (0, 2, 4, 6):
        chunk = admin.api.expect(200, "GET", f"{ADMIN}/devices", query={"q": run.tag, "limit": 2, "offset": offset})
        check(chunk["total"] == 5, f"paged total: {chunk['total']}")
        paged.extend(row["id"] for row in chunk["devices"])
    check(paged == [row["id"] for row in tagged["devices"]], f"pages must partition the listing: {paged}")
    filtered = admin.api.expect(
        200, "GET", f"{ADMIN}/devices", query={"q": run.tag, "status": "online", "limit": 1, "offset": 1}
    )
    check(filtered["total"] == 2 and len(filtered["devices"]) == 1, f"status + paging: {filtered}")

    luna = rows[names["Luna"]]
    check(
        luna["owner"] == {"id": alpha.id, "email": alpha.email, "display_name": alpha.display_name}
        and luna["is_lost"] is True
        and luna["tracking_mode"] == "live"
        and luna["active_safe_zones_count"] == 1
        and luna["unacknowledged_alerts_count"] == 1
        and luna["last_location"]["recorded_at"] == iso(run.luna_newest)
        and luna["lost_expires_at"] is not None,
        f"unexpected Luna row: {luna}",
    )
    check(rows[names["Milo"]]["last_location"] is None, f"Milo was never seen: {rows[names['Milo']]}")
    ok("5 tagged collars; status/battery/lost/owner filters and searches exact; 2-row pages partition the list")
    return rows


def check_device_details(run, admin, rows):
    step("GET /admin/devices/:id, and the status rule agrees in SQL, Elixir and here")
    names = {device["id"]: name for name, device in run.devices.items()}
    details = {}
    for device_id, row in rows.items():
        detail = admin.api.expect(200, "GET", f"{ADMIN}/devices/{device_id}")
        now = time.time()
        scan_secrets(detail, "device detail", run.secret_values)
        recomputed = expected_status(detail["last_location"], detail["config"], now)
        check(
            row["operational_status"] == detail["operational_status"] == recomputed,
            f"{names[device_id]}: listing {row['operational_status']}, detail {detail['operational_status']}, "
            f"rule {recomputed}",
        )
        check(detail["has_token"] is True and detail["config"]["device_id"] == device_id, f"{detail}")
        details[names[device_id]] = detail
    luna = details["Luna"]
    check(
        luna["latest_telemetry"]["recorded_at"] == iso(run.luna_newest)
        and luna["latest_telemetry"]["battery_pct"] == 80
        and [zone["id"] for zone in luna["safe_zones"]] == [run.zone["id"]]
        and [alert["alert_type"] for alert in luna["recent_alerts"]] == ["exited_safe_zone"]
        and luna["recent_deliveries"] == []
        and luna["owner"]["role"] == "owner"
        and "community_handle" in luna["owner"],
        f"unexpected Luna detail: {luna}",
    )
    check(details["Milo"]["latest_telemetry"] is None, "Milo has no telemetry")
    check(
        [alert["alert_type"] for alert in details["Toby"]["recent_alerts"]] == ["critical_battery"],
        f"Toby: {details['Toby']['recent_alerts']}",
    )
    luna_cells = admin.api.expect(200, "GET", f"{ADMIN}/devices/{luna['id']}/cells")
    check(
        luna_cells == {"device_id": luna["id"], "count": 0, "observations": []},
        f"Luna reported no cell: {luna_cells}",
    )
    for suffix in ("", "/cells"):
        unknown = f"{ADMIN}/devices/{'0' * 8}-0000-4000-8000-{'0' * 12}{suffix}"
        admin.api.expect_error(404, "GET", unknown, "Device not found")
        admin.api.expect_error(400, "GET", f"{ADMIN}/devices/nope{suffix}", "Device id must be a valid UUID")
    statuses = {name: detail["operational_status"] for name, detail in details.items()}
    ok(f"statuses {statuses}; telemetry, config, zones and alerts present; no secrets")


def check_invalid_queries(admin):
    step("Invalid admin query parameters are 400")
    for path, query, message in (
        ("owners", {"limit": "0"}, "limit must be an integer between 1 and 200"),
        ("owners", {"role": "root"}, "role must be one of: owner, admin"),
        ("owners", {"q": "x" * 101}, "q must be at most 100 characters long"),
        ("devices", {"offset": "-1"}, "offset must be an integer between 0 and 1000000"),
        ("devices", {"status": "lost"}, "status must be one of: online, stale, offline, never_seen"),
        ("devices", {"battery_tier": "empty"}, "battery_tier must be one of: normal, low, critical"),
        ("devices", {"owner_id": "nope"}, "owner_id must be a valid UUID"),
        ("devices", {"lost_only": "yes"}, "lost_only must be true or false"),
        ("cells", {"rat": "5g"}, "rat must be one of: lte_cat_m, nb_iot, lte, gsm"),
        ("cells", {"device_id": "nope"}, "device_id must be a valid UUID"),
        ("cells", {"limit": "201"}, "limit must be an integer between 1 and 200"),
        ("deliveries", {"status": "failed"}, "status must be one of: pending, delivered, dead_letter"),
        ("deliveries", {"channel": "email"}, "channel must be one of: web_push, webhook, mobile_push"),
        ("audit-logs", {"limit": "201"}, "limit must be an integer between 1 and 200"),
    ):
        admin.api.expect_error(400, "GET", f"{ADMIN}/{path}", message, query=query)
    status, payload = admin.api.request("GET", f"{ADMIN}/audit-logs", query={"action": "nope"})
    check(status == 400 and payload["error"].startswith("action must be one of:"), f"action=nope: {status} {payload}")
    ok("15 invalid filters -> 400 with the reason")


# Cell towers -------------------------------------------------------------------------------


def upload_cell(run, device, fixes, cell):
    """Upload `fixes` ((lat, lng, epoch) triples), oldest first, with one serving
    cell: a single upload for one fix, a batch for more."""
    points = [
        {"latitude": lat, "longitude": lng, "recorded_at": iso(at), "battery_pct": 80, "accuracy_m": 5.0}
        for lat, lng, at in fixes
    ]
    if len(points) == 1:
        path, body = "/api/v1/telemetry", {"device_id": device["id"], **points[0], "cell": cell}
    else:
        path, body = "/api/v1/telemetry/batch", {"device_id": device["id"], "points": points, "cell": cell}
    run.anon.expect(201, "POST", path, body=body, headers={"Authorization": f"Bearer {device['token']}"})


def cell_path(cell):
    return f"{ADMIN}/cells/{cell['rat']}/{cell['mcc']}/{cell['mnc']}/{cell['tac']}/{cell['cell_id']}"


def distance_m(a, b):
    lat1, lng1, lat2, lng2 = map(math.radians, (*a, *b))
    h = math.sin((lat2 - lat1) / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin((lng2 - lng1) / 2) ** 2
    return 2 * 6_371_008.8 * math.asin(math.sqrt(h))


def check_cells(run, admin):
    step("GET /admin/cells: observations grouped by cell, with band, RF statistics and coverage")
    delta = sign_in(run, "delta", f"Delta {run.run_id}")
    nina, otto = create_device(run, delta, "Nina"), create_device(run, delta, "Otto")
    # Three cells with one cell id, so that q finds exactly them. "102" (a
    # PCI searched below) must not appear in their other numbers.
    while True:
        identity = {
            "mcc": CELLS_MCC,
            "mnc": 900 + secrets.randbelow(99),
            "tac": 10_000 + secrets.randbelow(50_000),
            "cell_id": 200_000_000 + secrets.randbelow(60_000_000),
        }
        if not any("102" in str(number) for number in identity.values()):
            break
    ltem = {"rat": "lte_cat_m", **identity}
    nbiot = {"rat": "nb_iot", **identity}  # the same numbers on another RAT: another cell
    gsm = {"rat": "gsm", **identity}
    neighbor = {"earfcn": 9260, "pci": 303, "rsrp": -120}

    now = int(time.time())
    lat, lng = CELLS_ORIGIN
    p1, p2, p3 = (lat, lng), (lat + 0.001, lng), (lat, lng + 0.001)
    near = {"pci": 101, "earfcn": 9260, "rsrp": -90, "rsrq": -10, "rssi": -60, "sinr": 5, "neighbors": [neighbor]}
    far = {"pci": 102, "earfcn": 2500, "rsrp": -110, "rsrq": -15, "rssi": -71, "sinr": -2}
    upload_cell(run, nina, [(*p1, now - 300)], {**ltem, **near})
    upload_cell(run, nina, [(*p2, now - 240)], {**ltem, **far})
    # A batch stores its cell with its newest point: the first one, a degree
    # away, must not count towards the coverage.
    upload_cell(run, otto, [(lat - 1, lng, now - 200), (*p3, now - 120)], {**ltem, "pci": 101, "earfcn": 9260})
    upload_cell(run, nina, [(*p1, now - 60)], nbiot)
    upload_cell(run, otto, [(*p2, now - 30)], {**gsm, "earfcn": 9260, "rsrp": -100})

    def listing(**query):
        page = admin.api.expect(200, "GET", f"{ADMIN}/cells", query={"q": identity["cell_id"], **query})
        scan_secrets(page, "cells", run.secret_values)
        check(page["total"] == page["summary"]["unique_cells"], f"cells {query}: total and summary differ: {page}")
        return page

    page = listing()
    check(
        page["summary"]
        == {
            "unique_cells": 3,
            "total_observations": 5,
            "unique_devices": 2,
            "geolocated_cells": 3,
            "avg_rsrp": -100.0,
        }
        and (page["limit"], page["offset"]) == (50, 0),
        f"unexpected cells summary: {page}",
    )
    check([c["rat"] for c in page["cells"]] == ["gsm", "nb_iot", "lte_cat_m"], f"most recent first: {page['cells']}")
    gsm_row, nbiot_row, row = page["cells"]

    # RSRP-weighted: max(1, rsrp + 160), and -110 when not reported.
    weighted = [(p1, 70.0), (p2, 50.0), (p3, 50.0)]
    total_weight = sum(weight for _point, weight in weighted)
    centroid = tuple(sum(point[axis] * weight for point, weight in weighted) / total_weight for axis in (0, 1))
    spread = max(distance_m(centroid, point) for point, _weight in weighted)
    check(
        abs(row.pop("centroid_lat") - centroid[0]) < 2e-6 and abs(row.pop("centroid_lng") - centroid[1]) < 2e-6,
        f"centroid: expected {centroid}, got {page['cells'][2]}",
    )
    got_spread = row.pop("spread_radius_m")
    check(abs(got_spread - spread) < 0.01 * spread, f"spread radius: expected about {spread:.1f} m, got {got_spread}")
    expected = {
        **ltem,
        "enodeb_id": identity["cell_id"] // 256,
        "sector_id": identity["cell_id"] % 256,
        "pcis": [101, 102],
        "earfcns": [2500, 9260],
        "band": "B28",  # of the newest observation's channel; 2500 is B5
        "observations_count": 3,
        "devices_count": 2,
        "neighbors_observations": 1,
        "first_seen_at": iso(now - 300),
        "last_seen_at": iso(now - 120),
        "rsrp": {"min": -110, "avg": -100.0, "max": -90},
        "rsrq": {"min": -15, "avg": -12.5, "max": -10},
        "rssi": {"min": -71, "avg": -65.5, "max": -60},
        "sinr": {"min": -2, "avg": 1.5, "max": 5},
        "gnss_samples": 3,
    }
    check(row == expected, f"LTE-M cell: expected {expected}, got {row}")
    none = {"min": None, "avg": None, "max": None}
    check(
        nbiot_row["pcis"] == nbiot_row["earfcns"] == []
        and nbiot_row["band"] is None
        and nbiot_row["rsrp"] == nbiot_row["sinr"] == none
        and nbiot_row["enodeb_id"] == identity["cell_id"] // 256
        and (nbiot_row["centroid_lat"], nbiot_row["centroid_lng"]) == p1
        and nbiot_row["gnss_samples"] == 1
        and nbiot_row["spread_radius_m"] == 0.0,
        f"NB-IoT cell, one bare observation: {nbiot_row}",
    )
    check(
        gsm_row["enodeb_id"] is None and gsm_row["sector_id"] is None and gsm_row["band"] is None,
        f"a GSM cell has no eNodeB, sector or LTE band: {gsm_row}",
    )
    ok(f"3 cells share a cell id; LTE-M: B28, 2 PCIs, 3 fixes, centroid and ~{got_spread} m spread as recomputed here")

    step("GET /admin/cells: filters, paging and totals")
    plmn = f"{identity['mcc']}-{identity['mnc']}"
    for query, rats, observations in (
        ({"rat": "nb_iot"}, ["nb_iot"], 1),
        ({"rat": "lte"}, [], 0),
        ({"device_id": nina["id"]}, ["nb_iot", "lte_cat_m"], 3),
        ({"device_id": otto["id"], "rat": "lte_cat_m"}, ["lte_cat_m"], 1),
        ({"q": plmn, "device_id": nina["id"]}, ["nb_iot", "lte_cat_m"], 3),
        ({"q": f" {identity['tac']} ", "device_id": otto["id"]}, ["gsm", "lte_cat_m"], 2),
        # The filters select observations: only one of Nina's had PCI 102.
        ({"q": "102", "device_id": nina["id"]}, ["lte_cat_m"], 1),
        ({"q": "2500", "device_id": nina["id"], "rat": "lte_cat_m"}, ["lte_cat_m"], None),
        ({"q": "%"}, [], 0),
        ({"q": "_"}, [], 0),
        ({"device_id": f"{'0' * 8}-0000-4000-8000-{'0' * 12}"}, [], 0),
    ):
        filtered = listing(**query)
        check([c["rat"] for c in filtered["cells"]] == rats, f"cells {query}: expected {rats}, got {filtered}")
        if observations is not None:
            check(filtered["summary"]["total_observations"] == observations, f"cells {query}: {filtered['summary']}")
        if not rats:
            check(
                filtered["summary"]["avg_rsrp"] is None and filtered["summary"]["unique_devices"] == 0,
                f"cells {query}: an empty summary: {filtered['summary']}",
            )
    paged = []
    for offset in range(4):
        chunk = listing(limit=1, offset=offset)
        check(chunk["summary"] == page["summary"], f"the summary must cover every page: {chunk['summary']}")
        check(len(chunk["cells"]) == (1 if offset < 3 else 0), f"cells page at offset {offset}: {chunk}")
        paged.extend(c["rat"] for c in chunk["cells"])
    check(paged == ["gsm", "nb_iot", "lte_cat_m"], f"pages must partition the listing: {paged}")
    everything, total = list_all(admin.api, f"{ADMIN}/cells", "cells", {})
    keys = [cell_path(c) for c in everything]
    check(len(keys) == len(set(keys)) == total, f"{total} cells, but {len(set(keys))} distinct of {len(keys)} listed")
    check({cell_path(c) for c in (ltem, nbiot, gsm)} <= set(keys), "the unfiltered listing misses a cell")
    ok(f"q (cell id, TAC, MCC-MNC, PCI, EARFCN; wildcards escaped), rat, device_id, 1-row pages; {total} cells in all")

    step("GET /admin/cells/:rat/:mcc/:mnc/:tac/:cell_id")
    path = cell_path(ltem)
    detail = admin.api.expect(200, "GET", path)
    scan_secrets(detail, "cell detail", run.secret_values)
    check(detail["cell"] == listing(rat="lte_cat_m")["cells"][0], f"the detail and the listing differ: {detail['cell']}")
    owner = {"owner_id": delta.id, "owner_name": delta.display_name, "owner_email": delta.email}
    check(
        detail["devices"]
        == [
            {
                "id": device["id"],
                "name": device["name"],
                "hardware_id": device["hardware_id"],
                **owner,
                "observations_count": observations,
                "avg_rsrp": avg_rsrp,
                "last_seen_at": iso(at),
            }
            for device, observations, avg_rsrp, at in ((otto, 1, None, now - 120), (nina, 2, -100.0, now - 240))
        ],
        f"collars seen on the cell: {detail['devices']}",
    )
    absent = {field: None for field in ("pci", "earfcn", "rsrp", "rsrq", "rssi", "sinr")}
    signal_only = {field: None for field in ("rsrq", "rssi", "sinr")}
    observations = [dict(o) for o in detail["observations"]]
    for observation in observations:
        check(observation.pop("id") and observation.pop("received_at"), f"observation without id: {detail}")
    check(
        observations
        == [
            {
                "device_id": device["id"],
                "device_name": device["name"],
                "observed_at": iso(at),
                **absent,
                **radio,
                "neighbors": neighbors,
                "latitude": point[0],
                "longitude": point[1],
                "accuracy_m": 5.0,
            }
            for device, at, point, radio, neighbors in (
                (otto, now - 120, p3, {"pci": 101, "earfcn": 9260}, []),
                (nina, now - 240, p2, far, []),
                (nina, now - 300, p1, {**near, "neighbors": None}, [{**signal_only, **neighbor}]),
            )
        ],
        f"recent observations: {detail['observations']}",
    )
    newest = admin.api.expect(200, "GET", path, query={"limit": 1})
    check(
        newest["observations"] == detail["observations"][:1]
        and newest["cell"] == detail["cell"]
        and newest["devices"] == detail["devices"],
        f"limit bounds only the observations: {newest}",
    )
    admin.api.expect_error(404, "GET", cell_path({**ltem, "rat": "lte"}), "Cell not found")
    for change, message in (
        ({"rat": "5g"}, "rat must be one of: lte_cat_m, nb_iot, lte, gsm"),
        ({"mcc": 1000}, "mcc must be an integer between 0 and 999"),
        ({"mnc": -1}, "mnc must be an integer between 0 and 999"),
        ({"tac": 65_536}, "tac must be an integer between 0 and 65535"),
        ({"cell_id": 268_435_456}, "cell_id must be an integer between 0 and 268435455"),
        ({"cell_id": "abc"}, "cell_id must be an integer between 0 and 268435455"),
    ):
        admin.api.expect_error(400, "GET", cell_path({**ltem, **change}), message)
    admin.api.expect_error(400, "GET", path, "limit must be an integer between 1 and 200", query={"limit": 0})
    # The owner of the collars is still not an admin, and other owners' routes know nothing of this one.
    delta.api.expect_error(403, "GET", path, "Admin access required")
    run.anon.expect_error(401, "GET", path, "Authentication required")
    ok("2 collars with their owner, 3 observations with their fixes and neighbors; unknown -> 404, malformed -> 400")


def audit_entries(admin, action):
    rows, _total = list_all(admin.api, f"{ADMIN}/audit-logs", "audit_logs", {"action": action})
    check(all(row["action"] == action for row in rows), f"action={action} listed other actions")
    return rows


def check_anti_lockout(run, admin):
    step("Demoting the only admin is refused (anti-lockout)")
    admins = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"role": "admin"})
    check(
        admins["total"] == 1 and admins["owners"][0]["id"] == admin.id,
        f"the anti-lockout check needs {admin.email} to be the only admin, found: "
        f"{[row['email'] for row in admins['owners']]}",
    )
    path = f"{ADMIN}/owners/{admin.id}/role"
    admin.api.expect_error(409, "PATCH", path, "Cannot remove the last admin account", body={"role": "owner"})
    check(admin.api.expect(200, "GET", "/api/v1/auth/me")["owner"]["role"] == "admin", "the admin was demoted")
    # Body validation.
    admin.api.expect_error(400, "PATCH", path, "role must be one of: owner, admin", body={"role": "root"})
    admin.api.expect_error(400, "PATCH", path, "Request body must include at least one of: role", body={})
    admin.api.expect_error(
        400, "PATCH", path, "Unknown field: email (allowed: role)", body={"role": "admin", "email": "x@example.com"}
    )
    admin.api.expect_error(400, "PATCH", path, "Invalid field role: expected string, got null", body={"role": None})
    status, _ = admin.api.request("PATCH", path, raw=b"role=owner", content_type="application/x-www-form-urlencoded")
    check(status == 415, f"a form body must be 415, got {status}")
    admin.api.expect_error(404, "PATCH", f"{ADMIN}/owners/{'0' * 8}-0000-4000-8000-{'0' * 12}/role", "Owner not found", body={"role": "admin"})
    admin.api.expect_error(400, "PATCH", f"{ADMIN}/owners/nope/role", "Owner id must be a valid UUID", body={"role": "admin"})
    # Setting the current role again succeeds without an audit entry, also
    # through a same-origin cookie request.
    before = len(audit_entries(admin, "owner_role_changed"))
    same = admin.api.expect(200, "PATCH", path, body={"role": "admin"})
    check(same["owner"]["role"] == "admin" and same["owner"]["id"] == admin.id, f"idempotent PATCH: {same}")
    run.anon.expect(
        200, "PATCH", path, body={"role": "admin"}, headers={"Cookie": f"pt_session={admin.token}", "Origin": run.base_url}
    )
    check(len(audit_entries(admin, "owner_role_changed")) == before, "a no-op role change must not be audited")
    ok("PATCH own role -> owner: 409; invalid bodies 400/415; unknown owner 404; no-op PATCH (bearer, cookie) unaudited")


def check_promotion(run, admin, bravo):
    step("A promoted owner can use the admin API; demoted, they cannot")
    path = f"{ADMIN}/owners/{bravo.id}/role"
    promoted = admin.api.expect(200, "PATCH", path, body={"role": "admin"})["owner"]
    check(promoted["role"] == "admin" and promoted["email"] == bravo.email, f"promotion: {promoted}")
    bravo.api.expect(200, "GET", f"{ADMIN}/overview")
    check(bravo.api.expect(200, "GET", "/api/v1/auth/me")["owner"]["role"] == "admin", "Bravo's /auth/me")
    demoted = admin.api.expect(200, "PATCH", path, body={"role": "owner"})["owner"]
    check(demoted["role"] == "owner", f"demotion: {demoted}")
    bravo.api.expect_error(403, "GET", f"{ADMIN}/overview", "Admin access required")
    ok("Bravo promoted -> GET /admin/overview 200; demoted -> 403 again (same session)")


def check_concurrent_demotion(run, admin, bravo):
    step("Two admins demoting each other at once leave exactly one admin")
    admin.api.expect(200, "PATCH", f"{ADMIN}/owners/{bravo.id}/role", body={"role": "admin"})
    barrier = threading.Barrier(2)
    results = {}

    def demote(actor, target):
        client = actor.api.as_token(actor.token, actor.label)
        barrier.wait()
        results[actor.label] = client.request("PATCH", f"{ADMIN}/owners/{target.id}/role", body={"role": "owner"})

    threads = [
        threading.Thread(target=demote, args=(admin, bravo)),
        threading.Thread(target=demote, args=(bravo, admin)),
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    statuses = {label: status for label, (status, _payload) in results.items()}
    # Role changes lock every admin row in id order, so they run one after
    # the other; the loser is no longer an admin when its turn comes (403,
    # from the admin check or the re-check under the lock). Never two
    # successes, never a 500 or a deadlock.
    check(sorted(statuses.values()) == [200, 403], f"concurrent demotions answered {results}")
    loser = admin if statuses["admin"] == 403 else bravo
    winner = bravo if loser is admin else admin
    loser.api.expect_error(403, "GET", f"{ADMIN}/overview", "Admin access required")
    if loser is admin:
        # Bravo demoted the admin: put things back.
        bravo.api.expect(200, "PATCH", f"{ADMIN}/owners/{admin.id}/role", body={"role": "admin"})
        admin.api.expect(200, "PATCH", f"{ADMIN}/owners/{bravo.id}/role", body={"role": "owner"})
    admins = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"role": "admin"})
    check(admins["total"] == 1 and admins["owners"][0]["id"] == admin.id, f"admins after the race: {admins}")
    bravo.api.expect_error(403, "GET", f"{ADMIN}/overview", "Admin access required")
    ok(f"{winner.label} won (200), {loser.label} got 403; {admin.email} is the only admin again")


def check_revoke_sessions(run, admin, charlie):
    step("Revoking an owner's sessions signs them out everywhere")
    tokens = charlie.tokens
    for token in tokens:
        run.anon.as_token(token, "charlie").expect(200, "GET", "/api/v1/auth/me")
    result = admin.api.expect(200, "POST", f"{ADMIN}/owners/{charlie.id}/revoke-sessions")
    check(result == {"owner_id": charlie.id, "revoked_sessions": 2}, f"revoke-sessions: {result}")
    for token in tokens:
        run.anon.as_token(token, "charlie").expect_error(401, "GET", "/api/v1/auth/me", "Authentication required")
    summary = admin.api.expect(200, "GET", f"{ADMIN}/owners", query={"q": charlie.email})["owners"][0]
    check(summary["active_session_count"] == 0, f"Charlie still has sessions: {summary}")
    # A fresh development session works again (same account, untouched).
    third = dev_session(run, charlie.email)
    check(third["owner"]["id"] == charlie.id, f"a new dev-session for Charlie returned another owner: {third}")
    check(third["session_token"] not in tokens, "a new dev-session reused a revoked token")
    run.anon.as_token(third["session_token"], "charlie").expect(200, "GET", "/api/v1/auth/me")
    admin.api.expect_error(404, "POST", f"{ADMIN}/owners/{'0' * 8}-0000-4000-8000-{'0' * 12}/revoke-sessions", "Owner not found")
    ok("2 sessions revoked -> both tokens 401 at once; a new dev-session works")


def collect_types(listener, wanted, timeout=10.0):
    """Messages until every (type, predicate) in `wanted` has been seen."""
    pending = dict(wanted)
    received = []
    deadline = time.monotonic() + timeout
    while pending:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise CheckFailed(f"WebSocket events {sorted(pending)} not received; got {[m.get('type') for m in received]}")
        message = listener.next(timeout=remaining)
        received.append(message)
        predicate = pending.get(message.get("type"))
        if predicate is not None and predicate(message):
            del pending[message["type"]]
    return received


def check_clear_lost(run, admin, alpha, watcher, luna):
    step("Clearing a lost report as an admin: normal mode, live updates, community map")
    alpha_feed = open_listener(run.base_url, "/api/v1/ws", alpha.token)
    watcher_feed = open_listener(run.base_url, "/api/v1/ws", watcher.token)
    try:
        visible = watcher.api.expect(200, "GET", "/api/v1/community/pets", query={"lost_only": "true", "limit": 500})
        check(any(pet["pet_id"] == luna["id"] and pet["is_lost"] for pet in visible["pets"]), "Luna must be on the map, lost")
        path = f"{ADMIN}/devices/{luna['id']}/lost"
        cleared = admin.api.expect(200, "DELETE", path)
        device = cleared["device"]
        check(
            cleared["changed"] is True
            and device["id"] == luna["id"]
            and device["is_lost"] is False
            and device["lost_since"] is None
            and device["config"]["tracking_mode"] == "normal"
            and device["config"]["config_version"] == run.devices["Luna"]["config"]["config_version"] + 1,
            f"unexpected clear-lost response: {cleared}",
        )
        scan_secrets(cleared, "clear lost", run.secret_values)
        collect_types(
            alpha_feed,
            {
                "device_updated": lambda m: m["device"]["id"] == luna["id"] and m["device"]["is_lost"] is False,
                "config_updated": lambda m: m["config"]["device_id"] == luna["id"]
                and m["config"]["tracking_mode"] == "normal",
            },
        )
        collect_types(watcher_feed, {"community_pet_removed": lambda m: m["pet_id"] == luna["id"]})
    finally:
        alpha_feed.close()
        watcher_feed.close()
    owner_view = alpha.api.expect(200, "GET", f"/api/v1/devices/{luna['id']}")
    check(owner_view["is_lost"] is False and owner_view["config"]["tracking_mode"] == "normal", f"{owner_view}")
    detail = admin.api.expect(200, "GET", f"{ADMIN}/devices/{luna['id']}")
    check(detail["is_lost"] is False and detail["tracking_mode"] == "normal", f"admin detail: {detail}")
    visible = watcher.api.expect(200, "GET", "/api/v1/community/pets", query={"limit": 500})
    check(all(pet["pet_id"] != luna["id"] for pet in visible["pets"]), "Luna must have left the community map")
    again = admin.api.expect(200, "DELETE", path)
    check(again["changed"] is False and again["device"] == device, f"clearing again must change nothing: {again}")
    admin.api.expect_error(404, "DELETE", f"{ADMIN}/devices/{'0' * 8}-0000-4000-8000-{'0' * 12}/lost", "Device not found")
    ok("Luna found: normal mode (config_version +1), Alpha got device_updated + config_updated, "
       "the Watcher got community_pet_removed; a second DELETE changes nothing")


def wait_for_delivery(admin, device_id, alert_id, status, timeout):
    deadline = time.monotonic() + timeout
    while True:
        detail = admin.api.expect(200, "GET", f"{ADMIN}/devices/{device_id}")
        found = [d for d in detail["recent_deliveries"] if d["alert_id"] == alert_id]
        if found and found[0]["status"] == status:
            return found[0]
        if time.monotonic() > deadline:
            raise CheckFailed(f"the delivery of alert {alert_id} is not {status} after {timeout:.0f} s: {found}")
        time.sleep(0.2)


def check_retry_delivery(run, admin, bravo, kira, endpoint):
    step("Retrying a dead-lettered delivery delivers it once the receiver recovers")
    dead = wait_for_delivery(admin, kira["id"], run.kira_alert_id, "dead_letter", run.args.timeout)
    check(
        dead["channel"] == "webhook"
        and dead["owner_email"] == bravo.email
        and dead["owner_id"] == bravo.id
        and dead["device_name"] == kira["name"]
        and dead["alert_type"] == "low_battery"
        and dead["last_status_code"] == 500
        and dead["attempts"] == dead["max_attempts"],
        f"unexpected dead letter: {dead}",
    )
    listed, _total = list_all(admin.api, f"{ADMIN}/deliveries", "deliveries", {"status": "dead_letter", "channel": "webhook"})
    check(any(row["id"] == dead["id"] for row in listed), "the dead letter must be listed in /admin/deliveries")
    check(all(row["status"] == "dead_letter" and row["channel"] == "webhook" for row in listed), "delivery filters")
    scan_secrets(listed, "deliveries", run.secret_values)
    with run.receiver.lock:
        failed_attempts = len(endpoint.attempts)
        endpoint.default = (200, [])
    retried = admin.api.expect(200, "POST", f"{ADMIN}/deliveries/{dead['id']}/retry")["delivery"]
    check(
        retried["id"] == dead["id"]
        and retried["status"] == "pending"
        and retried["attempts"] == 0
        and retried["last_error"] is None
        and retried["last_status_code"] is None
        and retried["dead_lettered_at"] is None
        and retried["next_attempt_at"] is not None,
        f"unexpected retry response: {retried}",
    )
    delivered = wait_for_delivery(admin, kira["id"], run.kira_alert_id, "delivered", run.args.timeout)
    check(delivered["attempts"] >= 1 and delivered["delivered_at"] is not None, f"{delivered}")
    with run.receiver.lock:
        processed = list(endpoint.processed)
        invalid = [attempt.errors for attempt in endpoint.attempts if attempt.errors]
        later = endpoint.attempts[failed_attempts:]
    check(not invalid, f"receiver rejected attempts: {invalid}")
    check(processed == [run.kira_alert_id], f"the alert must be processed exactly once, got {processed}")
    check(all(attempt.delivery_id == run.kira_alert_id for attempt in later), "unexpected delivery ids")
    owner_view = bravo.api.expect(200, "GET", "/api/v1/deliveries", query={"alert_id": run.kira_alert_id})["deliveries"]
    check([d["status"] for d in owner_view] == ["delivered"], f"Bravo's own view: {owner_view}")
    admin.api.expect_error(
        409, "POST", f"{ADMIN}/deliveries/{dead['id']}/retry", "Only dead_letter deliveries can be retried"
    )
    admin.api.expect_error(404, "POST", f"{ADMIN}/deliveries/{'0' * 8}-0000-4000-8000-{'0' * 12}/retry", "Delivery not found")
    ok(f"dead letter after {dead['attempts']} attempts -> retried -> delivered once (signed); retrying again -> 409")
    run.retried_delivery = dead
    return dead


def check_audit_log(run, admin, bravo, charlie, luna):
    step("Every support action left exactly its audit entries")
    page = admin.api.expect(200, "GET", f"{ADMIN}/audit-logs", query={"limit": 200})
    scan_secrets(page, "audit logs", run.secret_values)
    check(newest_first(page["audit_logs"]), "the audit log must be newest first")
    check({row["action"] for row in page["audit_logs"]} >= set(ALL_ACTIONS), f"all four actions: {page['audit_logs'][:8]}")

    def mine(action, target_id):
        return [
            row
            for row in audit_entries(admin, action)
            if row["target_id"] == target_id and row["actor_email"] == admin.email and row["actor_owner_id"] == admin.id
        ]

    # Whoever won the race, the admin changed Bravo's role four times:
    # promoted, demoted, promoted, demoted (in the race, or after restoring).
    roles = mine("owner_role_changed", bravo.id)
    check(len(roles) == 4, f"expected 4 role changes of Bravo by the admin, got {len(roles)}: {roles}")
    check(
        all(row["target_type"] == "owner" and row["metadata"]["target_email"] == bravo.email for row in roles)
        and {(row["metadata"]["previous_role"], row["metadata"]["new_role"]) for row in roles}
        == {("owner", "admin"), ("admin", "owner")},
        f"role change metadata: {roles}",
    )
    revoked = mine("owner_sessions_revoked", charlie.id)
    check(
        len(revoked) == 1
        and revoked[0]["target_type"] == "owner"
        and revoked[0]["metadata"] == {"revoked_sessions": 2, "target_email": charlie.email},
        f"revoke audit: {revoked}",
    )
    cleared = mine("device_lost_cleared", luna["id"])
    check(
        len(cleared) == 1
        and cleared[0]["target_type"] == "device"
        and cleared[0]["metadata"]["device_name"] == luna["name"]
        and cleared[0]["metadata"]["owner_id"] == luna["owner"].id
        and cleared[0]["metadata"]["was_lost"] is True
        and cleared[0]["metadata"]["was_effectively_lost"] is True
        and cleared[0]["metadata"]["tracking_mode_reverted"] is True,
        f"clear-lost audit (the second DELETE must add nothing): {cleared}",
    )
    dead = run.retried_delivery
    retried = mine("delivery_retried", dead["id"])
    check(
        len(retried) == 1
        and retried[0]["target_type"] == "delivery"
        and retried[0]["metadata"]
        == {
            "alert_id": run.kira_alert_id,
            "channel": "webhook",
            "owner_id": bravo.id,
            "previous_attempts": dead["attempts"],
        },
        f"retry audit (the 409 retry must add nothing): {retried}",
    )
    # A filtered page is exact too.
    one = admin.api.expect(200, "GET", f"{ADMIN}/audit-logs", query={"action": "device_lost_cleared", "limit": 1})
    check(len(one["audit_logs"]) <= 1 and one["total"] >= 1, f"audit paging: {one}")
    ok(f"{len(roles)} role changes, 1 revocation, 1 lost report cleared, 1 retry; actor {admin.email}")


# Main ------------------------------------------------------------------------------------


def run_checks(args, receiver):
    run = Run(args, receiver)
    health = run.anon.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected /health payload: {health}")
    log(f"Run {run.tag} against {run.base_url}; fake receiver at {receiver.origin}")

    check_admin_console(run)
    placeholder = f"{'0' * 8}-0000-4000-8000-{'0' * 12}"
    check_unauthenticated(run, admin_routes(placeholder, placeholder, placeholder))

    step("Bootstrap: a role in the dev-session body is ignored; ADMIN_EMAILS makes admins")
    alpha = sign_in(run, "alpha", f"Alpha {run.run_id}", extra_body={"role": "admin"})
    check(alpha.owner["role"] == "owner", f"a 'role' in the dev-session body must be ignored: {alpha.owner}")
    check(alpha.api.expect(200, "GET", "/api/v1/auth/me")["owner"]["role"] == "owner", "Alpha's /auth/me role")
    again = dev_session(run, alpha.email, "Alpha renamed", extra_body={"role": "admin"})
    check(
        again["owner"] == alpha.owner and again["session_token"] != alpha.token,
        f"signing in to Alpha again must return the same, untouched owner with a new session: {again}",
    )
    # End that extra session again: Alpha's summary below counts exactly one.
    run.anon.as_token(again["session_token"], "alpha").expect(204, "POST", "/api/v1/auth/logout")
    ok('dev-session with "role": "admin" in the body -> role=owner (new account and existing account alike)')
    admin = admin_session(run)
    bravo = sign_in(run, "bravo", f"Bravo {run.run_id}")
    charlie = sign_in(run, "charlie", f"Charlie {run.run_id}")
    second = dev_session(run, charlie.email)
    check(second["owner"]["id"] == charlie.id, f"a second dev-session for Charlie returned another owner: {second}")
    charlie.tokens.append(second["session_token"])
    watcher = sign_in(run, "watcher", f"Watcher {run.run_id}")

    endpoint = receiver.endpoint("webhook", "admin-retry", [], (500, []))
    luna, _milo, _rocky, _toby, kira = setup_fixtures(run, alpha, bravo, endpoint)
    routes = admin_routes(alpha.id, luna["id"], placeholder)
    check_forbidden(run, routes, alpha)
    check_cross_origin(run, routes, admin, alpha)
    check_methods(admin, routes)
    check_owner_routes_unchanged(admin, luna)
    check_invalid_queries(admin)

    check_overview(run, admin)
    check_owner_listing(run, admin, alpha, bravo, charlie, watcher)
    rows = check_device_listing(run, admin, alpha, bravo)
    check_device_details(run, admin, rows)
    check_cells(run, admin)

    check_anti_lockout(run, admin)
    check_promotion(run, admin, bravo)
    check_concurrent_demotion(run, admin, bravo)
    check_revoke_sessions(run, admin, charlie)
    check_clear_lost(run, admin, alpha, watcher, luna)
    check_retry_delivery(run, admin, bravo, kira, endpoint)
    check_audit_log(run, admin, bravo, charlie, luna)

    step("Every admin response was cache-control: no-store (checked on each request)")
    log("")
    log("All admin API checks passed.")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--base-url", default="http://localhost:8080", help="API base URL (default: %(default)s)")
    parser.add_argument(
        "--admin-email",
        default="ci-admin@example.com",
        help="an email listed in the stack's ADMIN_EMAILS (default: %(default)s)",
    )
    parser.add_argument(
        "--receiver-host",
        default="host.docker.internal",
        help="host name the API uses to reach the fake webhook receiver (default: %(default)s)",
    )
    parser.add_argument("--bind", help="address the receiver listens on (default: derived from --receiver-host)")
    parser.add_argument(
        "--timeout", type=float, default=90.0, help="seconds to wait for a delivery to settle (default: %(default)s)"
    )
    args = parser.parse_args()

    bind = args.bind or verify_deliveries.default_bind(args.receiver_host)
    receiver = verify_deliveries.Receiver(bind, args.receiver_host)
    receiver.start()
    try:
        run_checks(args, receiver)
    except (CheckFailed, verify_deliveries.CheckFailed, simulate_collar.CheckFailed) as error:
        print(f"FAILED: {error}", file=sys.stderr, flush=True)
        return 1
    finally:
        receiver.stop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
