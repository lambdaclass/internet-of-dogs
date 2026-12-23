#!/usr/bin/env python3
"""Multi-user live simulator for the internet-of-dogs community map.

Seeds five demo owners in Buenos Aires, each with two pets, and keeps their
collars reporting so the web map shows several owners' pets moving at once:

    Owner      Handle   Email                  Pet     Sharing
    Sofía      Sofi     sofia@demo.local       Luna    community, ~150 m   (Bosques de Palermo)
                                               Milo    private             (indoor cat, Palermo Soho)
    Mateo      -        mateo@demo.local       Rocky   community, exact    (Recoleta)
                                               Nina    community, ~150 m   (Plaza Francia)
    Valentina  Vale     valentina@demo.local   Coco    community, ~150 m   (Parque Las Heras; gets lost)
                                               Lola    lost only, ~150 m   (Alto Palermo)
    Lucas      -        lucas@demo.local       Max     community, exact    (Puerto Madero)
                                               Toby    community, ~150 m   (Reserva Ecológica)
    Camila     Cami     camila@demo.local      Kira    community, ~150 m   (Parque Centenario; naps in one spot)
                                               Simón   private             (Caballito)

Owners without a handle ("-") appear on the community map by pet name only.

With --with-admin it also seeds a platform admin, admin@demo.local
("Platform Admin", no pets), for the admin console at /admin. The API makes
it an admin only when its email is listed in ADMIN_EMAILS (when the account
is created, or when the API starts), so start the stack with
DEMO_MODE=true DEV_AUTH_ENABLED=true ADMIN_EMAILS=admin@demo.local. Without
--with-admin nothing changes: the five owners and ten pets above are all that
is seeded.

Demo accounts have no password. The simulator creates them (or signs in to
them) through the development sign-in, POST /api/v1/auth/dev-session, so
start the API with DEMO_MODE=true DEV_AUTH_ENABLED=true (local demo only;
production refuses both): DEV_AUTH_ENABLED lets the simulator seed and sign
in, and DEMO_MODE adds the one-click demo logins (POST
/api/v1/auth/demo-login) and the "Switch user" picker to the web map.

Setup is idempotent: each owner is created (or signed in to, if the email
already has an account, which is then left as it is) and gets the community
handle above (set or cleared), existing demo-*
collars are reused with a freshly rotated token (or created), the sharing
settings and one safe zone per pet are enforced, any lost report left by an
earlier run is cleared, and every pet starts in "normal" tracking mode.

Then, once per tick, every pet uploads one GPS fix. Coco is reported lost
(POST /api/v1/devices/:id/lost, which also switches the collar to "live")
at tick --lost-at, wanders out of its safe zone, and is found again (DELETE
.../lost, back to "normal") at tick --found-at. In continuous mode the story
repeats every --cycle ticks, and Lola (lost only) also goes missing for a
while, so whoever watches the map sees her appear and disappear.

With --verify it runs a bounded scenario (--found-at + 2 ticks, no delay
unless --interval is given) and checks, as each owner:

1. GET /api/v1/devices lists exactly that owner's two demo pets.
2. GET /api/v1/community/pets shows other owners' "community" pets and
   "lost_only" pets only while reported lost, never their own or "private"
   pets, with owner_handle set to the owner's handle (or null).
3. Approximate pets sit at a static anchor in the real fix's 150 m cell
   (within 160 m of it) with approximate_radius_m=150; exact pets report the
   real fix. recorded_at is that of the fix that last changed what the map
   shows, so a pet that stays in its cell does not reveal its wake cadence.
4. Once Coco is reported lost: is_lost, status "lost", exact position, and
   ?lost_only=true lists Coco alone among the demo pets. Once found, Coco is
   approximate again.
5. No community pet carries a private field.
6. Sofía's /api/v1/ws received exactly one community frame per change of a
   pet's published state (a new cell, new exact coordinates, every fix while
   lost, lost/found): no duplicate frames, none for Kira while it naps in one
   cell, and no other owner's private events.

Uses only the Python 3 standard library. Exits 0 when every check passes and
1 on the first failure.

    DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d   # in backend/
    python3 scripts/simulate_community.py                     # run until Ctrl+C
    python3 scripts/simulate_community.py --interval 0 --verify
    python3 scripts/simulate_community.py --base-url http://localhost:18082 --ticks 60
    python3 scripts/simulate_community.py --with-admin   # plus admin@demo.local for /admin
"""

import argparse
import json
import math
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone

# The WebSocket client, the community grid and the failure type are shared
# with the collar simulator (a sibling file without import side effects).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from simulate_collar import (  # noqa: E402
    CheckFailed,
    check,
    community_cell,
    community_cell_center,
    event_device_id,
    open_listener,
)

DEV_SESSION_PATH = "/api/v1/auth/dev-session"
# Seeded by --with-admin; an admin only while listed in the API's ADMIN_EMAILS.
ADMIN_EMAIL = "admin@demo.local"
ADMIN_DISPLAY_NAME = "Platform Admin"
METRES_PER_DEGREE = 111_320.0
APPROXIMATE_RADIUS_M = 150
# The server's approximation stays within ~146 m; this leaves room for rounding.
APPROXIMATE_TOLERANCE_M = 160.0
EXACT_TOLERANCE_M = 1.0
# Wait this long after the last request before closing the WebSocket stream
# with a ping, so every frame already published has been delivered.
WS_SETTLE_SECONDS = 0.5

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
FORBIDDEN_FIELDS = {
    "hardware_id",
    "battery_pct",
    "battery_tier",
    "safe_zones",
    "config",
    "token_hash",
    "email",
    "display_name",
    "owner_display_name",
    "signal_rssi",
    "device_token",
    "owner_id",
    "lost_since",
    "lost_expires_at",
}
COMMUNITY_EVENTS = ("community_pet_updated", "community_pet_removed")


# Scenario -----------------------------------------------------------------------


@dataclass
class PetSpec:
    name: str
    hardware_id: str
    map_visibility: str
    approximate_location: bool
    center: tuple  # (latitude, longitude)
    place: str
    # "loop": walks an ellipse around the center; "indoor": stays home.
    route: str = "loop"
    radius_m: float = 140.0
    period: int = 24
    phase: float = 0.0
    zone_name: str = "Home"
    zone_radius_m: float = 250.0
    battery: int = 90
    # Indoor pets only: stay around the centre of the center's 150 m community
    # cell, so the pet never changes cell and must produce no community frames.
    pin_to_cell: bool = False


@dataclass
class OwnerSpec:
    email: str
    display_name: str
    # Public community handle; None shows the owner's pets by name only.
    handle: object
    pets: list


OWNERS = [
    OwnerSpec(
        "sofia@demo.local",
        "Sofía",
        "Sofi",
        [
            PetSpec("Luna", "demo-luna", "community", True, (-34.5735, -58.4145), "Bosques de Palermo",
                    radius_m=180, period=28, zone_name="Home", zone_radius_m=320, battery=88),
            PetSpec("Milo", "demo-milo", "private", True, (-34.5885, -58.4305), "Palermo Soho",
                    route="indoor", zone_name="Home", zone_radius_m=60, battery=71),
        ],
    ),
    OwnerSpec(
        "mateo@demo.local",
        "Mateo",
        None,
        [
            PetSpec("Rocky", "demo-rocky", "community", False, (-34.5880, -58.3935), "Recoleta",
                    radius_m=130, period=22, phase=1.2, zone_name="Home", zone_radius_m=260, battery=93),
            PetSpec("Nina", "demo-nina", "community", True, (-34.5855, -58.3925), "Plaza Francia",
                    radius_m=90, period=18, phase=2.5, zone_name="Plaza Francia", zone_radius_m=200, battery=64),
        ],
    ),
    OwnerSpec(
        "valentina@demo.local",
        "Valentina",
        "Vale",
        [
            PetSpec("Coco", "demo-coco", "community", True, (-34.5842, -58.4068), "Parque Las Heras",
                    radius_m=110, period=20, phase=0.6, zone_name="Parque Las Heras", zone_radius_m=200,
                    battery=82),
            PetSpec("Lola", "demo-lola", "lost_only", True, (-34.5882, -58.4105), "Alto Palermo",
                    radius_m=70, period=16, phase=3.1, zone_name="Home", zone_radius_m=150, battery=77),
        ],
    ),
    OwnerSpec(
        "lucas@demo.local",
        "Lucas",
        None,
        [
            PetSpec("Max", "demo-max", "community", False, (-34.6095, -58.3635), "Puerto Madero",
                    radius_m=160, period=26, phase=4.0, zone_name="Home", zone_radius_m=300, battery=95),
            PetSpec("Toby", "demo-toby", "community", True, (-34.6065, -58.3525), "Reserva Ecológica",
                    radius_m=220, period=30, phase=5.2, zone_name="Reserva", zone_radius_m=400, battery=58),
        ],
    ),
    OwnerSpec(
        "camila@demo.local",
        "Camila",
        "Cami",
        [
            PetSpec("Kira", "demo-kira", "community", True, (-34.6065, -58.4355), "Parque Centenario",
                    route="indoor", pin_to_cell=True, phase=1.9, zone_name="Parque Centenario",
                    zone_radius_m=280, battery=86),
            PetSpec("Simón", "demo-simon", "private", True, (-34.6185, -58.4420), "Caballito",
                    route="indoor", zone_name="Home", zone_radius_m=60, battery=69),
        ],
    ),
]

# Pets whose owners report them lost during the scenario.
COCO = "demo-coco"
LOLA = "demo-lola"
# Stays in one community cell: its frames prove that unchanged fixes publish nothing.
KIRA = "demo-kira"


def offset(center, north_m, east_m):
    lat, lng = center
    return (
        round(lat + north_m / METRES_PER_DEGREE, 6),
        round(lng + east_m / (METRES_PER_DEGREE * math.cos(math.radians(lat))), 6),
    )


def haversine_m(a, b):
    lat1, lng1 = map(math.radians, a)
    lat2, lng2 = map(math.radians, b)
    h = math.sin((lat2 - lat1) / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin((lng2 - lng1) / 2) ** 2
    return 2 * 6_371_008.8 * math.asin(math.sqrt(h))


def home(spec):
    """Where an indoor pet stays: its center, or the centre of the center's
    community cell for pets pinned to one cell."""
    if spec.pin_to_cell:
        return community_cell_center(*community_cell(*spec.center))
    return spec.center


def position(spec, tick, lost_for):
    """Where a pet is at a tick. `lost_for` counts ticks spent lost (0 when
    not lost): a lost pet wanders away from its safe zone."""
    if spec.route == "indoor" and lost_for == 0:
        angle = tick * 1.7 + spec.phase
        return offset(home(spec), 4 * math.sin(angle), 4 * math.cos(angle * 0.7))
    if lost_for > 0:
        distance = min(spec.zone_radius_m + 60 + 45 * lost_for, spec.zone_radius_m + 600)
        angle = spec.phase + 0.35 * lost_for
        return offset(spec.center, distance * math.sin(angle), distance * math.cos(angle))
    angle = 2 * math.pi * tick / spec.period + spec.phase
    return offset(spec.center, spec.radius_m * 0.75 * math.sin(angle), spec.radius_m * math.cos(angle))


def iso(ts):
    return ts.strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_utc(value):
    return datetime.strptime(value[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)


# HTTP ---------------------------------------------------------------------------


def decode(raw):
    if not raw:
        return None
    try:
        return json.loads(raw)
    except json.JSONDecodeError:
        return raw.decode("utf-8", "replace")


class Api:
    """JSON client; `token` is a pts_ session (owner endpoints) or a ptk_
    collar token (telemetry)."""

    def __init__(self, base_url, token=None):
        self.base_url = base_url.rstrip("/")
        self.token = token

    def request(self, method, path, body=None, query=None, token=None):
        url = self.base_url + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        headers = {"Accept": "application/json"}
        bearer = token or self.token
        if bearer:
            headers["Authorization"] = f"Bearer {bearer}"
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=15) as response:
                return response.status, decode(response.read())
        except urllib.error.HTTPError as error:
            return error.code, decode(error.read())
        except (urllib.error.URLError, OSError) as error:
            reason = getattr(error, "reason", error)
            raise CheckFailed(f"{method} {url} failed: {reason}") from error

    def expect(self, status, method, path, body=None, query=None, token=None):
        actual, payload = self.request(method, path, body=body, query=query, token=token)
        check(actual == status, f"{method} {path}: expected HTTP {status}, got {actual}: {payload}")
        return payload


# State ---------------------------------------------------------------------------


@dataclass
class Pet:
    spec: PetSpec
    owner: "Owner"
    id: str = ""
    token: str = ""
    zone_id: str = ""
    mode: str = "normal"
    lost: bool = False  # reported lost (POST .../lost) and not found yet
    lost_for: int = 0
    last_fix: dict = field(default_factory=dict)
    fixes: int = 0  # fixes uploaded since the WebSocket observer opened
    # What other owners see now: None (hidden) or {"key": published_key(),
    # "point": {"latitude", "longitude", "recorded_at"} of the fix that last
    # changed the published state}.
    published: object = None
    # Community frames other owners must receive since the observer opened.
    frames: list = field(default_factory=list)


@dataclass
class Owner:
    spec: OwnerSpec
    api: Api
    id: str = ""
    pets: list = field(default_factory=list)


def log(message):
    print(message, flush=True)


# Community map model -------------------------------------------------------------
#
# The server publishes a pet only while it is visible (community, or lost_only
# while reported lost; never private), exactly while it is reported lost or
# approximate_location is off, and otherwise at a static anchor per (owner,
# 150 m cell). It sends a frame only when that published state changes: a new
# cell (approximate), new coordinates (exact), every fix while lost, or a
# lost/found transition.


def published_key(pet, point):
    if not point:
        return None
    visibility = pet.spec.map_visibility
    if visibility == "private" or (visibility == "lost_only" and not pet.lost):
        return None
    exact = pet.lost or not pet.spec.approximate_location
    where = (point["latitude"], point["longitude"]) if exact else community_cell(point["latitude"], point["longitude"])
    return (pet.lost, exact, where)


def expected_frame(pet):
    if pet.published is None:
        return {"type": "community_pet_removed"}
    lost, exact, _ = pet.published["key"]
    return {"type": "community_pet_updated", "point": pet.published["point"], "lost": lost, "exact": exact}


def publish(pet, key, point):
    pet.published = None if key is None else {"key": key, "point": dict(point)}
    pet.frames.append(expected_frame(pet))


def note_upload(pet):
    """The pet's last location advanced to `pet.last_fix`."""
    key = published_key(pet, pet.last_fix)
    current = pet.published["key"] if pet.published else None
    if key is None:
        if current is not None:
            publish(pet, None, None)
    elif current is None or key[0] or key != current:
        publish(pet, key, pet.last_fix)


def note_change(pet):
    """The lost state changed without a new fix."""
    key = published_key(pet, pet.last_fix)
    current = pet.published["key"] if pet.published else None
    if key != current:
        publish(pet, key, pet.last_fix)


# Setup ---------------------------------------------------------------------------


def dev_session(anon, email, display_name):
    """Create (or sign in to) a demo account through the development sign-in
    and return the 200 payload. A 404 means DEV_AUTH_ENABLED is off."""
    body = {"email": email, "display_name": display_name}
    status, payload = anon.request("POST", DEV_SESSION_PATH, body=body)
    check(
        status != 404,
        f"POST {DEV_SESSION_PATH} returned 404: development sign-in is off. Start the API with "
        "DEMO_MODE=true DEV_AUTH_ENABLED=true (local demo only; production refuses both), e.g. "
        "`DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d` in backend/.",
    )
    check(status == 200, f"POST {DEV_SESSION_PATH} ({email}): expected HTTP 200, got {status}: {payload}")
    check(
        payload["owner"]["email"] == email and payload["session_token"].startswith("pts_"),
        f"POST {DEV_SESSION_PATH} ({email}): unexpected payload: {payload}",
    )
    return payload


def sign_in_owner(anon, spec):
    """Create (or sign in to) the demo owner through the development sign-in
    and set (or clear) its community handle."""
    payload = dev_session(anon, spec.email, spec.display_name)
    action = "signed in"
    token = payload["session_token"]
    owner = Owner(spec=spec, api=Api(anon.base_url, token), id=payload["owner"]["id"])
    if payload["owner"].get("community_handle") != spec.handle:
        updated = owner.api.expect(200, "PATCH", "/api/v1/auth/me", body={"community_handle": spec.handle})
        check(
            updated["owner"]["community_handle"] == spec.handle,
            f"{spec.email}: PATCH /api/v1/auth/me did not set community_handle={spec.handle!r}: {updated}",
        )
    return owner, action


def ensure_pet(owner, spec, existing):
    """Reuse (rotating its token) or create a demo collar, then enforce its
    sharing settings, safe zone, no lost report and normal tracking mode."""
    api = owner.api
    pet = Pet(spec=spec, owner=owner)
    device = existing.get(spec.hardware_id)
    if device:
        pet.id = device["id"]
        rotated = api.expect(200, "POST", f"/api/v1/devices/{pet.id}/rotate-token")
        pet.token = rotated["device_token"]
        if device.get("map_visibility") != spec.map_visibility or device.get(
            "approximate_location"
        ) != spec.approximate_location:
            api.expect(
                200,
                "PATCH",
                f"/api/v1/devices/{pet.id}/sharing",
                body={"map_visibility": spec.map_visibility, "approximate_location": spec.approximate_location},
            )
        if device.get("is_lost"):
            # Left lost by an interrupted run (the report may have expired).
            api.expect(200, "DELETE", f"/api/v1/devices/{pet.id}/lost")
        reused = True
    else:
        status, created = api.request(
            "POST",
            "/api/v1/devices",
            body={
                "name": spec.name,
                "hardware_id": spec.hardware_id,
                "map_visibility": spec.map_visibility,
                "approximate_location": spec.approximate_location,
            },
        )
        check(
            status != 409,
            f"hardware_id {spec.hardware_id} is registered to another account; delete that device first",
        )
        check(status == 201, f"create {spec.name}: expected HTTP 201, got {status}: {created}")
        check(
            created["map_visibility"] == spec.map_visibility and created["is_lost"] is False,
            f"create {spec.name}: unexpected sharing or lost state: {created}",
        )
        pet.id = created["id"]
        pet.token = created["device_token"]
        reused = False

    zones = api.expect(200, "GET", f"/api/v1/devices/{pet.id}/safe-zones")["safe_zones"]
    if zones:
        pet.zone_id = zones[0]["id"]
    else:
        zone = api.expect(
            201,
            "POST",
            f"/api/v1/devices/{pet.id}/safe-zones",
            body={
                "name": spec.zone_name,
                "center_lat": spec.center[0],
                "center_lng": spec.center[1],
                "radius_m": spec.zone_radius_m,
            },
        )
        pet.zone_id = zone["id"]

    config = api.expect(200, "GET", f"/api/v1/devices/{pet.id}/config")
    if config["tracking_mode"] != "normal":
        api.expect(200, "PATCH", f"/api/v1/devices/{pet.id}/config", body={"tracking_mode": "normal"})
    pet.mode = "normal"
    pet.lost = False
    status, latest = api.request("GET", f"/api/v1/devices/{pet.id}/latest")
    if status == 200:
        point = latest["telemetry"]
        pet.last_fix = {key: point[key] for key in ("latitude", "longitude", "recorded_at")}
    return pet, reused


def setup(base_url):
    anon = Api(base_url)
    health = anon.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected /health payload: {health}")
    owners = []
    for spec in OWNERS:
        owner, action = sign_in_owner(anon, spec)
        listed = owner.api.expect(200, "GET", "/api/v1/devices")["devices"]
        existing = {device["hardware_id"]: device for device in listed}
        notes = []
        for pet_spec in spec.pets:
            pet, reused = ensure_pet(owner, pet_spec, existing)
            owner.pets.append(pet)
            notes.append(f"{pet_spec.name} ({'reused' if reused else 'created'})")
        owners.append(owner)
        handle = spec.handle if spec.handle is not None else "no handle"
        log(f"  {spec.display_name:<10} {action:<10} {handle:<10} {', '.join(notes)}")
    load_published(owners)
    return owners


def ensure_admin(base_url, strict):
    """Create (or sign in to) the demo platform admin through the development
    sign-in and check that the API made it one. The role comes only from
    ADMIN_EMAILS (never from the request): with `strict` (--verify) a plain
    owner fails the run, otherwise it is a warning."""
    anon = Api(base_url)
    payload = dev_session(anon, ADMIN_EMAIL, ADMIN_DISPLAY_NAME)
    action = "signed in"
    role = payload["owner"].get("role")
    admin = Api(base_url, payload["session_token"])
    if role != "admin":
        message = (
            f"{ADMIN_EMAIL} is a regular owner (role={role!r}): restart the API with "
            f"ADMIN_EMAILS={ADMIN_EMAIL} to promote it, then open /admin"
        )
        check(not strict, message)
        log(f"  warning: {message}")
        return
    status, overview = admin.request("GET", "/api/v1/admin/overview")
    check(status == 200, f"GET /api/v1/admin/overview as {ADMIN_EMAIL}: expected HTTP 200, got {status}: {overview}")
    log(
        f"  {ADMIN_DISPLAY_NAME:<10} {action:<10} role=admin  /admin sees "
        f"{overview['owners_total']} owners, {overview['devices_total']} collars"
    )


def load_published(owners):
    """Read what the community map shows for every demo pet before the
    first tick (earlier runs may have published them), checking it agrees
    with the model."""
    lists = {owner.id: community_list(owner) for owner in owners[:2]}
    for owner in owners:
        viewer = owners[0] if owner is not owners[0] else owners[1]
        listed = lists[viewer.id]
        for pet in owner.pets:
            pet.frames = []
            key = published_key(pet, pet.last_fix)
            item = listed.get(pet.id)
            where = f"{viewer.spec.display_name} -> {pet.spec.name} (before the first tick)"
            if key is None:
                check(item is None, f"{where}: the pet must not be on the community map: {item}")
                pet.published = None
                continue
            check(item is not None, f"{where}: the pet has a fix and must be on the community map")
            pet.published = {"key": key, "point": {**pet.last_fix, "recorded_at": item["recorded_at"]}}
            check_projection(item, pet, where)


def last_recorded_at(owners):
    """Newest stored fix of any demo pet, so new fixes always come after it."""
    newest = None
    for owner in owners:
        for pet in owner.pets:
            if pet.last_fix:
                recorded = parse_utc(pet.last_fix["recorded_at"])
                newest = recorded if newest is None or recorded > newest else newest
    return newest


def sharing_label(spec):
    if spec.map_visibility == "private":
        return "private"
    label = spec.map_visibility.replace("_", " ")
    return f"{label}, {'~150 m' if spec.approximate_location else 'exact'}"


def print_banner(base_url, verify, with_admin=False):
    log("internet-of-dogs community demo")
    log("=" * 74)
    log(f"Open {base_url.rstrip('/')}/app and pick any demo owner (one-click demo login, DEMO_MODE=true).")
    log("Demo accounts have no password; the simulator seeds them through POST /api/v1/auth/dev-session.")
    log("")
    log(f"  {'Email':<22} {'Name':<10} {'Handle':<7} Pets")
    for spec in OWNERS:
        pets = ", ".join(f"{pet.name} ({sharing_label(pet)})" for pet in spec.pets)
        log(f"  {spec.email:<22} {spec.display_name:<10} {spec.handle or '-':<7} {pets}")
    log("")
    log("Start the API with DEMO_MODE=true DEV_AUTH_ENABLED=true (local demo only): DEV_AUTH_ENABLED")
    log("lets this simulator seed the accounts, DEMO_MODE adds one-click demo logins and the user switcher.")
    if with_admin:
        log(
            f"Admin demo login: {ADMIN_EMAIL} (start with DEMO_MODE=true DEV_AUTH_ENABLED=true "
            f"ADMIN_EMAILS={ADMIN_EMAIL} and open {base_url.rstrip('/')}/admin)"
        )
    if verify:
        log("Mode: --verify (bounded run with assertions)")
    log("=" * 74)


# Simulation -------------------------------------------------------------------------


class Schedule:
    """Which pets are lost at a tick."""

    def __init__(self, lost_at, found_at, cycle):
        self.lost_at = lost_at
        self.found_at = found_at
        self.cycle = cycle
        # Lola goes missing a little after Coco is found, when the cycle has room.
        self.lola = (found_at + 5, found_at + 11) if cycle and cycle >= found_at + 12 else None

    def phase(self, tick):
        return tick % self.cycle if self.cycle else tick

    def is_lost(self, hardware_id, tick):
        phase = self.phase(tick)
        if hardware_id == COCO:
            return self.lost_at <= phase < self.found_at
        if hardware_id == LOLA and self.lola:
            return self.lola[0] <= phase < self.lola[1]
        return False


def set_lost(pet, lost):
    """Report the pet lost (POST .../lost) or found (DELETE .../lost)."""
    path = f"/api/v1/devices/{pet.id}/lost"
    if lost:
        device = pet.owner.api.expect(200, "POST", path, body={})
        check(
            device["is_lost"] is True and device["config"]["tracking_mode"] == "live",
            f"{pet.spec.name}: POST /lost must mark the pet lost and switch it to live: {device}",
        )
    else:
        device = pet.owner.api.expect(200, "DELETE", path)
        check(
            device["is_lost"] is False and device["config"]["tracking_mode"] == "normal",
            f"{pet.spec.name}: DELETE /lost must clear the report and switch it back to normal: {device}",
        )
    pet.lost = lost
    pet.mode = device["config"]["tracking_mode"]
    pet.lost_for = 0
    note_change(pet)


def upload(pet, recorded_at, tick):
    lat, lng = position(pet.spec, tick, pet.lost_for)
    walking = pet.spec.route != "indoor"
    body = {
        "device_id": pet.id,
        "recorded_at": iso(recorded_at),
        "latitude": lat,
        "longitude": lng,
        "altitude_m": 25.0,
        "accuracy_m": 5.0 if walking else 12.0,
        "speed_mps": (2.4 if pet.lost_for else 1.3) if walking else 0.0,
        # Drains slowly and recharges; never low enough to raise battery alerts.
        "battery_pct": 60 + (pet.spec.battery - 60 - tick // 6) % 36,
        "signal_rssi": -68 - (tick % 9),
    }
    api = pet.owner.api
    status, payload = api.request("POST", "/api/v1/telemetry", body=body, token=pet.token)
    check(status == 201, f"{pet.spec.name}: upload at {body['recorded_at']} returned HTTP {status}: {payload}")
    pet.last_fix = {"latitude": lat, "longitude": lng, "recorded_at": body["recorded_at"]}
    pet.fixes += 1
    note_upload(pet)
    return payload


def run_tick(owners, schedule, tick, recorded_at):
    events = []
    for owner in owners:
        for pet in owner.pets:
            lost = schedule.is_lost(pet.spec.hardware_id, tick)
            if lost and not pet.lost:
                set_lost(pet, True)
                events.append(f"{pet.spec.name} is reported LOST")
            elif not lost and pet.lost:
                set_lost(pet, False)
                events.append(f"{pet.spec.name} was found")
            if lost:
                pet.lost_for += 1
            result = upload(pet, recorded_at, tick)
            for alert in result.get("alerts_triggered", []):
                events.append(f"{pet.spec.name}: {alert['alert_type']}")
    return events


def reset_lost(owners):
    """Best effort: leave no demo pet reported lost (or in live mode)."""
    for owner in owners:
        for pet in owner.pets:
            if pet.lost:
                try:
                    set_lost(pet, False)
                except CheckFailed as error:
                    log(f"warning: could not mark {pet.spec.name} as found: {error}")


# Verification -------------------------------------------------------------------------


def all_pets(owners):
    return [pet for owner in owners for pet in owner.pets]


def visible_to_others(pet):
    if pet.spec.map_visibility == "community":
        return bool(pet.last_fix)
    return pet.spec.map_visibility == "lost_only" and pet.lost and bool(pet.last_fix)


def check_public_fields(item, where):
    keys = set(item)
    leaked = sorted(keys & FORBIDDEN_FIELDS)
    check(not leaked, f"{where}: a community pet leaked {leaked}: {item}")
    check(keys == COMMUNITY_PET_KEYS, f"{where}: unexpected community pet fields {sorted(keys)}: {item}")


def community_list(owner, query=None):
    query = {"limit": "500", **(query or {})}
    pets = owner.api.expect(200, "GET", "/api/v1/community/pets", query=query)["pets"]
    where = f"{owner.spec.display_name}: GET /api/v1/community/pets?{urllib.parse.urlencode(query)}"
    for item in pets:
        check_public_fields(item, where)
    ids = [item["pet_id"] for item in pets]
    check(len(ids) == len(set(ids)), f"{where}: a pet is listed twice: {ids}")
    return {item["pet_id"]: item for item in pets}


def check_frame_projection(item, pet, expected, where):
    """`item` (a community pet) matches the expected published state."""
    point = expected["point"]
    real = (pet.last_fix["latitude"], pet.last_fix["longitude"])
    published = (point["latitude"], point["longitude"])
    reported = (item["latitude"], item["longitude"])
    check(
        item["recorded_at"] == point["recorded_at"],
        f"{where}: recorded_at {item['recorded_at']} != {point['recorded_at']}, the fix that last changed "
        f"what the map shows (newest fix {pet.last_fix.get('recorded_at')})",
    )
    check(
        item["name"] == pet.spec.name and item["owner_handle"] == pet.owner.spec.handle,
        f"{where}: expected name {pet.spec.name!r} and owner_handle {pet.owner.spec.handle!r}: {item}",
    )
    if expected["lost"]:
        check(
            item["is_lost"] is True and item["status"] == "lost",
            f"{where}: a pet reported lost must be lost: {item}",
        )
    else:
        check(
            item["is_lost"] is False and item["status"] == "community",
            f"{where}: a pet that is not reported lost must not be lost: {item}",
        )
    if expected["exact"]:
        distance = haversine_m(published, reported)
        check(
            item["is_approximate"] is False and item["approximate_radius_m"] is None,
            f"{where}: expected an exact position: {item}",
        )
        check(
            distance <= EXACT_TOLERANCE_M,
            f"{where}: exact position is {distance:.2f} m from the published fix {published}: {reported}",
        )
    else:
        distance = haversine_m(real, reported)
        check(
            item["is_approximate"] is True and item["approximate_radius_m"] == APPROXIMATE_RADIUS_M,
            f"{where}: expected an approximate position with approximate_radius_m=150: {item}",
        )
        check(
            community_cell(*reported) == community_cell(*published),
            f"{where}: the anchor {reported} is not in the published fix's 150 m cell {community_cell(*published)}",
        )
        check(
            distance <= APPROXIMATE_TOLERANCE_M,
            f"{where}: approximate position is {distance:.1f} m from the real fix (max {APPROXIMATE_TOLERANCE_M:.0f})",
        )
    return haversine_m(real, reported)


def check_projection(item, pet, where):
    check(pet.published is not None, f"{where}: the pet must not be on the community map: {item}")
    return check_frame_projection(item, pet, expected_frame(pet), where)


def verify_devices(owners):
    log("check: every owner lists only their own two demo devices")
    ids_by_owner = {owner.id: {pet.id for pet in owner.pets} for owner in owners}
    for owner in owners:
        listed = owner.api.expect(200, "GET", "/api/v1/devices")["devices"]
        ids = {device["id"] for device in listed}
        hardware = sorted(device["hardware_id"] for device in listed)
        foreign = [
            device["hardware_id"]
            for device in listed
            if any(device["id"] in pet_ids for other, pet_ids in ids_by_owner.items() if other != owner.id)
        ]
        check(not foreign, f"{owner.spec.display_name} can see other owners' devices: {foreign}")
        check(
            ids == ids_by_owner[owner.id] and len(listed) == 2,
            f"{owner.spec.display_name} must list exactly their 2 demo devices, got {hardware}",
        )
        log(f"  ok  {owner.spec.display_name:<10} {', '.join(hardware)}")
    sofia, mateo = owners[0], owners[1]
    rocky = mateo.pets[0]
    sofia.api.expect(404, "GET", f"/api/v1/devices/{rocky.id}")
    sofia.api.expect(404, "POST", f"/api/v1/devices/{rocky.id}/lost", body={})
    sofia.api.expect(404, "DELETE", f"/api/v1/devices/{rocky.id}/lost")
    log("  ok  another owner's device answers 404, including POST/DELETE .../lost (Sofía -> Rocky)")


def verify_community(owners, label):
    log(f"check: community map as seen by each owner ({label})")
    pets = all_pets(owners)
    demo_ids = {pet.id: pet for pet in pets}
    for viewer in owners:
        listed = community_list(viewer)
        seen = {pet_id for pet_id in listed if pet_id in demo_ids}
        expected = {pet.id for pet in pets if pet.owner is not viewer and visible_to_others(pet)}
        names = lambda ids: sorted(demo_ids[i].spec.name for i in ids)  # noqa: E731
        check(
            seen == expected,
            f"{viewer.spec.display_name} sees {names(seen)} among the demo pets, expected {names(expected)}",
        )
        own = [pet.spec.name for pet in viewer.pets if pet.id in listed]
        check(not own, f"{viewer.spec.display_name} sees their own pets on the community map: {own}")
        for pet_id in seen:
            check_projection(listed[pet_id], demo_ids[pet_id], f"{viewer.spec.display_name} -> {demo_ids[pet_id].spec.name}")
        log(f"  ok  {viewer.spec.display_name:<10} sees {', '.join(names(seen))}")


def verify_sofia_view(owners, label, lost=()):
    """The spec's headline check, from Sofía's account."""
    sofia = owners[0]
    by_name = {pet.spec.name: pet for pet in all_pets(owners)}
    listed = community_list(sofia)
    visible = {name for name, pet in by_name.items() if pet.id in listed}
    must = {"Rocky", "Nina", "Coco", "Max", "Toby", "Kira"}
    must_not = {"Luna", "Milo", "Simón", "Lola"}
    check(must <= visible, f"Sofía ({label}) must see {sorted(must)}, sees {sorted(visible)}")
    check(not (must_not & visible), f"Sofía ({label}) must not see {sorted(must_not & visible)}")
    details = []
    for name in sorted(must):
        pet = by_name[name]
        distance = check_projection(listed[pet.id], pet, f"Sofía -> {name}")
        item = listed[pet.id]
        kind = "LOST exact" if item["is_lost"] else ("~150 m" if item["is_approximate"] else "exact")
        owner = item["owner_handle"] or "no handle"
        details.append(f"{name} [{owner}] {kind} ({distance:.0f} m)")
    log(f"  ok  Sofía sees {len(must)} pets: {', '.join(details)}")
    log("  ok  Sofía does not see Luna/Milo (own), Simón (private) or Lola (lost only, not reported lost)")
    return listed


def verify_lost(owners):
    log("check: Coco is reported lost")
    sofia = owners[0]
    coco = next(pet for pet in all_pets(owners) if pet.spec.hardware_id == COCO)
    listed = verify_sofia_view(owners, "Coco lost")
    item = listed[coco.id]
    check(
        item["is_lost"] is True
        and item["status"] == "lost"
        and item["is_approximate"] is False
        and item["approximate_radius_m"] is None
        and (item["latitude"], item["longitude"]) == (coco.last_fix["latitude"], coco.last_fix["longitude"])
        and item["recorded_at"] == coco.last_fix["recorded_at"],
        f"Sofía must see Coco lost at its exact newest fix {coco.last_fix}: {item}",
    )
    log(f"  ok  Coco: is_lost=true status=lost exact {item['latitude']}, {item['longitude']}")
    lost = community_list(sofia, {"lost_only": "true"})
    for pet_id, entry in lost.items():
        check(entry["is_lost"] is True, f"?lost_only=true returned a pet that is not lost: {entry}")
    demo_ids = {pet.id: pet.spec.name for pet in all_pets(owners)}
    lost_demo = sorted(demo_ids[pet_id] for pet_id in lost if pet_id in demo_ids)
    check(lost_demo == ["Coco"], f"?lost_only=true must list only Coco among the demo pets, got {lost_demo}")
    others = len(lost) - len(lost_demo)
    suffix = f" (plus {others} lost pet(s) of non-demo owners)" if others else ""
    log(f"  ok  ?lost_only=true lists only Coco{suffix}")


def verify_found(owners):
    log("check: Coco was found")
    coco = next(pet for pet in all_pets(owners) if pet.spec.hardware_id == COCO)
    listed = verify_sofia_view(owners, "Coco found")
    item = listed[coco.id]
    check(
        item["is_lost"] is False and item["status"] == "community" and item["is_approximate"] is True,
        f"Sofía must see Coco approximate and not lost once found: {item}",
    )
    device = coco.owner.api.expect(200, "GET", f"/api/v1/devices/{coco.id}")
    check(
        device["is_lost"] is False and device["lost_since"] is None and device["config"]["tracking_mode"] == "normal",
        f"a found pet must not be lost and must be back in normal mode: {device}",
    )
    lost = community_list(owners[0], {"lost_only": "true"})
    check(coco.id not in lost, "?lost_only=true must not list Coco once found")
    log("  ok  Coco: is_lost=false, approximate again, tracking_mode=normal, not in ?lost_only=true")


def verify_frames(owners, observer, listener):
    """Every community frame the observer received since it connected,
    against the frames predicted from each pet's published state."""
    log(f"check: {observer.spec.display_name}'s /api/v1/ws carried one community frame per published change")
    time.sleep(WS_SETTLE_SECONDS)
    listener.send_text("ping")
    messages = listener.collect_until(lambda m: m.get("type") == "pong")[:-1]
    own_ids = {pet.id for pet in observer.pets}
    demo = {pet.id: pet for pet in all_pets(owners) if pet.owner is not observer}
    received = {pet_id: [] for pet_id in demo}
    for message in messages:
        kind = message.get("type")
        if kind in COMMUNITY_EVENTS:
            pet_id = message["pet"]["pet_id"] if kind == "community_pet_updated" else message["pet_id"]
            check(pet_id not in own_ids, f"{observer.spec.display_name} received a community frame about their own pet: {message}")
            if kind == "community_pet_updated":
                check_public_fields(message["pet"], f"{kind} frame")
            if pet_id in received:
                received[pet_id].append(message)
        else:
            check(
                event_device_id(message) in own_ids,
                f"{observer.spec.display_name} received another owner's private event: {message}",
            )
    total = 0
    for pet_id, pet in demo.items():
        frames = received[pet_id]
        expected = pet.frames
        name = pet.spec.name
        got = [
            (m["type"].replace("community_pet_", ""), m["pet"]["recorded_at"] if "pet" in m else None)
            for m in frames
        ]
        want = [
            (e["type"].replace("community_pet_", ""), e["point"]["recorded_at"] if "point" in e else None)
            for e in expected
        ]
        check(
            len(frames) == len(expected) and [m["type"] for m in frames] == [e["type"] for e in expected],
            f"{name}: expected {len(expected)} community frame(s) {want}, got {len(frames)} {got}",
        )
        previous = None
        for index, (message, entry) in enumerate(zip(frames, expected)):
            if entry["type"] != "community_pet_updated":
                previous = None
                continue
            item = message["pet"]
            check_frame_projection_at(item, pet, entry, f"{name} frame {index}")
            shown = (item["latitude"], item["longitude"], item["is_lost"], item["is_approximate"])
            check(
                item["is_lost"] or shown != previous,
                f"{name} frame {index}: duplicate frame for an unchanged published state {shown}",
            )
            previous = shown
        total += len(frames)
    kira = next(pet for pet in demo.values() if pet.spec.hardware_id == KIRA)
    kira_frames = len(received[kira.id])
    check(
        kira_frames <= 1,
        f"Kira stayed in one 150 m cell for {kira.fixes} fixes but produced {kira_frames} community frames",
    )
    log(
        f"  ok  {total} community frames for {len(demo)} pets over {sum(p.fixes for p in demo.values())} fixes, "
        f"all predicted, no duplicates; Kira (napping in one cell): {kira_frames} frame(s) for {kira.fixes} fixes"
    )


def check_frame_projection_at(item, pet, entry, where):
    """Like check_frame_projection, against the fix the frame published
    rather than the pet's newest fix."""
    snapshot = pet.last_fix
    try:
        pet.last_fix = entry["point"]
        check_frame_projection(item, pet, entry, where)
    finally:
        pet.last_fix = snapshot


def verify_demo_accounts(base_url, with_admin=False):
    anon = Api(base_url)
    status, payload = anon.request("GET", "/api/v1/auth/demo-accounts")
    if status == 404:
        log("  ok  GET /api/v1/auth/demo-accounts -> 404 (DEMO_MODE is off)")
        return
    check(status == 200, f"GET /api/v1/auth/demo-accounts: expected 200 or 404, got {status}: {payload}")
    check(payload.get("demo_mode") is True, f"unexpected demo-accounts payload: {payload}")
    accounts = {account["email"]: account for account in payload["accounts"]}
    for account in payload["accounts"]:
        check(
            set(account) == {"email", "display_name", "pet_count", "role"},
            f"a demo account must carry only email, display_name, pet_count and role: {account}",
        )
        check(account["role"] in ("owner", "admin"), f"unexpected demo account role: {account}")
        check(account["email"].endswith("@demo.local"), f"a non-demo account is listed: {account}")
    for spec in OWNERS:
        account = accounts.get(spec.email)
        check(
            account is not None and account["display_name"] == spec.display_name and account["pet_count"] == 2,
            f"demo-accounts must list {spec.email} with 2 pets: {account}",
        )
    if with_admin:
        admin = accounts.get(ADMIN_EMAIL)
        check(
            admin is not None and admin["role"] == "admin" and admin["pet_count"] == 0,
            f"demo-accounts must list {ADMIN_EMAIL} with role admin and no pets: {admin}",
        )
    names = [account["display_name"] for account in payload["accounts"]]
    demo_order = [name for name in names if name in {spec.display_name for spec in OWNERS}]
    check(
        demo_order == ["Camila", "Lucas", "Mateo", "Sofía", "Valentina"],
        f"demo-accounts must be ordered by display name, got {names}",
    )
    others = [name for name in names if name not in demo_order]
    also = f"; also listed: {', '.join(others)}" if others else ""
    log(f"  ok  GET /api/v1/auth/demo-accounts (DEMO_MODE on): {', '.join(demo_order)}, 2 pets each{also}, no secrets")
    if with_admin:
        log(f"  ok  {ADMIN_EMAIL} is listed with role admin and no pets")


def verify_handles(owners):
    log("check: community handles")
    for owner in owners:
        me = owner.api.expect(200, "GET", "/api/v1/auth/me")["owner"]
        check(
            me["community_handle"] == owner.spec.handle,
            f"{owner.spec.email}: community_handle {me['community_handle']!r} != {owner.spec.handle!r}",
        )
    named = ", ".join(f"{o.spec.display_name}={o.spec.handle!r}" for o in owners)
    log(f"  ok  {named} (None: pets shown by name only)")


# Main --------------------------------------------------------------------------------


def run(args):
    print_banner(args.base_url, args.verify, args.with_admin)
    log("Setting up demo owners and collars...")
    owners = setup(args.base_url)
    if args.with_admin:
        ensure_admin(args.base_url, strict=args.verify)
    newest = last_recorded_at(owners)
    schedule = Schedule(args.lost_at, args.found_at, 0 if args.verify else args.cycle)
    ticks = args.ticks
    listener = None
    if args.verify:
        verify_demo_accounts(args.base_url, args.with_admin)
        verify_handles(owners)
        verify_devices(owners)
        observer = owners[0]
        listener = open_listener(args.base_url, "/api/v1/ws", observer.api.token)
        log(f"  ok  {observer.spec.display_name} is watching /api/v1/ws")

    log(f"Simulating {'until Ctrl+C' if ticks == 0 else f'{ticks} ticks'} every {args.interval:g} s...")
    previous = newest
    tick = 0
    failures = 0
    try:
        while ticks == 0 or tick < ticks:
            now = datetime.now(timezone.utc).replace(microsecond=0)
            recorded_at = now if previous is None or now > previous else previous + timedelta(seconds=1)
            try:
                events = run_tick(owners, schedule, tick, recorded_at)
                failures = 0
            except CheckFailed as error:
                if args.verify:
                    raise
                failures += 1
                log(f"warning: tick {tick}: {error}")
                if failures >= 3:
                    log("Re-running the setup (tokens rotated, devices deleted, or the API restarted?)")
                    try:
                        owners = setup(args.base_url)
                        failures = 0
                    except CheckFailed as setup_error:
                        log(f"warning: setup failed: {setup_error}")
                time.sleep(max(args.interval, 1.0))
                tick += 1
                continue
            previous = recorded_at
            suffix = f"  {'; '.join(events)}" if events else ""
            log(f"tick {tick:>4}  {iso(recorded_at)}  {len(all_pets(owners))} fixes{suffix}")

            if args.verify and tick == args.lost_at - 1:
                verify_sofia_view(owners, "nobody reported lost")
                verify_community(owners, "nobody reported lost")
            if args.verify and tick == args.lost_at:
                verify_lost(owners)
                verify_community(owners, "Coco lost")
            if args.verify and tick == args.found_at:
                verify_found(owners)
                verify_community(owners, "Coco found")

            tick += 1
            if args.interval > 0 and (ticks == 0 or tick < ticks):
                time.sleep(args.interval)
        if listener is not None:
            verify_frames(owners, owners[0], listener)
    except KeyboardInterrupt:
        log("\nStopping...")
    finally:
        if listener is not None:
            listener.close()
        reset_lost(owners)

    if args.verify:
        log(f"\nPASS: community map verified for {len(owners)} owners and {len(all_pets(owners))} pets")
    else:
        log(f"\nDone after {tick} tick(s). Demo pets were left found, in normal tracking mode.")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__.splitlines()[0],
        epilog="Demo accounts have no password: start the API with DEMO_MODE=true DEV_AUTH_ENABLED=true "
        "(local demo only) so the simulator can seed them through POST /api/v1/auth/dev-session.",
    )
    parser.add_argument("--base-url", default="http://localhost:8080")
    parser.add_argument(
        "--interval",
        type=float,
        default=None,
        help="seconds between ticks (default: 2.0, or 0 with --verify)",
    )
    parser.add_argument("--ticks", type=int, default=None, help="number of ticks; 0 runs until Ctrl+C (default: 0)")
    parser.add_argument("--lost-at", type=int, default=5, help="tick at which Coco is reported lost (default: 5)")
    parser.add_argument("--found-at", type=int, default=15, help="tick at which Coco is found (default: 15)")
    parser.add_argument(
        "--cycle",
        type=int,
        default=30,
        help="repeat the lost/found story every N ticks, 0 to run it once (default: 30; ignored by --verify)",
    )
    parser.add_argument(
        "--with-admin",
        action="store_true",
        help=f"also seed the platform admin {ADMIN_EMAIL} for /admin (the API must list it in ADMIN_EMAILS)",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="run --found-at + 2 ticks (or --ticks) and assert tenant isolation, the community map rules "
        "and the community WebSocket frames",
    )
    args = parser.parse_args()
    if args.interval is None:
        args.interval = 0.0 if args.verify else 2.0
    if args.interval < 0:
        parser.error("--interval must not be negative")
    if not 1 <= args.lost_at < args.found_at:
        parser.error("--lost-at must be at least 1 and lower than --found-at")
    if args.cycle and args.cycle <= args.found_at:
        parser.error("--cycle must be greater than --found-at (or 0)")
    if args.ticks is None:
        args.ticks = args.found_at + 2 if args.verify else 0
    if args.ticks < 0:
        parser.error("--ticks must not be negative")
    if args.verify and args.ticks < args.lost_at + 1:
        parser.error(f"--verify needs at least --lost-at + 1 = {args.lost_at + 1} ticks")
    sys.stdout.reconfigure(line_buffering=True)
    try:
        run(args)
    except CheckFailed as failure:
        print(f"\nFAIL: {failure}", file=sys.stderr)
        sys.exit(1)
    except KeyboardInterrupt:
        print("\nInterrupted during setup.", file=sys.stderr)
        sys.exit(130)


if __name__ == "__main__":
    main()
