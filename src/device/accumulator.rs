use super::Request;
use crate::frame::{Fed, Framer};
use crate::response::Error;
use crate::{Checksum, Crc};

/// An [`Accumulator`] that owns a `[u8; N]` buffer.
///
/// Construct with [`ArrayAccumulator::new`].
pub type ArrayAccumulator<const N: usize, K = Crc> = Accumulator<[u8; N], K>;

/// An [`Accumulator`] that borrows its buffer.
///
/// Construct with [`SliceAccumulator::new`].
pub type SliceAccumulator<'a, K = Crc> = Accumulator<&'a mut [u8], K>;

/// An accumulator used to collect chunked requests
///
/// Mirrors [`response::Accumulator`](crate::response::Accumulator), for the
/// display's side of the link. A buffer of 255 bytes holds any frame.
///
/// # Example
///
/// ```rust
/// use dguscard::device::{ArrayAccumulator, FeedResult, Request};
/// use dguscard::{Address, Crc};
///
/// let mut acc = ArrayAccumulator::<255>::new(Crc::on());
///
/// // A read of the version, with CRC, arriving in two pieces.
/// let FeedResult::Consumed = acc.feed(&[0x5A, 0xA5, 0x06, 0x83]) else {
///     panic!("expected the rest to come")
/// };
/// let FeedResult::Success(Request::Read(addr, wlen), rest) = acc.feed(&[0x00, 0x0F, 0x01, 0xED, 0x90]) else {
///     panic!("expected a read")
/// };
/// assert_eq!((addr, wlen), (Address::Word(0x000F), 1));
/// assert!(rest.is_empty());
/// ```
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Accumulator<B: AsRef<[u8]> + AsMut<[u8]>, K: Checksum = Crc> {
    framer: Framer<B, K>,
}

/// The result of feeding the accumulator
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FeedResult<'de, 'a> {
    /// Consumed all data, still pending.
    Consumed,
    /// Accumulation failed. Contains remaining section of input, if any.
    Error(Error, &'a [u8]),
    /// Accumulation successful. Contains a request and remaining section of input, if any.
    Success(Request<'de>, &'a [u8]),
}

impl<const N: usize, K: Checksum> ArrayAccumulator<N, K> {
    /// Create a new accumulator backed by an owned `[u8; N]`.
    ///
    /// Pass [`Crc::on()`] or [`Crc::off()`] for `crc`, matching how the display
    /// is configured, or `Some(..)` to supply your own [`Checksum`].
    pub const fn new(crc: Option<K>) -> Self {
        Self::with_buffer([0; N], crc)
    }
}

impl<'a, K: Checksum> SliceAccumulator<'a, K> {
    /// Create a new accumulator backed by a borrowed buffer.
    ///
    /// Pass [`Crc::on()`] or [`Crc::off()`] for `crc`, matching how the display
    /// is configured, or `Some(..)` to supply your own [`Checksum`].
    pub const fn new(buf: &'a mut [u8], crc: Option<K>) -> Self {
        Self::with_buffer(buf, crc)
    }
}

impl<B: AsRef<[u8]> + AsMut<[u8]>, K: Checksum> Accumulator<B, K> {
    /// Create a new accumulator.
    ///
    /// It should rarely be necessary to call this directly:
    /// [`ArrayAccumulator::new`] and [`SliceAccumulator::new`] cover the two common cases.
    ///
    /// Pass [`Crc::on()`] or [`Crc::off()`] for `crc`, matching how the display
    /// is configured, or `Some(..)` to supply your own [`Checksum`].
    pub const fn with_buffer(buf: B, crc: Option<K>) -> Self {
        Accumulator {
            framer: Framer::new(buf, crc),
        }
    }

    /// Appends data to the internal buffer and attempts to grab a [`Request`].
    pub fn feed<'de, 'a>(&'de mut self, input: &'a [u8]) -> FeedResult<'de, 'a> {
        match self.framer.feed(input) {
            Fed::Consumed => FeedResult::Consumed,
            Fed::Error(e, remaining) => FeedResult::Error(e, remaining),
            Fed::Frame(len, remaining) => match Request::from_content_bytes(self.framer.content(len)) {
                Ok(request) => FeedResult::Success(request, remaining),
                Err(e) => FeedResult::Error(e, remaining),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Address;

    #[test]
    fn resyncs_after_garbage() {
        let mut acc = ArrayAccumulator::<255>::new(Crc::off());
        let mut input: &[u8] = &[0x00, 0xFF, 0x5A, 0xA5, 0x04, 0x83, 0x00, 0x14, 0x01];

        let mut errors = 0;
        let request = loop {
            input = match acc.feed(input) {
                FeedResult::Error(Error::BadHeader, rest) => {
                    errors += 1;
                    rest
                }
                FeedResult::Success(request, rest) => {
                    assert!(rest.is_empty());
                    break request;
                }
                other => panic!("unexpected {other:?}"),
            };
        };
        assert_eq!(errors, 2);
        assert!(matches!(request, Request::Read(Address::Word(0x0014), 1)));
    }

    #[test]
    fn several_requests_in_one_feed() {
        let mut acc = ArrayAccumulator::<255>::new(Crc::off());
        let input = &[
            0x5A, 0xA5, 0x05, 0x82, 0x10, 0x00, 0x00, 0x01, 0x5A, 0xA5, 0x04, 0x83, 0x10, 0x00, 0x01,
        ];

        let FeedResult::Success(Request::Write(addr, mut payload), rest) = acc.feed(input) else {
            panic!("expected a write")
        };
        assert_eq!((addr, payload.take::<u16>().unwrap()), (Address::Word(0x1000), 1));

        let FeedResult::Success(Request::Read(addr, 1), rest) = acc.feed(rest) else {
            panic!("expected a read")
        };
        assert_eq!(addr, Address::Word(0x1000));
        assert!(rest.is_empty());
    }

    #[test]
    fn bad_crc_drops_the_frame() {
        let mut acc = ArrayAccumulator::<255>::new(Crc::on());
        let input = &[0x5A, 0xA5, 0x06, 0x83, 0x00, 0x0F, 0x01, 0x00, 0x00, 0xAA];

        let FeedResult::Error(Error::BadCrc, rest) = acc.feed(input) else {
            panic!("expected a CRC error")
        };
        assert_eq!(rest, &[0xAA]);
    }

    #[test]
    fn unknown_command_is_an_error() {
        let mut backing = [0u8; 16];
        let mut acc = SliceAccumulator::new(&mut backing, Crc::off());

        let FeedResult::Error(Error::UnknownCmd, rest) = acc.feed(&[0x5A, 0xA5, 0x03, 0x85, 0x00, 0x01]) else {
            panic!("expected an unknown command")
        };
        assert!(rest.is_empty());
    }
}
