# Dev-kit prototype enclosure

> **Status: early dev-kit prototype enclosure (a parametric OpenSCAD draft and
> a concept render). It has not been sliced, 3D-printed, or fit-checked on
> physical hardware.** Every dimension below is computed from the SCAD
> parameters, not measured on a part. The CAD has known gaps, listed at the
> end of this file, that must be fixed before a first print.

![Concept render of the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell](concept-render.jpg)

*Concept render, not a photograph of a printed unit. It illustrates the intent
and does not match `internet-of-dogs-case.scad` in every detail. It adds label
text and a cable leaving the far end, where the SCAD has no opening. It draws
the GNSS window as a closed light-gray cap at the USB-C end, while the SCAD
places an open cut at the opposite end. It also draws the strap slots taller
than they are long, while the SCAD's are 10 mm long and 5 mm tall.*

| File | Contents |
| --- | --- |
| [internet-of-dogs-case.scad](internet-of-dogs-case.scad) | Parametric OpenSCAD source with two modules, `case_bottom()` and `case_top()`. |
| [concept-render.jpg](concept-render.jpg) | Concept render (illustrative only). |

No STL, 3MF, or STEP export is committed yet.

## Role in the roadmap

This housing holds the off-the-shelf LILYGO T-SIM7080G-S3 dev kit (see
[firmware/README.md](../../../firmware/README.md#hardware-lilygo-t-sim7080g-s3))
and an 18650 cell. It is meant for bench work, such as the dev-kit bench
validation in milestone H1, and for early collar-attachment trials. It is
intentionally bulky (about 117.4 x 39.4 x 45.9 mm from the SCAD parameters)
and is **not** the final pet-collar form factor:

- [research/COMPARISONS.md](../../../research/COMPARISONS.md) lists the bare
  board at ~66 g and ~110 x 32 x 19.5 mm. A typical 18650 cell alone weighs
  ~45-50 g, so the board and cell together exceed the collar weight target
  before the case is added. That document also states that the dev kit must
  not be worn by a small or medium pet.
- Section 1 of
  [research/hardware-research.md](../../../research/hardware-research.md) sets
  the collar targets: a PCB no more than 25-30 mm wide, and ~25-45 g complete
  (battery and enclosure included) for small-to-medium dogs, or under
  ~20-25 g for cats and toy breeds.
- Miniaturization is milestone H2 in [ROADMAP.md](../../../ROADMAP.md): a
  custom PCB (rev 1) with a compact single-cell LiPo and an IP67 enclosure.
  H2 requires the enclosure source and STEP files in `hardware/` and at least
  3 units that pass a 1 m / 30 min immersion test. This prototype meets none
  of H2's acceptance criteria.

## CAD parameters and features

All values come from `internet-of-dogs-case.scad`. Coordinates are in mm from the
case origin: x runs along the length (the USB-C end is at x = 0), y runs
across the width, and z runs up from the outside of the floor.

| Parameter | Value | Notes |
| --- | --- | --- |
| `board_length` x `board_width` x `board_height` | 111 x 33 x 20 mm | LILYGO T-SIM7080G-S3 envelope as assumed by the SCAD. COMPARISONS.md lists ~110 x 32 x 19.5 mm. Not measured. |
| `battery_diameter` | 18.5 mm | 18650 cell, stacked with the board in `case_height`. |
| `wall` | 2.2 mm | Side walls and floor. |
| `clearance` | 1.0 mm | Per side, around the board. |
| `usb_width` x `usb_height` | 10 x 4.5 mm | USB-C cutout. |

Outer envelope as computed from the SCAD formulas:

| Dimension | Formula | Value |
| --- | --- | --- |
| `case_length` | `board_length + wall*2 + clearance*2` | 117.4 mm |
| `case_width` | `board_width + wall*2 + clearance*2` | 39.4 mm |
| `case_height` | `board_height + battery_diameter + wall*2 + 3` | 45.9 mm (the inline comment estimates ~44 mm) |

The shell is split in two. `case_bottom()` is `case_height/2 + 2` = 24.95 mm
tall, with a 2.2 mm floor and an open top. `case_top()` is `case_height/2` =
22.95 mm tall and is modeled in its assembled position, raised by
`case_height/2`. Outer corners have a 3 mm radius and inner cavity corners a
1.5 mm radius.

Cutouts:

- **USB-C port:** 10 x 4.5 mm through the short end at x = 0, centered across
  the width and on `case_height/2` (z = 20.7 to 25.2 mm). It is cut in
  `case_bottom()` only.
- **Collar strap slots:** two 10 x 5 mm through-cuts across the full width of
  `case_bottom()`, near both ends: x = 12 to 22 mm and x = 95.4 to 105.4 mm,
  both at z = 8 to 13 mm.
- **GNSS antenna window:** 26 x 26 mm in `case_top()`, starting at
  x = `case_length*0.72` (84.5 mm) and centered across the width. As written
  it does not cut the roof (gap 1 below).

Material: the concept render labels the case PETG. That is the intended
prototype material; nothing has been printed or tested in it.

Printers for this PETG case, and for the ASA/ABS and TPU parts of the H2
enclosure, are compared in
[research/enclosure-3d-printers.md](../../../research/enclosure-3d-printers.md),
with build volumes and a dated Argentine price snapshot.

## Preview and export in OpenSCAD

1. Open `internet-of-dogs-case.scad` in OpenSCAD.
2. The `VIEW` section at the bottom of the file selects what is drawn. By
   default only `case_bottom();` is active.
   - Top half: comment out `case_bottom();` and uncomment
     `translate([0, case_width+15, 0]) case_top();`. If you leave
     `case_bottom();` active, both halves appear side by side.
   - Assembled view: comment out `case_bottom();` and uncomment the two
     `color(...)` lines. The halves overlap by 2 mm (gap 2 below).
3. Preview with F5, render with F6, then use File > Export > Export as STL.
   Export each half to its own file. From the command line,
   `openscad -o case-bottom.stl internet-of-dogs-case.scad` exports whatever the
   `VIEW` section currently selects.
4. `case_top()` is modeled roof-up at its assembled height. Turn it roof-down
   on the bed in the slicer before printing.

## Known CAD gaps to fix before the first print

1. **The GNSS window does not cut the roof.** In `case_top()` the 26 x 26 mm
   cube sits at local z = -1 with height `wall + 2` (local z = -1 to 3.2 mm),
   which is the open bottom rim of the top half, not its roof. That volume
   lies entirely inside the hollow cavity, so the cut removes no material and
   the roof has no window. The cavity also starts at local z = -1 with height
   `case_height/2`, which leaves a 1.0 mm roof instead of `wall` (2.2 mm).
   One fix: give the cavity a height of `case_height/2 - wall + 1` (a 2.2 mm
   roof), and place the window at local z = `case_height/2 - wall - 1` with
   height `wall + 2`.
2. **Nothing joins the halves.** `case_bottom()` is `case_height/2 + 2` tall,
   so it overlaps `case_top()` by 2 mm (z = 22.95 to 24.95 mm). Both halves
   have the same outer profile and wall footprint in that band, so as modeled
   they would collide instead of nesting. There is no stepped lip, groove,
   gasket channel, snap-fit, or fastener boss yet.
3. **The top half blocks most of the USB-C opening.** The port cutout
   straddles the split line, and `case_top()` has no matching cut. Once the
   case is assembled, only z = 20.7 to 22.95 mm stays open: about
   10 x 2.25 mm, which is lower than a USB-C plug shell (about 8.25 x 2.4 mm).
   The cutout also runs 0.25 mm past the top rim of `case_bottom()`.
4. **The strap slots open into the electronics cavity.** Each slot crosses
   the whole width at z = 8 to 13 mm, above the 2.2 mm floor. A strap would
   therefore pass through the battery and board space, and each slot is
   another unsealed opening. The slots also limit the strap to 10 mm wide and
   5 mm thick.
5. **Curve resolution is not set.** The file sets no `$fn`, `$fa`, or `$fs`,
   so OpenSCAD's defaults (`$fa = 12`, `$fs = 2`) apply. They give 10
   segments per circle for the 3 mm outer corners and 5 for the 1.5 mm inner
   corners, which leaves visible facets.
6. **There is no internal mounting.** The file has no standoffs, rails, or
   screw bosses for the board, no 18650 holder or retention, and no
   pass-through or strain relief for antenna or charging cables.
7. **The stacking assumption is unverified.** `case_height` stacks the full
   `board_height` (20 mm) and `battery_diameter` (18.5 mm). Check on the real
   board whether the cell sits under the board or within its listed ~19.5 mm
   height. If it sits within that height, the case is about 18.5 mm taller
   than it needs to be.
8. **Nothing has been fit-checked on physical hardware.** All of these are
   still unverified: the USB-C vertical and horizontal offset relative to the
   board, SIM card and microSD access, BOOT button access, LTE and GNSS
   antenna placement and cable routing, and weather sealing (including a
   cover for the GNSS window and the exposed USB-C port).
