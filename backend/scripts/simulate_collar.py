#!/usr/bin/env python3
"""End-to-end collar simulator for the pet-tracker backend.

Registers a device, creates a 150 m safe zone, walks the "pet" out of the
zone and back in, and asserts that ingestion, PostGIS geofencing alerts and
time-series history queries behave as expected.

With --verify-ws it also listens on the live WebSocket endpoints (using a
minimal RFC 6455 client built on the standard library) and asserts that every
change is broadcast: the device, its safe zone and all telemetry events on
/api/v1/ws, and only this device's events on /api/v1/devices/:id/ws.

Uses only the Python 3 standard library. Exits 0 when every check passes and
1 on the first failure.

    python3 scripts/simulate_collar.py --base-url http://localhost:8080 --interval 0
    python3 scripts/simulate_collar.py --interval 0 --verify-ws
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


class Api:
    def __init__(self, base_url):
        self.base_url = base_url.rstrip("/")

    def request(self, method, path, body=None, query=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        data = None
        headers = {"Accept": "application/json"}
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=10) as response:
                return response.status, decode(response.read())
        except urllib.error.HTTPError as error:
            return error.code, decode(error.read())
        except urllib.error.URLError as error:
            raise CheckFailed(f"{method} {url} failed: {error.reason}") from error

    def expect(self, status, method, path, body=None, query=None):
        actual, payload = self.request(method, path, body=body, query=query)
        check(
            actual == status,
            f"{method} {path}: expected HTTP {status}, got {actual}: {payload}",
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
    if kind == "safe_zone_created":
        return message["safe_zone"]["device_id"]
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


def run(args):
    api = Api(args.base_url)
    hardware_id = args.hardware_id or f"sim-collar-{uuid.uuid4().hex[:12]}"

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
        scenario(api, args, hardware_id, listeners)
    finally:
        for listener in listeners:
            listener.close()


def scenario(api, args, hardware_id, listeners):
    step(f"Register device {args.device_name!r} ({hardware_id})")
    device = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": args.device_name, "hardware_id": hardware_id},
    )
    device_id = device["id"]
    check(device["hardware_id"] == hardware_id, f"unexpected device: {device}")
    ok(f"device id {device_id}")

    if args.verify_ws:
        path = f"/api/v1/devices/{device_id}/ws"
        step(f"Open WebSocket {path} (this device only)")
        listeners.append(open_listener(args.base_url, path))
        ok("connected")

    step(f"Create a {ZONE_RADIUS_M:.0f} m safe zone around {ZONE_CENTER}")
    zone = api.expect(
        201,
        "POST",
        f"/api/v1/devices/{device_id}/safe-zones",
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
    ok(f"safe zone id {zone['id']}")

    step(f"Send {len(ROUTE)} GPS points")
    start = datetime.now(timezone.utc).replace(microsecond=0) - timedelta(
        seconds=STEP_SECONDS * (len(ROUTE) + 1)
    )
    sent = []
    responses = []
    for index, ((dlat, dlng), expect_inside, expect_alert) in enumerate(ROUTE):
        lat = round(ZONE_CENTER[0] + dlat, 6)
        lng = round(ZONE_CENTER[1] + dlng, 6)
        local_distance = haversine_m(ZONE_CENTER, (lat, lng))
        recorded_at = iso(start + timedelta(seconds=STEP_SECONDS * index))
        battery = 95 - index

        result = api.expect(
            201,
            "POST",
            "/api/v1/telemetry",
            body={
                "device_id": device_id,
                "recorded_at": recorded_at,
                "latitude": lat,
                "longitude": lng,
                "altitude_m": 25.0,
                "accuracy_m": 4.5,
                "speed_mps": 1.2,
                "battery_pct": battery,
                "signal_rssi": -70 - index,
            },
        )
        sent.append({"recorded_at": recorded_at, "latitude": lat, "longitude": lng})
        responses.append(result)

        statuses = result["geofence_status"]
        check(len(statuses) == 1, f"point {index + 1}: expected 1 zone status, got {statuses}")
        status = statuses[0]
        check(
            status["inside"] is expect_inside,
            f"point {index + 1}: expected inside={expect_inside}, got {status}",
        )
        check(
            abs(status["distance_m"] - local_distance) < 5.0,
            f"point {index + 1}: server distance {status['distance_m']} m differs from "
            f"local estimate {local_distance:.1f} m (lat/lng swapped?)",
        )

        alerts = result["alerts_triggered"]
        if expect_alert is None:
            check(alerts == [], f"point {index + 1}: expected no alerts, got {alerts}")
        else:
            check(
                [a["alert_type"] for a in alerts] == [expect_alert],
                f"point {index + 1}: expected [{expect_alert}], got {alerts}",
            )
        check(
            result["telemetry"]["battery_pct"] == battery,
            f"point {index + 1}: battery not echoed back: {result['telemetry']}",
        )

        label = "inside " if status["inside"] else "outside"
        alert_text = alerts[0]["alert_type"] if alerts else "-"
        ok(
            f"#{index + 1} {recorded_at} {label} {status['distance_m']:>8.2f} m"
            f"  battery={battery:>3}%  alert={alert_text}"
        )
        if args.interval > 0:
            time.sleep(args.interval)

    step("Latest position")
    latest = api.expect(200, "GET", f"/api/v1/devices/{device_id}/latest")["telemetry"]
    final = sent[-1]
    check(
        (latest["latitude"], latest["longitude"]) == (final["latitude"], final["longitude"]),
        f"latest point {latest} does not match final point {final}",
    )
    check(latest["recorded_at"] == final["recorded_at"], f"latest timestamp mismatch: {latest}")
    ok(f"({latest['latitude']}, {latest['longitude']}) at {latest['recorded_at']}")

    step("History")
    history = api.expect(200, "GET", f"/api/v1/devices/{device_id}/history")
    check(history["count"] == len(ROUTE), f"expected {len(ROUTE)} points, got {history['count']}")
    timestamps = [point["recorded_at"] for point in history["points"]]
    check(timestamps == sorted(timestamps), f"history is not chronological: {timestamps}")
    check(
        timestamps == [point["recorded_at"] for point in sent],
        f"history timestamps {timestamps} do not match sent points",
    )
    windowed = api.expect(
        200,
        "GET",
        f"/api/v1/devices/{device_id}/history",
        query={"from": sent[3]["recorded_at"], "to": sent[5]["recorded_at"], "limit": 10},
    )
    check(windowed["count"] == 3, f"expected 3 points in [from, to], got {windowed['count']}")
    ok(f"{history['count']} points in chronological order; from/to window returned 3")

    step("Alerts")
    alerts = api.expect(200, "GET", f"/api/v1/devices/{device_id}/alerts")["alerts"]
    types = [a["alert_type"] for a in alerts]
    check(
        types == ["entered_safe_zone", "exited_safe_zone"],
        f"expected [entered_safe_zone, exited_safe_zone], got {types}",
    )
    for alert in alerts:
        ok(f"{alert['recorded_at']} {alert['alert_type']}: {alert['message']}")

    if args.verify_ws:
        all_devices, this_device = listeners
        verify_websockets(api, args, hardware_id, device, zone, responses, all_devices, this_device)

    print(f"\nPASS: all checks succeeded for device {device_id}")


def verify_websockets(api, args, hardware_id, device, zone, responses, all_devices, this_device):
    device_id = device["id"]

    # A second, short-lived device produces every event type, including the
    # deletions, and must not leak into the device-scoped socket.
    step("Create, update and delete a decoy device")
    decoy = api.expect(
        201,
        "POST",
        "/api/v1/devices",
        body={"name": f"{args.device_name} decoy", "hardware_id": f"{hardware_id}-decoy"},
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
    )
    api.expect(204, "DELETE", f"/api/v1/devices/{decoy_id}/safe-zones/{decoy_zone['id']}")
    api.expect(204, "DELETE", f"/api/v1/devices/{decoy_id}")
    ok(f"decoy {decoy_id}: created, zone added, 1 point, zone deleted, device deleted")

    step("WebSocket /api/v1/ws received every event")
    events = all_devices.collect_until(
        lambda m: m.get("type") == "device_deleted" and m.get("device_id") == decoy_id
    )
    mine = [m for m in events if event_device_id(m) == device_id]
    kinds = [m["type"] for m in mine]
    expected_kinds = ["device_created", "safe_zone_created"] + ["telemetry"] * len(ROUTE)
    check(kinds == expected_kinds, f"expected {expected_kinds}, got {kinds}")
    check(
        mine[0] == {"type": "device_created", "device": device},
        f"device_created does not match the REST response: {mine[0]}",
    )
    ok(f"device_created     {device['name']} ({device['hardware_id']})")
    check(
        mine[1] == {"type": "safe_zone_created", "safe_zone": zone},
        f"safe_zone_created does not match the REST response: {mine[1]}",
    )
    ok(f"safe_zone_created  {zone['name']} r={zone['radius_m']:.0f} m")
    check_telemetry_events(mine[2:], responses)

    decoy_kinds = [m["type"] for m in events if event_device_id(m) == decoy_id]
    expected_decoy = [
        "device_created",
        "safe_zone_created",
        "telemetry",
        "safe_zone_deleted",
        "device_deleted",
    ]
    check(decoy_kinds == expected_decoy, f"decoy events: expected {expected_decoy}, got {decoy_kinds}")
    ok(f"decoy events       {', '.join(decoy_kinds)}")

    path = f"/api/v1/devices/{device_id}/ws"
    step(f"WebSocket {path} received only this device's events")
    # The pong is queued behind every event already published to this
    # connection, so it marks the end of the stream deterministically.
    this_device.send_text("ping")
    scoped = this_device.collect_until(lambda m: m.get("type") == "pong")[:-1]
    foreign = [m for m in scoped if event_device_id(m) != device_id]
    check(not foreign, f"device-scoped socket received other devices' events: {foreign}")
    scoped_kinds = [m["type"] for m in scoped]
    expected_scoped = ["safe_zone_created"] + ["telemetry"] * len(ROUTE)
    check(scoped_kinds == expected_scoped, f"expected {expected_scoped}, got {scoped_kinds}")
    check(scoped[0] == mine[1], f"safe_zone_created differs between sockets: {scoped[0]}")
    check(scoped[1:] == mine[2:], "telemetry events differ between the two sockets")
    ok(f"{len(scoped)} events for this device, 0 of the decoy's 5; ping answered with pong")


def check_telemetry_events(events, responses):
    for index, (event, response, (_, expect_inside, expect_alert)) in enumerate(
        zip(events, responses, ROUTE)
    ):
        check(
            event == {"type": "telemetry", **response},
            f"telemetry event {index + 1} does not match the REST response:\n"
            f"  event:    {event}\n  response: {response}",
        )
        inside = event["geofence_status"][0]["inside"]
        alert_types = [alert["alert_type"] for alert in event["alerts_triggered"]]
        check(inside is expect_inside, f"telemetry event {index + 1}: inside={inside}")
        check(
            alert_types == ([expect_alert] if expect_alert else []),
            f"telemetry event {index + 1}: alerts {alert_types}",
        )
        point = event["telemetry"]
        ok(
            f"telemetry #{index + 1}       ({point['latitude']}, {point['longitude']}) "
            f"{'inside ' if inside else 'outside'} alert={alert_types[0] if alert_types else '-'}"
        )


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
        "--verify-ws",
        action="store_true",
        help="also verify the live WebSocket events (adds a short-lived decoy device)",
    )
    args = parser.parse_args()
    # Keep progress output ordered with the FAIL line on stderr when piped.
    sys.stdout.reconfigure(line_buffering=True)
    try:
        run(args)
    except CheckFailed as failure:
        print(f"\nFAIL: {failure}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
