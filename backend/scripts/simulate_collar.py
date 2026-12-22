#!/usr/bin/env python3
"""End-to-end collar simulator for the internet-of-dogs backend.

Signs an owner in through the development sign-in (POST
/api/v1/auth/dev-session, which only exists when the API runs with
DEV_AUTH_ENABLED=true), registers a collar (keeping the device token that the
API returns only once), creates a 150 m safe zone, and walks through the whole
collar protocol:

1. Token authentication: uploads without a token get 401, with a wrong
   token 403, and both `Authorization: Bearer` and `X-Device-Token` work.
2. A walk out of the safe zone and back in (8 single uploads), asserting
   PostGIS geofencing alerts and the configuration piggybacked on every
   response. Re-sending a point returns 409 with the configuration.
3. Remote configuration: invalid PATCHes are rejected with 400, switching
   tracking_mode to "live" bumps config_version, and the next upload
   piggybacks the new configuration.
4. Battery alerts with hysteresis: 19 % raises low_battery, a 22 % -> 19 %
   wobble raises nothing, and 9 % raises critical_battery.
5. Batch upload: 2 new points plus 1 duplicate (201), the same batch again
   (409), and a batch with one malformed point (400, nothing stored).
6. Latest position, history and the alert list.
7. Safe zone edits (resize and rename, disable, enable) and alert
   acknowledgement.
8. Token rotation: the old token stops working and the new one works.
9. Polygon safe zones, on a second short-lived device: invalid rings are
   rejected with 400 (unclosed, fewer than 4 entries, a self-intersecting
   bowtie, collinear points, 180 degrees or wider, larger than half the
   Earth per PostGIS, fields of the other shape). A concave L and a ring
   across the antimeridian near Fiji, each submitted clockwise and
   counter-clockwise, are stored identically (counter-clockwise) and
   evaluated by PostGIS: inside, the concave notch (or 179.5 degrees) is
   outside with exited_safe_zone, a late out-of-order point raises nothing,
   and re-entry raises entered_safe_zone. Polygon PATCHes: moving the
   vertices resets the zone's state, renaming does not, and circle fields or
   a shape change get 400.
10. Favorites and ring requests: marking the pet as a favorite lists it before
    a newer device and clearing it restores the order, and invalid bodies get
    400. A ring request gets 202 (queued), and another one within the 15 s
    cooldown gets 429 with Retry-After.

Around the collar protocol it checks owner accounts and tenant isolation:

- Unauthenticated dashboard requests (REST and WebSocket) get 401, and a
  collar ptk_ token is not an owner session.
- Development sign-in (POST /api/v1/auth/dev-session): 200 with a session
  token and an HttpOnly pt_session cookie; signing in again with the same
  email (any case) returns the same, untouched owner with a new session; a
  "role" in the body is ignored; an invalid email or display_name is 400 and
  a cross-origin Origin is 403. The retired password routes
  (/api/v1/auth/register and /api/v1/auth/login) are 404. /auth/me works with
  the bearer token and with the pt_session cookie, and logout ends only the
  presented session.
- A second owner (Owner B) gets 404 on every endpoint of Owner A's device,
  including its WebSocket and the lost endpoints, and never sees it in
  GET /api/v1/devices.
- The community map: a new device is "lost_only" (hidden) until Owner A opts
  it in to "community". Owner B then sees only the public fields at a static
  approximate anchor (one point per owner and 150 m cell, within 150 m of the
  fix) whose recorded_at only changes when the published state changes.
  Spatial filters match the published point, never the real fix. Switching
  tracking_mode to "live" changes nothing Owner B sees; only
  POST /api/v1/devices/:id/lost publishes the exact position (is_lost=true),
  renewing keeps lost_since, and DELETE .../lost ("found") removes or
  re-approximates it. Owner A's optional community handle (PATCH
  /api/v1/auth/me) is the only owner detail on the map. "private" pets are
  never published, not even while lost.

With --verify-ws it also listens on the live WebSocket endpoints (using a
minimal RFC 6455 client built on the standard library) and asserts that every
change is broadcast in order and identical to its REST response, including
config_updated, device_updated, safe_zone_updated, alert_acknowledged, and the
low_battery and critical_battery alerts inside telemetry events. The polygon
device's own socket must carry its safe_zone_created / safe_zone_updated /
safe_zone_deleted events with the polygon vertices. /api/v1/ws must also carry
a short-lived decoy device's events, and /api/v1/devices/:id/ws must not.
Owner B's /api/v1/ws must receive exactly the predicted community_pet_updated /
community_pet_removed frames for Owner A's pet (one per change of the
published state, none for uploads that stay in the same cell, none for the
live toggle) and none of Owner A's private events.

To drive a device created elsewhere (for example in the web dashboard), pass
--device-id and, if the device has a token, --device-token. The simulator then
skips registration, token rotation, and every community map, lost-report,
handle, favorite and ring step, appends its points after the device's latest
one, and only checks
what this run created. Such a device belongs to an owner, so pass that owner's
session with --session-token (pts_...), or their email with --owner-email to
start a development session for them.

Uses only the Python 3 standard library. Exits 0 when every check passes and
1 on the first failure.

    DEV_AUTH_ENABLED=true docker compose up --build -d   # in backend/
    python3 scripts/simulate_collar.py --base-url http://localhost:8080 --interval 0
    python3 scripts/simulate_collar.py --interval 0 --verify-ws
    python3 scripts/simulate_collar.py --device-id <uuid> --device-token ptk_... \
        --session-token pts_...
"""

import argparse
import base64
import hashlib
import json
import math
import os
import queue
import socket
import struct
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from datetime import datetime, timedelta, timezone

ZONE_CENTER = (-34.6037, -58.3816)  # (latitude, longitude), Buenos Aires
ZONE_RADIUS_M = 150.0
STEP_SECONDS = 30
# The API accepts recorded_at up to 5 minutes ahead of its clock.
MAX_AHEAD_SECONDS = 240

# (latitude offset, longitude offset) in degrees from the zone center, with
# the expected inside/outside result and alert for each point.
ROUTE = [
    # Three points inside (< 150 m from the center).
    ((0.0002, 0.0001), True, None),
    ((0.0004, 0.0003), True, None),
    ((0.0007, 0.0005), True, None),
    # Three points outside (> 250 m from the center).
    ((0.0030, 0.0010), False, "exited_safe_zone"),
    ((0.0040, 0.0020), False, None),
    ((0.0050, 0.0030), False, None),
    # Two points back inside (< 100 m from the center).
    ((0.0006, 0.0002), True, "entered_safe_zone"),
    ((0.0002, 0.0000), True, None),
]

# After the walk the pet rests in the yard while the battery drains. Tiers
# follow tracker-core: low at <= 20 %, critical at <= 10 %, and leaving low
# needs >= 25 %, so the wobble below raises no second alert.
REST_SPOT = (0.0001, -0.0001)
BATTERY_SCRIPT = [
    (19, "low_battery"),  # normal -> low
    (22, None),  # wobble up: still low
    (19, None),  # wobble down: still low, no duplicate alert
    (9, "critical_battery"),  # low -> critical
]
BATCH_BATTERY = [8, 7]  # still critical: no alerts
FINAL_BATTERY = 6

# One recorded_at slot per stored point, oldest first.
WALK_SLOTS = list(range(len(ROUTE)))
BATTERY_SLOTS = list(range(len(ROUTE), len(ROUTE) + len(BATTERY_SCRIPT)))
BATCH_SLOTS = list(range(BATTERY_SLOTS[-1] + 1, BATTERY_SLOTS[-1] + 1 + len(BATCH_BATTERY)))
FINAL_SLOT = BATCH_SLOTS[-1] + 1
SLOT_COUNT = FINAL_SLOT + 1

DEFAULT_CONFIG = {
    "config_version": 1,
    "tracking_mode": "normal",
    "normal_interval_s": 300,
    "live_interval_s": 30,
    "eco_interval_s": 900,
    "stationary_max_interval_s": 1800,
    "stationary_radius_m": 25,
    "gnss_timeout_warm_s": 75,
    "gnss_timeout_cold_s": 90,
    "max_batches_per_wake": 8,
}
BATTERY_ALERTS = ("low_battery", "critical_battery")
WRONG_TOKEN = "ptk_" + "0" * 64
# Every field of a community pet; anything else would be a private leak.
COMMUNITY_PET_KEYS = {
    "pet_id",
    "name",
    "owner_handle",
    "status",
    "is_lost",
    "latitude",
    "longitude",
    "is_approximate",
    "approximate_radius_m",
    "recorded_at",
}
PRIVATE_FIELDS = ("hardware_id", "battery_pct", "safe_zone", "config", "device_token", "owner_id", "email")
APPROXIMATE_RADIUS_M = 150
# Coordinates are rounded to 6 decimals (about 0.1 m).
DISTANCE_TOLERANCE_M = 1.0
COMMUNITY_EVENTS = ("community_pet_updated", "community_pet_removed")
RING_COOLDOWN_SECONDS = 15
OWNER_KEYS = {"id", "email", "display_name", "community_handle", "role", "created_at"}
HANDLE_LENGTH_ERROR = "community_handle must be between 1 and 40 characters long"
# The community map grid (domain/community.gleam): 150 m rows, each split into
# 150 m columns at the row's centre latitude.
METRES_PER_DEGREE = 111_320.0
CELL_SIZE_M = 150.0
MIN_COS_LATITUDE = 0.1

# Polygon safe zones: a concave L as (lat, lng) offsets in units of 0.001
# degrees from POLYGON_BASE, counter-clockwise: a 4 x 1.5 bottom arm and a
# 1.5 x 4 left arm. The notch, which holds the center of the bounding box,
# is outside the zone.
POLYGON_BASE = (-34.6100, -58.3900)
L_UNITS = [(0, 0), (0, 4), (1.5, 4), (1.5, 1.5), (4, 1.5), (4, 0)]
L_SPOTS = {"arm": (0.7, 3.0), "other arm": (3.0, 0.7), "notch": (3.0, 3.0), "corner": (0.7, 0.7)}
# Moving the L this far north puts every spot above outside it.
L_MOVE_LAT = 0.01
# 0.2 degrees across the antimeridian near Fiji, counter-clockwise.
FIJI_RING = [(-17.0, 179.9), (-17.0, -179.9), (-16.8, -179.9), (-16.8, 179.9)]
POLYGON_SLOT_SECONDS = 5
POLYGON_SLOTS = 40


class CheckFailed(Exception):
    """Raised when an expectation about the API is not met."""


def check(condition, message):
    if not condition:
        raise CheckFailed(message)


def haversine_m(a, b):
    """Great-circle distance in metres between two (lat, lng) pairs."""
    lat1, lng1 = map(math.radians, a)
    lat2, lng2 = map(math.radians, b)
    h = (
        math.sin((lat2 - lat1) / 2) ** 2
        + math.cos(lat1) * math.cos(lat2) * math.sin((lng2 - lng1) / 2) ** 2
    )
    return 2 * 6_371_008.8 * math.asin(math.sqrt(h))


def community_cell(latitude, longitude):
    """The (row, column) of the server's 150 m community grid cell holding a
    fix, computed exactly like `community.fuzz` (domain/community.gleam).
    A non-lost approximate pet is published at one static anchor per (owner,
    cell), within 40 m of the cell centre, so this predicts every change of
    its published point."""
    cell_lat = CELL_SIZE_M / METRES_PER_DEGREE
    row = math.floor(latitude / cell_lat)
    center_lat = (row + 0.5) * cell_lat
    lng_scale = METRES_PER_DEGREE * max(math.cos(center_lat * math.pi / 180.0), MIN_COS_LATITUDE)
    return row, math.floor(longitude / (CELL_SIZE_M / lng_scale))


def community_cell_bounds(row, column):
    """(min_lat, max_lat, min_lng, max_lng) of a community grid cell."""
    cell_lat = CELL_SIZE_M / METRES_PER_DEGREE
    center_lat = (row + 0.5) * cell_lat
    lng_scale = METRES_PER_DEGREE * max(math.cos(center_lat * math.pi / 180.0), MIN_COS_LATITUDE)
    cell_lng = CELL_SIZE_M / lng_scale
    return row * cell_lat, (row + 1) * cell_lat, column * cell_lng, (column + 1) * cell_lng


def community_cell_center(row, column):
    min_lat, max_lat, min_lng, max_lng = community_cell_bounds(row, column)
    return (min_lat + max_lat) / 2, (min_lng + max_lng) / 2


def iso(ts):
    return ts.isoformat(timespec="seconds").replace("+00:00", "Z")


def parse_utc(value):
    """Parse an API timestamp (always UTC with a Z suffix) to whole seconds."""
    return datetime.strptime(value[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)


def without(payload, *keys):
    return {key: value for key, value in payload.items() if key not in keys}


def bearer(token):
    return {"Authorization": f"Bearer {token}"} if token else {}


class Api:
    """JSON client. With a session token, every dashboard request carries
    `Authorization: Bearer pts_...`; the collar endpoints never get it (collars
    authenticate with their own ptk_ token)."""

    def __init__(self, base_url, session_token=None):
        self.base_url = base_url.rstrip("/")
        self.session_token = session_token
        # Lowercase response headers of the most recent request.
        self.last_headers = {}

    def as_owner(self, session_token):
        return Api(self.base_url, session_token)

    def request(self, method, path, body=None, query=None, headers=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        data = None
        all_headers = {"Accept": "application/json"}
        if self.session_token and not path.startswith("/api/v1/telemetry"):
            all_headers["Authorization"] = f"Bearer {self.session_token}"
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            all_headers["Content-Type"] = "application/json"
        all_headers.update(headers or {})
        req = urllib.request.Request(url, data=data, method=method, headers=all_headers)
        try:
            with urllib.request.urlopen(req, timeout=10) as response:
                self.last_headers = {k.lower(): v for k, v in response.headers.items()}
                return response.status, decode(response.read())
        except urllib.error.HTTPError as error:
            self.last_headers = {k.lower(): v for k, v in error.headers.items()}
            return error.code, decode(error.read())
        except urllib.error.URLError as error:
            raise CheckFailed(f"{method} {url} failed: {error.reason}") from error

    def expect(self, status, method, path, body=None, query=None, headers=None):
        actual, payload = self.request(method, path, body=body, query=query, headers=headers)
        check(
            actual == status,
            f"{method} {path}: expected HTTP {status}, got {actual}: {payload}",
        )
        return payload

    def expect_error(self, status, method, path, contains, body=None, headers=None, query=None):
        """Expect an error status whose JSON message contains `contains`."""
        payload = self.expect(status, method, path, body=body, headers=headers, query=query)
        message = payload.get("error", "") if isinstance(payload, dict) else ""
        check(
            contains in message,
            f"{method} {path}: expected an error mentioning {contains!r}, got {payload}",
        )
        return payload


# WebSocket client -------------------------------------------------------------

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
WS_TIMEOUT = 10.0
OP_CONTINUATION, OP_TEXT, OP_BINARY = 0x0, 0x1, 0x2
OP_CLOSE, OP_PING, OP_PONG = 0x8, 0x9, 0xA


class WebSocketError(Exception):
    """Raised when the WebSocket handshake or framing fails."""

    def __init__(self, message, status=None):
        super().__init__(message)
        # The HTTP status of a rejected handshake.
        self.status = status


class WebSocketClient:
    """A minimal RFC 6455 client: text/binary messages, ping/pong and close.

    Only plain ws:// is supported, which is all the simulator needs.
    """

    def __init__(self, url, timeout=WS_TIMEOUT, headers=None):
        parts = urllib.parse.urlsplit(url)
        if parts.scheme != "ws":
            raise WebSocketError(f"unsupported WebSocket URL {url!r} (only ws://)")
        host, port = parts.hostname, parts.port or 80
        path = (parts.path or "/") + (f"?{parts.query}" if parts.query else "")
        self.closing = False
        self._buffer = b""
        self._send_lock = threading.Lock()
        self.sock = socket.create_connection((host, port), timeout=timeout)

        key = base64.b64encode(os.urandom(16)).decode("ascii")
        host_header = host if parts.port is None else f"{host}:{port}"
        extra = "".join(f"{name}: {value}\r\n" for name, value in (headers or {}).items())
        self.sock.sendall(
            (
                f"GET {path} HTTP/1.1\r\n"
                f"Host: {host_header}\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n"
                f"{extra}\r\n"
            ).encode("ascii")
        )
        status, headers = self._read_handshake()
        if status != 101:
            body = self._buffer.decode("utf-8", errors="replace").strip()
            self.sock.close()
            raise WebSocketError(f"handshake for {path} failed: HTTP {status} {body}", status)
        accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode("ascii")).digest())
        if headers.get("sec-websocket-accept") != accept.decode("ascii"):
            raise WebSocketError("handshake failed: wrong Sec-WebSocket-Accept")
        # From here on, reads wake up every second so close() can stop them.
        self.sock.settimeout(1.0)

    def _read_handshake(self):
        while b"\r\n\r\n" not in self._buffer:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise WebSocketError("connection closed during the handshake")
            self._buffer += chunk
        head, self._buffer = self._buffer.split(b"\r\n\r\n", 1)
        status_line, *lines = head.decode("iso-8859-1").split("\r\n")
        fields = status_line.split(" ", 2)
        status = int(fields[1]) if len(fields) > 1 and fields[1].isdigit() else 0
        headers = {}
        for line in lines:
            name, _, value = line.partition(":")
            headers[name.strip().lower()] = value.strip()
        if status != 101:
            # Error responses carry a short JSON body; read it for the message.
            length = int(headers.get("content-length", "0") or 0)
            while len(self._buffer) < length:
                chunk = self.sock.recv(4096)
                if not chunk:
                    break
                self._buffer += chunk
        return status, headers

    def _recv_exact(self, size):
        while len(self._buffer) < size:
            try:
                chunk = self.sock.recv(65536)
            except socket.timeout:
                if self.closing:
                    raise WebSocketError("closed by client") from None
                continue
            if not chunk:
                raise WebSocketError("connection closed by the server")
            self._buffer += chunk
        data, self._buffer = self._buffer[:size], self._buffer[size:]
        return data

    def _send_frame(self, opcode, payload):
        # Client-to-server frames must be masked (RFC 6455 section 5.3).
        mask = os.urandom(4)
        length = len(payload)
        if length < 126:
            header = struct.pack("!BB", 0x80 | opcode, 0x80 | length)
        elif length < 1 << 16:
            header = struct.pack("!BBH", 0x80 | opcode, 0x80 | 126, length)
        else:
            header = struct.pack("!BBQ", 0x80 | opcode, 0x80 | 127, length)
        masked = bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload))
        with self._send_lock:
            self.sock.sendall(header + mask + masked)

    def send_text(self, text):
        self._send_frame(OP_TEXT, text.encode("utf-8"))

    def recv_message(self):
        """Return the next data message, answering pings along the way."""
        opcode, fragments = None, []
        while True:
            first, second = self._recv_exact(2)
            fin, frame_opcode = first & 0x80, first & 0x0F
            if second & 0x80:
                raise WebSocketError("server frames must not be masked")
            length = second & 0x7F
            if length == 126:
                (length,) = struct.unpack("!H", self._recv_exact(2))
            elif length == 127:
                (length,) = struct.unpack("!Q", self._recv_exact(8))
            payload = self._recv_exact(length)

            if frame_opcode == OP_PING:
                self._send_frame(OP_PONG, payload)
            elif frame_opcode == OP_PONG:
                pass
            elif frame_opcode == OP_CLOSE:
                code = struct.unpack("!H", payload[:2])[0] if len(payload) >= 2 else 1005
                raise WebSocketError(f"server closed the connection (code {code})")
            elif frame_opcode in (OP_TEXT, OP_BINARY):
                opcode, fragments = frame_opcode, [payload]
            elif frame_opcode == OP_CONTINUATION and opcode is not None:
                fragments.append(payload)
            else:
                raise WebSocketError(f"unexpected frame opcode {frame_opcode}")

            if fin and opcode is not None and frame_opcode not in (OP_PING, OP_PONG):
                data = b"".join(fragments)
                return data.decode("utf-8") if opcode == OP_TEXT else data

    def close(self):
        if self.closing:
            return
        self.closing = True
        try:
            self._send_frame(OP_CLOSE, struct.pack("!H", 1000))
        except OSError:
            pass


class WebSocketListener:
    """Connects on a background thread and queues every JSON message received."""

    def __init__(self, url, headers=None):
        self.url = url
        self.headers = headers
        self.client = None
        self._inbox = queue.Queue()
        self._thread = threading.Thread(target=self._run, name=f"ws {url}", daemon=True)
        self._thread.start()

    def _run(self):
        try:
            self.client = WebSocketClient(self.url, headers=self.headers)
            while True:
                self._inbox.put(json.loads(self.client.recv_message()))
        except Exception as error:  # Reported to the main thread by next().
            self._inbox.put(error)

    def next(self, timeout=WS_TIMEOUT):
        try:
            item = self._inbox.get(timeout=timeout)
        except queue.Empty:
            raise CheckFailed(f"{self.url}: no WebSocket message within {timeout:.0f} s") from None
        if isinstance(item, Exception):
            raise CheckFailed(f"{self.url}: {item}")
        return item

    def collect_until(self, done, timeout=WS_TIMEOUT):
        """Return messages up to and including the first one where done(message)."""
        deadline = time.monotonic() + timeout
        received = []
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                kinds = [message.get("type") for message in received]
                raise CheckFailed(f"{self.url}: expected event not received; got {kinds}")
            message = self.next(timeout=remaining)
            received.append(message)
            if done(message):
                return received

    def send_text(self, text):
        self.client.send_text(text)

    def close(self):
        if self.client is not None:
            self.client.close()


def ws_url(base_url, path):
    parts = urllib.parse.urlsplit(base_url)
    if parts.scheme != "http":
        raise CheckFailed("--verify-ws supports http:// base URLs only")
    return urllib.parse.urlunsplit(("ws", parts.netloc, path, "", ""))


def open_listener(base_url, path, session_token):
    listener = WebSocketListener(ws_url(base_url, path), headers=bearer(session_token))
    first = listener.next()
    check(first == {"type": "connected"}, f"{path}: expected a connected frame first, got {first}")
    return listener


def expect_handshake_rejected(base_url, path, status, headers=None):
    """Open a WebSocket that the server must refuse with HTTP `status`."""
    try:
        client = WebSocketClient(ws_url(base_url, path), headers=headers)
    except WebSocketError as error:
        check(error.status == status, f"{path}: expected handshake HTTP {status}, got {error}")
        return
    client.close()
    raise CheckFailed(f"{path}: the WebSocket handshake must be refused with HTTP {status}")


def event_device_id(message):
    kind = message.get("type")
    if kind in ("device_created", "device_updated"):
        return message["device"]["id"]
    if kind in ("safe_zone_created", "safe_zone_updated"):
        return message["safe_zone"]["device_id"]
    if kind == "config_updated":
        return message["config"]["device_id"]
    if kind == "telemetry":
        return message["telemetry"]["device_id"]
    return message.get("device_id")


def decode(raw):
    if not raw:
        return None
    try:
        return json.loads(raw)
    except json.JSONDecodeError:
        return raw.decode("utf-8", errors="replace")


def step(message):
    print(f"==> {message}")


def ok(message):
    print(f"    ok  {message}")


# Expected WebSocket events ------------------------------------------------------


class ExpectedEvent:
    """One event the scenario caused, in the order the API must publish it."""

    def __init__(self, kind, description, payload=None, verify=None):
        self.kind = kind
        self.description = description
        self.payload = payload
        self._verify = verify

    def verify(self, message):
        if self.payload is not None:
            check(
                message == self.payload,
                f"{self.description}: WebSocket event does not match the REST response:\n"
                f"  event:    {message}\n  expected: {self.payload}",
            )
        if self._verify is not None:
            self._verify(message)


def check_event_stream(label, messages, expected):
    kinds = [message.get("type") for message in messages]
    expected_kinds = [entry.kind for entry in expected]
    check(
        kinds == expected_kinds,
        f"{label}: expected event types\n  {expected_kinds}\ngot\n  {kinds}",
    )
    for message, entry in zip(messages, expected):
        entry.verify(message)


# Scenario ------------------------------------------------------------------------


class Run:
    """State shared by the steps of one simulator run."""

    def __init__(self, api, args, owner, owner_b):
        self.api = api  # Owner A's session: owns the simulated device
        self.args = args
        self.owner = owner  # Owner A's account JSON
        self.owner_b = owner_b  # Owner B's session: another tenant
        self.community_listener = None  # Owner B's /api/v1/ws, with --verify-ws
        # Community map model, kept only for a device this run registered:
        # the settings that decide what other owners see, and what they see.
        self.sharing = None  # {"map_visibility": ..., "approximate_location": ...}
        self.lost = False  # reported lost with POST .../lost (never expires here)
        self.handle = owner.get("community_handle")  # Owner A's community handle
        # What other owners see now: None (hidden) or {"key": published_key(),
        # "point": the stored point whose position/recorded_at is published}.
        self.published = None
        # Community frames Owner B must receive about the device, in order:
        # {"type": "community_pet_removed"} or {"type": "community_pet_updated",
        # "point", "exact", "lost", "handle"} (see expected_pet()).
        self.community = []
        self.device = None  # public Device JSON (never carries the token)
        self.token = None
        self.created = False  # registered by this run (vs. --device-id)
        self.zone = None
        self.config = None
        self.slots = []  # recorded_at strings, oldest first
        self.sent = []  # stored points: {"recorded_at", "latitude", "longitude"}
        self.alerts = {}  # alert id -> alert, as returned by ingestion
        self.events = []  # ExpectedEvent, excluding device_created

    @property
    def device_id(self):
        return self.device["id"]

    def auth(self):
        return bearer(self.token)

    def expect_event(self, kind, description, payload=None, verify=None):
        self.events.append(ExpectedEvent(kind, description, payload, verify))

    # Community map model. The server publishes a pet only while it is visible
    # (community, or lost_only while reported lost; never private), exactly
    # while it is reported lost or approximate_location is off, and otherwise
    # at a static anchor per (owner, 150 m cell). It emits a frame only when
    # the published state changes: a new cell (approximate), new coordinates
    # (exact), every advancing fix while lost, a visibility change, or a new
    # owner handle.

    def published_key(self, point):
        """What other owners would see for `point` under the current settings,
        as a comparable key, or None when the pet is hidden."""
        if point is None or self.sharing is None:
            return None
        visibility = self.sharing["map_visibility"]
        if visibility == "private" or (visibility == "lost_only" and not self.lost):
            return None
        exact = self.lost or not self.sharing["approximate_location"]
        where = (
            (point["latitude"], point["longitude"])
            if exact
            else community_cell(point["latitude"], point["longitude"])
        )
        return (self.lost, exact, where)

    def expected_pet(self):
        """What other owners must see now (None while hidden)."""
        if self.published is None:
            return None
        lost, exact, _ = self.published["key"]
        return {
            "type": "community_pet_updated",
            "point": self.published["point"],
            "exact": exact,
            "lost": lost,
            "handle": self.handle,
        }

    def _publish(self, key, point):
        if key is None:
            self.published = None
            self.community.append({"type": "community_pet_removed"})
        else:
            self.published = {"key": key, "point": point}
            self.community.append(self.expected_pet())

    def community_after_upload(self):
        """An upload advanced the pet's last location to `self.sent[-1]`."""
        if not self.created:
            return
        point = self.sent[-1]
        key = self.published_key(point)
        current = self.published["key"] if self.published else None
        if key is None:
            if current is not None:
                self._publish(None, None)
        elif current is None or key[0] or key != current:
            # First appearance, every fix while lost, or a new cell/position.
            self._publish(key, point)

    def community_after_change(self):
        """Sharing settings or the lost state changed (no new fix): publish
        only if what other owners see changes."""
        if not self.created:
            return
        point = self.sent[-1] if self.sent else None
        key = self.published_key(point)
        current = self.published["key"] if self.published else None
        if key != current:
            self._publish(key, point)

    def community_after_handle_change(self):
        """Owner A's community handle changed: a published pet is re-sent."""
        if self.created and self.published is not None:
            self.community.append(self.expected_pet())

    def fix(self, slot, offset, battery):
        lat = round(ZONE_CENTER[0] + offset[0], 6)
        lng = round(ZONE_CENTER[1] + offset[1], 6)
        return {
            "device_id": self.device_id,
            "recorded_at": self.slots[slot],
            "latitude": lat,
            "longitude": lng,
            "altitude_m": 25.0,
            "accuracy_m": 4.5,
            "speed_mps": 1.2,
            "battery_pct": battery,
            "signal_rssi": -70 - slot,
        }

    def upload(self, body, headers=None):
        """POST one point that must be stored; record the expected event."""
        result = self.api.expect(
            201,
            "POST",
            "/api/v1/telemetry",
            body=body,
            headers=self.auth() if headers is None else headers,
        )
        check(
            result.get("config") == self.config,
            f"upload at {body['recorded_at']}: expected the current config to be "
            f"piggybacked, got {result.get('config')}",
        )
        check(
            result["telemetry"]["battery_pct"] == body["battery_pct"],
            f"battery not echoed back: {result['telemetry']}",
        )
        self.sent.append(
            {key: body[key] for key in ("recorded_at", "latitude", "longitude")}
        )
        self.community_after_upload()
        for alert in self.relevant_alerts(result):
            self.alerts[alert["id"]] = alert
        # The telemetry event is the REST response without `config`.
        self.expect_event(
            "telemetry",
            f"telemetry {body['recorded_at']}",
            payload={"type": "telemetry", **without(result, "config")},
        )
        return result

    def zone_status(self, result):
        """This run's zone in a response's geofence_status (devices created
        elsewhere may have more zones)."""
        statuses = [s for s in result["geofence_status"] if s["safe_zone_id"] == self.zone["id"]]
        check(len(statuses) == 1, f"expected a status for zone {self.zone['id']}: {result['geofence_status']}")
        if self.created:
            check(
                len(result["geofence_status"]) == 1,
                f"expected 1 zone status, got {result['geofence_status']}",
            )
        return statuses[0]

    def relevant_alerts(self, result):
        """Alerts raised by this run's zone or the battery."""
        return [
            alert
            for alert in result["alerts_triggered"]
            if alert["safe_zone_id"] == self.zone["id"] or alert["alert_type"] in BATTERY_ALERTS
        ]


def run(args):
    anon = Api(args.base_url)

    step("Health check")
    health = anon.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected health payload: {health}")
    ok(f"status={health['status']} database={health['database']}")

    check_unauthenticated(anon)
    api, owner = owner_a_session(anon, args)
    owner_b, _ = new_owner_session(anon, "Owner B", f"sim-b-{uuid.uuid4().hex[:12]}@example.com", "Sim Owner B")
    state = Run(api, args, owner, owner_b)

    listeners = []
    try:
        if args.verify_ws:
            step("Open WebSocket /api/v1/ws as Owner A (own devices) and Owner B (community)")
            listeners.append(open_listener(args.base_url, "/api/v1/ws", api.session_token))
            state.community_listener = open_listener(args.base_url, "/api/v1/ws", owner_b.session_token)
            ok("connected")
        scenario(state, listeners)
    finally:
        for listener in listeners + [state.community_listener]:
            if listener is not None:
                listener.close()


def scenario(state, listeners):
    args = state.args
    if args.device_id:
        use_existing_device(state)
    else:
        register_device(state)
    check_collar_token_is_not_a_session(state)

    if args.verify_ws:
        path = f"/api/v1/devices/{state.device_id}/ws"
        step(f"Open WebSocket {path} (this device only)")
        listeners.append(open_listener(args.base_url, path, state.api.session_token))
        ok("connected")

    plan_slots(state)
    check_authentication(state)
    create_zone(state)
    share_with_community(state)
    walk(state)
    check_community_approximate(state)
    switch_to_live_mode(state)
    report_lost(state)
    check_community_lost(state)
    drain_battery(state)
    upload_batches(state)
    check_history(state)
    check_alert_list(state)
    check_tenant_isolation(state)
    edit_zone(state)
    acknowledge_alert(state)
    rotate_token(state)
    set_community_handle(state)
    change_sharing(state)
    verify_polygon_zones(state)
    toggle_favorite(state)
    ring_collar(state)

    if args.verify_ws:
        all_devices, this_device = listeners
        decoy_id = verify_websockets(state, all_devices, this_device)
        verify_community_stream(state, decoy_id)

    print(f"\nPASS: all checks succeeded for device {state.device_id}")


# Owner accounts ------------------------------------------------------------------


DEV_SESSION_PATH = "/api/v1/auth/dev-session"
DEV_SESSION_OFF_HINT = (
    "development sign-in is off. Start the API with DEV_AUTH_ENABLED=true (development only; "
    "production refuses it), e.g. `DEV_AUTH_ENABLED=true docker compose up --build -d` in backend/, "
    "or pass an existing owner's --session-token"
)


def check_session_cookie(api, token):
    cookie = api.last_headers.get("set-cookie", "")
    parts = [part.strip() for part in cookie.split(";")]
    check(
        parts[0] == f"pt_session={token}"
        and {"HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=604800"} <= set(parts),
        f"unexpected session cookie: {cookie!r}",
    )
    check(api.last_headers.get("cache-control") == "no-store", f"session responses must not be cached: {api.last_headers}")


def check_session_payload(api, payload, email, display_name):
    token = payload.get("session_token", "")
    check(token.startswith("pts_") and len(token) == 68, f"expected a pts_ session token: {payload}")
    owner = payload.get("owner", {})
    check(
        set(owner) == OWNER_KEYS
        and owner["email"] == email
        and owner["display_name"] == display_name,
        f"unexpected owner: {owner}",
    )
    check("password" not in json.dumps(payload), "an auth response leaked a password (hash)")
    check_session_cookie(api, token)
    return token, owner


def dev_session(anon, email, display_name=None, extra=None, headers=None):
    """POST /api/v1/auth/dev-session (no Origin: a script, not a browser).
    Returns the 200 payload; a 404 means DEV_AUTH_ENABLED is off."""
    body = {"email": email}
    if display_name is not None:
        body["display_name"] = display_name
    body.update(extra or {})
    status, payload = anon.request("POST", DEV_SESSION_PATH, body=body, headers=headers)
    if status == 404:
        raise CheckFailed(f"POST {DEV_SESSION_PATH} returned 404: {DEV_SESSION_OFF_HINT}")
    check(status == 200, f"POST {DEV_SESSION_PATH} ({email}): expected HTTP 200, got {status}: {payload}")
    return payload


def new_owner_session(anon, label, email, display_name):
    """Create a fresh owner (a unique email) through the development sign-in
    and return (owner Api, owner JSON)."""
    step(f"Sign in {label} ({email}) through POST {DEV_SESSION_PATH}")
    payload = dev_session(anon, email, display_name)
    token, owner = check_session_payload(anon, payload, email, display_name)
    check(owner["community_handle"] is None, f"a new owner must have no community handle: {owner}")
    # Simulator accounts are never listed in ADMIN_EMAILS.
    check(owner["role"] == "owner", f"a new owner must have role 'owner': {owner}")
    ok(f"owner {owner['id']}, session {token[:8]}..., community_handle=null, role=owner")
    return anon.as_owner(token), owner


def owner_a_session(anon, args):
    """Owner A: an existing session (--session-token), or a development
    session (--owner-email, or a fresh generated email) whose cookie, re-sign
    in and logout flows are checked."""
    if args.session_token:
        api = anon.as_owner(args.session_token)
        step("Use the existing owner session")
        owner = api.expect(200, "GET", "/api/v1/auth/me")["owner"]
        ok(f"{owner['display_name']} <{owner['email']}>")
        return api, owner

    if args.owner_email:
        email = args.owner_email.strip().lower()
        step(f"Sign in Owner A ({email}) through POST {DEV_SESSION_PATH}")
        # The account may already exist (a previous run, or a CI restart
        # check): its display name, handle and role are kept as they are.
        payload = dev_session(anon, args.owner_email, "Sim Owner A")
        token, owner = check_session_payload(anon, payload, email, payload.get("owner", {}).get("display_name"))
        ok(f"owner {owner['id']} ({owner['display_name']!r}, role={owner['role']}), session {token[:8]}...")
        api = anon.as_owner(token)
    else:
        api, owner = new_owner_session(anon, "Owner A", f"sim-a-{uuid.uuid4().hex[:12]}@example.com", "Sim Owner A")
    check_owner_sessions(anon, api, owner)
    if owner["community_handle"] is not None:
        # A fixed --owner-email account keeps the handle a previous run set;
        # the community checks start from "no handle" (pet name only).
        owner = api.expect(200, "PATCH", "/api/v1/auth/me", body={"community_handle": None})["owner"]
        check(owner["community_handle"] is None, f"PATCH community_handle=null did not clear it: {owner}")
        ok("cleared the community handle left by a previous run")
    return api, owner


def check_owner_sessions(anon, api, owner):
    email = owner["email"]
    step("Owner sessions: /auth/me, retired password routes, development sign-in again, logout")
    me = api.expect(200, "GET", "/api/v1/auth/me")
    check(me.get("owner") == owner and isinstance(me.get("demo_mode"), bool), f"unexpected /auth/me: {me}")
    cookie = {"Cookie": f"pt_session={api.session_token}"}
    check(anon.expect(200, "GET", "/api/v1/auth/me", headers=cookie)["owner"] == owner, "cookie session differs")
    ok(f"GET /auth/me works with the bearer token and with the pt_session cookie (demo_mode={me['demo_mode']})")

    # Password sign-in is gone: both routes are unknown paths for every method.
    for path in ("/api/v1/auth/register", "/api/v1/auth/login"):
        for method, body in (
            ("POST", {"email": email, "password": "sim-" + uuid.uuid4().hex, "display_name": "Copycat"}),
            ("GET", None),
        ):
            anon.expect_error(404, method, path, "Not found", body=body)
    ok("POST and GET /api/v1/auth/register and /api/v1/auth/login -> 404 Not found")

    anon.expect_error(
        400, "POST", DEV_SESSION_PATH, "email must be a valid email address", body={"email": "not-an-email"}
    )
    anon.expect_error(
        400,
        "POST",
        DEV_SESSION_PATH,
        "display_name must be between 1 and 60 characters long",
        body={"email": f"x-{email}", "display_name": "   "},
    )
    anon.expect_error(400, "POST", DEV_SESSION_PATH, "Missing required field: email", body={"display_name": "X"})
    anon.expect_error(
        403,
        "POST",
        DEV_SESSION_PATH,
        "Cross-origin request rejected",
        body={"email": email},
        headers={"Origin": "https://evil.example"},
    )
    ok("dev-session: invalid email, blank display_name or no email -> 400; a cross-origin Origin -> 403")

    # The same email again (any case, padded), with another display name and
    # a role: the same owner, untouched, with a new session.
    second = dev_session(anon, f"  {email.upper()} ", "Copycat", extra={"role": "admin"})
    token, signed_in = check_session_payload(anon, second, email, owner["display_name"])
    check(signed_in == owner and token != api.session_token, f"a second dev-session returned {second}")
    other = anon.as_owner(token)
    # A cookie-authenticated write from another origin is refused.
    anon.expect_error(
        403,
        "POST",
        "/api/v1/auth/logout",
        "Cross-origin request rejected",
        headers={"Cookie": f"pt_session={token}", "Origin": "https://evil.example"},
    )
    other.expect(204, "POST", "/api/v1/auth/logout")
    cleared = other.last_headers.get("set-cookie", "")
    check(cleared.startswith("pt_session=;") and "Max-Age=0" in cleared, f"logout must clear the cookie: {cleared!r}")
    other.expect_error(401, "GET", "/api/v1/auth/me", "Authentication required")
    api.expect(200, "GET", "/api/v1/auth/me")
    ok(
        "dev-session again (any case, a role in the body) -> the same owner, untouched, new session; "
        "cross-origin cookie logout -> 403; logout -> 204 ends only that session"
    )


def check_unauthenticated(anon):
    step("Dashboard endpoints require an owner session")
    unknown_session = bearer("pts_" + "0" * 64)
    for path in ("/api/v1/devices", "/api/v1/community/pets", "/api/v1/auth/me", "/api/v1/ws"):
        for headers in (None, unknown_session):
            anon.expect_error(401, "GET", path, "Authentication required", headers=headers)
            check(
                anon.last_headers.get("www-authenticate") == "Bearer",
                f"GET {path}: 401 must carry WWW-Authenticate: Bearer: {anon.last_headers}",
            )
    expect_handshake_rejected(anon.base_url, "/api/v1/ws", 401)
    ok("no session or an unknown session -> 401 (devices, community, me, ws), WebSocket handshake -> 401")


def check_collar_token_is_not_a_session(state):
    if not state.token:
        return
    step("A collar token is not an owner session")
    anon = Api(state.api.base_url)
    for headers in (bearer(state.token), {"Cookie": f"pt_session={state.token}"}):
        anon.expect_error(401, "GET", "/api/v1/devices", "Authentication required", headers=headers)
    ok("GET /api/v1/devices with the ptk_ token (bearer or cookie) -> 401")


def register_device(state):
    api, args = state.api, state.args
    hardware_id = args.hardware_id or f"sim-collar-{uuid.uuid4().hex[:12]}"
    step(f"Register device {args.device_name!r} ({hardware_id})")
    created = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": args.device_name, "hardware_id": hardware_id},
    )
    token = created.get("device_token", "")
    check(
        token.startswith("ptk_") and len(token) == 68,
        f"expected a ptk_ device token in the registration response: {created}",
    )
    check(
        api.last_headers.get("cache-control") == "no-store",
        f"the response carrying the token must not be cached: {api.last_headers}",
    )
    device = without(created, "device_token")
    check(device["hardware_id"] == hardware_id, f"unexpected device: {device}")
    check(device["has_token"] is True, f"a new device must have a token: {device}")
    check(device["battery_tier"] == "normal", f"a new device starts at battery tier normal: {device}")
    check(
        device["config"] == {"device_id": device["id"], **DEFAULT_CONFIG},
        f"a new device must start with the default config: {device['config']}",
    )
    check(
        device["map_visibility"] == "lost_only" and device["approximate_location"] is True,
        f"a new device must default to map_visibility=lost_only (opt-in community sharing) "
        f"with approximate_location=true: {device}",
    )
    check(
        device["is_lost"] is False and device["lost_since"] is None and device["lost_expires_at"] is None,
        f"a new device must not be lost: {device}",
    )
    check(
        device["is_favorite"] is False and device["ring_requested_at"] is None,
        f"a new device must be neither a favorite nor rung: {device}",
    )
    state.device, state.token, state.created = device, token, True
    state.config = device["config"]
    state.sharing = {key: device[key] for key in ("map_visibility", "approximate_location")}
    ok(
        f"device id {device['id']}, token {token[:8]}..., config v{state.config['config_version']}, "
        "map_visibility=lost_only, is_lost=false"
    )

    fetched = api.expect(200, "GET", f"/api/v1/devices/{device['id']}")
    check(fetched == device, f"GET differs from the registration response: {fetched}")
    check("device_token" not in json.dumps(fetched), "GET must never return the token")
    ok("GET /api/v1/devices/:id matches and carries no token")
    listed = api.expect(200, "GET", "/api/v1/devices")["devices"]
    check(device in listed, f"the new device is not in Owner A's list: {listed}")
    ok("GET /api/v1/devices lists it for its owner")


def use_existing_device(state):
    api, args = state.api, state.args
    step(f"Use existing device {args.device_id}")
    device = api.expect(200, "GET", f"/api/v1/devices/{args.device_id}")
    check(
        not device["has_token"] or args.device_token,
        "this device has a collar token: pass it with --device-token",
    )
    state.device, state.token = device, args.device_token
    state.config = device["config"]
    ok(
        f"{device['name']} ({device['hardware_id']}), has_token={device['has_token']}, "
        f"config v{state.config['config_version']} {state.config['tracking_mode']}"
    )


def plan_slots(state):
    """Pick one recorded_at per point: in the recent past, and after the
    device's latest point so a re-run never collides with earlier data."""
    now = datetime.now(timezone.utc).replace(microsecond=0)
    spacing = STEP_SECONDS
    start = now - timedelta(seconds=STEP_SECONDS * (SLOT_COUNT + 1))
    status, latest = state.api.request("GET", f"/api/v1/devices/{state.device_id}/latest")
    if status == 200:
        after = parse_utc(latest["telemetry"]["recorded_at"]) + timedelta(seconds=1)
        if after > start:
            start = after
            room = now + timedelta(seconds=MAX_AHEAD_SECONDS) - start
            spacing = min(STEP_SECONDS, int(room.total_seconds()) // SLOT_COUNT)
            check(
                spacing >= 1,
                "the device's latest point is too recent to append more points; retry in a few minutes",
            )
    state.slots = [iso(start + timedelta(seconds=spacing * index)) for index in range(SLOT_COUNT)]


def check_authentication(state):
    api = state.api
    body = state.fix(WALK_SLOTS[0], ROUTE[0][0], 95)
    step("Collar token authentication")
    if state.device["has_token"]:
        api.expect_error(401, "POST", "/api/v1/telemetry", "Missing device token", body=body)
        check(
            api.last_headers.get("www-authenticate") == "Bearer",
            f"401 must carry WWW-Authenticate: Bearer: {api.last_headers}",
        )
        api.expect_error(
            403, "POST", "/api/v1/telemetry", "Invalid device token", body=body, headers=bearer(WRONG_TOKEN)
        )
        api.expect_error(
            403,
            "POST",
            "/api/v1/telemetry/batch",
            "Invalid device token",
            body={"device_id": state.device_id, "points": [without(body, "device_id")]},
            headers={"X-Device-Token": WRONG_TOKEN},
        )
        api.expect_error(
            401,
            "POST",
            "/api/v1/telemetry/batch",
            "Missing device token",
            body={"device_id": state.device_id, "points": [without(body, "device_id")]},
        )
        ok("no token -> 401, wrong token -> 403 (single and batch); nothing stored")
    else:
        ok("legacy device without a token: uploads are not authenticated")
    unknown = {**body, "device_id": str(uuid.uuid4())}
    api.expect_error(404, "POST", "/api/v1/telemetry", "Device not found", body=unknown, headers=state.auth())
    ok("unknown device -> 404")


def create_zone(state):
    api = state.api
    step(f"Create a {ZONE_RADIUS_M:.0f} m safe zone around {ZONE_CENTER}")
    zone = api.expect(
        201,
        "POST",
        f"/api/v1/devices/{state.device_id}/safe-zones",
        body={
            "name": "Home Yard",
            "center_lat": ZONE_CENTER[0],
            "center_lng": ZONE_CENTER[1],
            "radius_m": ZONE_RADIUS_M,
        },
    )
    check(zone["active"] is True, f"zone should be active: {zone}")
    check(
        (zone["center_lat"], zone["center_lng"]) == ZONE_CENTER,
        f"zone center mismatch: {zone}",
    )
    state.zone = zone
    state.expect_event(
        "safe_zone_created", "safe_zone_created", payload={"type": "safe_zone_created", "safe_zone": zone}
    )
    ok(f"safe zone id {zone['id']}")


def share_with_community(state):
    """New devices are lost_only; opt this one in to the community map."""
    if not state.created:
        return
    api, b = state.api, state.owner_b
    step("Opt in to the community map (new devices are lost_only)")
    check(community_pet(b, state.device_id) is None, "Owner B must not see a lost_only device")
    shared = api.expect(
        200, "PATCH", f"/api/v1/devices/{state.device_id}/sharing", body={"map_visibility": "community"}
    )
    check(shared == {**state.device, "map_visibility": "community"}, f"PATCH sharing returned {shared}")
    state.expect_event("device_updated", "device_updated community", payload={"type": "device_updated", "device": shared})
    state.sharing["map_visibility"] = "community"
    state.community_after_change()  # no fix yet: nothing to publish
    check(community_pet(b, state.device_id) is None, "a device without a fix must not be on the community map")
    ok("map_visibility=community; still not on Owner B's map until its first fix")


def walk(state):
    api, args = state.api, state.args
    step(f"Send {len(ROUTE)} GPS points")
    for index, ((dlat, dlng), expect_inside, expect_alert) in enumerate(ROUTE):
        body = state.fix(WALK_SLOTS[index], (dlat, dlng), 95 - index)
        # Exercise every way of presenting the token.
        if index == 1 and state.token:
            headers = {"X-Device-Token": state.token}
        elif index == 2 and state.token:
            headers = {"Authorization": f"bearer  {state.token} "}
        else:
            headers = None
        result = state.upload(body, headers=headers)

        status = state.zone_status(result)
        local_distance = haversine_m(ZONE_CENTER, (body["latitude"], body["longitude"]))
        check(
            status["inside"] is expect_inside,
            f"point {index + 1}: expected inside={expect_inside}, got {status}",
        )
        check(
            abs(status["distance_m"] - local_distance) < 5.0,
            f"point {index + 1}: server distance {status['distance_m']} m differs from "
            f"local estimate {local_distance:.1f} m (lat/lng swapped?)",
        )
        alerts = state.relevant_alerts(result)
        expected = [expect_alert] if expect_alert else []
        check(
            [a["alert_type"] for a in alerts] == expected,
            f"point {index + 1}: expected alerts {expected}, got {alerts}",
        )

        label = "inside " if status["inside"] else "outside"
        alert_text = alerts[0]["alert_type"] if alerts else "-"
        ok(
            f"#{index + 1} {body['recorded_at']} {label} {status['distance_m']:>8.2f} m"
            f"  battery={body['battery_pct']:>3}%  alert={alert_text}"
        )
        if args.interval > 0:
            time.sleep(args.interval)
    ok(f"every response piggybacked config v{state.config['config_version']}")

    step("Re-send a point (collar retry after a lost response)")
    duplicate = api.expect(
        409, "POST", "/api/v1/telemetry", body=state.fix(WALK_SLOTS[0], ROUTE[0][0], 95), headers=state.auth()
    )
    check(
        duplicate.get("config") == state.config and "already been received" in duplicate.get("error", ""),
        f"409 must carry the error and the current config: {duplicate}",
    )
    ok("409 with the piggybacked config; geofences not evaluated again")


def switch_to_live_mode(state):
    api = state.api
    path = f"/api/v1/devices/{state.device_id}/config"
    step("Remote configuration")
    fetched = api.expect(200, "GET", path)
    check(fetched == state.config, f"GET config {fetched} differs from {state.config}")
    ok(f"GET config: v{fetched['config_version']} {fetched['tracking_mode']}")

    api.expect(405, "PUT", path, body={"tracking_mode": "live"})
    check(api.last_headers.get("allow") == "GET, PATCH", f"405 allow header: {api.last_headers}")
    ok("PUT -> 405 (allow: GET, PATCH)")

    rejected = [
        ({"live_interval_s": 600}, "live_interval_s must be between 15 and 300"),
        (
            {"live_interval_s": 300, "normal_interval_s": 120},
            "live_interval_s must be less than or equal to normal_interval_s",
        ),
        (
            {"gnss_timeout_warm_s": 120, "gnss_timeout_cold_s": 60},
            "gnss_timeout_warm_s must be less than or equal to gnss_timeout_cold_s",
        ),
        ({"tracking_mode": "turbo"}, "tracking_mode must be one of"),
        ({"tracking_mode": "live", "colour": "red"}, "Unknown field: colour"),
        ({"normal_interval_s": "300"}, "expected integer, got string"),
        ({}, "at least one of"),
    ]
    for body, message in rejected:
        api.expect_error(400, "PATCH", path, message, body=body)
    check(api.expect(200, "GET", path) == state.config, "a rejected PATCH must not change the config")
    ok(f"{len(rejected)} invalid patches -> 400 (bounds, cross-field rules, types, unknown fields)")

    before = state.config["config_version"]
    seen_before = community_pet(state.owner_b, state.device_id) if state.created else None
    updated = api.expect(200, "PATCH", path, body={"tracking_mode": "live"})
    expected = {**state.config, "tracking_mode": "live", "config_version": before + 1}
    check(updated == expected, f"PATCH config: expected {expected}, got {updated}")
    if state.created:
        check(updated["config_version"] == 2, f"expected config_version 2, got {updated}")
    state.config = updated
    state.expect_event(
        "config_updated", "config_updated", payload={"type": "config_updated", "config": updated}
    )
    ok(f"PATCH tracking_mode=live -> v{updated['config_version']}")
    if state.created:
        # Live is private high-frequency tracking: it neither marks the pet
        # lost nor changes what other owners see (no community frame either;
        # the WebSocket stream check covers that).
        device = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}")
        check(
            device["is_lost"] is False and device["lost_since"] is None,
            f"tracking_mode=live must not mark the pet lost: {device}",
        )
        seen_after = community_pet(state.owner_b, state.device_id)
        check(
            seen_after == seen_before,
            f"tracking_mode=live changed what Owner B sees:\n  before {seen_before}\n  after  {seen_after}",
        )
        check(
            seen_after is not None and seen_after["is_lost"] is False and seen_after["is_approximate"] is True,
            f"live mode must leave the pet on the map, approximate and not lost: {seen_after}",
        )
        ok("live mode alone: is_lost=false, Owner B's view identical (approximate, not lost), no community frame")


def parse_timestamp(value, where):
    check(isinstance(value, str), f"{where}: expected an RFC 3339 timestamp, got {value!r}")
    try:
        return parse_utc(value)
    except ValueError:
        raise CheckFailed(f"{where}: not an RFC 3339 timestamp: {value!r}") from None


def check_lost_report(device, ttl_hours, where):
    """A lost device: lost_expires_at is exactly ttl_hours after the moment
    the server handled the report. Returns (lost_since, lost_expires_at)."""
    check(device["is_lost"] is True, f"{where}: expected is_lost=true: {device}")
    since = parse_timestamp(device["lost_since"], f"{where} lost_since")
    expires = parse_timestamp(device["lost_expires_at"], f"{where} lost_expires_at")
    now = datetime.now(timezone.utc)
    skew = abs((since - now).total_seconds())
    check(skew < 300, f"{where}: lost_since {device['lost_since']} is {skew:.0f} s away from this machine's clock")
    off = abs((expires - (now + timedelta(hours=ttl_hours))).total_seconds())
    check(off < 300, f"{where}: lost_expires_at {device['lost_expires_at']} is not about {ttl_hours} h from now")
    return since, expires


def report_lost(state):
    """POST /api/v1/devices/:id/lost: the explicit Lost report that, and only
    that, publishes the exact position."""
    if not state.created:
        return
    api = state.api
    device_path = f"/api/v1/devices/{state.device_id}"
    path = f"{device_path}/lost"
    step("Report the pet lost (POST /lost)")
    rejected = [
        ({"ttl_hours": 0}, "ttl_hours must be between 1 and 168"),
        ({"ttl_hours": 169}, "ttl_hours must be between 1 and 168"),
        ({"ttl_hours": "24"}, "ttl_hours"),
        ({"ttl": 24}, "Unknown field: ttl"),
    ]
    for body, message in rejected:
        api.expect_error(400, "POST", path, message, body=body)
    api.expect_error(404, "POST", f"/api/v1/devices/{uuid.uuid4()}/lost", "Device not found")
    api.expect_error(404, "DELETE", f"/api/v1/devices/{uuid.uuid4()}/lost", "Device not found")
    api.expect(405, "GET", path)
    before = api.expect(200, "GET", device_path)
    check(before["is_lost"] is False, f"rejected lost reports must change nothing: {before}")
    ok(f"{len(rejected)} invalid bodies -> 400, unknown device -> 404, GET -> 405")

    # No body at all (and no Content-Type): the default 24 h report.
    reported = api.expect(200, "POST", path)
    since, expires = check_lost_report(reported, 24, "POST /lost")
    check(
        (expires - since).total_seconds() == 24 * 3600,
        f"lost_expires_at must be lost_since + 24 h by default: {reported['lost_since']} .. {reported['lost_expires_at']}",
    )
    expected = {
        **before,
        "is_lost": True,
        "lost_since": reported["lost_since"],
        "lost_expires_at": reported["lost_expires_at"],
    }
    # Already in live mode, so the configuration (and config_version) stays.
    check(reported == expected, f"POST /lost: expected {expected}, got {reported}")
    state.expect_event("device_updated", "device_updated lost", payload={"type": "device_updated", "device": reported})
    state.lost = True
    state.community_after_change()
    ok(f"is_lost=true since {reported['lost_since']}, expires {reported['lost_expires_at']} (24 h); config unchanged (already live)")

    renewed = api.expect(200, "POST", path, body={"ttl_hours": 48})
    _, renewed_expires = check_lost_report(renewed, 48, "POST /lost renewal")
    check(renewed["lost_since"] == reported["lost_since"], f"renewing must keep lost_since: {renewed}")
    extension = (renewed_expires - since).total_seconds()
    check(
        48 * 3600 <= extension <= 48 * 3600 + 300,
        f"a 48 h renewal must expire 48 h after the renewal: {renewed['lost_expires_at']} (lost since {renewed['lost_since']})",
    )
    check(
        renewed == {**reported, "lost_expires_at": renewed["lost_expires_at"]},
        f"renewing must only move lost_expires_at: {renewed}",
    )
    state.expect_event("device_updated", "device_updated lost renewed", payload={"type": "device_updated", "device": renewed})
    state.community_after_change()  # same exact pin: nothing new for other owners
    ok("renewed with ttl_hours=48: lost_since kept, lost_expires_at extended, no new community frame")


def drain_battery(state):
    args = state.args
    step("Battery drains while the pet rests in the yard")
    for index, (battery, expect_alert) in enumerate(BATTERY_SCRIPT):
        result = state.upload(state.fix(BATTERY_SLOTS[index], REST_SPOT, battery))
        if index == 0:
            check(
                result["config"]["tracking_mode"] == "live",
                f"the next upload must piggyback tracking_mode=live: {result['config']}",
            )
            ok(f"next upload piggybacked tracking_mode=live, config_version={result['config']['config_version']}")
        check(state.zone_status(result)["inside"] is True, "the pet should rest inside the zone")
        alerts = state.relevant_alerts(result)
        expected = [expect_alert] if expect_alert else []
        check(
            [a["alert_type"] for a in alerts] == expected,
            f"battery {battery}%: expected alerts {expected}, got {alerts}",
        )
        for alert in alerts:
            level = "low" if alert["alert_type"] == "low_battery" else "critical"
            check(
                alert["safe_zone_id"] is None
                and alert["acknowledged_at"] is None
                and alert["message"] == f"{state.device['name']} battery is {level} ({battery}%)",
                f"unexpected battery alert: {alert}",
            )
        ok(f"battery={battery:>3}%  alert={expected[0] if expected else '-'}")
        if args.interval > 0:
            time.sleep(args.interval)
    ok("22% -> 19% wobble raised no duplicate low_battery alert")


def upload_batches(state):
    api = state.api
    path = "/api/v1/telemetry/batch"
    step("Batch upload (a collar flushing its offline queue)")
    first, second = (
        without(state.fix(slot, REST_SPOT, battery), "device_id")
        for slot, battery in zip(BATCH_SLOTS, BATCH_BATTERY)
    )
    # The last battery point again: its response was "lost", so it is resent.
    duplicate = without(state.fix(BATTERY_SLOTS[-1], REST_SPOT, BATTERY_SCRIPT[-1][0]), "device_id")
    # Deliberately out of order: the API sorts points oldest first.
    body = {"device_id": state.device_id, "points": [second, duplicate, first]}

    result = api.expect(201, "POST", path, body=body, headers=state.auth())
    check(
        (result["accepted"], result["duplicates"]) == (2, 1),
        f"expected 2 accepted and 1 duplicate: {without(result, 'telemetry', 'config')}",
    )
    stored_at = [point["recorded_at"] for point in result["telemetry"]]
    check(stored_at == [first["recorded_at"], second["recorded_at"]], f"batch not chronological: {stored_at}")
    check(result["config"] == state.config, f"batch must piggyback the config: {result['config']}")
    check(result["alerts_triggered"] == [], f"no alerts expected: {result['alerts_triggered']}")
    statuses = [s for s in result["geofence_status"] if s["safe_zone_id"] == state.zone["id"]]
    check(statuses and statuses[0]["inside"], f"newest point should be inside: {result['geofence_status']}")
    for index, point in enumerate(result["telemetry"]):
        state.sent.append({key: point[key] for key in ("recorded_at", "latitude", "longitude")})
    # At most one community update per upload, for its newest point (the pet
    # is lost here, so exactly one).
    state.community_after_upload()
    for index, point in enumerate(result["telemetry"]):

        def verify(message, index=index, last=index == len(result["telemetry"]) - 1):
            check(
                message["telemetry"] == result["telemetry"][index],
                f"batch point {index}: event {message['telemetry']} != {result['telemetry'][index]}",
            )
            check(message["alerts_triggered"] == [], f"batch point {index}: unexpected alerts")
            if last:
                check(
                    message["geofence_status"] == result["geofence_status"],
                    "the newest batch point's geofence_status differs from the response",
                )

        state.expect_event("telemetry", f"batch point {index}", verify=verify)
    ok(f"201 accepted=2 duplicates=1, stored oldest first: {stored_at[0]} .. {stored_at[1]}")

    again = api.expect(409, "POST", path, body=body, headers=state.auth())
    check(
        (again.get("accepted"), again.get("duplicates")) == (0, 3) and again.get("config") == state.config,
        f"an all-duplicate batch must answer 409 with counts and config: {again}",
    )
    ok("same batch again -> 409 accepted=0 duplicates=3 (with config)")

    final = without(state.fix(FINAL_SLOT, REST_SPOT, FINAL_BATTERY), "device_id")
    malformed = {**final, "recorded_at": state.slots[FINAL_SLOT], "latitude": 95.0}
    api.expect_error(
        400,
        "POST",
        path,
        "points[1]: latitude must be between -90.0 and 90.0",
        body={"device_id": state.device_id, "points": [final, malformed]},
        headers=state.auth(),
    )
    api.expect_error(
        400,
        "POST",
        path,
        "points must contain between 1 and 100 items",
        body={"device_id": state.device_id, "points": []},
        headers=state.auth(),
    )
    api.expect(405, "GET", path)
    check(api.last_headers.get("allow") == "POST", f"405 allow header: {api.last_headers}")
    ok("malformed item -> 400 for the whole batch; empty batch -> 400; GET -> 405")


def check_history(state):
    api = state.api
    sent = state.sent
    step("Latest position")
    latest = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}/latest")["telemetry"]
    final = sent[-1]
    check(
        (latest["latitude"], latest["longitude"]) == (final["latitude"], final["longitude"]),
        f"latest point {latest} does not match final point {final}",
    )
    check(latest["recorded_at"] == final["recorded_at"], f"latest timestamp mismatch: {latest}")
    ok(f"({latest['latitude']}, {latest['longitude']}) at {latest['recorded_at']}")

    step("History")
    query = {"from": sent[0]["recorded_at"], "limit": 1000}
    history = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}/history", query=query)
    timestamps = [point["recorded_at"] for point in history["points"]]
    check(
        timestamps == [point["recorded_at"] for point in sent],
        f"history timestamps {timestamps} do not match the {len(sent)} stored points "
        "(rejected uploads must store nothing)",
    )
    windowed = api.expect(
        200,
        "GET",
        f"/api/v1/devices/{state.device_id}/history",
        query={"from": sent[3]["recorded_at"], "to": sent[5]["recorded_at"], "limit": 10},
    )
    check(windowed["count"] == 3, f"expected 3 points in [from, to], got {windowed['count']}")
    ok(f"{len(sent)} points in chronological order; from/to window returned 3")


def check_alert_list(state):
    api = state.api
    step("Alerts")
    listed = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}/alerts")["alerts"]
    mine = [alert for alert in listed if alert["id"] in state.alerts]
    types = [alert["alert_type"] for alert in mine]
    expected = ["critical_battery", "low_battery", "entered_safe_zone", "exited_safe_zone"]
    check(types == expected, f"expected {expected} (newest first), got {types}")
    if state.created:
        check(len(listed) == len(mine), f"unexpected extra alerts: {listed}")
    for alert in mine:
        check(alert == state.alerts[alert["id"]], f"listed alert differs from ingestion: {alert}")
        ok(f"{alert['recorded_at']} {alert['alert_type']}: {alert['message']}")


def edit_zone(state):
    api = state.api
    path = f"/api/v1/devices/{state.device_id}/safe-zones/{state.zone['id']}"
    step("Edit the safe zone")
    api.expect_error(400, "PATCH", path, "radius_m must be greater than 0", body={"radius_m": 0})
    api.expect_error(400, "PATCH", path, "Unknown field: radius", body={"radius": 10})
    api.expect_error(
        404,
        "PATCH",
        f"/api/v1/devices/{state.device_id}/safe-zones/{uuid.uuid4()}",
        "Safe zone not found",
        body={"active": False},
    )
    api.expect_error(
        400,
        "PATCH",
        f"/api/v1/devices/{state.device_id}/safe-zones/not-a-uuid",
        "Safe zone id must be a valid UUID",
        body={"active": False},
    )
    ok("invalid radius / unknown field -> 400, unknown zone -> 404")

    edits = [
        ({"name": "Home Yard + Garden", "radius_m": 200}, {"name": "Home Yard + Garden", "radius_m": 200.0}),
        ({"active": False}, {"active": False}),
        ({"active": True}, {"active": True}),
    ]
    zone = state.zone
    for body, changes in edits:
        updated = api.expect(200, "PATCH", path, body=body)
        expected = {**zone, **changes}
        check(updated == expected, f"PATCH {body}: expected {expected}, got {updated}")
        zone = updated
        state.expect_event(
            "safe_zone_updated", f"safe_zone_updated {body}", payload={"type": "safe_zone_updated", "safe_zone": updated}
        )
        ok(f"PATCH {json.dumps(body)} -> 200")
    state.zone = zone
    listed = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}/safe-zones")["safe_zones"]
    check(zone in listed, f"the edited zone is not listed: {listed}")
    ok(f"zone listed as {zone['name']!r}, r={zone['radius_m']:.0f} m, active={zone['active']}")


def acknowledge_alert(state):
    api = state.api
    step("Acknowledge the low battery alert")
    low = next(alert for alert in state.alerts.values() if alert["alert_type"] == "low_battery")
    path = f"/api/v1/devices/{state.device_id}/alerts/{low['id']}/ack"
    acknowledged = api.expect(200, "POST", path)
    check(acknowledged["acknowledged_at"] is not None, f"acknowledged_at not set: {acknowledged}")
    check(
        without(acknowledged, "acknowledged_at") == without(low, "acknowledged_at"),
        f"acknowledging changed other fields: {acknowledged}",
    )
    again = api.expect(200, "POST", path)
    check(
        again["acknowledged_at"] == acknowledged["acknowledged_at"],
        f"acknowledging twice must keep the first timestamp: {again}",
    )
    for payload in (acknowledged, again):
        state.expect_event(
            "alert_acknowledged",
            "alert_acknowledged",
            payload={"type": "alert_acknowledged", "device_id": state.device_id, "alert": payload},
        )
    state.alerts[low["id"]] = acknowledged
    ok(f"acknowledged_at={acknowledged['acknowledged_at']} (idempotent)")

    api.expect_error(
        404, "POST", f"/api/v1/devices/{state.device_id}/alerts/{uuid.uuid4()}/ack", "Alert not found"
    )
    api.expect_error(
        404, "POST", f"/api/v1/devices/{uuid.uuid4()}/alerts/{low['id']}/ack", "Alert not found"
    )
    api.expect_error(400, "POST", f"/api/v1/devices/{state.device_id}/alerts/nope/ack", "Alert id must be a valid UUID")
    ok("unknown alert or another device's URL -> 404, malformed id -> 400")
    listed = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}/alerts")["alerts"]
    check(acknowledged in listed, "the alert list must show the acknowledgement")


def rotate_token(state):
    api = state.api
    final = state.fix(FINAL_SLOT, REST_SPOT, FINAL_BATTERY)
    if not state.created:
        step("Final upload (token rotation skipped for a device created elsewhere)")
        state.upload(final)
        ok("stored")
        return

    step("Rotate the collar token")
    path = f"/api/v1/devices/{state.device_id}/rotate-token"
    rotated = api.expect(200, "POST", path)
    new_token = rotated.get("device_token", "")
    check(
        rotated.get("device_id") == state.device_id and new_token.startswith("ptk_") and new_token != state.token,
        f"unexpected rotate-token response: {rotated}",
    )
    check(api.last_headers.get("cache-control") == "no-store", "the new token must not be cached")
    api.expect_error(403, "POST", "/api/v1/telemetry", "Invalid device token", body=final, headers=state.auth())
    ok("the old token is rejected with 403")
    state.token = new_token
    result = state.upload(final)
    check(result["alerts_triggered"] == [], f"no alert expected at {FINAL_BATTERY}%: {result['alerts_triggered']}")
    ok("the new token is accepted")
    api.expect_error(404, "POST", f"/api/v1/devices/{uuid.uuid4()}/rotate-token", "Device not found")

    device = api.expect(200, "GET", f"/api/v1/devices/{state.device_id}")
    check(
        device["battery_tier"] == "critical" and device["config"] == state.config and device["has_token"],
        f"unexpected device state: {device}",
    )
    ok(f"device battery_tier={device['battery_tier']}, tracking_mode={device['config']['tracking_mode']}")


# Community map and tenant isolation ---------------------------------------------


def check_public_fields(pet, where):
    check(set(pet) == COMMUNITY_PET_KEYS, f"{where}: a community pet must carry only {sorted(COMMUNITY_PET_KEYS)}: {pet}")
    encoded = json.dumps(pet)
    leaked = [field for field in PRIVATE_FIELDS if f'"{field}' in encoded]
    check(not leaked, f"{where}: a community pet leaked {leaked}: {pet}")


def check_projection(pet, expected, where):
    """A community pet as `expected` (Run.expected_pet()) says: the published
    stored point exactly while lost (or with approximate_location off), else
    the static anchor of that point's 150 m cell, within 150 m of it; and the
    recorded_at of the fix that last changed the published state."""
    check(expected is not None, f"{where}: the pet must not be on the community map: {pet}")
    point = expected["point"]
    real = (point["latitude"], point["longitude"])
    reported = (pet["latitude"], pet["longitude"])
    check(
        pet["recorded_at"] == point["recorded_at"],
        f"{where}: recorded_at {pet['recorded_at']} != {point['recorded_at']} (the fix that last changed "
        "the published state; same-cell fixes of a pet that is not lost must not move it)",
    )
    check(pet["owner_handle"] == expected["handle"], f"{where}: owner_handle {pet['owner_handle']!r} != {expected['handle']!r}")
    status = "lost" if expected["lost"] else "community"
    check(
        pet["is_lost"] is expected["lost"] and pet["status"] == status,
        f"{where}: expected is_lost={expected['lost']} status={status}: {pet}",
    )
    if expected["exact"]:
        check(
            reported == real and pet["is_approximate"] is False and pet["approximate_radius_m"] is None,
            f"{where}: expected the exact position {real}: {pet}",
        )
    else:
        distance = haversine_m(real, reported)
        check(
            pet["is_approximate"] is True and pet["approximate_radius_m"] == APPROXIMATE_RADIUS_M,
            f"{where}: expected an approximate position (approximate_radius_m=150): {pet}",
        )
        check(
            reported != real and distance <= APPROXIMATE_RADIUS_M + DISTANCE_TOLERANCE_M,
            f"{where}: approximate position {reported} is {distance:.1f} m from the fix {real}",
        )
        check(
            community_cell(*reported) == community_cell(*real),
            f"{where}: the anchor {reported} is not in the fix's 150 m cell {community_cell(*real)}",
        )
    return reported


def community_pet(api, device_id, query=None):
    """The device as `api`'s owner sees it on the community map, or None."""
    pets = api.expect(200, "GET", "/api/v1/community/pets", query={"limit": 500, **(query or {})})["pets"]
    found = [pet for pet in pets if pet["pet_id"] == device_id]
    check(len(found) <= 1, f"the pet is listed twice: {found}")
    for pet in pets:
        check_public_fields(pet, "GET /api/v1/community/pets")
    return found[0] if found else None


def check_community_approximate(state):
    if not state.created:
        return
    b, device_id = state.owner_b, state.device_id
    step("Owner B sees the pet on the community map, approximately")
    pet = community_pet(b, device_id)
    check(pet is not None, "Owner B does not see Owner A's community pet")
    check(
        pet["name"] == state.device["name"] and pet["owner_handle"] is None,
        f"unexpected community pet (no community handle set, so owner_handle must be null): {pet}",
    )
    reported = check_projection(pet, state.expected_pet(), "normal mode")
    real_point = state.sent[-1]
    real = (real_point["latitude"], real_point["longitude"])
    ok(
        f"only public fields, owner_handle=null; {haversine_m(real, reported):.0f} m from the newest fix, "
        f"approximate_radius_m=150, recorded_at {pet['recorded_at']} (fix that entered the current cell)"
    )
    check(community_pet(state.api, device_id) is None, "an owner must not see their own pets on the community map")
    ok("Owner A does not see their own pet there")

    def listed(query):
        return community_pet(b, device_id, query=query) is not None

    def box(center, half):
        return {
            "min_lat": center[0] - half,
            "max_lat": center[0] + half,
            "min_lng": center[1] - half,
            "max_lng": center[1] + half,
        }

    check(listed(box(reported, 0.0005)), "a box around the reported position must find the pet")
    check(not listed(box((reported[0] + 1, reported[1]), 0.0005)), "a box 1 degree away must not find the pet")
    check(listed({"lat": reported[0], "lng": reported[1], "radius_m": 30}), "a 30 m circle around the reported position must find the pet")
    check(not listed({"lost_only": "true"}), "lost_only=true must skip a pet that is not lost")
    # Filters see only the published position: probing around the real fix
    # answers exactly as the published position dictates.
    tiny = box(real, 0.00001)
    inside = tiny["min_lat"] <= reported[0] <= tiny["max_lat"] and tiny["min_lng"] <= reported[1] <= tiny["max_lng"]
    check(listed(tiny) == inside, "a box around the real fix must answer by the reported position")
    near = haversine_m(real, reported) <= 1.0
    check(listed({"lat": real[0], "lng": real[1], "radius_m": 1}) == near, "a 1 m circle around the real fix must answer by the reported position")
    check(listed(box(reported, 0.0000005)), "a box of +-0.0000005 deg around the published point must find the pet (no widening)")
    check(
        not listed(box((reported[0] + 0.00002, reported[1]), 0.000005)),
        "a box 2 m north of the published point must not find the pet (filters are exact, not widened)",
    )
    ok("box and circle filters match the published position exactly (never the real fix); lost_only=true skips it")

    for query, message in (
        ({"limit": 0}, "limit must be an integer between 1 and 500"),
        ({"lost_only": "maybe"}, "lost_only must be true or false"),
        ({"min_lat": 1}, "max_lat is required together with"),
        ({"lat": 1, "lng": 2, "radius_m": 0}, "radius_m must be greater than 0"),
        ({"lat": 1, "lng": 2, "radius_m": 10, "min_lat": 0}, "not both"),
    ):
        b.expect_error(400, "GET", "/api/v1/community/pets", message, query=query)
    ok("invalid limit, lost_only, box and circle parameters -> 400")


def check_community_lost(state):
    if not state.created:
        return
    step("Reported lost: Owner B sees the exact position, marked lost")
    pet = community_pet(state.owner_b, state.device_id)
    check(pet is not None, "the lost pet disappeared from the community map")
    check_projection(pet, state.expected_pet(), "reported lost")
    check(
        community_pet(state.owner_b, state.device_id, query={"lost_only": "true"}) == pet,
        "lost_only=true must list a lost pet",
    )
    ok(f"is_lost=true, status=lost, exact ({pet['latitude']}, {pet['longitude']}); lost_only=true lists it")


def check_tenant_isolation(state):
    api, b, device_id = state.api, state.owner_b, state.device_id
    base = f"/api/v1/devices/{device_id}"
    step("Owner B cannot see or touch Owner A's device")
    listed = b.expect(200, "GET", "/api/v1/devices")["devices"]
    check(all(device["id"] != device_id for device in listed), f"Owner B lists Owner A's device: {listed}")

    def snapshot():
        return (
            api.expect(200, "GET", base),
            api.expect(200, "GET", base + "/safe-zones"),
            api.expect(200, "GET", base + "/alerts"),
            api.expect(200, "GET", base + "/latest"),
        )

    before = snapshot()
    zone_path = f"{base}/safe-zones/{state.zone['id']}"
    alert_id = next(iter(state.alerts))
    zone = {"name": "Intruder", "center_lat": 0, "center_lng": 0, "radius_m": 10}
    attempts = [
        ("GET", base, None, "Device not found"),
        ("DELETE", base, None, "Device not found"),
        ("POST", base + "/rotate-token", None, "Device not found"),
        ("GET", base + "/config", None, "Device not found"),
        ("PATCH", base + "/config", {"tracking_mode": "eco"}, "Device not found"),
        ("PATCH", base + "/sharing", {"map_visibility": "private"}, "Device not found"),
        ("POST", base + "/lost", None, "Device not found"),
        ("POST", base + "/lost", {"ttl_hours": 1}, "Device not found"),
        ("DELETE", base + "/lost", None, "Device not found"),
        ("PATCH", base + "/favorite", {"is_favorite": True}, "Device not found"),
        ("POST", base + "/ring", None, "Device not found"),
        ("GET", base + "/safe-zones", None, "Device not found"),
        ("POST", base + "/safe-zones", zone, "Device not found"),
        ("PATCH", zone_path, {"active": False}, "Device not found"),
        ("DELETE", zone_path, None, "Device not found"),
        ("GET", base + "/latest", None, "Device not found"),
        ("GET", base + "/history", None, "Device not found"),
        ("GET", base + "/alerts", None, "Device not found"),
        ("POST", f"{base}/alerts/{alert_id}/ack", None, "Alert not found"),
    ]
    for method, path, body, message in attempts:
        b.expect_error(404, method, path, message, body=body)
    expect_handshake_rejected(state.args.base_url, base + "/ws", 404, headers=bearer(b.session_token))
    check(snapshot() == before, "Owner B's attempts changed Owner A's device")
    ok(f"{len(attempts)} REST calls and the device WebSocket -> 404 (same as an unknown device); nothing changed")


def set_community_handle(state):
    """PATCH /api/v1/auth/me: the optional public handle is the only owner
    detail on the community map, and changing it re-sends Owner A's
    published pets to other owners."""
    if not state.created:
        return
    api, b, device_id = state.api, state.owner_b, state.device_id
    path = "/api/v1/auth/me"
    step("Community handle (PATCH /api/v1/auth/me)")
    before = community_pet(b, device_id)
    check(before is not None and before["owner_handle"] is None, f"expected a published pet with owner_handle=null: {before}")
    rejected = [
        ({"community_handle": "   "}, HANDLE_LENGTH_ERROR),
        ({"community_handle": "x" * 41}, HANDLE_LENGTH_ERROR),
        ({"community_handle": 7}, "community_handle"),
        ({"handle": "Ana"}, "Unknown field: handle"),
        ({"community_handle": "Ana", "display_name": "Ana"}, "Unknown field: display_name"),
        ({}, "at least one of: community_handle"),
    ]
    for body, message in rejected:
        api.expect_error(400, "PATCH", path, message, body=body)
    anon = Api(api.base_url)
    anon.expect_error(
        403,
        "PATCH",
        path,
        "Cross-origin request rejected",
        body={"community_handle": "Evil"},
        headers={"Cookie": f"pt_session={api.session_token}", "Origin": "https://evil.example"},
    )
    anon.expect_error(401, "PATCH", path, "Authentication required", body={"community_handle": "Anon"})
    check(api.expect(200, "GET", path)["owner"]["community_handle"] is None, "rejected PATCHes must change nothing")
    ok(f"{len(rejected)} invalid bodies -> 400, cross-origin cookie -> 403, no session -> 401")

    updated = api.expect(200, "PATCH", path, body={"community_handle": "  Sim A  "})
    expected_owner = {**state.owner, "community_handle": "Sim A"}
    check(
        updated.get("owner") == expected_owner and isinstance(updated.get("demo_mode"), bool),
        f"PATCH /auth/me: expected owner {expected_owner}, got {updated}",
    )
    check(api.expect(200, "GET", path)["owner"] == expected_owner, "GET /auth/me must show the new handle")
    state.owner = expected_owner
    state.handle = "Sim A"
    state.community_after_handle_change()
    after = community_pet(b, device_id)
    check(
        after == {**before, "owner_handle": "Sim A"},
        f"only owner_handle may change on the community map:\n  before {before}\n  after  {after}",
    )
    check_projection(after, state.expected_pet(), "after setting the handle")
    ok("handle trimmed to 'Sim A'; Owner B sees owner_handle='Sim A' (same pin and recorded_at)")

    again = api.expect(200, "PATCH", path, body={"community_handle": "Sim A"})
    check(again.get("owner") == expected_owner, f"re-setting the same handle: {again}")
    ok("setting the same handle again -> 200, no new community frame")


def change_sharing(state):
    """Sharing changes and the end of the lost report, in an order that
    exercises every published-state transition: no frame while the pin stays
    the same, a removal when the pet leaves the map, an approximate pin when
    it comes back, and nothing at all while it is private."""
    if not state.created:
        return
    api, b, device_id = state.api, state.owner_b, state.device_id
    device_path = f"/api/v1/devices/{device_id}"
    path = f"{device_path}/sharing"
    lost_path = f"{device_path}/lost"
    step("Sharing settings")
    rejected = [
        ({}, "at least one of: map_visibility, approximate_location"),
        ({"map_visibility": "public"}, "map_visibility must be one of: community, private, lost_only"),
        ({"map_visibility": None}, "expected string, got null"),
        ({"approximate_location": "no"}, "expected boolean, got string"),
        ({"map_visibility": "private", "colour": "red"}, "Unknown field: colour"),
    ]
    for body, message in rejected:
        api.expect_error(400, "PATCH", path, message, body=body)
    api.expect(405, "PUT", path, body={"map_visibility": "private"})
    check(api.last_headers.get("allow") == "PATCH", f"405 allow header: {api.last_headers}")
    ok(f"{len(rejected)} invalid patches -> 400; PUT -> 405 (allow: PATCH)")

    def patch_sharing(body, description):
        current = api.expect(200, "GET", device_path)
        updated = api.expect(200, "PATCH", path, body=body)
        check(updated == {**current, **body}, f"PATCH sharing {body} returned {updated}")
        state.expect_event("device_updated", f"device_updated {description}", payload={"type": "device_updated", "device": updated})
        state.sharing.update(body)
        state.community_after_change()
        return updated

    def lost_request(method, body, description):
        current = api.expect(200, "GET", device_path)
        updated = api.expect(200, method, lost_path, body=body)
        if method == "POST":
            check_lost_report(updated, body["ttl_hours"], description)
            config = {**state.config, "tracking_mode": "live"}
            lost = {"is_lost": True, "lost_since": updated["lost_since"], "lost_expires_at": updated["lost_expires_at"]}
        else:
            # Found: a pet that was reported lost leaves live mode.
            config = {**state.config, "tracking_mode": "normal"}
            lost = {"is_lost": False, "lost_since": None, "lost_expires_at": None}
        if config["tracking_mode"] != state.config["tracking_mode"]:
            config["config_version"] = state.config["config_version"] + 1
        expected = {**current, **lost, "config": config}
        check(updated == expected, f"{description}: expected {expected}, got {updated}")
        state.expect_event("device_updated", f"device_updated {description}", payload={"type": "device_updated", "device": updated})
        if config != state.config:
            state.expect_event("config_updated", f"config_updated {description}", payload={"type": "config_updated", "config": config})
            state.config = config
        state.lost = method == "POST"
        state.community_after_change()
        return updated

    before = community_pet(b, device_id)
    patch_sharing({"map_visibility": "lost_only"}, "lost_only")
    check(community_pet(b, device_id) == before, "a lost pet must stay on the map, unchanged, with map_visibility=lost_only")
    ok("map_visibility=lost_only while lost: same exact pin for Owner B, no community frame")

    found = lost_request("DELETE", None, "DELETE /lost (found)")
    check(community_pet(b, device_id) is None, "a found lost_only pet must leave the community map")
    check(community_pet(b, device_id, query={"lost_only": "true"}) is None, "a found pet must not be listed as lost")
    ok(
        f"DELETE /lost: is_lost=false, tracking_mode=normal (v{found['config']['config_version']}); "
        "lost_only pet removed from Owner B's map"
    )
    again = api.expect(200, "DELETE", lost_path)
    check(again == found, f"DELETE /lost on a pet that is not lost must change nothing: {again}")
    ok("DELETE /lost again -> 200, unchanged, no events")

    patch_sharing({"map_visibility": "community"}, "community again")
    pet = community_pet(b, device_id)
    check(pet is not None, "Owner B must see the pet again once it is shared with the community")
    check_projection(pet, state.expected_pet(), "community again")
    ok(f"map_visibility=community: back on Owner B's map at the approximate anchor ({pet['latitude']}, {pet['longitude']})")

    hidden = patch_sharing({"map_visibility": "private", "approximate_location": False}, "private")
    check(community_pet(b, device_id) is None, "a private pet must leave the community map")
    check(api.expect(200, "GET", device_path) == hidden, "GET must show the new sharing settings")
    ok("map_visibility=private: gone from Owner B's community map")

    lost_request("POST", {"ttl_hours": 1}, "POST /lost while private")
    check(community_pet(b, device_id) is None, "a private pet must never be published, not even while lost")
    check(community_pet(b, device_id, query={"lost_only": "true"}) is None, "a private lost pet must not be listed as lost")
    ok("reported lost while private: tracking_mode=live, still invisible to Owner B, no community frame")
    final = lost_request("DELETE", None, "DELETE /lost while private")
    check(api.expect(200, "GET", device_path) == final, "GET must show the found pet")
    ok(f"found again: is_lost=false, tracking_mode=normal (v{final['config']['config_version']}), nothing published")


# Polygon safe zones ----------------------------------------------------------------


def ring(points):
    """A closed ring of {"lat", "lng"} vertices from (lat, lng) pairs."""
    return [{"lat": lat, "lng": lng} for lat, lng in list(points) + list(points[:1])]


def l_points(lat_offset=0.0):
    return [
        (round(POLYGON_BASE[0] + lat_offset + a * 0.001, 6), round(POLYGON_BASE[1] + b * 0.001, 6))
        for a, b in L_UNITS
    ]


def l_spot(name, lat_offset=0.0):
    a, b = L_SPOTS[name]
    return (round(POLYGON_BASE[0] + lat_offset + a * 0.001, 6), round(POLYGON_BASE[1] + b * 0.001, 6))


def planar_area(vertices):
    """Signed shoelace area of a ring (positive when counter-clockwise), with
    negative longitudes shifted by +360 when the ring crosses the antimeridian."""
    crosses = any(abs(b["lng"] - a["lng"]) > 180 for a, b in zip(vertices, vertices[1:]))
    xs = [v["lng"] + 360 if crosses and v["lng"] < 0 else v["lng"] for v in vertices]
    ys = [v["lat"] for v in vertices]
    return sum(xs[i] * ys[i + 1] - xs[i + 1] * ys[i] for i in range(len(vertices) - 1)) / 2


def same_vertices(actual, expected):
    return len(actual) == len(expected) and all(
        abs(a["lat"] - e["lat"]) < 1e-9 and abs(a["lng"] - e["lng"]) < 1e-9 for a, e in zip(actual, expected)
    )


class PolygonRun:
    """State of the polygon phase: its own device, so the main device's zone,
    alerts and event stream stay exactly as the earlier steps expect."""

    def __init__(self, state):
        self.state = state
        self.api = state.api
        self.device = None
        self.token = None
        self.listener = None  # the device's own WebSocket, with --verify-ws
        self.events = []  # ExpectedEvent on that socket
        now = datetime.now(timezone.utc).replace(microsecond=0)
        start = now - timedelta(seconds=POLYGON_SLOT_SECONDS * (POLYGON_SLOTS + 1))
        self.slots = [iso(start + timedelta(seconds=POLYGON_SLOT_SECONDS * i)) for i in range(POLYGON_SLOTS)]
        self.next_slot = 0

    @property
    def device_id(self):
        return self.device["id"]

    def zones_path(self, zone_id=None):
        path = f"/api/v1/devices/{self.device_id}/safe-zones"
        return f"{path}/{zone_id}" if zone_id else path

    def slot(self):
        check(self.next_slot < len(self.slots), "the polygon phase ran out of recorded_at slots")
        self.next_slot += 1
        return self.next_slot - 1

    def expect_event(self, kind, description, payload):
        self.events.append(ExpectedEvent(kind, description, payload))

    def create_zone(self, body, label):
        zone = self.api.expect(201, "POST", self.zones_path(), body=body)
        self.expect_event("safe_zone_created", f"safe_zone_created {label}", {"type": "safe_zone_created", "safe_zone": zone})
        return zone

    def patch_zone(self, zone, body, label):
        updated = self.api.expect(200, "PATCH", self.zones_path(zone["id"]), body=body)
        self.expect_event("safe_zone_updated", f"safe_zone_updated {label}", {"type": "safe_zone_updated", "safe_zone": updated})
        return updated

    def delete_zone(self, zone):
        self.api.expect(204, "DELETE", self.zones_path(zone["id"]))
        self.expect_event(
            "safe_zone_deleted",
            f"safe_zone_deleted {zone['name']}",
            {"type": "safe_zone_deleted", "device_id": self.device_id, "safe_zone_id": zone["id"]},
        )

    def upload(self, zone, slot, point):
        """Store one point; return this zone's status and alerts for it."""
        body = {
            "device_id": self.device_id,
            "recorded_at": self.slots[slot],
            "latitude": point[0],
            "longitude": point[1],
        }
        result = self.api.expect(201, "POST", "/api/v1/telemetry", body=body, headers=bearer(self.token))
        self.expect_event("telemetry", f"telemetry {body['recorded_at']}", {"type": "telemetry", **without(result, "config")})
        statuses = [s for s in result["geofence_status"] if s["safe_zone_id"] == zone["id"]]
        check(len(statuses) == 1, f"expected one status for zone {zone['name']!r}: {result['geofence_status']}")
        alerts = [a for a in result["alerts_triggered"] if a.get("safe_zone_id") == zone["id"]]
        return statuses[0], alerts

    def walk(self, zone, steps):
        """steps: (label, slot, (lat, lng), inside, alert type or None[, (min, max)
        distance in metres to the boundary when outside])."""
        for label, slot, point, inside, alert, *distance in steps:
            status, alerts = self.upload(zone, slot, point)
            check(
                status["inside"] is inside,
                f"{zone['name']}: {label} {point} expected inside={inside}, got {status}",
            )
            # PostGIS distance to a polygon: 0 inside, to the nearest edge outside.
            low, high = distance[0] if distance else ((0, 0) if inside else (1, math.inf))
            check(
                low <= status["distance_m"] <= high,
                f"{zone['name']}: {label} has distance_m {status['distance_m']}, expected {low}..{high} m",
            )
            kinds = [a["alert_type"] for a in alerts]
            check(kinds == ([alert] if alert else []), f"{zone['name']}: {label} expected alert {alert}, got {alerts}")
            if alert == "exited_safe_zone":
                check(
                    "m outside the boundary)" in alerts[0]["message"],
                    f"the exit alert should give the distance outside the polygon: {alerts[0]['message']}",
                )
            if alert == "entered_safe_zone":
                check(
                    alerts[0]["message"].endswith("(inside the boundary)"),
                    f"unexpected entry alert message: {alerts[0]['message']}",
                )
            where = "inside " if status["inside"] else "outside"
            ok(
                f"{self.slots[slot]} {label:<22} {where} {status['distance_m']:>10.2f} m  "
                f"alert={alerts[0]['message'] if alerts else '-'}"
            )


def verify_polygon_zones(state):
    run = PolygonRun(state)
    api, args = run.api, state.args
    step("Polygon safe zones: register a second device")
    created = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{args.device_name} polygons", "hardware_id": f"sim-polygons-{uuid.uuid4().hex[:12]}"},
    )
    run.token = created["device_token"]
    run.device = without(created, "device_token")
    if args.verify_ws:
        run.listener = open_listener(args.base_url, f"/api/v1/devices/{run.device_id}/ws", api.session_token)
    try:
        # Keep the test fixes off the community map.
        hidden = api.expect(200, "PATCH", f"/api/v1/devices/{run.device_id}/sharing", body={"map_visibility": "private"})
        run.expect_event("device_updated", "device_updated private", {"type": "device_updated", "device": hidden})
        ok(f"device {run.device_id} (private)")

        reject_invalid_polygons(run)
        lower_left = None
        for clockwise in (False, True):
            stored = concave_l_zone(run, clockwise, keep=not clockwise)
            if lower_left is None:
                lower_left = stored
        antimeridian_zone(run, clockwise=False)
        antimeridian_zone(run, clockwise=True)
        patch_polygon_zone(run, lower_left)
        patch_circle_with_polygon_fields(run)
        if run.listener is not None:
            verify_polygon_events(run)
    finally:
        if run.listener is not None:
            run.listener.close()
    api.expect(204, "DELETE", f"/api/v1/devices/{run.device_id}")
    ok("polygon device deleted")


def reject_invalid_polygons(run):
    step("Polygon safe zones: invalid shapes are rejected with 400")
    api, path = run.api, run.zones_path()
    square = [(0.0, 0.0), (0.0, 0.001), (0.001, 0.001), (0.001, 0.0)]
    arc = [(round((i * 0.001) ** 2, 9), round(i * 0.001, 6)) for i in range(256)]
    cases = [
        ("unclosed ring", {"vertices": ring(square)[:-1]}, "closed ring"),
        ("3 entries", {"vertices": ring(square[:2])}, "at least 4 entries"),
        ("257 entries", {"vertices": ring(arc)}, "at most 256 entries"),
        ("bowtie", {"vertices": ring([(0.0, 0.0), (0.002, 0.002), (0.0, 0.002), (0.002, 0.001)])}, "self-intersect"),
        ("collinear points", {"vertices": ring([(0.0, 0.0), (0.001, 0.001), (0.002, 0.002)])}, "non-zero area"),
        ("pinched figure 8", {"vertices": ring([(0, 0), (0, 1), (1, 1), (2, 1), (2, 2), (1, 1), (1, 0)])}, "repeats vertices[2]"),
        ("180 degrees wide", {"vertices": ring([(0.0, -100.0), (0.0, 80.0), (10.0, 80.0)])}, "less than 180 degrees"),
        ("out of range", {"vertices": ring([(0.0, 0.0), (91.0, 0.0), (1.0, 1.0)])}, "vertices[1].lat must be between"),
        # Valid in planar terms, but PostGIS measures more than half the Earth.
        ("larger than a hemisphere", {"vertices": ring([(-89.0, 0.0), (-89.0, 179.0), (89.0, 179.0), (89.0, 0.0)])}, "half of the Earth"),
        ("polygon with radius_m", {"vertices": ring(square), "radius_m": 50}, "radius_m is not allowed with shape \"polygon\""),
    ]
    for label, extra, message in cases:
        api.expect_error(400, "POST", path, message, body={"name": "Bad", "shape": "polygon", **extra})
    api.expect_error(
        400, "POST", path, "vertices requires shape \"polygon\"",
        body={"name": "Bad", "center_lat": 0.0, "center_lng": 0.0, "radius_m": 50, "vertices": ring(square)},
    )
    api.expect_error(400, "POST", path, "shape must be \"circle\" or \"polygon\"", body={"name": "Bad", "shape": "hexagon", "vertices": ring(square)})
    api.expect_error(400, "POST", path, "Missing required field: vertices", body={"name": "Bad", "shape": "polygon"})
    listed = api.expect(200, "GET", path)["safe_zones"]
    check(listed == [], f"no invalid zone may be stored: {listed}")
    ok(f"{len(cases) + 3} invalid requests -> 400, nothing stored")


def check_stored_ring(zone, submitted):
    """The stored ring is the submitted one, oriented counter-clockwise."""
    check(zone["shape"] == "polygon", f"expected a polygon zone: {zone}")
    check(not any(key in zone for key in ("center_lat", "center_lng", "radius_m")), f"a polygon has no circle fields: {zone}")
    vertices = zone["vertices"]
    check(vertices[0] == vertices[-1], f"the stored ring must be closed: {vertices}")
    check(planar_area(vertices) > 0, f"the stored ring must be counter-clockwise: {vertices}")
    expected = submitted if planar_area(submitted) > 0 else list(reversed(submitted))
    check(same_vertices(vertices, expected), f"stored vertices differ from the submitted ring:\n  {vertices}\n  {submitted}")


def concave_l_zone(run, clockwise, keep):
    orientation = "clockwise" if clockwise else "counter-clockwise"
    step(f"Polygon safe zones: concave L, {orientation}")
    points = l_points()
    submitted = ring(list(reversed(points)) if clockwise else points)
    zone = run.create_zone({"name": f"L Yard ({orientation})", "shape": "polygon", "vertices": submitted}, orientation)
    check_stored_ring(zone, submitted)
    check(planar_area(submitted) > 0 if not clockwise else planar_area(submitted) < 0, "fixture orientation")
    ok(f"201 {zone['name']}: {len(zone['vertices']) - 1} vertices, stored counter-clockwise")

    arm, other_arm, stale, notch, back = (run.slot() for _ in range(5))
    run.walk(zone, [
        ("bottom arm", arm, l_spot("arm"), True, None),
        ("left arm", other_arm, l_spot("other arm"), True, None),
        # 0.0015 degrees of longitude east of the left arm: ~137 m.
        ("concave notch", notch, l_spot("notch"), False, "exited_safe_zone", (130, 145)),
        # Older than the notch point: evaluated, but changes nothing.
        ("late point (inside)", stale, l_spot("corner"), True, None),
        ("back inside", back, l_spot("corner"), True, "entered_safe_zone"),
    ])
    listed = run.api.expect(200, "GET", run.zones_path())["safe_zones"]
    check(zone in listed, f"the polygon zone is not listed: {listed}")
    if keep:
        # Pause it so the next zones are evaluated alone; patch_polygon_zone resumes it.
        return run.patch_zone(zone, {"active": False}, "pause")
    run.delete_zone(zone)
    return None


def antimeridian_zone(run, clockwise):
    orientation = "clockwise" if clockwise else "counter-clockwise"
    step(f"Polygon safe zones: across the antimeridian near Fiji, {orientation}")
    submitted = ring(list(reversed(FIJI_RING)) if clockwise else FIJI_RING)
    zone = run.create_zone({"name": f"Fiji ({orientation})", "shape": "polygon", "vertices": submitted}, orientation)
    check_stored_ring(zone, submitted)
    check(all(-180 <= v["lng"] <= 180 for v in zone["vertices"]), f"longitudes must stay in range: {zone['vertices']}")
    ok(f"201 {zone['name']}: stored counter-clockwise, longitudes within [-180, 180]")
    east, west, stale, outside, back = (run.slot() for _ in range(5))
    run.walk(zone, [
        ("179.95 (inside)", east, (-16.9, 179.95), True, None),
        ("-179.95 (inside)", west, (-16.9, -179.95), True, None),
        # 0.4 degrees of longitude west of the 179.9 edge: ~42.6 km.
        ("179.5 (outside)", outside, (-16.9, 179.5), False, "exited_safe_zone", (42_000, 43_200)),
        ("late point (inside)", stale, (-16.9, 179.95), True, None),
        ("-179.95 again", back, (-16.9, -179.95), True, "entered_safe_zone"),
    ])
    run.delete_zone(zone)


def patch_polygon_zone(run, zone):
    step("Polygon safe zones: PATCH")
    api, path = run.api, run.zones_path(zone["id"])
    rejected = [
        ({"radius_m": 50}, "can only be changed on a circle safe zone"),
        ({"center_lat": -34.6, "center_lng": -58.4}, "can only be changed on a circle safe zone"),
        ({"shape": "circle", "name": "Round"}, "shape cannot be changed: this safe zone is a polygon"),
        ({"vertices": ring(l_points())[:-1]}, "closed ring"),
        ({"vertices": ring(l_points()), "radius_m": 50}, "cannot be combined"),
    ]
    for body, message in rejected:
        api.expect_error(400, "PATCH", path, message, body=body)
    ok(f"{len(rejected)} invalid polygon patches -> 400")

    zone = run.patch_zone(zone, {"active": True}, "resume")
    # Echoing the zone back (shape and read-only fields included) changes nothing.
    echoed = run.patch_zone(zone, zone, "echo")
    check(echoed == zone, f"echoing the zone must not change it: {echoed}")
    ok("PATCH active=true and an echo of the whole zone -> 200")

    baseline, first, second = run.slot(), run.slot(), run.slot()
    # Pausing cleared the zone's state: the first point is a new baseline.
    run.walk(zone, [("resumed, inside", baseline, l_spot("corner"), True, None)])
    moved = ring(l_points(L_MOVE_LAT))
    updated = run.patch_zone(zone, {"vertices": moved}, "vertices")
    check_stored_ring(updated, moved)
    check(updated["name"] == zone["name"] and updated["active"] is True, f"PATCH vertices changed more: {updated}")
    ok("PATCH vertices -> 200: the L moved 1.1 km north")
    # The pet was inside; moving the zone reset its state, so the same spot
    # (now outside) is a new baseline instead of an exit.
    run.walk(updated, [("after the move", first, l_spot("corner"), False, None)])
    renamed = run.patch_zone(updated, {"name": "L Yard (moved)"}, "rename")
    check(renamed["vertices"] == updated["vertices"], f"a rename must keep the vertices: {renamed}")
    # A rename keeps the state: walking into the moved L is an entry.
    run.walk(renamed, [("into the moved L", second, l_spot("corner", L_MOVE_LAT), True, "entered_safe_zone")])
    listed = api.expect(200, "GET", run.zones_path())["safe_zones"]
    check(listed == [renamed], f"GET must list the renamed zone only: {listed}")
    run.delete_zone(renamed)
    ok("vertex moves reset the zone state, renames do not")


def patch_circle_with_polygon_fields(run):
    step("Polygon safe zones: a circle rejects polygon fields")
    circle = run.create_zone(
        {"name": "Round yard", "center_lat": POLYGON_BASE[0], "center_lng": POLYGON_BASE[1], "radius_m": 80},
        "circle",
    )
    check(circle["shape"] == "circle" and "vertices" not in circle, f"a circle has no vertices: {circle}")
    path = run.zones_path(circle["id"])
    run.api.expect_error(400, "PATCH", path, "vertices can only be changed on a polygon safe zone", body={"vertices": ring(l_points())})
    run.api.expect_error(400, "PATCH", path, "shape cannot be changed: this safe zone is a circle", body={"shape": "polygon", "name": "x"})
    run.delete_zone(circle)
    ok("PATCH vertices or shape on a circle -> 400")


def verify_polygon_events(run):
    path = f"/api/v1/devices/{run.device_id}/ws"
    step(f"WebSocket {path} received the polygon zone events, in order")
    run.listener.send_text("ping")
    events = run.listener.collect_until(lambda m: m.get("type") == "pong")[:-1]
    check_event_stream(path, events, run.events)
    zone_events = [m for m in events if m["type"].startswith("safe_zone_")]
    polygons = [m for m in zone_events if m.get("safe_zone", {}).get("shape") == "polygon"]
    check(all(len(m["safe_zone"]["vertices"]) >= 4 for m in polygons), "zone events must carry the vertices")
    counts = {}
    for message in zone_events:
        counts[message["type"]] = counts.get(message["type"], 0) + 1
    ok(f"{len(events)} events, identical to the REST responses: " + ", ".join(f"{k} x{v}" for k, v in counts.items()))


# Favorites and ring requests -------------------------------------------------------


def listing_order(devices):
    """The order of GET /api/v1/devices: favorites first, then newest first,
    then by id."""

    def created(device):
        # Timestamps drop trailing zeros of the fraction (or all of it).
        seconds, _, fraction = device["created_at"].rstrip("Z").partition(".")
        return seconds, fraction.ljust(9, "0")

    newest_first = sorted(sorted(devices, key=lambda device: device["id"]), key=created, reverse=True)
    return sorted(newest_first, key=lambda device: not device["is_favorite"])


def toggle_favorite(state):
    """PATCH /api/v1/devices/:id/favorite: favorites are listed first."""
    if not state.created:
        return
    api, b, args = state.api, state.owner_b, state.args
    device_path = f"/api/v1/devices/{state.device_id}"
    path = f"{device_path}/favorite"
    step("Favorite pets (PATCH /favorite)")
    before = api.expect(200, "GET", device_path)
    rejected = [
        ({}, "Missing required field: is_favorite"),
        ({"is_favorite": None}, "expected boolean, got null"),
        ({"is_favorite": "yes"}, "expected boolean, got string"),
        ({"is_favorite": 1}, "expected boolean, got integer"),
        ({"is_favorite": True, "colour": "red"}, "Unknown field: colour"),
    ]
    for body, message in rejected:
        api.expect_error(400, "PATCH", path, message, body=body)
    api.expect_error(400, "PATCH", "/api/v1/devices/not-a-uuid/favorite", "valid UUID", body={"is_favorite": True})
    api.expect_error(404, "PATCH", f"/api/v1/devices/{uuid.uuid4()}/favorite", "Device not found", body={"is_favorite": True})
    b.expect_error(404, "PATCH", path, "Device not found", body={"is_favorite": True})
    api.expect(405, "POST", path, body={"is_favorite": True})
    check(api.last_headers.get("allow") == "PATCH", f"405 allow header: {api.last_headers}")
    check(api.expect(200, "GET", device_path) == before, "rejected favorite requests must change nothing")
    ok(f"{len(rejected)} invalid bodies -> 400, unknown device and Owner B -> 404, POST -> 405 (allow: PATCH)")

    # A newer device, listed before the simulated one until that is a favorite.
    newer = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{args.device_name} newer", "hardware_id": f"sim-newer-{uuid.uuid4().hex[:12]}"},
    )

    def patch_favorite(value):
        updated = api.expect(200, "PATCH", path, body={"is_favorite": value})
        check(updated == {**before, "is_favorite": value}, f"PATCH favorite {value} returned {updated}")
        state.expect_event(
            "device_updated", f"device_updated is_favorite={value}", payload={"type": "device_updated", "device": updated}
        )
        listed = api.expect(200, "GET", "/api/v1/devices")["devices"]
        check(updated in listed, f"GET /devices does not show is_favorite={value}: {listed}")
        ids = [device["id"] for device in listed]
        check(ids == [device["id"] for device in listing_order(listed)], f"GET /devices is out of order: {listed}")
        return ids.index(state.device_id), ids.index(newer["id"])

    mine, other = patch_favorite(True)
    check(mine < other, f"the favorite must be listed before the newer device: {mine} > {other}")
    ok("is_favorite=true: listed before a newer device")
    mine, other = patch_favorite(False)
    check(other < mine, f"without favorites the newer device must come first: {other} > {mine}")
    ok("is_favorite=false: the newer device is listed first again")
    api.expect(204, "DELETE", f"/api/v1/devices/{newer['id']}")


def ring_collar(state):
    """POST /api/v1/devices/:id/ring: 202, then 429 during the cooldown."""
    if not state.created:
        return
    api, b = state.api, state.owner_b
    device_path = f"/api/v1/devices/{state.device_id}"
    path = f"{device_path}/ring"
    step("Ring the collar (POST /ring)")
    before = api.expect(200, "GET", device_path)
    check(before["ring_requested_at"] is None, f"rejected ring requests must change nothing: {before}")
    api.expect_error(400, "POST", "/api/v1/devices/not-a-uuid/ring", "valid UUID")
    api.expect_error(404, "POST", f"/api/v1/devices/{uuid.uuid4()}/ring", "Device not found")
    api.expect(405, "GET", path)
    check(api.last_headers.get("allow") == "POST", f"405 allow header: {api.last_headers}")

    rung = api.expect(202, "POST", path)
    check(api.last_headers.get("cache-control") == "no-store", f"a ring response must not be cached: {api.last_headers}")
    rung_at = rung.get("ring_requested_at")
    skew = abs((parse_timestamp(rung_at, "POST /ring") - datetime.now(timezone.utc)).total_seconds())
    check(skew < 300, f"ring_requested_at {rung_at} is {skew:.0f} s away from this machine's clock")
    # Nothing else changes: not the configuration, nor its config_version.
    expected = {
        "device": {**before, "ring_requested_at": rung_at},
        "ring_requested_at": rung_at,
        "delivery": "queued",
        "cooldown_seconds": RING_COOLDOWN_SECONDS,
    }
    check(rung == expected, f"POST /ring: expected {expected}, got {rung}")
    state.expect_event("device_updated", "device_updated ring", payload={"type": "device_updated", "device": rung["device"]})
    ok(f"202 queued, ring_requested_at={rung_at}, cooldown_seconds={RING_COOLDOWN_SECONDS}; nothing else changed")

    api.expect_error(429, "POST", path, "Collar was rung recently")
    retry_after = api.last_headers.get("retry-after", "")
    check(
        retry_after.isdigit() and 1 <= int(retry_after) <= RING_COOLDOWN_SECONDS,
        f"429 must carry Retry-After 1..{RING_COOLDOWN_SECONDS}, got {retry_after!r}",
    )
    # Owner B cannot tell a device that was just rung from an unknown one.
    b.expect_error(404, "POST", path, "Device not found")
    check(api.expect(200, "GET", device_path) == rung["device"], "a refused ring request must change nothing")
    ok(f"again -> 429 (Retry-After: {retry_after}); Owner B -> 404; ring_requested_at unchanged")


# WebSocket verification ----------------------------------------------------------


def verify_websockets(state, all_devices, this_device):
    api = state.api
    device_id = state.device_id

    # A second, short-lived device produces device, zone, telemetry and
    # deletion events, which must not leak into the device-scoped socket.
    step("Create, update and delete a decoy device")
    # Shared with the community explicitly (the default is lost_only), so its
    # fix and deletion also reach Owner B's feed.
    decoy = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={
            "name": f"{state.device['name']} decoy",
            "hardware_id": f"sim-decoy-{uuid.uuid4().hex[:12]}",
            "map_visibility": "community",
        },
    )
    check(decoy["map_visibility"] == "community", f"the decoy must be created as a community pet: {decoy}")
    decoy_id = decoy["id"]
    decoy_zone = api.expect(
        201,
        "POST",
        f"/api/v1/devices/{decoy_id}/safe-zones",
        body={
            "name": "Decoy Yard",
            "center_lat": ZONE_CENTER[0],
            "center_lng": ZONE_CENTER[1],
            "radius_m": ZONE_RADIUS_M,
        },
    )
    api.expect(
        201,
        "POST",
        "/api/v1/telemetry",
        body={
            "device_id": decoy_id,
            "recorded_at": iso(datetime.now(timezone.utc).replace(microsecond=0)),
            "latitude": ZONE_CENTER[0] + 0.0001,
            "longitude": ZONE_CENTER[1] - 0.0001,
        },
        headers=bearer(decoy["device_token"]),
    )
    api.expect(204, "DELETE", f"/api/v1/devices/{decoy_id}/safe-zones/{decoy_zone['id']}")
    api.expect(204, "DELETE", f"/api/v1/devices/{decoy_id}")
    ok(f"decoy {decoy_id}: created, zone added, 1 point, zone deleted, device deleted")

    expected = list(state.events)
    if state.created:
        created = ExpectedEvent(
            "device_created",
            "device_created",
            payload={"type": "device_created", "device": state.device},
        )
        expected.insert(0, created)

    step("WebSocket /api/v1/ws received every event, in order")
    events = all_devices.collect_until(
        lambda m: m.get("type") == "device_deleted" and m.get("device_id") == decoy_id
    )
    mine = [m for m in events if event_device_id(m) == device_id]
    check_event_stream("/api/v1/ws", mine, expected)
    for message in mine:
        check("device_token" not in json.dumps(message), f"an event leaked a device token: {message}")
    summarize(mine)

    decoy_events = [m for m in events if event_device_id(m) == decoy_id]
    decoy_kinds = [m["type"] for m in decoy_events]
    expected_decoy = ["device_created", "safe_zone_created", "telemetry", "safe_zone_deleted", "device_deleted"]
    check(decoy_kinds == expected_decoy, f"decoy events: expected {expected_decoy}, got {decoy_kinds}")
    check(
        decoy_events[0]["device"] == without(decoy, "device_token"),
        f"device_created must carry the device without its token: {decoy_events[0]}",
    )
    ok(f"decoy events       {', '.join(decoy_kinds)}")

    path = f"/api/v1/devices/{device_id}/ws"
    step(f"WebSocket {path} received only this device's events")
    # The pong is queued behind every event already published to this
    # connection, so it marks the end of the stream deterministically.
    this_device.send_text("ping")
    scoped = this_device.collect_until(lambda m: m.get("type") == "pong")[:-1]
    foreign = [m for m in scoped if event_device_id(m) != device_id]
    check(not foreign, f"device-scoped socket received other devices' events: {foreign}")
    check_event_stream(path, scoped, state.events)
    check(
        scoped == [m for m in mine if m["type"] != "device_created"],
        "events differ between the two sockets",
    )
    ok(f"{len(scoped)} events for this device, 0 of the decoy's {len(decoy_kinds)}; ping answered with pong")
    return decoy_id


def verify_community_stream(state, decoy_id):
    """Owner B's /api/v1/ws must carry exactly the predicted community events
    about Owner A's pet (one per change of the published state) and nothing
    else of Owner A's."""
    listener = state.community_listener
    step("WebSocket /api/v1/ws of Owner B received only community events")
    events = listener.collect_until(
        lambda m: m.get("type") == "community_pet_removed" and m.get("pet_id") == decoy_id
    )
    kinds = [m.get("type") for m in events]
    check(all(kind in COMMUNITY_EVENTS for kind in kinds), f"Owner B received private events: {kinds}")
    for message in events:
        if message["type"] == "community_pet_updated":
            check(set(message) == {"type", "pet"}, f"unexpected frame: {message}")
            check_public_fields(message["pet"], "community_pet_updated")
        else:
            check(set(message) == {"type", "pet_id"}, f"unexpected frame: {message}")

    def pet_id(message):
        return message["pet"]["pet_id"] if message["type"] == "community_pet_updated" else message["pet_id"]

    decoy_kinds = [m["type"] for m in events if pet_id(m) == decoy_id]
    check(decoy_kinds == list(COMMUNITY_EVENTS), f"decoy community events: {decoy_kinds}")
    mine = [m for m in events if pet_id(m) == state.device_id]
    if state.created:
        expected = [entry["type"] for entry in state.community]

        def describe(entries):
            return [
                entry["type"].replace("community_pet_", "")
                + (
                    f"({'lost' if entry['lost'] else 'exact' if entry['exact'] else 'approx'} "
                    f"{entry['point']['recorded_at']})"
                    if entry["type"] == "community_pet_updated"
                    else ""
                )
                for entry in entries
            ]

        check(
            [m["type"] for m in mine] == expected,
            f"community events for the pet:\n  expected {describe(state.community)}\n"
            f"  got      {[m['type'] for m in mine]} "
            f"{[m['pet']['recorded_at'] for m in mine if m['type'] == 'community_pet_updated']}",
        )
        anchors = {}
        for index, (message, entry) in enumerate(zip(mine, state.community)):
            if entry["type"] != "community_pet_updated":
                continue
            reported = check_projection(message["pet"], entry, f"community event {index}")
            if not entry["exact"]:
                # One static anchor per (owner, cell): no time bucket.
                cell = community_cell(entry["point"]["latitude"], entry["point"]["longitude"])
                check(
                    anchors.setdefault(cell, reported) == reported,
                    f"community event {index}: cell {cell} was published at {anchors[cell]} before, now {reported}",
                )
        updates = [entry for entry in state.community if entry["type"] == "community_pet_updated"]
        approximate = sum(1 for entry in updates if not entry["exact"])
        lost = sum(1 for entry in updates if entry["lost"])
        removals = len(state.community) - len(updates)
        ok(
            f"{len(mine)} events for the pet over {len(state.sent)} stored fixes: {approximate} approximate "
            f"(one per new cell, {len(anchors)} distinct cells, static anchors), {lost} exact while reported lost, "
            f"{len(updates) - approximate - lost} for other changes, {removals} removals; "
            f"decoy: {', '.join(decoy_kinds)}"
        )
    ok(f"{len(events)} frames, all community events with only public fields; 0 private events")


def summarize(messages):
    counts = {}
    for message in messages:
        counts[message["type"]] = counts.get(message["type"], 0) + 1
    ok("events: " + ", ".join(f"{kind} x{count}" for kind, count in counts.items()))
    for message in messages:
        kind = message["type"]
        if kind == "config_updated":
            config = message["config"]
            ok(f"config_updated      tracking_mode={config['tracking_mode']} v{config['config_version']}")
        elif kind == "safe_zone_updated":
            zone = message["safe_zone"]
            ok(f"safe_zone_updated   {zone['name']!r} r={zone['radius_m']:.0f} m active={zone['active']}")
        elif kind == "alert_acknowledged":
            alert = message["alert"]
            ok(f"alert_acknowledged  {alert['alert_type']} at {alert['acknowledged_at']}")
        elif kind == "telemetry":
            for alert in message["alerts_triggered"]:
                ok(f"telemetry alert     {alert['alert_type']}: {alert['message']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base-url", default="http://localhost:8080")
    parser.add_argument(
        "--interval",
        type=float,
        default=0.3,
        help="seconds to wait between GPS points (default: 0.3)",
    )
    parser.add_argument("--device-name", default="Luna")
    parser.add_argument(
        "--hardware-id",
        help="collar hardware id (default: a unique generated id)",
    )
    parser.add_argument(
        "--device-id",
        help="drive an existing device (e.g. created in the web dashboard) instead of registering one",
    )
    parser.add_argument(
        "--device-token",
        help="collar token of the --device-id device (ptk_...), if it has one",
    )
    parser.add_argument(
        "--verify-ws",
        action="store_true",
        help="also verify the live WebSocket events (adds a short-lived decoy device)",
    )
    parser.add_argument(
        "--session-token",
        help="act as an existing owner (pts_...) instead of signing in Owner A",
    )
    parser.add_argument(
        "--owner-email",
        help="sign in Owner A with this email through POST /api/v1/auth/dev-session (needs DEV_AUTH_ENABLED=true), "
        "creating the account if it does not exist (default: a unique generated email)",
    )
    args = parser.parse_args()
    if args.device_token and not args.device_id:
        parser.error("--device-token requires --device-id")
    if args.device_id and not (args.session_token or args.owner_email):
        parser.error("--device-id requires the device owner's --session-token (or --owner-email)")
    if args.session_token and args.owner_email:
        parser.error("use either --session-token or --owner-email, not both")
    # Keep progress output ordered with the FAIL line on stderr when piped.
    sys.stdout.reconfigure(line_buffering=True)
    try:
        run(args)
    except CheckFailed as failure:
        print(f"\nFAIL: {failure}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
