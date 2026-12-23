# JEPA-Based Intelligence Opportunities for a GPS Dog Tracker

> **Status:** exploratory proposal / research document. Nothing described here is implemented: `internet-of-dogs` has no IMU pipeline, no sensor dataset collection, and no JEPA training or inference in the firmware, the backend, or the app. The collar firmware has no motion sensor today (stationary detection uses GNSS), and the rev 1 plan is a 3-axis wake-on-motion accelerometer, not the 6-axis IMU assumed below. The core GPS tracking MVP does not depend on JEPA, and this proposal is not a milestone in [ROADMAP.md](../ROADMAP.md).
>
> **Related documents:**
>
> - [hardware-research.md](hardware-research.md): the collar's size, weight, and battery constraints, and the 3-axis accelerometer planned for rev 1 ([Supporting silicon](hardware-research.md#supporting-silicon)).
> - [firmware-architecture.md](firmware-architecture.md): the wake cycle, the flash telemetry queue, and the planned `MotionDetector` port a motion sensor would plug into (§7).
> - [power-budget.md](power-budget.md): the wake-cycle energy model that any IMU sampling rate would have to fit.
> - [backend-and-database.md](backend-and-database.md): the Elixir + TimescaleDB + PostGIS backend that would store sensor windows for offline analysis.
> - [location-privacy.md](location-privacy.md): the threat model for location history, which applies to any dataset collected for this research.
> - [ROADMAP.md](../ROADMAP.md): the work that comes first (M3 board bring-up, H1 bench validation, H2 rev 1 PCB), telemetry retention (B4), and community-map privacy (B5).

## 1. Overview

The core product is a lightweight wearable device that helps owners locate their dogs using GNSS/GPS and cellular connectivity (LTE-M). The initial MVP should focus on reliable location reporting, battery life, and a robust data pipeline.

JEPA (Joint Embedding Predictive Architecture) models could add a second layer of value: learning patterns from a dog's movement and routine rather than merely reporting coordinates.

The key distinction is:

- **Tracking answers:** Where is the dog?
- **Behavior intelligence answers:** What is the dog likely doing, what is typical for this individual, and what has changed?

JEPA should not be required for basic GPS tracking. It is an experimental intelligence layer that can be developed alongside or after the core tracker.

## 2. Potential Application Areas

### 2.1 Activity and Behavior Representation

**Goal:** Learn useful representations of movement from wearable sensor data.

Potential input signals:

- 3-axis accelerometer
- 3-axis gyroscope
- GNSS position, speed, and timestamps
- Optional contextual signals, such as time of day

Potential behaviors or states to investigate:

- Walking
- Running
- Resting
- Jumping
- Shaking
- Scratching
- Repeated or unusual movement patterns

A temporal JEPA-style model could be trained to predict representations of withheld or future portions of sensor sequences. The learned embeddings could then support downstream tasks such as activity classification or clustering.

**MVP note:** Start with a conventional baseline (for example, engineered IMU features plus a small classifier). Compare it with a JEPA-style representation-learning approach. This establishes whether the additional complexity provides measurable value.

### 2.2 Personalized Routine Modeling

**Goal:** Learn each dog's normal activity and movement patterns rather than applying one universal definition of normal behavior.

The system could build an individual baseline from:

- Activity levels across the day
- Typical rest and active periods
- Common walking durations
- Usual movement intensity
- Repeated routes and locations

A model could learn representations of daily or weekly sequences and identify meaningful deviations from the dog's own history.

This should be framed as behavioral change detection, not medical diagnosis. An alert may prompt an owner to observe the dog or consult a veterinarian; it should not claim to identify a disease.

### 2.3 Anomaly and Change Detection

**Goal:** Identify changes that differ from an individual dog's learned baseline.

Examples worth investigating:

- A sustained reduction in movement
- Unusually high activity during normal rest periods
- A change in typical walking duration
- Repeated movement patterns not seen in the baseline
- A sudden change in route or movement dynamics

A practical first implementation could use embeddings from a temporal encoder followed by a simple anomaly detector. Alerts should account for sensor noise, missing data, changes in routine, and false positives.

### 2.4 Trajectory and Route Modeling

**Goal:** Use location history and movement context to understand and predict likely movement patterns.

Potential capabilities:

- Learn frequently visited routes and areas
- Detect deviations from familiar routes
- Estimate likely short-term movement direction
- Identify recurring walking routines
- Provide context for geofence events

GPS data is noisy and may be unavailable indoors or in dense urban environments. A trajectory model should therefore include uncertainty and avoid presenting predictions as certain. Conventional map matching and statistical trajectory baselines should be evaluated before introducing JEPA.

### 2.5 Future Visual Understanding

If the product later includes access to video—for example, from a home camera or a separate camera device—video JEPA models could be explored for learning motion and behavior representations.

This is not a priority for the collar MVP. A camera would add significant weight, power consumption, privacy considerations, and hardware complexity.

## 3. Candidate JEPA Directions

### I-JEPA

I-JEPA learns visual representations by predicting representations of image regions from context. It may be relevant if the project later incorporates still images or visual data.

Repository: [facebookresearch/ijepa](https://github.com/facebookresearch/ijepa)

### V-JEPA

V-JEPA learns representations from video by predicting in latent space. It could be useful for offline research on canine movement and behavior using labeled or unlabeled video datasets.

Research code: [facebookresearch/jepa](https://github.com/facebookresearch/jepa)

### Temporal JEPA for Wearable Sensors

The most relevant research direction for the collar is a temporal JEPA-style architecture designed for multivariate time series.

Possible inputs:

- Accelerometer and gyroscope windows
- GPS-derived speed and displacement
- Time-of-day and elapsed-time features

A context encoder could process one portion of a sequence and predict the representation of a future or withheld segment produced by a target encoder. The resulting embeddings could be evaluated on activity recognition, clustering, personalized baseline learning, and anomaly detection.

This would likely require adapting an existing time-series architecture or implementing a suitable JEPA-style model. The project should not assume that a ready-made, dog-specific JEPA model exists.

## 4. Proposed System Architecture

```text
┌──────────────────────────────────────────────┐
│                 DOG TRACKER                  │
│                                              │
│  GNSS/GPS  ·  LTE-M modem  ·  IMU  · Battery │
└──────────────────────┬───────────────────────┘
                       │
                       ▼
┌──────────────────────────────────────────────┐
│               DATA COLLECTION                │
│                                              │
│  Timestamped sensor windows and GPS events   │
│  Device status, battery level, signal data   │
└──────────────────────┬───────────────────────┘
                       │ LTE-M
                       ▼
┌──────────────────────────────────────────────┐
│              BACKEND / STORAGE               │
│                                              │
│  Ingestion API · Time-series storage         │
│  Data validation · Device and dog profiles   │
└──────────────────────┬───────────────────────┘
                       │
                       ▼
┌──────────────────────────────────────────────┐
│                 AI LAYER                     │
│                                              │
│  Temporal encoder / JEPA-style representation│
│       ├── Activity analysis                  │
│       ├── Personalized routine embeddings    │
│       ├── Change and anomaly detection       │
│       └── Movement / trajectory analysis     │
└──────────────────────┬───────────────────────┘
                       │
                       ▼
┌──────────────────────────────────────────────┐
│                APPLICATION                   │
│                                              │
│  Live and historical map · Activity insights │
│  Routine summaries · Carefully calibrated    │
│  alerts                                      │
└──────────────────────────────────────────────┘
```

For the first versions, model inference and training should run on a server or development workstation. The ESP32-S3 should focus on sensor acquisition, basic preprocessing, power management, and data transmission. On-device inference can be considered later if a small model demonstrably fits the device's memory, compute, and energy budget.

In `internet-of-dogs` today, the device box is the ESP32-S3 firmware ([firmware-architecture.md](firmware-architecture.md)) and the backend / storage box is the Elixir + TimescaleDB + PostGIS service ([backend-and-database.md](backend-and-database.md)); the sensor-window collection and the AI layer do not exist yet.

## 5. Data Collection Strategy

A useful model depends on consistent, well-described data.

### Initial sensor set

| Signal | Purpose | Suggested collection approach |
| --- | --- | --- |
| Accelerometer | Movement intensity and patterns | Short, timestamped windows |
| Gyroscope | Rotation and movement dynamics | Synchronized with accelerometer |
| GNSS location | Position and route history | Periodic fixes |
| GNSS speed | Approximate movement speed | When available |
| Timestamp | Daily and weekly patterns | Every sample/window |
| Battery and connectivity | Device diagnostics | Periodic status reports |

The IMU is especially important because it can provide movement information even when GPS is unavailable or inaccurate.

### Data quality and labeling

- Keep sensor timestamps synchronized.
- Record sensor sampling rates and device orientation.
- Preserve missing-data indicators rather than silently filling gaps.
- Record firmware and hardware versions.
- Collect a small set of human-labeled activity examples for evaluation.
- Obtain owner consent and minimize collection of unnecessary location data.

The project should establish a clear data-retention and access policy, since location history can reveal owners' routines as well as a pet's movements. The existing threat model is in [location-privacy.md](location-privacy.md); telemetry retention is milestone B4 and community-map privacy is B5 in [ROADMAP.md](../ROADMAP.md).

## 6. MVP Roadmap

### Phase 1 — Reliable Tracking

**Objective:** Validate the physical device and end-to-end location pipeline.

- Build the GPS + LTE-M prototype.
- Confirm SIM activation and coverage.
- Send timestamped coordinates to a backend.
- Display the dog's current and historical locations.
- Measure battery life under realistic reporting intervals.

**Deliverable:** A dependable GPS tracker. No JEPA dependency.

### Phase 2 — Sensor Data Collection

**Objective:** Add movement sensing and create a usable dataset.

- Integrate a low-power 6-axis IMU.
- Define sampling rates and sensor windows.
- Store synchronized sensor and GPS data.
- Build basic data inspection and visualization tools.
- Collect consented data across different dogs and activities.

**Deliverable:** A documented, versioned dataset and baseline sensor pipeline.

### Phase 3 — Activity Baselines

**Objective:** Establish measurable behavior-recognition performance.

- Implement simple statistical and machine-learning baselines.
- Evaluate activity classification on held-out dogs and sessions.
- Measure the impact of sensor placement and orientation.
- Document uncertainty and common misclassifications.

**Deliverable:** A benchmark against which a JEPA-style model can be compared.

### Phase 4 — JEPA Research Prototype

**Objective:** Test whether self-supervised predictive representations improve performance.

- Train a temporal JEPA-style model on unlabeled sensor sequences.
- Compare its embeddings with supervised and self-supervised baselines.
- Evaluate activity recognition, clustering, and anomaly detection.
- Test generalization to dogs not seen during training.
- Measure compute requirements and inference latency.

**Deliverable:** An experiment report with reproducible metrics and a clear go/no-go decision.

### Phase 5 — Personalized Insights

**Objective:** Turn validated model outputs into useful owner-facing features.

- Learn per-dog activity and routine baselines.
- Detect sustained deviations with confidence estimates.
- Provide understandable summaries.
- Tune alert thresholds to reduce false alarms.
- Make it clear that insights are not veterinary diagnoses.

**Deliverable:** An opt-in behavioral insights feature.

## 7. Evaluation Criteria

JEPA should be adopted only if it offers a measurable advantage over simpler methods.

Suggested evaluation dimensions:

- **Activity recognition:** Macro-F1 and per-class precision/recall.
- **Generalization:** Performance on dogs and sessions excluded from training.
- **Anomaly detection:** False alerts per dog-day and detection delay.
- **Personalization:** Improvement over a population-level baseline.
- **Robustness:** Performance with missing GPS, sensor noise, and device orientation changes.
- **Efficiency:** Training cost, inference latency, memory use, and energy impact.
- **User value:** Whether insights are understandable and actionable.

Data splits should avoid leakage: windows from the same recording session or dog should not accidentally appear in both training and test sets when evaluating generalization to new dogs.

## 8. Hardware Implications

The initial tracker architecture can remain relatively simple:

- ESP32-S3 development board with SIM7080G modem (today the LILYGO T-SIM7080G-S3; see [firmware-architecture.md](firmware-architecture.md#3-verified-hardware-profile-and-safety-invariants-lilygo-t-sim7080g-s3) and [hardware-research.md](hardware-research.md))
- GNSS antenna
- LTE antenna
- Rechargeable battery and charging/protection circuitry
- 6-axis IMU (the rev 1 plan today is a 3-axis wake-on-motion accelerometer, see [hardware-research.md](hardware-research.md#supporting-silicon); for adding a sensor to the dev kit, see [firmware-architecture.md](firmware-architecture.md#7-extensibility-and-open-firmware-questions))
- 3D-printed enclosure and collar attachment

The IMU adds a relatively small hardware requirement compared with adding a camera. The team should verify the sensor's power consumption, sampling configuration, physical orientation, and firmware support before finalizing the enclosure.

The collar should not attempt to run a large JEPA model locally. Sensor collection and lightweight preprocessing are appropriate for the embedded device; model training and initial inference belong in the backend.

## 9. Risks and Open Questions

1. **Data availability:** Do we have enough varied, consented canine sensor data to train and evaluate useful representations?
2. **Ground truth:** How will activities be labeled, and how reliable are those labels?
3. **Generalization:** Will a model trained on some dogs work for different breeds, sizes, ages, and collar positions?
4. **Battery life:** What IMU sampling rate provides useful information without materially reducing battery life? ([power-budget.md](power-budget.md) budgets the rev 1 motion sensor only as a ~1 µA 3-axis LIS2DW12 for accelerometer gating, with no gyroscope or continuous sensor windows.)
5. **Connectivity:** How should data be buffered when LTE-M coverage is unavailable? (Today the firmware buffers telemetry in a 1 MiB power-loss-safe flash queue; see [firmware/README.md](../firmware/README.md#persistence).)
6. **GPS limitations:** How will the system handle indoor locations and urban multipath errors?
7. **Privacy:** How will location history be protected, retained, and shared? (See [location-privacy.md](location-privacy.md) and milestones B4 and B5 in [ROADMAP.md](../ROADMAP.md).)
8. **Model value:** Does JEPA outperform a simpler baseline enough to justify its complexity?

## 10. Recommendation

Build the tracker as a reliable GPS and sensor data-collection platform first. Add a low-power IMU to the hardware design, but keep the first firmware and backend simple.

In parallel, create a research pipeline for temporal JEPA-style learning. Begin with activity representations and personalized routine modeling, where IMU data provides a richer and more continuous signal than GPS alone.

The product opportunity is to evolve from a device that only answers **"Where is my dog?"** into a system that can also help answer **"What is typical for my dog, and what has changed?"**

The core principle is to treat JEPA as a hypothesis to validate, not as a requirement. Reliable tracking, good data, meaningful evaluation, and owner trust come first.
