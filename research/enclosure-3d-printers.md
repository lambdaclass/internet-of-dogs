# Enclosure 3D Printers

Which 3D printers sold in Argentina suit the `internet-of-dogs` enclosures: the PETG dev-kit prototype case now, and the ASA/ABS and TPU parts of the milestone H2 IP67 collar enclosure later.

> **Provenance (read first):**
>
> - **Prices and stock are a point-in-time snapshot.** They change often, so check the linked listing before buying. Every ARS price and availability figure comes from listings shown as in stock at one of two Buenos Aires retailers, both captured on **2026-12-21** in Argentine pesos (ARS):
>   - **TP3D** (<https://tp3d.com.ar/>): its in-stock printer listings, sections 3.1–3.3.
>   - **3DInsumos** (<https://3dinsumos.com.ar/>), a Bambu Lab Authorized Retail Store: nine selected models, compared with TP3D in section 3.4.
> - **US store prices (USD) are a reference baseline only.** The `US store (USD)` column gives official US manufacturer store prices (Bambu Lab, Creality, Anycubic, Flashforge) as of **2026-12-21**: the promotional price, with the regular MSRP after it where both apply. They are before US sales tax and shipping, and exclude Argentine import duties and taxes. They sit alongside the TP3D ARS prices in sections 3.1–3.3 for reference and are not a cost to buy in Argentina (section 2).
> - **Printer specifications are retailer listing values** from TP3D's listings. They are not manufacturer datasheets and were not measured by this project. A `—` cell means the snapshot did not capture that value. It has not been filled in from other sources. The 3DInsumos comparison records prices and installments only.
> - **One exception: chamber filtration for the Bambu Lab P1S and P2S** comes from Bambu Lab's manufacturer specifications, checked on **2026-12-21**. It appears in their section 3.2 notes and in section 4.2. Filtration was not checked for any other enclosed printer.
> - **Nothing here has been printed.** The project owns none of these printers, and the dev-kit enclosure has not been sliced, printed, or fit-checked ([prototype README](../hardware/enclosure/prototype/README.md)). The material guidance in section 1.3 is general FDM and resin practice, not project test results.

## 1. Scope and enclosure requirements

### 1.1 Dev-kit prototype enclosure

The dev-kit enclosure holds the LILYGO T-SIM7080G-S3 and an 18650 cell for bench work and early collar-attachment trials. Every value below is computed from the parameters in [internet-of-dogs-case.scad](../hardware/enclosure/prototype/internet-of-dogs-case.scad), as documented in [hardware/enclosure/prototype/README.md](../hardware/enclosure/prototype/README.md#cad-parameters-and-features).

| Parameter | Value |
| --- | --- |
| Outer envelope (assembled) | 117.4 x 39.4 x 45.9 mm |
| Printed halves | `case_bottom()` 24.95 mm tall, `case_top()` 22.95 mm tall, both on a 117.4 x 39.4 mm footprint |
| Wall and clearance | 2.2 mm wall, 1.0 mm clearance per side |
| Corner radii | 3 mm outer, 1.5 mm inner |
| Cutouts | USB-C 10 x 4.5 mm; two strap slots 10 x 5 mm; GNSS window 26 x 26 mm |
| Material | PETG intended (the concept render's label); not printed or tested |

**Build volume.** The whole assembled envelope fits inside 180 x 180 x 180 mm, the smallest build volume captured in section 3 (Bambu Lab A1 Mini). Every FDM printer with a captured build volume can therefore print either half in one piece. Both halves side by side, 15 mm apart as the SCAD's `VIEW` section lays them out, take a 117.4 x 93.8 mm footprint. The prototype README states no build-volume requirement. These figures are computed from the SCAD envelope.

**The CAD is not print-ready.** The [known CAD gaps](../hardware/enclosure/prototype/README.md#known-cad-gaps-to-fix-before-the-first-print) must be fixed before a first print. As modeled, the GNSS window does not cut the roof, and nothing joins the two halves. No printer choice changes that.

### 1.2 Rev 1 collar enclosure (milestone H2)

The production-like enclosure has no CAD yet. Its constraints come from [hardware-research.md](hardware-research.md) and [ROADMAP.md](../ROADMAP.md) (milestone H2):

| Constraint | Target | Source |
| --- | --- | --- |
| PCB width | <= 25-30 mm (custom rev 1 PCB) | [hardware-research.md §1](hardware-research.md#1-physical-and-mechanical-constraints) |
| Battery | Single-cell LiPo, 300-1000 mAh | [hardware-research.md §1](hardware-research.md#1-physical-and-mechanical-constraints) |
| Complete collar weight, battery and enclosure included | ~25-45 g for small-to-medium dogs; under ~20-25 g for cats and toy breeds | [hardware-research.md §1](hardware-research.md#1-physical-and-mechanical-constraints) |
| Ingress protection | IP67/IP68 target | [hardware-research.md §1](hardware-research.md#1-physical-and-mechanical-constraints) |
| H2 enclosure acceptance | Enclosure source and STEP files in `hardware/`; at least 3 units pass an IP67 immersion test (1 m for 30 min, per IEC 60529) | [ROADMAP.md H2](../ROADMAP.md#h2-custom-pcb-rev-1-antenna-tuning-ip67-enclosure-planned-after-h1s-radio-decision) |
| Charging and attachment | Sealed charging (magnetic pogo pins, a gasketed port, or inductive); strap loops or a low-profile clip (TPU/ABS or a potted shell) | [hardware-research.md §5](hardware-research.md#5-antennas-charging-and-enclosure-notes) |

The weight budget includes the enclosure, so H2 parts will be smaller and thinner-walled than the dev-kit case. Material toughness and dimensional accuracy matter more for them than build volume.

### 1.3 Material implications

General FDM and resin practice, applied to the two enclosures above:

| Material | Role in `internet-of-dogs` | What it asks of the printer |
| --- | --- | --- |
| **PETG** | Bench and prototype enclosures, including the dev-kit case. Tougher and more heat-resistant than PLA. | Prints on open-frame printers. |
| **TPU** | Flexible collar strap loops, bumpers, and gaskets. | Benefits from a direct-drive extruder. |
| **ASA / ABS** | The best FDM choice for outdoor H2 enclosures: UV and weather resistance, a higher heat deflection temperature, and vapor smoothing to help sealing. | Strongly prefers an enclosed printer, ideally with chamber heating and filtration. |
| **UV resin (MSLA / DLP)** | Highest dimensional precision, for tight snap-fits and O-ring or gasket channels. | Post-processing (wash and UV cure) with ventilation and PPE. Needs tough or engineering resins; standard resin is too brittle for collar impacts. |

PA, PC, and carbon-fiber-filled (CF) filaments appear in several listings. No requirement in the repository calls for them today.

**A material does not make an enclosure IP67.** Sealing comes from the design: a gasket channel, a closure, and sealed charging. Only H2's immersion test can show that it works. The dev-kit CAD has none of these features yet (gap 2 in the prototype README).

## 2. Pricing notes

TP3D shows up to four prices per listing. All are in ARS and written as on the site, with `.` as the thousands separator (`$ 578.900` is 578,900 pesos).

| Price | Meaning |
| --- | --- |
| **List** | The card price. Most listings offer interest-free installments (*cuotas sin interés*) at this price: 3, 6, or 9, depending on brand and item. |
| **Transfer** | 5% off the list price for payment by bank transfer (*transferencia bancaria*). |
| **Showroom cash** | A further 5% off the transfer price for cash at TP3D's showroom (*efectivo en Showroom*), on eligible items only. The two discounts compound. `—` means the listing showed no showroom price. |
| **Cuotas** | Number of interest-free installments x amount per installment. |

Every TP3D listing except the Hellbot follows these rules. To the nearest peso, the transfer price is 95% of list and the showroom price is 95% of transfer. The installments multiply back to the list price within a few pesos of rounding.

**The refurbished Hellbot Hidra Plus 300 (#1) uses a different scheme.** Its page shows `$ 559.900` next to a "-10%" badge and a current price of `$ 503.910` ("10% de descuento"). The 18 interest-free cuotas of `$ 27.995` add up to that current price. The transfer price, `$ 352.737`, carries a "30% OFF" badge: it is 30% off the current price, not 5% off list. No showroom cash price is shown. The initial capture's Hellbot figures did not reconcile, so its listing was re-read on 2026-12-21. Its build volume, bed temperature, extruder description, materials, warranty, and preorder terms in section 3.1 come from that reading.

**3DInsumos shows two prices per listing** (section 3.4), in the same notation. Its two Creality list prices also carry centavos after a `,` decimal separator (`$ 496.798,85`).

| Price | Meaning |
| --- | --- |
| **List** | The card price. Interest-free installments apply at this price: up to 9 on Bambu Lab listings, 3 on Creality listings. |
| **Transfer / cash** | About 12.08% off the list price for payment by bank transfer (*transferencia*) or cash at a 3DInsumos store (*efectivo en el local*). |
| **Cuotas** | Number of interest-free installments x amount per installment. |

All nine 3DInsumos rows follow these rules. To the nearest peso, the transfer / cash price is 87.92% of list, and the installments multiply back to the list price within a few pesos of rounding.

**Why 3DInsumos is cheaper for transfer or cash.** On the four Bambu Lab models in stock at both retailers, the list prices are identical. 3DInsumos then takes one ~12.08% discount. TP3D takes 5% for transfer, and 5% twice (9.75% compounded) for showroom cash. At equal list prices, the 3DInsumos transfer / cash price is therefore below both TP3D prices.

**The `US store (USD)` column is a reference baseline, not an Argentine price.** It gives the official US manufacturer store price (bambulab.com, creality.com, anycubic.com, flashforge.com) on 2026-12-21, written with `,` as the thousands separator (`$1,099` is 1,099 dollars):

- The first figure is the store's price that day. Where it was a promotion, `reg.` gives the regular MSRP. `(from)` marks a starting price.
- Prices are before US sales tax and shipping, and exclude Argentine import duties and taxes. No exchange rate is applied, so the column does not compare directly with the ARS columns.
- The US price is for a new unit. For #4 that differs from TP3D's refurbished A1: the US figure is the new standalone A1. For #3 it is the base standalone SPARKX i7.
- `—` for the Hellbot (#1) means there is no US MSRP: Hellbot is a regional LATAM/Argentina brand.

Price tiers in section 4 use the ARS list price. Neither retailer's snapshot recorded shipping, warranty terms (except the Hellbot's), or the cost of filament, resin, and spare parts.

## 3. Comparative tables

Sections 3.1–3.3 cover TP3D. Printers are grouped by category and sorted by list price, as in the 2026-12-21 snapshot, and each name links to its TP3D listing. Section 3.4 compares nine models at 3DInsumos, captured the same day, with those rows. The `US store (USD)` column is the official US store price, a reference baseline (section 2). Numbers (#) are used for cross-references in section 4. They number listings, not models, so a model in stock at both retailers has one number for each.

### 3.1 Open-frame FDM (bed-slinger)

| # | Printer | Condition | List | Transfer | Showroom cash | Interest-free cuotas | US store (USD) | Build volume (mm) | Max nozzle / bed | Materials listed | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | [Hellbot Hidra Plus 300](https://tp3d.com.ar/outlet/2117-impresora-hellbot-hidra-plus-v2.html) | Refurbished (outlet) | `$ 503.910` (-10% from `$ 559.900`) | `$ 352.737` (30% off) | — | Up to 18 x `$ 27.995` | — | 300 x 300 x 400 | — / 100 °C | PLA, ABS, PETG, HIPS, wood, TPU | Two direct-drive extruders, described as *doble extrusor independiente*. 3-month warranty. The listing shows no stock line and has preorder terms (imported; delivery subject to customs). See section 2. |
| 2 | [Bambu Lab A1 Mini](https://tp3d.com.ar/impresoras-fdm/1671-impresora-bambulab-a1-mini.html) | New | `$ 578.900` | `$ 549.955` | `$ 522.457` | 9 x `$ 64.322` | `$199` (reg. `$219`) | 180 x 180 x 180 | 300 °C / 80 °C | PLA, PETG, TPU | Smallest captured build volume; still fits the whole dev-kit envelope. |
| 3 | [Creality SPARKX i7 Color](https://tp3d.com.ar/impresoras-fdm/2669-impresora-creality-sparkx-i7-color.html) (without CFS Lite) | New | `$ 711.999` | `$ 676.399` | — | 3 x `$ 237.333` | `$269–$279` (base standalone) | 260 x 260 x 255 | 300 °C / — | PLA, PETG, TPU, CF | |
| 4 | [Bambu Lab A1](https://tp3d.com.ar/outlet/2598-refurbished-impresora-3d-bambu-lab-a1-fdm.html) | Refurbished (official Bambu Lab refurbished) | `$ 768.900` | `$ 730.455` | `$ 693.932` | 3 x `$ 256.300` | `$259–$359` (new standalone; reg. `$299–$399`) | 256 x 256 x 256 | — / — (100 °C bed per the A1 Combo listing, #8) | PLA, PETG, TPU, ABS/ASA | ABS/ASA listed, but open frame. |
| 5 | [Anycubic Kobra X Multicolor (4 colors)](https://tp3d.com.ar/impresoras-fdm/2675-impresora-3d-anycubic-kobra-x-multicolor-4-colores-fdm.html) | New | `$ 1.032.990` | `$ 981.341` | `$ 932.273` | 9 x `$ 114.777` | `$299` (reg. `$399`) | — | 300 °C / 100 °C | PLA, PETG, TPU, ASA, CF | Direct drive. Four-color multicolor. ASA listed, but open frame. |
| 6 | [Bambu Lab A1 Mini Combo](https://tp3d.com.ar/impresoras-fdm/1654-impresora-bambulab-a1-mini-combo.html) (AMS Lite) | New | `$ 1.056.900` | `$ 1.004.055` | `$ 953.852` | 9 x `$ 117.433` | `$299` (reg. `$329`) | 180 x 180 x 180 | 300 °C / 80 °C | PLA, PETG, TPU | A1 Mini plus the AMS Lite multicolor unit. |
| 7 | [Bambu Lab A2L](https://tp3d.com.ar/TP3D/2739-impresora-3d-bambu-lab-a2l.html) | New | `$ 1.373.900` | `$ 1.305.205` | `$ 1.239.945` | 9 x `$ 152.656` | `$439` (reg. `$469`) | 330 x 320 x 325 | — | — | Large-format open frame. |
| 8 | [Bambu Lab A1 Combo](https://tp3d.com.ar/impresoras-fdm/1886-impresora-3d-bambu-lab-a1-combo-multicolor-ams-fdm.html) (AMS Lite) | New | `$ 1.464.900` | `$ 1.391.655` | `$ 1.322.072` | 9 x `$ 162.767` | `$359` (reg. `$399`) | 256 x 256 x 256 | 300 °C / 100 °C | PLA, PETG, TPU, ABS/ASA | A1 plus the AMS Lite multicolor unit. ABS/ASA listed, but open frame. |

### 3.2 Enclosed CoreXY FDM

TP3D groups these as printers for technical materials (ASA, ABS, PA, PC, CF, plus PETG and TPU). The **Materials listed** column shows only what each listing's captured specifications name. None of these listings is marked refurbished. The TP3D snapshot captured no chamber filtration. The filtration notes for the P1S (#9) and P2S (#12) come from Bambu Lab's manufacturer specifications, checked on 2026-12-21. Filtration was not checked for the other rows.

| # | Printer | List | Transfer | Showroom cash | Interest-free cuotas | US store (USD) | Build volume (mm) | Max nozzle / bed / chamber | Materials listed | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 9 | [Bambu Lab P1S](https://tp3d.com.ar/impresoras-fdm/1890-impresora-3d-bambulab-p1s-fdm.html) | `$ 1.480.900` | `$ 1.406.855` | `$ 1.336.512` | 9 x `$ 164.544` | `$349` (reg. `$399`) | — | 300 °C / — / — | PLA, PETG, TPU, ABS, ASA, PA, CF | Direct drive. **Activated carbon filter only** (VOCs and odors, ~1,440 h rated life). **No factory HEPA filter** for ultrafine particles (UFPs). Cheapest enclosed printer at TP3D. Cheaper at 3DInsumos for transfer or cash (#27), which also stocks it refurbished (#25). |
| 10 | [Anycubic Kobra S1 Combo](https://tp3d.com.ar/impresoras-fdm/2680-impresora-3d-anycubic-kobra-s1-combo-fdm26.html) (ACE 2 Pro) | `$ 1.574.990` | `$ 1.496.241` | `$ 1.421.428` | 6 x `$ 262.498` | `$619` (reg. `$839`) | 250 x 250 x 250 | 320 °C / 120 °C / — | PLA, PETG, TPU, ABS, ASA | Includes the ACE 2 Pro multicolor unit. |
| 11 | [Creality K2 PRO Combo](https://tp3d.com.ar/impresoras-fdm/2392-impresora-3d-creality-k2-pro-combo-fdm.html) | `$ 2.009.999` | `$ 1.909.499` | — | 3 x `$ 670.000` | `$749` (reg. `$1,099`) | — | — / — / 60 °C (active) | — | Cheapest listing that states a heated chamber. Includes the CFS multicolor unit. |
| 12 | [Bambu Lab P2S](https://tp3d.com.ar/impresoras-fdm/2433-impresora-bambu-lab-p2s.html) | `$ 2.081.900` | `$ 1.977.805` | `$ 1.878.915` | 9 x `$ 231.322` | `$449` (reg. `$549`) | — | — / 110 °C / — | PLA, PETG, TPU, ABS, ASA, PA, PC, CF | Hardened steel extruder and nozzle. Widest listed material set. **Integrated HEPA filter module** in the chamber exhaust. |
| 13 | [Flashforge Creator 5 Pro](https://tp3d.com.ar/TP3D/2740-impresora-3d-flashforge-creator-5-pro-fdm.html) | `$ 2.151.900` | `$ 2.044.305` | — | 3 x `$ 717.300` | `$649` (reg. `$949`) | 256 x 256 x 256 | 320 °C / 120 °C / 65 °C | ABS, ASA, PA, PC | Four independent toolheads (FlashSwap). |
| 14 | [Anycubic Kobra S1 Max Combo](https://tp3d.com.ar/impresoras-fdm/2686-impresora-3d-anycubic-kobra-s1-max-combo-fdm.html) | `$ 2.740.990` | `$ 2.603.941` | `$ 2.473.743` | 9 x `$ 304.554` | `$899` (from) | 350 x 350 x 350 | 350 °C / 120 °C / 65 °C | — | |
| 15 | [Creality K2 PLUS Combo](https://tp3d.com.ar/impresoras-fdm/1850-impresora-3d-creality-k2-plus-combo-fdm.html) | `$ 3.040.999` | `$ 2.888.949` | — | 3 x `$ 1.013.666` | `$1,099` (reg. `$1,499`) | 350 x 350 x 350 | 350 °C / 120 °C / 60 °C | — | |

### 3.3 Resin (MSLA / DLP, for reference)

The **Technology** column repeats TP3D's listing title, which was not checked against the manufacturer. The snapshot captured no build volume for any resin printer, so whether each half of the dev-kit case fits its build plate is unknown.

| # | Printer | Technology (as listed) | Resolution class | List | Transfer | Showroom cash | Interest-free cuotas | US store (USD) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 16 | [Anycubic Photon Mono 4](https://tp3d.com.ar/impresoras-resina/2533-impresora-de-resina-3d-anycubic-photon-mono-4.html) | MSLA | 10K | `$ 518.990` | `$ 493.041` | `$ 468.388` | 9 x `$ 57.666` | `$245` |
| 17 | [Anycubic Photon Mono 4 Ultra](https://tp3d.com.ar/impresoras-resina/2246-impresora-3d-anycubic-photon-mono-4-ultra.html) | MSLA | 10K | `$ 760.990` | `$ 722.941` | `$ 686.793` | 9 x `$ 84.554` | `$299` |
| 18 | [Creality Halot Mage S](https://tp3d.com.ar/impresoras-resina/1518-impresora-3d-creality-halot-mage-s-dlp.html) | DLP | 14K | `$ 961.999` | `$ 913.899` | — | 3 x `$ 320.666` | `$391–$459` (reg. `$489`) |
| 19 | [Anycubic Photon Mono M7](https://tp3d.com.ar/impresoras-resina/1914-impresora-anycubic-photon-mono-m7.html) | DLP | 14K | `$ 1.192.990` | `$ 1.133.341` | `$ 1.076.673` | 9 x `$ 132.554` | `$349` (reg. `$519`) |

### 3.4 Second Buenos Aires retailer: 3DInsumos (selected models)

3DInsumos (<https://3dinsumos.com.ar/>) is a Bambu Lab Authorized Retail Store in Buenos Aires. It sells online from a warehouse in Villa Adelina and has physical stores in Palermo Soho and Villa Real (CABA). The table covers nine of its in-stock listings, captured on 2026-12-21: the four Bambu Lab models also in stock at TP3D, and five models TP3D had no in-stock listing for. It is not a full catalog comparison (section 5).

- Each name links to its 3DInsumos listing. Prices follow 3DInsumos's scheme (section 2): **Transfer / cash** is about 12.08% off list.
- **TP3D (#): transfer / showroom cash** repeats the matching TP3D row. **Saving** is that TP3D price minus the 3DInsumos transfer / cash price. "No in-stock listing" means TP3D showed none for that model on 2026-12-21.
- Only prices and installments were captured. Specifications for the models TP3D also stocks are in sections 3.1–3.2. None were captured for the Ender 3 V3 SE (#21) or the K1C (#26).

| # | Printer | Condition | List | Transfer / cash | Interest-free cuotas | TP3D (#): transfer / showroom cash | Saving vs TP3D transfer / showroom cash | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 20 | [Bambu Lab A1 Mini](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DA1MINI-Refurbished) | Refurbished | `$ 494.900` | `$ 435.116` | 9 x `$ 54.989` | No in-stock listing | — | Open frame, as #2. Cheapest Bambu Lab printer at either retailer. |
| 21 | [Creality Ender 3 V3 SE](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DEnder3V3SE) | New | `$ 496.798,85` | `$ 436.786` | 3 x `$ 165.600` | No in-stock listing | — | Specifications not captured. |
| 22 | [Bambu Lab A1 Mini](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DA1Mini) | New | `$ 578.900` | `$ 508.969` | 9 x `$ 64.322` | #2: `$ 549.955` / `$ 522.457` | `$ 40.986` / `$ 13.488` | Same list price and cuotas as TP3D. |
| 23 | [Bambu Lab A1](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DA1-Refurbished) | Refurbished | `$ 768.900` | `$ 676.017` | 9 x `$ 85.433` | #4: `$ 730.455` / `$ 693.932` | `$ 54.438` / `$ 17.915` | Same list price as TP3D, but 9 cuotas instead of 3. |
| 24 | [Bambu Lab A1](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DA1) | New | `$ 968.900` | `$ 851.857` | 9 x `$ 107.656` | No in-stock listing | — | Open frame, as #4. TP3D had the new A1 in stock only as the A1 Combo (#8). |
| 25 | [Bambu Lab P1S](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3D-P1S-Refurbished) | Refurbished | `$ 1.203.900` | `$ 1.058.469` | 9 x `$ 133.767` | No in-stock listing | — | Enclosed CoreXY, as #9. Cheapest enclosed printer at either retailer. |
| 26 | [Creality K1C](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DCrealityK1C) | New | `$ 1.385.748,85` | `$ 1.218.350` | 3 x `$ 461.916` | No in-stock listing | — | Enclosed CoreXY. Specifications not captured. |
| 27 | [Bambu Lab P1S](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3dP1s) | New | `$ 1.480.900` | `$ 1.302.007` | 9 x `$ 164.544` | #9: `$ 1.406.855` / `$ 1.336.512` | `$ 104.848` / `$ 34.505` | Same list price and cuotas as TP3D. |
| 28 | [Bambu Lab P2S](https://3dinsumos.com.ar/Producto/3DPrinter-Impresora3DP2S) | New | `$ 2.081.900` | `$ 1.830.406` | 9 x `$ 231.322` | #12: `$ 1.977.805` / `$ 1.878.915` | `$ 147.399` / `$ 48.509` | Same list price and cuotas as TP3D. |

## 4. Engineering trade-offs and recommendations

### 4.1 Dev-kit prototype and budget: Bambu Lab A1 Mini

**Recommendation: Bambu Lab A1 Mini (#2), list `$ 578.900`.**

- It is the cheapest new FDM printer at TP3D, and its 180 x 180 x 180 mm volume holds the whole dev-kit envelope (section 1.1). At 3DInsumos the new Creality Ender 3 V3 SE (#21) lists slightly lower, but its specifications were not captured, so it is not assessed here.
- PETG, the intended dev-kit material, and TPU, for strap-loop and bumper trials, are both in its listed materials.
- **Limits:** open frame, an 80 °C bed, and no ABS or ASA among its listed materials. It cannot make the H2 outdoor parts, which need one of the enclosed printers in section 4.2.
- **For transfer or cash, buy it at 3DInsumos** (section 4.5): `$ 508.969` (#22), against `$ 549.955` transfer or `$ 522.457` showroom cash at TP3D. 3DInsumos also has it refurbished (#20) for `$ 435.116`.

**If a larger bed or a 100 °C bed is wanted: refurbished Bambu Lab A1 (#4), list `$ 768.900`.** It has a 256 x 256 x 256 mm volume, and the A1 Combo listing (#8) gives the A1 a 100 °C bed. It lists ABS/ASA, but on an open frame those materials miss the enclosed printer that section 1.3 calls for. 3DInsumos sells it refurbished for `$ 676.017` transfer or cash, with 9 cuotas instead of 3 (#23).

**Lowest cash price: refurbished Hellbot Hidra Plus 300 (#1).** Its `$ 352.737` transfer price is the lowest at either retailer. It has a 300 x 300 x 400 mm volume, a 100 °C bed, two extruders, and PETG and TPU among its listed materials. Weigh that against a refurbished unit with a 3-month warranty, preorder terms (imported, delivery subject to customs), and a discount scheme unlike the other listings (section 2).

### 4.2 H2 outdoor and IP67 prototyping: Bambu Lab P1S or P2S

**Recommendation: Bambu Lab P1S (#9 / #27) for value, or Bambu Lab P2S (#12 / #28) when a factory HEPA filter is needed.**

Both are enclosed and list ASA, ABS, PETG, and TPU. Either one covers the H2 shell (ASA/ABS), TPU strap loops and gaskets, and PETG bench parts, including the dev-kit case. Each has the same list price and 9 interest-free cuotas at TP3D and 3DInsumos, and each is cheaper at 3DInsumos for transfer or cash (section 4.5). Their chamber filtration differs (Bambu Lab specifications, checked 2026-12-21), and that matters for printing ABS or ASA in a shared indoor room.

**Bambu Lab P1S (#9 at TP3D, #27 at 3DInsumos), list `$ 1.480.900`: the best-value enclosed printer.**

- It is the cheapest new enclosed printer at TP3D. At list, it costs about the same as the open-frame A1 Combo (#8, `$ 1.464.900`). For H2 work, the enclosure is worth more than the AMS Lite.
- It lists PA and CF besides ASA, ABS, PETG, and TPU, with a direct-drive extruder for TPU.
- **Filtration warning: activated carbon filter only, no factory HEPA filter.** The P1S comes with an activated carbon filter for VOCs and odors (~1,440 h rated life), but no HEPA filter for ultrafine particles (UFPs). To print ABS or ASA in a shared indoor room, vent the printer outside, or add a recirculating HEPA + carbon filter mod, for example a 3D-printed Bento Box.
- **Other limits:** the snapshot lists no heated chamber. Its build volume was not captured, but H2 parts are sized around a <= 25-30 mm wide PCB, so build volume is unlikely to limit them.
- **For transfer or cash, buy it at 3DInsumos** (section 4.5): `$ 1.302.007` (#27), `$ 104.848` less than TP3D's transfer price and `$ 34.505` less than its showroom cash price.
- **Refurbished at 3DInsumos (#25), `$ 1.058.469` transfer or cash:** the cheapest enclosed printer at either retailer, with 9 cuotas on its `$ 1.203.900` list price. It is the same model, so the same filtration warning applies. Warranty terms for the refurbished unit were not captured.

**Bambu Lab P2S (#12 at TP3D, #28 at 3DInsumos), list `$ 2.081.900`: when a factory HEPA filter is needed.**

- **It has a factory HEPA filter:** an integrated HEPA filter module in its chamber exhaust system. It is the pick when ABS or ASA will be printed indoors and the HEPA filter should come from the factory rather than an add-on mod.
- It has a hardened steel extruder and nozzle for abrasive CF filaments, a 110 °C bed, and the widest listed material set, PC included.
- **Limits:** as with the P1S, the snapshot lists no heated chamber, and its build volume was not captured.
- **For transfer or cash, buy it at 3DInsumos** (section 4.5): `$ 1.830.406` (#28), `$ 147.399` less than TP3D's transfer price and `$ 48.509` less than its showroom cash price.
- It costs `$ 601.000` more than the P1S at list, and `$ 528.399` more at 3DInsumos transfer / cash prices. Weigh that against venting a P1S outside or printing and fitting a filter mod for it.

**Choosing between them.** Pick the P1S if the printer can be vented outside, or if a printed HEPA + carbon recirculator is acceptable. Pick the P2S if ABS or ASA will be printed in a shared indoor room and a factory HEPA filter is wanted, or if abrasive CF filaments or PC are expected. This project has not tested either printer's filtration (section 5).

Alternatives (filtration was not checked for any of them; section 5):

- **Creality K1C at 3DInsumos (#26), `$ 1.218.350` transfer or cash:** an enclosed CoreXY priced between the refurbished and new P1S, with 3 cuotas. Its specifications were not captured, so check its materials, nozzle temperature, and filtration against section 1.3 before choosing it.
- **Anycubic Kobra S1 Combo (#10), list `$ 1.574.990`:** enclosed, with a 320 °C nozzle, a 120 °C bed, a 250 x 250 x 250 mm volume, and the ACE 2 Pro multicolor unit included, at a price close to the P1S. Its listed materials stop at ABS/ASA (no PA or CF), and it offers 6 interest-free cuotas instead of 9.
- **The ~2M ARS tier, alongside the P2S:**
  - **Creality K2 Pro Combo (#11), list `$ 2.009.999`:** an active 60 °C heated chamber, the cheapest listing that states one. Chamber heat helps ASA and ABS on larger or taller parts. It includes the CFS multicolor unit, but offers only 3 interest-free cuotas.
  - **Flashforge Creator 5 Pro (#13), list `$ 2.151.900`:** a 65 °C chamber and four independent toolheads. It is worth considering only if the H2 design turns into multi-material parts, for example a rigid shell with a flexible insert.
- **Not recommended for this project:** the Kobra S1 Max Combo (#14) and K2 PLUS Combo (#15). Their 350 x 350 x 350 mm volumes and prices buy capacity that collar-sized parts do not need.

**If only one printer is bought,** the P1S or the P2S covers both phases: PETG for the dev-kit case now, and ASA/ABS plus TPU for H2. With the P1S, print ABS and ASA with outside venting or an added HEPA + carbon filter. The P2S has a factory HEPA filter, for `$ 601.000` more at list. Buying the A1 Mini first and an enclosed printer later costs more in total than the P1S alone. That path makes sense only to start printing now at the lowest cost, or to keep a second printer on PETG and TPU while the enclosed one runs ASA.

### 4.3 Why resin is secondary

- **Post-processing overhead.** Every resin print needs a wash and a UV cure, with ventilation and PPE. A wash and cure station is not part of the snapshot prices.
- **Brittleness.** Standard resin is too brittle for collar impacts, so the enclosure would need tough or engineering resins. PETG, ASA/ABS, and TPU cover the enclosure's needs on FDM with less handling.
- **Where resin helps:** tight snap-fits, O-ring and gasket channels, masters or molds for cast gaskets, and tolerance coupons to compare against FDM parts. Revisit resin once the H2 CAD exists and shows whether FDM holds the gasket-channel tolerances.
- **Cheapest option if needed:** Anycubic Photon Mono 4 (#16), list `$ 518.990`. Check its build volume first (section 3.3).

### 4.4 Multicolor combos (AMS, CFS, ACE)

- **Unnecessary for single-material functional enclosures.** The dev-kit case is PETG, and an H2 shell would be ASA or ABS, each in one material. Compare the A1 Mini (#2, `$ 578.900`) with the A1 Mini Combo (#6, `$ 1.056.900`).
- **Useful for:**
  - support interfaces in a second material, for example PLA interface layers on PETG supports for cleaner removal;
  - color-coded test units, for example to tell apart CAD revisions or the H2 immersion-test units.
- Several enclosed options appear at TP3D only as combos: the Kobra S1 Combo (#10), K2 Pro Combo (#11), Kobra S1 Max Combo (#14), and K2 PLUS Combo (#15). The P1S (#9) and P2S (#12) listings are not combos.

### 4.5 Where to buy: TP3D or 3DInsumos

For **bank transfer or cash** in Buenos Aires, 3DInsumos beats TP3D on every Bambu Lab model in stock at both retailers (section 3.4).

- **Same printer, lower price.** The list prices match, and 3DInsumos's single ~12.08% discount is larger than either TP3D discount (section 2). Against TP3D's transfer / showroom cash prices, 3DInsumos saves:
  - `$ 40.986` / `$ 13.488` on the A1 Mini (#22);
  - `$ 54.438` / `$ 17.915` on the refurbished A1 (#23);
  - `$ 104.848` / `$ 34.505` on the P1S (#27);
  - `$ 147.399` / `$ 48.509` on the P2S (#28).
- **Printers TP3D had no in-stock listing for:** the refurbished A1 Mini (#20, `$ 435.116` transfer or cash), the refurbished P1S (#25, `$ 1.058.469`), and the Creality K1C (#26, `$ 1.218.350`). 3DInsumos also stocks the new A1 (#24) and the Creality Ender 3 V3 SE (#21).
- **By card in cuotas, the retailers tie** on the A1 Mini, P1S, and P2S: same list prices, same 9 interest-free installments. The refurbished A1 is the exception, with 9 cuotas at 3DInsumos (#23) against 3 at TP3D (#4).
- **Not compared:** the other TP3D rows, including the Hellbot (#1), the combos, and the resin printers, were not looked up at 3DInsumos. For them, TP3D's prices are the only ones captured.

### 4.6 Summary

The **Lowest transfer / cash** column is the lowest price captured for a new unit of each recommended model at either retailer. Refurbished units are under **Alternatives**.

| Need | Recommendation | List (ARS) | Lowest transfer / cash (ARS) | US store (USD) | Alternatives |
| --- | --- | --- | --- | --- | --- |
| Dev-kit PETG case, TPU trial parts | Bambu Lab A1 Mini (#2 at TP3D, #22 at 3DInsumos) | `$ 578.900` | `$ 508.969` (3DInsumos, #22) | `$199` (reg. `$219`) | Refurbished A1 Mini (#20, `$ 435.116` transfer or cash); refurbished A1 (#4 or #23, `$ 768.900`) for a larger, 100 °C bed; refurbished Hellbot Hidra Plus 300 (#1) for the lowest transfer price |
| H2 ASA/ABS enclosure, TPU loops and gaskets | Bambu Lab P1S (no HEPA — carbon only; #9 at TP3D, #27 at 3DInsumos) or Bambu Lab P2S (with HEPA; #12 at TP3D, #28 at 3DInsumos) | P1S `$ 1.480.900`; P2S `$ 2.081.900` | P1S `$ 1.302.007` (3DInsumos, #27); P2S `$ 1.830.406` (3DInsumos, #28) | P1S `$349` (reg. `$399`); P2S `$449` (reg. `$549`) | Refurbished P1S (#25, `$ 1.058.469` transfer or cash; carbon only); Creality K1C (#26, `$ 1.218.350`); Kobra S1 Combo (#10, `$ 1.574.990`); K2 Pro Combo (#11, `$ 2.009.999`) |
| Both phases with one printer | Bambu Lab P1S (no HEPA — carbon only; #9 at TP3D, #27 at 3DInsumos) or Bambu Lab P2S (with HEPA; #12 at TP3D, #28 at 3DInsumos) | P1S `$ 1.480.900`; P2S `$ 2.081.900` | P1S `$ 1.302.007` (3DInsumos, #27); P2S `$ 1.830.406` (3DInsumos, #28) | P1S `$349` (reg. `$399`); P2S `$449` (reg. `$549`) | Refurbished P1S (#25); Kobra S1 Combo (#10) |
| Precision gasket channels, snap-fit coupons, molds | Resin, only if FDM cannot hold the tolerances | `$ 518.990` (Photon Mono 4, #16) | `$ 468.388` (TP3D showroom cash, #16) | `$245` (Photon Mono 4, #16) | Other resin printers in section 3.3 |

## 5. Limitations and open questions

- **Two retailers, one day.** The ARS prices cover two Buenos Aires retailers on 2026-12-21 only: TP3D's in-stock printer listings (sections 3.1–3.3) and nine selected 3DInsumos listings (section 3.4). The US store column is a USD reference baseline, not an Argentine purchase option. The document does not compare other Argentine retailers, the used market, imports, or print services. ARS prices go stale quickly.
- **The 3DInsumos comparison is partial.** It covers nine models, not 3DInsumos's catalog. The other TP3D rows were not looked up there, so the absence of a 3DInsumos price does not mean 3DInsumos lacks the printer. "No in-stock listing" at TP3D means only that TP3D showed none on 2026-12-21.
- **Missing specifications.** The snapshot did not capture build volumes for #5, #9, #11, #12, and the resin printers, nozzle or bed temperatures for several rows, chamber filtration, or extruder type for most rows. These cells are `—`, not guesses. The 3DInsumos rows record prices and installments only, so nothing beyond price is known here about the Ender 3 V3 SE (#21) or K1C (#26). Warranty terms for the refurbished units at either retailer were not captured, except the Hellbot's.
- **Filtration was checked for the P1S and P2S only.** Their filtration notes (sections 3.2 and 4.2) come from Bambu Lab's manufacturer specifications, checked on 2026-12-21: activated carbon only and no factory HEPA filter on the P1S, and an integrated HEPA filter module on the P2S. They are manufacturer claims, and this project has made no air-quality measurement. Filtration was not checked for the other enclosed printers: the Kobra S1 Combo (#10), K2 Pro Combo (#11), Creator 5 Pro (#13), Kobra S1 Max Combo (#14), K2 PLUS Combo (#15), and K1C (#26).
- **The Hellbot row** was re-read from its listing because the initial capture did not reconcile (section 2). It is the only row whose retailer-listing details go beyond the initial capture. The P1S and P2S filtration notes are the only details taken from manufacturer specifications.
- **Resin technology labels** are TP3D's listing titles, not manufacturer specifications.
- **Running costs are excluded:** filament, resin, nozzles, build plates, a wash and cure station, and shipping.
- **Nothing has been printed.** Revisit this document after the first PETG print of the dev-kit case (once its CAD gaps are fixed), and again when the H2 enclosure CAD exists.

## Sources

- TP3D catalog, snapshot of 2026-12-21: <https://tp3d.com.ar/>. Each listing is linked from its row in sections 3.1–3.3.
- 3DInsumos catalog, snapshot of 2026-12-21 (nine selected in-stock listings): <https://3dinsumos.com.ar/>. Each listing is linked from its row in section 3.4.
- Bambu Lab manufacturer specifications for the P1S and P2S, checked 2026-12-21, for their chamber filtration (sections 3.2 and 4.2): <https://bambulab.com/>.
- Official US manufacturer stores, snapshot of 2026-12-21, for the `US store (USD)` column: Bambu Lab (<https://bambulab.com/>), Creality (<https://creality.com/>), Anycubic (<https://anycubic.com/>), and Flashforge (<https://flashforge.com/>).
- Dev-kit enclosure: [hardware/enclosure/prototype/README.md](../hardware/enclosure/prototype/README.md) and [internet-of-dogs-case.scad](../hardware/enclosure/prototype/internet-of-dogs-case.scad).
- Collar targets: [hardware-research.md](hardware-research.md), sections 1 and 5.
- H2 acceptance criteria: [ROADMAP.md](../ROADMAP.md), milestone H2.
