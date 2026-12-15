#!/usr/bin/env python3
"""Multi-user live simulator for the pet-tracker community map.

Seeds five demo owners in Buenos Aires, each with two pets, and keeps their
collars reporting so the web map shows several owners' pets moving at once:

    Owner      Email                  Pet     Sharing
    Sofía      sofia@demo.local       Luna    community, ~150 m   (Bosques de Palermo)
                                      Milo    private             (indoor cat, Palermo Soho)
    Mateo      mateo@demo.local       Rocky   community, exact    (Recoleta)
                                      Nina    community, ~150 m   (Plaza Francia)
    Valentina  valentina@demo.local   Coco    community, ~150 m   (Parque Las Heras; gets lost)
                                      Lola    lost only, ~150 m   (Alto Palermo)
    Lucas      lucas@demo.local       Max     community, exact    (Puerto Madero)
                                      Toby    community, ~150 m   (Reserva Ecológica)
    Camila     camila@demo.local      Kira    community, ~150 m   (Parque Centenario)
                                      Simón   private             (Caballito)

Every demo account uses the documented LOCAL DEMO password
"demo-pet-tracker". Never reuse it anywhere real. Start the API with
DEMO_MODE=true to get one-click demo logins and the "Switch user" picker in
the web map; the simulator itself works with or without it.

Setup is idempotent: each owner is registered (or logged in if the email is
taken), existing demo-* collars are reused with a freshly rotated token (or
created), the sharing settings and one safe zone per pet are enforced, and
every pet starts in "normal" tracking mode.

Then, once per tick, every pet uploads one GPS fix. Coco switches to "live"
(Lost Pet) mode at tick --lost-at, wanders out of its safe zone, and is found
again (back to "normal") at tick --found-at. In continuous mode the story
repeats every --cycle ticks, and Lola (lost only) also goes missing for a
while, so whoever watches the map sees her appear and disappear.

With --verify it runs a bounded scenario (8 ticks, no delay unless
--interval is given) and checks, as each owner:

1. GET /api/v1/devices lists exactly that owner's two demo pets.
2. GET /api/v1/community/pets shows other owners' "community" pets and
   "lost_only" pets only while lost, never their own or "private" pets.
3. Approximate pets are within 160 m of the real fix with
   approximate_radius_m=150; exact pets report the real fix.
4. Once Coco is lost: is_lost, status "lost", exact position, and
   ?lost_only=true lists Coco alone among the demo pets.
5. No community pet carries a private field.

Uses only the Python 3 standard library. Exits 0 when every check passes and
1 on the first failure.

    python3 scripts/simulate_community.py                     # run until Ctrl+C
    python3 scripts/simulate_community.py --interval 0 --verify
    python3 scripts/simulate_community.py --base-url http://localhost:18082 --ticks 60
"""

import argparse
import json
import math
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone

DEMO_PASSWORD = "demo-pet-tracker"
METRES_PER_DEGREE = 111_320.0
APPROXIMATE_RADIUS_M = 150
# The server's approximation stays within ~146 m; this leaves room for rounding.
APPROXIMATE_TOLERANCE_M = 160.0
EXACT_TOLERANCE_M = 1.0
VERIFY_TICKS = 8

COMMUNITY_PET_KEYS = {
    "pet_id",
    "name",
    "owner_display_name",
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
    "signal_rssi",
    "device_token",
    "owner_id",
}


class CheckFailed(Exception):
    """Raised when an expectation about the API is not met."""


def check(condition, message):
    if not condition:
        raise CheckFailed(message)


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


@dataclass
class OwnerSpec:
    email: str
    display_name: str
    pets: list


OWNERS = [
    OwnerSpec(
        "sofia@demo.local",
        "Sofía",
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
        [
            PetSpec("Kira", "demo-kira", "community", True, (-34.6065, -58.4355), "Parque Centenario",
                    radius_m=150, period=24, phase=1.9, zone_name="Parque Centenario", zone_radius_m=280,
                    battery=86),
            PetSpec("Simón", "demo-simon", "private", True, (-34.6185, -58.4420), "Caballito",
                    route="indoor", zone_name="Home", zone_radius_m=60, battery=69),
        ],
    ),
]

# Pets whose owners put them in Live (Lost Pet) mode during the scenario.
COCO = "demo-coco"
LOLA = "demo-lola"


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


def position(spec, tick, lost_for):
    """Where a pet is at a tick. `lost_for` counts ticks spent lost (0 when
    not lost): a lost pet wanders away from its safe zone."""
    if spec.route == "indoor":
        angle = tick * 1.7 + spec.phase
        return offset(spec.center, 4 * math.sin(angle), 4 * math.cos(angle * 0.7))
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
    lost_for: int = 0
    last_fix: dict = field(default_factory=dict)


@dataclass
class Owner:
    spec: OwnerSpec
    api: Api
    id: str = ""
    pets: list = field(default_factory=list)


def log(message):
    print(message, flush=True)


def login_owner(anon, spec):
    """Register the demo owner, or log in when the email is taken."""
    body = {"email": spec.email, "password": DEMO_PASSWORD, "display_name": spec.display_name}
    status, payload = anon.request("POST", "/api/v1/auth/register", body=body)
    if status == 409:
        status, payload = anon.request(
            "POST", "/api/v1/auth/login", body={"email": spec.email, "password": DEMO_PASSWORD}
        )
        check(
            status == 200,
            f"{spec.email} exists but the demo password does not work (HTTP {status}: {payload}). "
            "Delete that account or reset the database (docker compose down -v) to re-seed it.",
        )
        action = "logged in"
    else:
        check(status == 201, f"register {spec.email}: expected HTTP 201, got {status}: {payload}")
        action = "registered"
    token = payload["session_token"]
    owner = Owner(spec=spec, api=Api(anon.base_url, token), id=payload["owner"]["id"])
    return owner, action


def ensure_pet(owner, spec, existing):
    """Reuse (rotating its token) or create a demo collar, then enforce its
    sharing settings, safe zone and normal tracking mode."""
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
    return pet, reused


def setup(base_url):
    anon = Api(base_url)
    health = anon.expect(200, "GET", "/health")
    check(health.get("status") == "ok", f"unexpected /health payload: {health}")
    owners = []
    for spec in OWNERS:
        owner, action = login_owner(anon, spec)
        listed = owner.api.expect(200, "GET", "/api/v1/devices")["devices"]
        existing = {device["hardware_id"]: device for device in listed}
        notes = []
        for pet_spec in spec.pets:
            pet, reused = ensure_pet(owner, pet_spec, existing)
            owner.pets.append(pet)
            notes.append(f"{pet_spec.name} ({'reused' if reused else 'created'})")
        owners.append(owner)
        log(f"  {spec.display_name:<10} {action:<10} {', '.join(notes)}")
    return owners


def last_recorded_at(owners):
    """Newest stored fix of any demo pet, so new fixes always come after it."""
    newest = None
    for owner in owners:
        for pet in owner.pets:
            status, payload = owner.api.request("GET", f"/api/v1/devices/{pet.id}/latest")
            if status == 200:
                recorded = parse_utc(payload["telemetry"]["recorded_at"])
                newest = recorded if newest is None or recorded > newest else newest
    return newest


def sharing_label(spec):
    if spec.map_visibility == "private":
        return "private"
    label = spec.map_visibility.replace("_", " ")
    return f"{label}, {'~150 m' if spec.approximate_location else 'exact'}"


def print_banner(base_url, verify):
    log("pet-tracker community demo")
    log("=" * 74)
    log(f"Open {base_url.rstrip('/')}/ and sign in as any demo owner.")
    log(f"Password for every demo account (local demo only): {DEMO_PASSWORD}")
    log("")
    log(f"  {'Login':<22} {'Name':<10} Pets")
    for spec in OWNERS:
        pets = ", ".join(f"{pet.name} ({sharing_label(pet)})" for pet in spec.pets)
        log(f"  {spec.email:<22} {spec.display_name:<10} {pets}")
    log("")
    log("Tip: start the API with DEMO_MODE=true for one-click demo logins and the user switcher.")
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


def set_mode(pet, mode):
    pet.owner.api.expect(200, "PATCH", f"/api/v1/devices/{pet.id}/config", body={"tracking_mode": mode})
    pet.mode = mode
    pet.lost_for = 0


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
    return payload


def run_tick(owners, schedule, tick, recorded_at):
    events = []
    for owner in owners:
        for pet in owner.pets:
            lost = schedule.is_lost(pet.spec.hardware_id, tick)
            if lost and pet.mode != "live":
                set_mode(pet, "live")
                events.append(f"{pet.spec.name} is LOST (Live mode)")
            elif not lost and pet.mode == "live":
                set_mode(pet, "normal")
                events.append(f"{pet.spec.name} was found (Normal mode)")
            if lost:
                pet.lost_for += 1
            result = upload(pet, recorded_at, tick)
            for alert in result.get("alerts_triggered", []):
                events.append(f"{pet.spec.name}: {alert['alert_type']}")
    return events


def reset_modes(owners):
    """Best effort: leave no demo pet stuck in Live mode."""
    for owner in owners:
        for pet in owner.pets:
            if pet.mode == "live":
                try:
                    set_mode(pet, "normal")
                except CheckFailed as error:
                    log(f"warning: could not reset {pet.spec.name} to normal mode: {error}")


# Verification -------------------------------------------------------------------------


def all_pets(owners):
    return [pet for owner in owners for pet in owner.pets]


def visible_to_others(pet):
    if pet.spec.map_visibility == "community":
        return True
    return pet.spec.map_visibility == "lost_only" and pet.mode == "live"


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


def check_projection(item, pet, where):
    real = (pet.last_fix["latitude"], pet.last_fix["longitude"])
    reported = (item["latitude"], item["longitude"])
    distance = haversine_m(real, reported)
    check(
        item["recorded_at"] == pet.last_fix["recorded_at"],
        f"{where}: recorded_at {item['recorded_at']} != last fix {pet.last_fix['recorded_at']}",
    )
    check(
        item["name"] == pet.spec.name and item["owner_display_name"] == pet.owner.spec.display_name,
        f"{where}: unexpected name or owner: {item}",
    )
    lost = pet.mode == "live"
    if lost:
        check(
            item["is_lost"] is True and item["status"] == "lost",
            f"{where}: a pet in Live mode must be lost: {item}",
        )
    else:
        check(
            item["is_lost"] is False and item["status"] == "community",
            f"{where}: a pet in Normal mode must not be lost: {item}",
        )
    if pet.spec.approximate_location and not lost:
        check(
            item["is_approximate"] is True and item["approximate_radius_m"] == APPROXIMATE_RADIUS_M,
            f"{where}: expected an approximate position with approximate_radius_m=150: {item}",
        )
        check(
            distance <= APPROXIMATE_TOLERANCE_M,
            f"{where}: approximate position is {distance:.1f} m from the real fix (max {APPROXIMATE_TOLERANCE_M:.0f})",
        )
    else:
        check(
            item["is_approximate"] is False and item["approximate_radius_m"] is None,
            f"{where}: expected an exact position: {item}",
        )
        check(
            distance <= EXACT_TOLERANCE_M,
            f"{where}: exact position is {distance:.2f} m from the real fix {real}: {reported}",
        )
    return distance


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
    log("  ok  another owner's device answers 404 (Sofía -> Rocky)")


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


def verify_sofia_view(owners, label):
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
        details.append(f"{name} {kind} ({distance:.0f} m)")
    log(f"  ok  Sofía sees {len(must)} pets: {', '.join(details)}")
    log("  ok  Sofía does not see Luna/Milo (own), Simón (private) or Lola (lost only, not lost)")
    return listed


def verify_lost(owners):
    log("check: Coco is lost")
    sofia = owners[0]
    coco = next(pet for pet in all_pets(owners) if pet.spec.hardware_id == COCO)
    listed = verify_sofia_view(owners, "Coco lost")
    item = listed[coco.id]
    check(
        item["is_lost"] is True
        and item["status"] == "lost"
        and item["is_approximate"] is False
        and item["approximate_radius_m"] is None
        and (item["latitude"], item["longitude"]) == (coco.last_fix["latitude"], coco.last_fix["longitude"]),
        f"Sofía must see Coco lost at its exact position {coco.last_fix}: {item}",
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


def verify_demo_accounts(base_url):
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
            set(account) == {"email", "display_name", "pet_count"},
            f"a demo account must carry only email, display_name and pet_count: {account}",
        )
        check(account["email"].endswith("@demo.local"), f"a non-demo account is listed: {account}")
    for spec in OWNERS:
        account = accounts.get(spec.email)
        check(
            account is not None and account["display_name"] == spec.display_name and account["pet_count"] == 2,
            f"demo-accounts must list {spec.email} with 2 pets: {account}",
        )
    names = [account["display_name"] for account in payload["accounts"]]
    demo_order = [name for name in names if name in {spec.display_name for spec in OWNERS}]
    check(
        demo_order == ["Camila", "Lucas", "Mateo", "Sofía", "Valentina"],
        f"demo-accounts must be ordered by display name, got {names}",
    )
    log(f"  ok  GET /api/v1/auth/demo-accounts (DEMO_MODE on): {', '.join(names)}, 2 pets each, no secrets")


# Main --------------------------------------------------------------------------------


def run(args):
    print_banner(args.base_url, args.verify)
    log("Setting up demo owners and collars...")
    owners = setup(args.base_url)
    newest = last_recorded_at(owners)
    schedule = Schedule(args.lost_at, args.found_at, 0 if args.verify else args.cycle)
    ticks = args.ticks
    if args.verify:
        verify_demo_accounts(args.base_url)
        verify_devices(owners)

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
                verify_sofia_view(owners, "all pets in normal mode")
                verify_community(owners, "normal mode")
            if args.verify and tick == args.lost_at:
                verify_lost(owners)
                verify_community(owners, "Coco lost")

            tick += 1
            if args.interval > 0 and (ticks == 0 or tick < ticks):
                time.sleep(args.interval)
    except KeyboardInterrupt:
        log("\nStopping...")
    finally:
        reset_modes(owners)

    if args.verify:
        log(f"\nPASS: community map verified for {len(owners)} owners and {len(all_pets(owners))} pets")
    else:
        log(f"\nDone after {tick} tick(s). Demo pets were left in normal tracking mode.")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__.splitlines()[0],
        epilog=f"Every demo account uses the local demo password {DEMO_PASSWORD!r}.",
    )
    parser.add_argument("--base-url", default="http://localhost:8080")
    parser.add_argument(
        "--interval",
        type=float,
        default=None,
        help="seconds between ticks (default: 2.0, or 0 with --verify)",
    )
    parser.add_argument("--ticks", type=int, default=None, help="number of ticks; 0 runs until Ctrl+C (default: 0)")
    parser.add_argument("--lost-at", type=int, default=5, help="tick at which Coco gets lost (default: 5)")
    parser.add_argument("--found-at", type=int, default=15, help="tick at which Coco is found (default: 15)")
    parser.add_argument(
        "--cycle",
        type=int,
        default=30,
        help="repeat the lost/found story every N ticks, 0 to run it once (default: 30; ignored by --verify)",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help=f"run {VERIFY_TICKS} ticks (or --ticks) and assert tenant isolation and the community map rules",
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
        args.ticks = VERIFY_TICKS if args.verify else 0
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
