use serde::Deserialize;

use crate::response::{Deserializer, Error};
use crate::{Address, Checksum, frame};

/// A request, as the display receives it
///
/// The display answers a [`Write`](Request::Write) with an [`Ack`](super::Ack),
/// and a [`Read`](Request::Read) with [`Data`](super::Data): see
/// [`Response`](super::Response).
///
/// # Examples
///
/// ```rust
/// use dguscard::device::Request;
/// use dguscard::{Address, Crc};
///
/// // Write 0x0002 to 0x1000, as in DWIN's guide.
/// let frame = [0x5A, 0xA5, 0x05, 0x82, 0x10, 0x00, 0x00, 0x02];
/// let Request::Write(addr, mut payload) = Request::from_bytes(&frame, Crc::off()).unwrap() else {
///     panic!("expected a write")
/// };
/// assert_eq!(addr, Address::Word(0x1000));
/// assert_eq!(payload.take::<u16>().unwrap(), 2);
/// ```
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Request<'de> {
    /// Write the payload from the address on: `0x80`, `0x82`, `0x84` or `0x86`.
    Write(Address, Payload<'de>),
    /// Read from the address on: `0x81`, `0x83` or `0x87`.
    ///
    /// The length counts the address space's units: bytes for
    /// [`Address::Register`], words for [`Address::Word`] and double words
    /// for [`Address::Dword`].
    Read(Address, u8),
}

impl<'de> Request<'de> {
    /// Looks for a request within a byte slice.
    /// The unused portion (if any) of the byte slice is not returned.
    /// The byte slice is expected to contain a full request, including header, length, and CRC if enabled.
    ///
    /// Pass [`Crc::on()`][crate::Crc::on] or [`Crc::off()`][crate::Crc::off] for
    /// `crc`, matching how the display is configured.
    pub fn from_bytes<K: Checksum>(input: &'de [u8], crc: Option<K>) -> Result<Self, Error> {
        let (request, _) = Self::take_from_bytes(input, crc)?;
        Ok(request)
    }

    /// Looks for a request within a byte slice.
    /// The unused portion (if any) of the byte slice is returned for further usage.
    /// The byte slice is expected to contain a full request, including header, length, and CRC if enabled.
    ///
    /// Pass [`Crc::on()`][crate::Crc::on] or [`Crc::off()`][crate::Crc::off] for
    /// `crc`, matching how the display is configured.
    pub fn take_from_bytes<K: Checksum>(input: &'de [u8], crc: Option<K>) -> Result<(Self, &'de [u8]), Error> {
        let (input, rest) = frame::split(input, crc)?;
        Ok((Self::from_content_bytes(input)?, rest))
    }

    /// Looks for a request within a byte slice.
    /// The data byte slice is expected to contain the command and data section of the request,
    /// i.e. excluding header, length, and CRC if enabled.
    /// Intended to be used with an [`Accumulator`](super::Accumulator).
    pub fn from_content_bytes(input: &'de [u8]) -> Result<Self, Error> {
        let mut deserializer = Deserializer { input };
        let [code] = take(&mut deserializer)?;
        let addr = take_addr(&mut deserializer, code)?;
        // Reads have the odd codes
        if code % 2 == 1 {
            let [len] = take(&mut deserializer)?;
            Ok(Request::Read(addr, len))
        } else {
            Ok(Request::Write(addr, Payload { deserializer }))
        }
    }
}

/// Takes a framing field, `N` bytes, without going through `serde`.
fn take<const N: usize>(deserializer: &mut Deserializer<'_>) -> Result<[u8; N], Error> {
    deserializer.take_chunk().ok_or(Error::UnexpectedEnd)
}

/// Takes the address that follows the command `code`, read or write.
fn take_addr(deserializer: &mut Deserializer<'_>, code: u8) -> Result<Address, Error> {
    // A read's code is one above its write's.
    Ok(match code & !1 {
        Address::REGISTER => {
            let [page, addr] = take(deserializer)?;
            Address::Register(page, addr)
        }
        Address::WORD => Address::Word(u16::from_be_bytes(take(deserializer)?)),
        Address::DWORD => Address::Dword(u32::from_be_bytes(take(deserializer)?)),
        // The curve buffer is write only: there is no `0x85`.
        Address::CURVE if code == Address::CURVE => {
            let [ch_mode] = take(deserializer)?;
            Address::Curve(ch_mode)
        }
        _ => return Err(Error::UnknownCmd),
    })
}

/// The data of a [`Request::Write`], with a [`serde`] compatible deserializer
/// over its not-yet-taken bytes.
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Payload<'de> {
    deserializer: Deserializer<'de>,
}

impl<'de> Payload<'de> {
    /// Returns the remaining, not-yet-taken bytes of the payload.
    pub const fn as_bytes(&self) -> &'de [u8] {
        self.deserializer.input
    }

    /// Removes a `T` from the payload and returns it.
    pub fn take<T: Deserialize<'de>>(&mut self) -> Result<T, Error> {
        T::deserialize(&mut self.deserializer)
    }

    /// Returns the number of remaining bytes in the payload.
    pub const fn len(&self) -> usize {
        self.deserializer.input.len()
    }

    /// Returns true if the payload does not contain any remaining bytes.
    pub const fn is_empty(&self) -> bool {
        self.deserializer.input.is_empty()
    }
}
