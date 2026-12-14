//! Parser and validator for ESP-IDF partition table CSV files.
//!
//! Catches layout mistakes (misalignment, overlaps, overflowing the flash,
//! missing OTA metadata, label drift against `crates/storage`) in
//! `cargo test`, long before a board refuses to boot.

use std::collections::HashSet;
use std::fmt;

/// Flash size of the ESP32-S3-WROOM-1-N16R8 module on the T-SIM7080G-S3.
pub const FLASH_SIZE: u32 = 16 * 1024 * 1024;

/// First byte after the second-stage bootloader (`0x0..0x8000`) and the
/// partition table itself (`0x8000..0x9000`).
pub const FIRST_USABLE_OFFSET: u32 = 0x9000;

/// Required alignment of `app` partition offsets (flash MMU page).
pub const APP_ALIGN: u32 = 0x1_0000;

/// Required alignment of `data` partition offsets and of every size (sector).
pub const SECTOR_SIZE: u32 = 0x1000;

/// Size the ESP-IDF bootloader expects for the `otadata` partition.
pub const OTADATA_SIZE: u32 = 0x2000;

/// Longest partition label (the on-flash label field is 16 bytes).
pub const MAX_LABEL_LEN: usize = 16;

/// The board partition table, embedded at compile time.
pub const BOARD_PARTITIONS_CSV: &str =
    include_str!("../../../boards/lilygo-t-sim7080g-s3/partitions.csv");

/// Partition type column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionType {
    /// Firmware image slot.
    App,
    /// Data region.
    Data,
}

/// One row of a partition table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// Label.
    pub name: String,
    /// Type column.
    pub kind: PartitionType,
    /// Subtype column, verbatim.
    pub subtype: String,
    /// Start offset in bytes.
    pub offset: u32,
    /// Size in bytes.
    pub size: u32,
}

impl Partition {
    /// One past the last byte of the partition.
    #[must_use]
    pub fn end(&self) -> u64 {
        u64::from(self.offset) + u64::from(self.size)
    }

    fn is_ota_app(&self) -> bool {
        self.kind == PartitionType::App && self.subtype.starts_with("ota_")
    }
}

impl fmt::Display for Partition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            PartitionType::App => "app",
            PartitionType::Data => "data",
        };
        write!(
            f,
            "{:<10} {:<4} {:<9} {:#09x}..{:#09x} {:>8} KiB",
            self.name,
            kind,
            self.subtype,
            self.offset,
            self.end(),
            self.size / 1024
        )
    }
}

/// Parses a partition table CSV. Every row must have an explicit offset.
///
/// # Errors
///
/// A message naming the first malformed line.
pub fn parse(csv: &str) -> Result<Vec<Partition>, String> {
    csv.lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(number, line)| parse_row(line).map_err(|error| format!("line {number}: {error}")))
        .collect()
}

fn parse_row(line: &str) -> Result<Partition, String> {
    let mut fields = line.split(',').map(str::trim);
    let name = required_field(&mut fields, "name")?.to_owned();
    let kind = match required_field(&mut fields, "type")? {
        "app" => PartitionType::App,
        "data" => PartitionType::Data,
        other => return Err(format!("unsupported partition type `{other}`")),
    };
    let subtype = required_field(&mut fields, "subtype")?.to_owned();
    let offset = parse_number(required_field(&mut fields, "offset")?)?;
    let size = parse_number(required_field(&mut fields, "size")?)?;
    let _flags = fields.next();
    if fields.next().is_some() {
        return Err("too many columns".to_owned());
    }
    Ok(Partition {
        name,
        kind,
        subtype,
        offset,
        size,
    })
}

fn required_field<'a>(
    fields: &mut impl Iterator<Item = &'a str>,
    what: &str,
) -> Result<&'a str, String> {
    fields
        .next()
        .filter(|field| !field.is_empty())
        .ok_or_else(|| format!("missing {what}"))
}

/// Parses `0x`-prefixed hex, plain decimal, or decimal with a `K`/`M` suffix.
fn parse_number(text: &str) -> Result<u32, String> {
    let invalid = || format!("invalid number `{text}`");
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).map_err(|_| invalid());
    }
    let (digits, multiplier) = match text.char_indices().last() {
        Some((index, 'K' | 'k')) => (text.get(..index), 1024),
        Some((index, 'M' | 'm')) => (text.get(..index), 1024 * 1024),
        _ => (Some(text), 1),
    };
    digits
        .and_then(|digits| digits.parse::<u32>().ok())
        .and_then(|value| value.checked_mul(multiplier))
        .ok_or_else(invalid)
}

/// Validates a parsed table against `flash_size` and the labels that must
/// exist as `data` partitions.
///
/// # Errors
///
/// A message describing the first violated rule.
pub fn validate(
    partitions: &[Partition],
    flash_size: u32,
    required_data_labels: &[&str],
) -> Result<(), String> {
    if partitions.is_empty() {
        return Err("partition table is empty".to_owned());
    }

    let mut names = HashSet::new();
    for partition in partitions {
        let name = &partition.name;
        if name.len() > MAX_LABEL_LEN {
            return Err(format!("`{name}`: label longer than {MAX_LABEL_LEN} bytes"));
        }
        if !names.insert(name.as_str()) {
            return Err(format!("`{name}`: duplicate label"));
        }
        let align = match partition.kind {
            PartitionType::App => APP_ALIGN,
            PartitionType::Data => SECTOR_SIZE,
        };
        if partition.offset % align != 0 {
            return Err(format!(
                "`{name}`: offset {:#x} not aligned to {align:#x}",
                partition.offset
            ));
        }
        if partition.size == 0 || partition.size % SECTOR_SIZE != 0 {
            return Err(format!(
                "`{name}`: size {:#x} is not a non-zero multiple of {SECTOR_SIZE:#x}",
                partition.size
            ));
        }
        if partition.offset < FIRST_USABLE_OFFSET {
            return Err(format!(
                "`{name}`: offset {:#x} overlaps the bootloader or partition table",
                partition.offset
            ));
        }
        if partition.end() > u64::from(flash_size) {
            return Err(format!(
                "`{name}`: ends at {:#x}, beyond the {flash_size:#x}-byte flash",
                partition.end()
            ));
        }
    }

    for pair in partitions.windows(2) {
        if let [previous, next] = pair
            && u64::from(next.offset) < previous.end()
        {
            return Err(format!(
                "`{}` ({:#x}) overlaps or precedes `{}` (ends {:#x})",
                next.name,
                next.offset,
                previous.name,
                previous.end()
            ));
        }
    }

    validate_ota(partitions)?;

    for label in required_data_labels {
        if !partitions
            .iter()
            .any(|partition| partition.kind == PartitionType::Data && partition.name == *label)
        {
            return Err(format!("required data partition `{label}` is missing"));
        }
    }
    Ok(())
}

fn validate_ota(partitions: &[Partition]) -> Result<(), String> {
    let mut ota_apps = partitions.iter().filter(|partition| partition.is_ota_app());
    let Some(first_slot) = ota_apps.next() else {
        return Ok(());
    };
    if let Some(slot) = ota_apps.clone().find(|slot| slot.size != first_slot.size) {
        return Err(format!(
            "OTA slots `{}` and `{}` differ in size",
            first_slot.name, slot.name
        ));
    }
    if ota_apps.count() == 0 {
        return Err("OTA needs at least two ota_N app slots".to_owned());
    }
    let otadata: Vec<_> = partitions
        .iter()
        .filter(|partition| partition.kind == PartitionType::Data && partition.subtype == "ota")
        .collect();
    match otadata.as_slice() {
        [single] if single.size == OTADATA_SIZE => Ok(()),
        [single] => Err(format!(
            "`{}` must be exactly {OTADATA_SIZE:#x} bytes",
            single.name
        )),
        _ => Err("OTA slots require exactly one `otadata` partition".to_owned()),
    }
}

/// Bytes of flash not assigned to any partition (including alignment gaps).
#[must_use]
pub fn unallocated_bytes(partitions: &[Partition], flash_size: u32) -> u64 {
    let used: u64 = partitions
        .iter()
        .map(|partition| u64::from(partition.size))
        .sum();
    u64::from(flash_size).saturating_sub(u64::from(FIRST_USABLE_OFFSET) + used)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "# Name, Type, SubType, Offset, Size, Flags\n";

    fn table(rows: &str) -> Vec<Partition> {
        parse(&format!("{HEADER}{rows}")).unwrap()
    }

    #[test]
    fn parses_numbers_in_every_supported_notation() {
        assert_eq!(parse_number("0x9000"), Ok(0x9000));
        assert_eq!(parse_number("4096"), Ok(4096));
        assert_eq!(parse_number("64K"), Ok(0x1_0000));
        assert_eq!(parse_number("3M"), Ok(0x30_0000));
        assert!(parse_number("0xZZ").is_err());
        assert!(parse_number("K").is_err());
        assert!(parse_number("5000M").is_err(), "overflow must be rejected");
    }

    #[test]
    fn rejects_malformed_rows() {
        assert!(parse("nvs, data, nvs, 0x9000").is_err());
        assert!(parse("nvs, rom, nvs, 0x9000, 0x1000").is_err());
        assert!(parse("nvs, data, nvs, 0x9000, 0x1000, , extra").is_err());
    }

    #[test]
    fn rejects_overlaps_and_misalignment() {
        let overlapping =
            table("a, data, undefined, 0x9000, 0x2000,\nb, data, undefined, 0xa000, 0x1000,\n");
        assert!(
            validate(&overlapping, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("overlaps")
        );

        let misaligned_app = table("app0, app, factory, 0x18000, 0x10000,\n");
        assert!(
            validate(&misaligned_app, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("aligned")
        );

        let in_bootloader = table("a, data, undefined, 0x8000, 0x1000,\n");
        assert!(
            validate(&in_bootloader, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("bootloader")
        );

        let too_big = table("a, data, undefined, 0x9000, 0x1000000,\n");
        assert!(
            validate(&too_big, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("beyond")
        );
    }

    #[test]
    fn ota_requires_otadata_and_matching_slots() {
        let no_otadata =
            table("app0, app, ota_0, 0x10000, 0x10000,\napp1, app, ota_1, 0x20000, 0x10000,\n");
        assert!(
            validate(&no_otadata, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("otadata")
        );

        let uneven = table(
            "otadata, data, ota, 0x9000, 0x2000,\napp0, app, ota_0, 0x10000, 0x10000,\napp1, app, ota_1, 0x20000, 0x20000,\n",
        );
        assert!(
            validate(&uneven, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("differ")
        );

        let single_slot =
            table("otadata, data, ota, 0x9000, 0x2000,\napp0, app, ota_0, 0x10000, 0x10000,\n");
        assert!(
            validate(&single_slot, FLASH_SIZE, &[])
                .unwrap_err()
                .contains("two")
        );
    }

    #[test]
    fn reports_missing_required_labels() {
        let rows = table("a, data, undefined, 0x9000, 0x1000,\n");
        assert!(validate(&rows, FLASH_SIZE, &["a"]).is_ok());
        assert!(
            validate(&rows, FLASH_SIZE, &["telemetry"])
                .unwrap_err()
                .contains("telemetry")
        );
    }
}
