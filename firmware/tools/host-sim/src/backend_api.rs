//! Typed calls to the pet-tracker backend REST API
//! (`backend/src/pet_tracker/router.gleam`) over [`HttpClient`].
//!
//! Only the device token is secret: [`DeviceToken`] never prints it.

use std::fmt;

use serde_json::{Value, json};

use crate::http_client::{HttpClient, HttpError, HttpResponse};

/// A device bearer token (`ptk_` + 64 hex digits). `Debug` and `Display`
/// redact it.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceToken(String);

impl DeviceToken {
    /// Wraps a token.
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// The secret, for the `Authorization` header only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `ptk_` followed by 64 lowercase hex digits.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        self.0.strip_prefix("ptk_").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceToken(<redacted>)")
    }
}

impl fmt::Display for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ptk_<redacted, {} chars>", self.0.len())
    }
}

/// A failed API call: transport, or an unexpected status or body.
#[derive(Debug)]
pub enum ApiError {
    /// No HTTP status.
    Http(HttpError),
    /// A status other than the expected one.
    Status {
        /// The call.
        call: &'static str,
        /// The status received.
        status: u16,
        /// The body received.
        body: String,
    },
    /// The body is not the expected JSON.
    Body {
        /// The call.
        call: &'static str,
        /// What is missing or wrong.
        detail: String,
    },
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "{error}"),
            Self::Status { call, status, body } => {
                write!(f, "{call}: unexpected HTTP {status}: {body}")
            }
            Self::Body { call, detail } => write!(f, "{call}: unexpected body: {detail}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<HttpError> for ApiError {
    fn from(error: HttpError) -> Self {
        Self::Http(error)
    }
}

/// A device created by `POST /api/v1/devices`.
#[derive(Clone, Debug)]
pub struct CreatedDevice {
    /// Device UUID (lower case).
    pub id: String,
    /// One-time bearer token.
    pub token: DeviceToken,
    /// The device configuration the backend starts with.
    pub config: Value,
}

/// One stored telemetry row (`GET .../history`).
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryPoint {
    /// `recorded_at`, Unix seconds.
    pub recorded_at: u32,
    /// Latitude, degrees.
    pub latitude: f64,
    /// Longitude, degrees.
    pub longitude: f64,
    /// Battery percentage, if reported.
    pub battery_pct: Option<u8>,
}

/// One alert (`GET .../alerts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertRecord {
    /// `exited_safe_zone`, `entered_safe_zone`, `low_battery` or
    /// `critical_battery`.
    pub alert_type: String,
    /// `recorded_at` of the point that raised it, Unix seconds.
    pub recorded_at: u32,
    /// Human-readable message.
    pub message: String,
}

/// The backend API.
#[derive(Clone, Debug)]
pub struct BackendApi {
    client: HttpClient,
}

impl BackendApi {
    /// An API client for `base_url` (`http://host[:port]`).
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidUrl`].
    pub fn new(base_url: &str) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new(base_url)?,
        })
    }

    /// The normalised base URL.
    #[must_use]
    pub fn base_url(&self) -> String {
        self.client.base_url()
    }

    fn call(
        &self,
        call: &'static str,
        method: &str,
        path: &str,
        body: Option<&Value>,
        expected: u16,
    ) -> Result<Value, ApiError> {
        let body = body.map(Value::to_string);
        let response =
            self.client
                .request(method, path, &[], body.as_deref().map(str::as_bytes))?;
        if response.status != expected {
            return Err(ApiError::Status {
                call,
                status: response.status,
                body: response.text(),
            });
        }
        serde_json::from_slice(&response.body).map_err(|error| ApiError::Body {
            call,
            detail: error.to_string(),
        })
    }

    /// `GET /health`: `200 {"status":"ok",...}`.
    ///
    /// # Errors
    ///
    /// The backend is down or degraded.
    pub fn health(&self) -> Result<Value, ApiError> {
        let value = self.call("GET /health", "GET", "/health", None, 200)?;
        if value.get("status").and_then(Value::as_str) == Some("ok") {
            Ok(value)
        } else {
            Err(ApiError::Body {
                call: "GET /health",
                detail: value.to_string(),
            })
        }
    }

    /// `POST /api/v1/devices`.
    ///
    /// # Errors
    ///
    /// Anything but `201` with an `id` and a `device_token`.
    pub fn create_device(&self, name: &str, hardware_id: &str) -> Result<CreatedDevice, ApiError> {
        const CALL: &str = "POST /api/v1/devices";
        let value = self.call(
            CALL,
            "POST",
            "/api/v1/devices",
            Some(&json!({ "name": name, "hardware_id": hardware_id })),
            201,
        )?;
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| ApiError::Body {
                    call: CALL,
                    detail: format!("missing `{key}`"),
                })
        };
        Ok(CreatedDevice {
            id: text("id")?,
            token: DeviceToken::new(text("device_token")?),
            config: value.get("config").cloned().unwrap_or(Value::Null),
        })
    }

    /// `POST /api/v1/devices/:id/safe-zones` (a circle).
    ///
    /// # Errors
    ///
    /// Anything but `201`.
    pub fn create_safe_zone(
        &self,
        device_id: &str,
        name: &str,
        center: (f64, f64),
        radius_m: f64,
    ) -> Result<Value, ApiError> {
        self.call(
            "POST /api/v1/devices/:id/safe-zones",
            "POST",
            &format!("/api/v1/devices/{device_id}/safe-zones"),
            Some(&json!({
                "name": name,
                "center_lat": center.0,
                "center_lng": center.1,
                "radius_m": radius_m,
            })),
            201,
        )
    }

    /// `PATCH /api/v1/devices/:id/config`; returns the new configuration.
    ///
    /// # Errors
    ///
    /// Anything but `200`.
    pub fn patch_config(&self, device_id: &str, patch: &Value) -> Result<Value, ApiError> {
        self.call(
            "PATCH /api/v1/devices/:id/config",
            "PATCH",
            &format!("/api/v1/devices/{device_id}/config"),
            Some(patch),
            200,
        )
    }

    /// `GET /api/v1/devices/:id/config`: the current configuration.
    ///
    /// # Errors
    ///
    /// Anything but `200`.
    pub fn get_config(&self, device_id: &str) -> Result<Value, ApiError> {
        self.call(
            "GET /api/v1/devices/:id/config",
            "GET",
            &format!("/api/v1/devices/{device_id}/config"),
            None,
            200,
        )
    }

    /// `POST /api/v1/devices/:id/rotate-token`; returns the new token.
    ///
    /// # Errors
    ///
    /// Anything but `200` with a `device_token`.
    pub fn rotate_token(&self, device_id: &str) -> Result<DeviceToken, ApiError> {
        const CALL: &str = "POST /api/v1/devices/:id/rotate-token";
        let value = self.call(
            CALL,
            "POST",
            &format!("/api/v1/devices/{device_id}/rotate-token"),
            None,
            200,
        )?;
        value
            .get("device_token")
            .and_then(Value::as_str)
            .map(|token| DeviceToken::new(token.to_owned()))
            .ok_or_else(|| ApiError::Body {
                call: CALL,
                detail: "missing `device_token`".to_owned(),
            })
    }

    /// `POST /api/v1/telemetry/batch` with `Authorization: Bearer`.
    /// Returns the raw response, whatever its status.
    ///
    /// # Errors
    ///
    /// No status was obtained.
    pub fn post_batch(&self, token: &DeviceToken, body: &[u8]) -> Result<HttpResponse, HttpError> {
        let authorization = format!("Bearer {}", token.expose());
        self.client.request(
            "POST",
            "/api/v1/telemetry/batch",
            &[("Authorization", &authorization)],
            Some(body),
        )
    }

    /// `GET /api/v1/devices/:id/history?limit=5000`, oldest first.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed points.
    pub fn history(&self, device_id: &str) -> Result<Vec<HistoryPoint>, ApiError> {
        const CALL: &str = "GET /api/v1/devices/:id/history";
        let value = self.call(
            CALL,
            "GET",
            &format!("/api/v1/devices/{device_id}/history?limit=5000"),
            None,
            200,
        )?;
        let bad = |detail: &str| ApiError::Body {
            call: CALL,
            detail: detail.to_owned(),
        };
        let points = value
            .get("points")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("missing `points`"))?;
        points
            .iter()
            .map(|point| {
                Ok(HistoryPoint {
                    recorded_at: point
                        .get("recorded_at")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339)
                        .ok_or_else(|| bad("bad `recorded_at`"))?,
                    latitude: point
                        .get("latitude")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| bad("bad `latitude`"))?,
                    longitude: point
                        .get("longitude")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| bad("bad `longitude`"))?,
                    battery_pct: point
                        .get("battery_pct")
                        .and_then(Value::as_u64)
                        .and_then(|pct| u8::try_from(pct).ok()),
                })
            })
            .collect()
    }

    /// `GET /api/v1/devices/:id/alerts?limit=500`.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed alerts.
    pub fn alerts(&self, device_id: &str) -> Result<Vec<AlertRecord>, ApiError> {
        const CALL: &str = "GET /api/v1/devices/:id/alerts";
        let value = self.call(
            CALL,
            "GET",
            &format!("/api/v1/devices/{device_id}/alerts?limit=500"),
            None,
            200,
        )?;
        let bad = |detail: &str| ApiError::Body {
            call: CALL,
            detail: detail.to_owned(),
        };
        value
            .get("alerts")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("missing `alerts`"))?
            .iter()
            .map(|alert| {
                Ok(AlertRecord {
                    alert_type: alert
                        .get("alert_type")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad("missing `alert_type`"))?
                        .to_owned(),
                    recorded_at: alert
                        .get("recorded_at")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339)
                        .ok_or_else(|| bad("bad `recorded_at`"))?,
                    message: alert
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .collect()
    }
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff]Z` (UTC) into Unix seconds; the
/// fraction is truncated.
#[must_use]
pub fn parse_rfc3339(text: &str) -> Option<u32> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    let time = time.split('.').next()?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if date_parts.next().is_some()
        || time_parts.next().is_some()
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    u32::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
#[must_use]
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_redacted() {
        let token = DeviceToken::new(format!("ptk_{}", "a1".repeat(32)));
        assert!(token.is_well_formed());
        let rendered = format!("{token} {token:?}");
        assert!(!rendered.contains("a1a1"), "{rendered}");
        assert!(!DeviceToken::new("ptk_xyz".to_owned()).is_well_formed());
    }

    #[test]
    fn rfc3339_parsing() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-14T14:30:00Z"), Some(1_797_258_600));
        assert_eq!(
            parse_rfc3339("2026-12-14T14:30:00.123456Z"),
            Some(1_797_258_600)
        );
        assert_eq!(parse_rfc3339("2000-02-29T12:00:00Z"), Some(951_825_600));
        for bad in [
            "",
            "2026-12-14",
            "2026-12-14T14:30:00",
            "2026-13-01T00:00:00Z",
            "x-1-1T0:0:0Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }
}
