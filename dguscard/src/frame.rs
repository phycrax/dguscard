//! Taking frames apart, the same in both directions: the header, the length
//! byte and the CRC trailer. What lies between them is up to the
//! [`response`](crate::response) parser and its mirror in
//! [`device`](crate::device).

use crate::{CRC_LEN, Checksum, HEADER, MIN_CONTENT_LEN, response};

/// Splits a whole frame off the front of `input`. Returns its command and
/// data, checked against the CRC if there is one, and what follows the frame.
pub(crate) fn split<K: Checksum>(input: &[u8], mut crc: Option<K>) -> Result<(&[u8], &[u8]), response::Error> {
    use response::Error;

    // Strip header from input
    let input = input.strip_prefix(&u16::to_be_bytes(HEADER)).ok_or(Error::BadHeader)?;

    // Strip length from input
    let (len, input) = input.split_first().ok_or(Error::UnexpectedEnd)?;
    let len = *len as usize;
    if len < min_content_len(crc.is_some()) {
        return Err(Error::BadLen);
    }

    // Split input with the length, the frame declares more bytes than we got
    let (input, rest) = input.split_at_checked(len).ok_or(Error::UnexpectedEnd)?;

    // Strip and verify the checksum, which DGUS carries little-endian
    let input = if let Some(crc) = crc.as_mut() {
        let (input, trailer) = input.split_last_chunk().ok_or(Error::UnexpectedEnd)?;
        if u16::from_le_bytes(*trailer) != crc.compute(input) {
            return Err(Error::BadCrc);
        }
        input
    } else {
        input
    };

    Ok((input, rest))
}

const fn min_content_len(crc: bool) -> usize {
    MIN_CONTENT_LEN + if crc { CRC_LEN } else { 0 }
}

/// What feeding a [`Framer`] came to.
pub(crate) enum Fed<'a> {
    /// All input taken; the frame is not complete yet.
    Consumed,
    /// The input broke the frame, which is dropped. Holds the input after the
    /// offending byte.
    Error(response::Error, &'a [u8]),
    /// A frame is complete: its command and data are the first `len` bytes
    /// of the buffer. Holds the input after the frame.
    Frame(usize, &'a [u8]),
}

/// Collects a frame from chunks of input, checking its header, length and
/// CRC as they arrive.
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub(crate) struct Framer<B, K> {
    buf: B,
    idx: usize,
    crc: Option<K>,
    state: State,
}

/// How far a [`Framer`] is into a frame.
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum State {
    Empty,
    Header(bool),
    Length(u8),
    Data(u8),
}

impl<B: AsRef<[u8]> + AsMut<[u8]>, K: Checksum> Framer<B, K> {
    pub(crate) const fn new(buf: B, crc: Option<K>) -> Self {
        Self {
            buf,
            idx: 0,
            crc,
            state: State::Empty,
        }
    }

    const fn reset(&mut self) {
        self.idx = 0;
        self.state = State::Empty;
    }

    /// The command and data of the frame [`Fed::Frame`] reported.
    pub(crate) fn content(&self, len: usize) -> &[u8] {
        &self.buf.as_ref()[..len]
    }

    /// Takes `input` until a frame is complete, the input breaks the frame,
    /// or the input runs out.
    pub(crate) fn feed<'a>(&mut self, mut input: &'a [u8]) -> Fed<'a> {
        loop {
            let Some((&byte, remaining)) = input.split_first() else {
                break Fed::Consumed;
            };

            input = remaining;
            break match self.feed_byte(byte) {
                // Consumed byte, still need more
                Ok(false) => continue,
                // Found errors while consummation
                Err(e) => {
                    self.reset();
                    Fed::Error(e, remaining)
                }
                // There is a frame ready to be grabbed
                Ok(true) => {
                    let idx = self.idx;
                    self.reset();
                    Fed::Frame(idx, remaining)
                }
            };
        }
    }

    /// Feeds a single byte to the internal buffer. Returns whether it
    /// completed a frame.
    fn feed_byte(&mut self, byte: u8) -> Result<bool, response::Error> {
        use response::Error;

        self.state = match self.state {
            State::Empty => {
                if byte == HEADER.to_be_bytes()[0] {
                    State::Header(false)
                } else {
                    return Err(Error::BadHeader);
                }
            }
            State::Header(false) => {
                if byte == HEADER.to_be_bytes()[1] {
                    State::Header(true)
                } else {
                    return Err(Error::BadHeader);
                }
            }
            State::Header(true) => {
                if (byte as usize) < min_content_len(self.crc.is_some()) {
                    return Err(Error::BadLen);
                }
                if byte as usize > self.buf.as_ref().len() {
                    return Err(Error::FrameTooLarge);
                }
                State::Length(byte)
            }
            State::Length(length) | State::Data(length) => {
                // `length` was bounded by the buffer length above, so `idx` stays within it.
                self.buf.as_mut()[self.idx] = byte;
                self.idx += 1;
                State::Data(length - 1)
            }
        };

        if let State::Data(0) = self.state {
            if let Some(crc) = self.crc.as_mut() {
                let (content, trailer) = self.buf.as_ref()[..self.idx].split_at(self.idx - CRC_LEN);
                if u16::from_le_bytes([trailer[0], trailer[1]]) != crc.compute(content) {
                    return Err(Error::BadCrc);
                }
                self.idx -= CRC_LEN;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
