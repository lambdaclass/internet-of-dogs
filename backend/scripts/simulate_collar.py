#!/usr/bin/env python3
"""End-to-end collar simulator for the pet-tracker backend.

Registers a collar (keeping the device token that the API returns only once),
creates a 150 m safe zone, and walks through the whole collar protocol:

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

With --verify-ws it also listens on the live WebSocket endpoints (using a
minimal RFC 6455 client built on the standard library) and asserts that every
change is broadcast in order and identical to its REST response, including
config_updated, safe_zone_updated, alert_acknowledged, and the low_battery and
critical_battery alerts inside telemetry events. /api/v1/ws must also carry a
short-lived decoy device's events, and /api/v1/devices/:id/ws must not.

To drive a device created elsewhere (for example in the web dashboard), pass
--device-id and, if the device has a token, --device-token. The simulator then
skips registration and token rotation, appends its points after the device's
latest one, and only checks what this run created.

Uses only the Python 3 standard library. Exits 0 when every check passes and
1 on the first failure.

    python3 scripts/simulate_collar.py --base-url http://localhost:8080 --interval 0
    python3 scripts/simulate_collar.py --interval 0 --verify-ws
    python3 scripts/simulate_collar.py --device-id <uuid> --device-token ptk_...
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
    "gnss_timeout_warm_s": 45,
    "gnss_timeout_cold_s": 90,
    "max_batches_per_wake": 8,
}
BATTERY_ALERTS = ("low_battery", "critical_battery")
WRONG_TOKEN = "ptk_" + "0" * 64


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
    def __init__(self, base_url):
        self.base_url = base_url.rstrip("/")
        # Lowercase response headers of the most recent request.
        self.last_headers = {}

    def request(self, method, path, body=None, query=None, headers=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        data = None
        all_headers = {"Accept": "application/json"}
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

    def expect_error(self, status, method, path, contains, body=None, headers=None):
        """Expect an error status whose JSON message contains `contains`."""
        payload = self.expect(status, method, path, body=body, headers=headers)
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


class WebSocketClient:
    """A minimal RFC 6455 client: text/binary messages, ping/pong and close.

    Only plain ws:// is supported, which is all the simulator needs.
    """

    def __init__(self, url, timeout=WS_TIMEOUT):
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
        self.sock.sendall(
            (
                f"GET {path} HTTP/1.1\r\n"
                f"Host: {host_header}\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n\r\n"
            ).encode("ascii")
        )
        status, headers = self._read_handshake()
        if status != 101:
            body = self._buffer.decode("utf-8", errors="replace").strip()
            raise WebSocketError(f"handshake for {path} failed: HTTP {status} {body}")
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

    def __init__(self, url):
        self.url = url
        self.client = None
        self._inbox = queue.Queue()
        self._thread = threading.Thread(target=self._run, name=f"ws {url}", daemon=True)
        self._thread.start()

    def _run(self):
        try:
            self.client = WebSocketClient(self.url)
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


def open_listener(base_url, path):
    listener = WebSocketListener(ws_url(base_url, path))
    first = listener.next()
    check(first == {"type": "connected"}, f"{path}: expected a connected frame first, got {first}")
    return listener


def event_device_id(message):
    kind = message.get("type")
    if kind == "device_created":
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

    def __init__(self, api, args):
        self.api = api
        self.args = args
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
    api = Api(args.base_url)
    state = Run(api, args)

    step("Health check")
    health = api.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected health payload: {health}")
    ok(f"status={health['status']} database={health['database']}")

    listeners = []
    try:
        if args.verify_ws:
            step("Open WebSocket /api/v1/ws (all devices)")
            listeners.append(open_listener(args.base_url, "/api/v1/ws"))
            ok("connected")
        scenario(state, listeners)
    finally:
        for listener in listeners:
            listener.close()


def scenario(state, listeners):
    args = state.args
    if args.device_id:
        use_existing_device(state)
    else:
        register_device(state)

    if args.verify_ws:
        path = f"/api/v1/devices/{state.device_id}/ws"
        step(f"Open WebSocket {path} (this device only)")
        listeners.append(open_listener(args.base_url, path))
        ok("connected")

    plan_slots(state)
    check_authentication(state)
    create_zone(state)
    walk(state)
    switch_to_live_mode(state)
    drain_battery(state)
    upload_batches(state)
    check_history(state)
    check_alert_list(state)
    edit_zone(state)
    acknowledge_alert(state)
    rotate_token(state)

    if args.verify_ws:
        all_devices, this_device = listeners
        verify_websockets(state, all_devices, this_device)

    print(f"\nPASS: all checks succeeded for device {state.device_id}")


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
    state.device, state.token, state.created = device, token, True
    state.config = device["config"]
    ok(f"device id {device['id']}, token {token[:8]}..., config v{state.config['config_version']}")

    fetched = api.expect(200, "GET", f"/api/v1/devices/{device['id']}")
    check(fetched == device, f"GET differs from the registration response: {fetched}")
    check("device_token" not in json.dumps(fetched), "GET must never return the token")
    ok("GET /api/v1/devices/:id matches and carries no token")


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


# WebSocket verification ----------------------------------------------------------


def verify_websockets(state, all_devices, this_device):
    api = state.api
    device_id = state.device_id

    # A second, short-lived device produces device, zone, telemetry and
    # deletion events, which must not leak into the device-scoped socket.
    step("Create, update and delete a decoy device")
    decoy = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{state.device['name']} decoy", "hardware_id": f"sim-decoy-{uuid.uuid4().hex[:12]}"},
    )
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
    args = parser.parse_args()
    if args.device_token and not args.device_id:
        parser.error("--device-token requires --device-id")
    # Keep progress output ordered with the FAIL line on stderr when piped.
    sys.stdout.reconfigure(line_buffering=True)
    try:
        run(args)
    except CheckFailed as failure:
        print(f"\nFAIL: {failure}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
