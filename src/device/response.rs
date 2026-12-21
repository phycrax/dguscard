use core::marker::PhantomData;

use serde::Serialize;

#[cfg(feature = "heapless")]
use crate::request::HVec;
use crate::request::{Error, Serializer, Slice, Storage};
use crate::{Address, Checksum, Crc, FRAME_OVERHEAD, HEADER, MAX_CONTENT_LEN, Sealed};

/// Response builder, the display's answer to a request
///
/// Mirrors [`request::Request`](crate::request::Request): output type,
/// checksum and errors work the same way. A response is built from an
/// [`Address`] and a kind, [`Ack`] or [`Data`]. Only a
/// [`Response<Data, S, K>`] can be pushed into, so an ack cannot carry data.
///
/// A read's answer and an auto-upload, which the display sends unasked when a
/// touch control changes a variable, are the same [`Data`] frame.
///
/// # Example
///
/// ```rust
/// use dguscard::device::{Ack, Data, Response};
/// use dguscard::{Address, Crc};
///
/// let buf = &mut [0u8; 50];
///
/// // Answer a write.
/// let frame = Response::with_slice(buf, Address::Word(0x1000), Ack, Crc::on())
///     .unwrap()
///     .finalize()
///     .unwrap();
/// assert_eq!(frame, [0x5A, 0xA5, 0x05, 0x82, b'O', b'K', 0xA5, 0xEF]);
///
/// // Upload the 0x005A a touch left at 0x1001, as in DWIN's guide.
/// let mut upload = Response::with_slice(buf, Address::Word(0x1001), Data(1), Crc::off()).unwrap();
/// upload.push(&0x005A_u16).unwrap();
/// let frame = upload.finalize().unwrap();
/// assert_eq!(frame, [0x5A, 0xA5, 0x06, 0x83, 0x10, 0x01, 0x01, 0x00, 0x5A]);
/// ```
///
/// An ack takes no data:
///
/// ```compile_fail
/// # use dguscard::device::{Ack, Response};
/// # use dguscard::{Address, Crc};
/// let buf = &mut [0u8; 20];
/// let mut frame = Response::with_slice(buf, Address::Word(0), Ack, Crc::off()).unwrap();
/// frame.push(&42u8).unwrap();
/// ```
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Response<R, S: Storage, K: Checksum = Crc> {
    serializer: Serializer<S>,
    crc: Option<K>,
    reply: PhantomData<R>,
}

impl<'a, R: Reply, K: Checksum> Response<R, Slice<'a>, K> {
    /// Returns a new builder that uses a [`Slice`] as a given backing buffer.
    /// The response will be finalized as [`u8`] slice.
    ///
    /// Pass [`Crc::on()`] or [`Crc::off()`] for `crc`, or `Some(&mut ..)` to
    /// lend your own [`Checksum`] implementation.
    pub fn with_slice(buf: &'a mut [u8], addr: Address, reply: R, crc: Option<K>) -> Result<Self, Error> {
        Self::new(Slice::new(buf), addr, reply, crc)
    }
}

#[cfg(feature = "heapless")]
impl<R: Reply, K: Checksum, const N: usize> Response<R, HVec<N>, K> {
    /// Returns a new builder that uses [`HVec`] as a buffer.
    /// The response will be finalized as [`Vec<u8, N>`][heapless::Vec].
    ///
    /// Pass [`Crc::on()`] or [`Crc::off()`] for `crc`, or `Some(&mut ..)` to
    /// lend your own [`Checksum`] implementation.
    pub fn with_hvec(addr: Address, reply: R, crc: Option<K>) -> Result<Self, Error> {
        Self::new(HVec::new(), addr, reply, crc)
    }
}

impl<S, O, K> Response<Data, S, K>
where
    S: Storage<Output = O>,
    K: Checksum,
{
    /// Appends a `T` into the [`Response<Data, S, K>`].
    pub fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        value.serialize(&mut self.serializer)
    }
}

impl<R, S, O, K> Response<R, S, K>
where
    R: Reply,
    S: Storage<Output = O>,
    K: Checksum,
{
    /// Returns a new builder with an output type that implements [`Storage`] trait.
    /// The response will be finalized as the given output type.
    /// It should rarely be necessary to directly use this function unless you implemented your own [`Storage`].
    ///
    /// For an [`Ack`], `addr` is the address of the write being answered.
    /// Only its kind goes on the wire, in the command code.
    pub fn new(output: S, addr: Address, reply: R, crc: Option<K>) -> Result<Self, Error> {
        // Repeats `Request::new` rather than sharing a helper with it: at
        // `opt-level = "z"` a shared helper stays out of line, which costs
        // the host's firmware flash.
        let mut serializer = Serializer { output };
        // Push header
        HEADER.serialize(&mut serializer)?;
        // Push length placeholder
        0u8.serialize(&mut serializer)?;
        // Push command code
        addr.code(reply.wlen().is_some()).serialize(&mut serializer)?;
        let Some(wlen) = reply.wlen() else {
            // An ack carries no address, only `OK`
            serializer.output.try_extend(b"OK")?;
            return Ok(Self {
                serializer,
                crc,
                reply: PhantomData,
            });
        };
        // Push address
        match addr {
            Address::Register(page, addr) => {
                page.serialize(&mut serializer)?;
                addr.serialize(&mut serializer)?;
            }
            Address::Word(addr) => addr.serialize(&mut serializer)?,
            Address::Dword(addr) => addr.serialize(&mut serializer)?,
            Address::Curve(ch_mode) => ch_mode.serialize(&mut serializer)?,
        }
        // Push length
        wlen.serialize(&mut serializer)?;
        Ok(Self {
            serializer,
            crc,
            reply: PhantomData,
        })
    }

    /// Finalizes the response, appending the checksum if the builder was
    /// given one, and returns the output.
    pub fn finalize(mut self) -> Result<O, Error> {
        if let Some(crc) = self.crc.as_mut() {
            let sum = crc.compute(&self.serializer.output[FRAME_OVERHEAD..]);
            self.serializer.output.try_extend(&sum.to_le_bytes())?;
        }
        let content_len = self.serializer.output.len() - FRAME_OVERHEAD;
        if content_len > MAX_CONTENT_LEN {
            return Err(Error::OversizedFrame);
        }
        self.serializer.output[2] = content_len as u8;
        Ok(self.serializer.output.finalize())
    }
}

/// Answers a write
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ack;

/// Carries data with its length, answering a read or uploaded unasked
///
/// The length counts the address space's units, like a
/// [`Request::Read`](super::Request::Read)'s: bytes for
/// [`Address::Register`], words for [`Address::Word`] and double words for
/// [`Address::Dword`].
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Data(pub u8);

/// Response kind trait (sealed)
///
/// Implemented by [`Ack`] and [`Data`]. Users are responsible for valid
/// parameters, such as a length that matches the data pushed.
#[expect(private_bounds)]
pub trait Reply: Sealed {
    /// Returns the length for data, or `None` for an ack.
    fn wlen(&self) -> Option<u8>;
}

impl Sealed for Ack {}
impl Reply for Ack {
    fn wlen(&self) -> Option<u8> {
        None
    }
}

impl Sealed for Data {}
impl Reply for Data {
    fn wlen(&self) -> Option<u8> {
        Some(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checksum that returns a fixed value, so the trailer is unmistakable.
    struct StubCrc;

    impl Checksum for StubCrc {
        fn compute(&mut self, _data: &[u8]) -> u16 {
            0xAABB
        }
    }

    #[test]
    fn user_checksum_is_used_and_written_little_endian() {
        let buf = &mut [0u8; 20];
        let mut stub = StubCrc;
        let output = Response::with_slice(buf, Address::Word(0x1234), Ack, Some(&mut stub))
            .unwrap()
            .finalize()
            .unwrap();
        assert_eq!(output, &[0x5A, 0xA5, 5, 0x82, b'O', b'K', 0xBB, 0xAA]);
    }

    #[test]
    fn buffer_full() {
        let buf = &mut [0u8; 8];
        let mut reply = Response::with_slice(buf, Address::Word(0x1234), Data(2), Crc::off()).unwrap();
        assert_eq!(reply.push(&0x1122_3344_u32), Err(Error::BufferFull));
    }
}
