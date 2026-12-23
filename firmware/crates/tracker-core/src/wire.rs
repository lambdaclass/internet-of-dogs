//! Bounds-checked little-endian cursors, and the CRC-32, of the firmware's
//! binary layouts ([`crate::rtc_state`], and the flash records and
//! `otadata` in the `storage` crate).
//!
//! Neither cursor can index out of bounds: a short buffer turns into `None`
//! (reads) or a sticky overflow flag (writes), so codecs built on them keep
//! the crate's no-panic policy without `unwrap` or slice indexing.

/// Feeds `bytes` into a CRC-32 register that holds `init`, and returns the
/// register (reflected polynomial `0xEDB8_8320`).
///
/// The initial value and the final XOR are the caller's, because the two
/// users differ: [`crate::rtc_state::crc32`] is the IEEE CRC (starts from
/// `0xFFFF_FFFF`), the ESP-IDF `otadata` CRC starts from 0. Both invert the
/// result.
///
/// Bitwise and table-free: the inputs are a few dozen bytes, so speed is
/// irrelevant and 1 KiB of lookup table in flash is not worth it.
#[must_use]
pub const fn crc32_update(init: u32, bytes: &[u8]) -> u32 {
    let mut crc = init;
    let mut rest = bytes;
    while let [byte, tail @ ..] = rest {
        crc ^= *byte as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            bit += 1;
        }
        rest = tail;
    }
    crc
}

/// Sequential little-endian writer into a caller-provided buffer.
#[derive(Debug)]
pub struct ByteWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
    overflow: bool,
}

impl<'a> ByteWriter<'a> {
    /// Starts writing at the beginning of `buf`.
    #[must_use]
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self {
            buf,
            pos: 0,
            overflow: false,
        }
    }

    /// Appends raw bytes. On overflow nothing is written and the writer is
    /// marked as failed; see [`Self::finish`].
    pub fn put(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        let Some(end) = self.pos.checked_add(bytes.len()) else {
            self.overflow = true;
            return;
        };
        match self.buf.get_mut(self.pos..end) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.pos = end;
            }
            None => self.overflow = true,
        }
    }

    /// Appends one byte.
    pub fn put_u8(&mut self, value: u8) {
        self.put(&[value]);
    }

    /// Appends a little-endian `u16`.
    pub fn put_u16(&mut self, value: u16) {
        self.put(&value.to_le_bytes());
    }

    /// Appends a little-endian `i16`.
    pub fn put_i16(&mut self, value: i16) {
        self.put(&value.to_le_bytes());
    }

    /// Appends a little-endian `u32`.
    pub fn put_u32(&mut self, value: u32) {
        self.put(&value.to_le_bytes());
    }

    /// Appends a little-endian `i32`.
    pub fn put_i32(&mut self, value: i32) {
        self.put(&value.to_le_bytes());
    }

    /// Appends the IEEE 754 bit pattern of `value`, little-endian.
    pub fn put_f32(&mut self, value: f32) {
        self.put(&value.to_le_bytes());
    }

    /// Bytes written so far.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.pos
    }

    /// Total bytes written, or `None` if any write did not fit.
    #[must_use]
    pub const fn finish(self) -> Option<usize> {
        if self.overflow { None } else { Some(self.pos) }
    }
}

/// Sequential little-endian reader over a byte slice.
#[derive(Clone, Copy, Debug)]
pub struct ByteReader<'a> {
    rest: &'a [u8],
}

impl<'a> ByteReader<'a> {
    /// Starts reading at the beginning of `bytes`.
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    /// Takes the next `N` bytes, or `None` if fewer remain (nothing is
    /// consumed in that case).
    pub fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.rest.split_first_chunk::<N>()?;
        self.rest = tail;
        Some(*head)
    }

    /// Takes the next `len` bytes, or `None` if fewer remain (nothing is
    /// consumed in that case).
    pub fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.rest.split_at_checked(len)?;
        self.rest = tail;
        Some(head)
    }

    /// Reads one byte.
    pub fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|[byte]| byte)
    }

    /// Reads a little-endian `u16`.
    pub fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    /// Reads a little-endian `i16`.
    pub fn i16(&mut self) -> Option<i16> {
        self.take().map(i16::from_le_bytes)
    }

    /// Reads a little-endian `u32`.
    pub fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    /// Reads a little-endian `i32`.
    pub fn i32(&mut self) -> Option<i32> {
        self.take().map(i32::from_le_bytes)
    }

    /// Reads a little-endian IEEE 754 `f32` bit pattern (may be NaN; callers
    /// validate).
    pub fn f32(&mut self) -> Option<f32> {
        self.take().map(f32::from_le_bytes)
    }

    /// Bytes not yet consumed.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.rest.len()
    }

    /// `true` once every byte has been consumed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_and_reader_round_trip_every_width() {
        let mut buf = [0_u8; 17];
        let mut writer = ByteWriter::new(&mut buf);
        writer.put_u8(0xAB);
        writer.put_u16(0x1234);
        writer.put_i16(-2);
        writer.put_u32(0xDEAD_BEEF);
        writer.put_i32(-34_603_700);
        writer.put_f32(-1.5);
        assert_eq!(writer.finish(), Some(17));

        let mut reader = ByteReader::new(&buf);
        assert_eq!(reader.u8(), Some(0xAB));
        assert_eq!(reader.u16(), Some(0x1234));
        assert_eq!(reader.i16(), Some(-2));
        assert_eq!(reader.u32(), Some(0xDEAD_BEEF));
        assert_eq!(reader.i32(), Some(-34_603_700));
        assert_eq!(reader.f32(), Some(-1.5));
        assert!(reader.is_empty());
        assert_eq!(reader.u8(), None);
    }

    #[test]
    fn writer_overflow_is_sticky_and_writes_nothing() {
        let mut buf = [0_u8; 3];
        let mut writer = ByteWriter::new(&mut buf);
        writer.put_u16(0xFFFF);
        writer.put_u16(0xFFFF); // does not fit
        writer.put_u8(0xFF); // would fit, but the writer already failed
        assert_eq!(writer.position(), 2);
        assert_eq!(writer.finish(), None);
        assert_eq!(buf, [0xFF, 0xFF, 0x00]);
    }

    #[test]
    fn reader_short_read_consumes_nothing() {
        let mut reader = ByteReader::new(&[1, 2, 3]);
        assert_eq!(reader.u32(), None);
        assert_eq!(reader.bytes(4), None);
        assert_eq!(reader.remaining(), 3);
        assert_eq!(reader.u16(), Some(0x0201));
    }

    #[test]
    fn reader_takes_runtime_lengths() {
        let mut reader = ByteReader::new(b"\x02apn");
        let len = reader.u8().map(usize::from).unwrap();
        assert_eq!(reader.bytes(len), Some(&b"ap"[..]));
        assert_eq!(reader.bytes(0), Some(&b""[..]));
        assert_eq!(reader.bytes(1), Some(&b"n"[..]));
        assert!(reader.is_empty());
    }

    #[test]
    fn crc32_update_is_the_raw_register() {
        // Standard check value: IEEE init and final XOR.
        assert_eq!(!crc32_update(u32::MAX, b"123456789"), 0xCBF4_3926);
        // Splitting the input does not change the result.
        let head = crc32_update(u32::MAX, b"1234");
        assert_eq!(!crc32_update(head, b"56789"), 0xCBF4_3926);
        assert_eq!(crc32_update(7, b""), 7);
    }
}
