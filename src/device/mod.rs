//! The display's side: request parser and response builder
//!
//! The rest of the crate speaks for the host, which builds
//! [`request`](crate::request)s and parses [`response`](crate::response)s.
//! This module mirrors it for whatever stands in for the display, such as a
//! simulator or a test double: it parses [`Request`]s, collecting them from
//! chunks of input with an [`Accumulator`], and builds [`Response`]s.
//!
//! The errors are the ones the host side has, since they are about the
//! frames, whichever side reads or writes them: parsing reports
//! [`response::Error`](crate::response::Error), building
//! [`request::Error`](crate::request::Error).
//!
//! # Example
//!
//! ```rust
//! use dguscard::device::{Ack, ArrayAccumulator, Data, FeedResult, Request, Response};
//! use dguscard::{Address, Crc};
//!
//! let mut vp = [0u16; 0x2000];
//! let mut acc = ArrayAccumulator::<255>::new(Crc::off());
//! let tx_buf = &mut [0u8; 64];
//!
//! // Write 0x3132 to 0x1000, then read it back.
//! let mut input: &[u8] = &[
//!     0x5A, 0xA5, 0x05, 0x82, 0x10, 0x00, 0x31, 0x32,
//!     0x5A, 0xA5, 0x04, 0x83, 0x10, 0x00, 0x01,
//! ];
//! let mut sent = Vec::new();
//! while let FeedResult::Success(request, rest) = acc.feed(input) {
//!     let frame = match request {
//!         Request::Write(Address::Word(addr), mut payload) => {
//!             let mut addr = addr as usize;
//!             while !payload.is_empty() {
//!                 vp[addr] = payload.take().unwrap();
//!                 addr += 1;
//!             }
//!             Response::with_slice(tx_buf, Address::Word(0), Ack, Crc::off())
//!                 .unwrap()
//!                 .finalize()
//!                 .unwrap()
//!         }
//!         Request::Read(Address::Word(addr), wlen) => {
//!             let mut response =
//!                 Response::with_slice(tx_buf, Address::Word(addr), Data(wlen), Crc::off()).unwrap();
//!             let start = addr as usize;
//!             response.push(&vp[start..start + wlen as usize]).unwrap();
//!             response.finalize().unwrap()
//!         }
//!         _ => unimplemented!("only words here"),
//!     };
//!     sent.extend_from_slice(frame);
//!     input = rest;
//! }
//!
//! assert_eq!(
//!     sent,
//!     [
//!         0x5A, 0xA5, 0x03, 0x82, b'O', b'K',
//!         0x5A, 0xA5, 0x06, 0x83, 0x10, 0x00, 0x01, 0x31, 0x32,
//!     ]
//! );
//! ```

mod accumulator;
mod request;
mod response;

pub use self::accumulator::{Accumulator, ArrayAccumulator, FeedResult, SliceAccumulator};
pub use self::request::{Payload, Request};
pub use self::response::{Ack, Data, Reply, Response};

#[cfg(test)]
mod tests {
    //! Both sides together, and the examples in DWIN's T5L DGUSII
    //! Application Development Guide, §4.1 and system variable `0x000C`.

    use super::*;
    use crate::request::{self, Read, Write};
    use crate::response::{self, Error};
    use crate::{Address, Crc};

    /// Parses one whole request, which must use up `frame`.
    fn parse(frame: &[u8], crc: Option<Crc>) -> Request<'_> {
        let (request, rest) = Request::take_from_bytes(frame, crc).unwrap();
        assert!(rest.is_empty());
        request
    }

    fn ack(buf: &mut [u8], crc: Option<Crc>) -> &[u8] {
        Response::with_slice(buf, Address::Word(0), Ack, crc)
            .unwrap()
            .finalize()
            .unwrap()
    }

    fn data<'a>(buf: &'a mut [u8], addr: u16, words: &[u16], crc: Option<Crc>) -> &'a [u8] {
        let mut response = Response::with_slice(buf, Address::Word(addr), Data(words.len() as u8), crc).unwrap();
        response.push(words).unwrap();
        response.finalize().unwrap()
    }

    #[test]
    fn guide_read() {
        for (frame, crc) in [
            (&[0x5A, 0xA5, 0x04, 0x83, 0x00, 0x0F, 0x01][..], Crc::off()),
            (&[0x5A, 0xA5, 0x06, 0x83, 0x00, 0x0F, 0x01, 0xED, 0x90], Crc::on()),
        ] {
            let Request::Read(addr, wlen) = parse(frame, crc) else {
                panic!("expected a read")
            };
            assert_eq!((addr, wlen), (Address::Word(0x000F), 1));
        }

        let buf = &mut [0u8; 16];
        assert_eq!(
            data(buf, 0x000F, &[0x1410], Crc::off()),
            [0x5A, 0xA5, 0x06, 0x83, 0x00, 0x0F, 0x01, 0x14, 0x10]
        );
        assert_eq!(
            data(buf, 0x000F, &[0x1410], Crc::on()),
            [0x5A, 0xA5, 0x08, 0x83, 0x00, 0x0F, 0x01, 0x14, 0x10, 0x43, 0xF0]
        );
    }

    #[test]
    fn guide_write() {
        for (frame, crc) in [
            (&[0x5A, 0xA5, 0x05, 0x82, 0x10, 0x00, 0x31, 0x32][..], Crc::off()),
            (&[0x5A, 0xA5, 0x07, 0x82, 0x10, 0x00, 0x31, 0x32, 0xCC, 0x9B], Crc::on()),
        ] {
            let Request::Write(addr, payload) = parse(frame, crc) else {
                panic!("expected a write")
            };
            assert_eq!(addr, Address::Word(0x1000));
            assert_eq!(payload.as_bytes(), [0x31, 0x32]);
        }

        let buf = &mut [0u8; 16];
        assert_eq!(ack(buf, Crc::off()), [0x5A, 0xA5, 0x03, 0x82, b'O', b'K']);
        assert_eq!(ack(buf, Crc::on()), [0x5A, 0xA5, 0x05, 0x82, b'O', b'K', 0xA5, 0xEF]);
    }

    #[test]
    fn guide_touch_upload() {
        let buf = &mut [0u8; 16];
        assert_eq!(
            data(buf, 0x1001, &[0x005A], Crc::off()),
            [0x5A, 0xA5, 0x06, 0x83, 0x10, 0x01, 0x01, 0x00, 0x5A]
        );
        assert_eq!(
            data(buf, 0x1001, &[0x005A], Crc::on()),
            [0x5A, 0xA5, 0x08, 0x83, 0x10, 0x01, 0x01, 0x00, 0x5A, 0x0E, 0x2C]
        );
    }

    #[test]
    fn guide_uart2_config() {
        // Close CRC, then change the baud rate as well, both sent with CRC on.
        let close: &[u8] = &[0x5A, 0xA5, 0x07, 0x82, 0x00, 0x0C, 0x5A, 0x00, 0xA6, 0xBD];
        let Request::Write(addr, mut payload) = parse(close, Crc::on()) else {
            panic!("expected a write")
        };
        assert_eq!((addr, payload.take::<u16>().unwrap()), (Address::Word(0x000C), 0x5A00));
        assert!(payload.is_empty());

        let baud: &[u8] = &[0x5A, 0xA5, 0x09, 0x82, 0x00, 0x0C, 0x5A, 0x00, 0x00, 0x1C, 0xBA, 0x18];
        let Request::Write(_, mut payload) = parse(baud, Crc::on()) else {
            panic!("expected a write")
        };
        assert_eq!(payload.take::<(u8, u8, u16)>().unwrap(), (0x5A, 0x00, 0x001C));

        // The version, read with CRC on.
        let buf = &mut [0u8; 16];
        assert_eq!(
            data(buf, 0x000F, &[0x6322], Crc::on()),
            [0x5A, 0xA5, 0x08, 0x83, 0x00, 0x0F, 0x01, 0x63, 0x22, 0xE5, 0xD5]
        );
    }

    /// What the host builds, the display parses, and the other way around,
    /// in every address space.
    #[test]
    fn round_trips_with_the_host() {
        let addrs = [
            Address::Register(0x08, 0x10),
            Address::Word(0x1234),
            Address::Dword(0x0001_0203),
        ];
        for crc in [Crc::off(), Crc::on()] {
            for addr in addrs.into_iter().chain([Address::Curve(0x83)]) {
                let host_buf = &mut [0u8; 32];
                let mut write = request::Request::with_slice(host_buf, addr, Write, crc).unwrap();
                write.push(&0xBEEF_u16).unwrap();
                let frame = write.finalize().unwrap();
                let Request::Write(parsed, mut payload) = parse(frame, crc) else {
                    panic!("expected a write")
                };
                assert_eq!(parsed, addr);
                assert_eq!(payload.take::<u16>().unwrap(), 0xBEEF);

                let device_buf = &mut [0u8; 32];
                let frame = Response::with_slice(device_buf, addr, Ack, crc)
                    .unwrap()
                    .finalize()
                    .unwrap();
                assert!(matches!(
                    response::Response::from_bytes(frame, crc),
                    Ok(response::Response::Ack)
                ));
            }

            // One of each space's units: a byte, a word, a double word.
            let units: [&[u8]; 3] = [&[0xCA], &[0xCA, 0xFE], &[0xCA, 0xFE, 0xF0, 0x0D]];
            for (addr, unit) in addrs.into_iter().zip(units) {
                let host_buf = &mut [0u8; 32];
                let frame = request::Request::with_slice(host_buf, addr, Read(1), crc)
                    .unwrap()
                    .finalize()
                    .unwrap();
                assert!(matches!(parse(frame, crc), Request::Read(parsed, 1) if parsed == addr));

                let device_buf = &mut [0u8; 32];
                let mut reply = Response::with_slice(device_buf, addr, Data(1), crc).unwrap();
                reply.push(unit).unwrap();
                let frame = reply.finalize().unwrap();
                let Ok(response::Response::Data(content)) = response::Response::from_bytes(frame, crc) else {
                    panic!("expected data")
                };
                assert_eq!((content.addr(), content.wlen()), (addr, 1));
                assert_eq!(content.as_bytes(), unit);
            }
        }
    }

    #[test]
    fn acks_carry_the_write_code_only() {
        let buf = &mut [0u8; 16];
        let frame = Response::with_slice(buf, Address::Register(0x08, 0x10), Ack, Crc::off())
            .unwrap()
            .finalize()
            .unwrap();
        assert_eq!(frame, [0x5A, 0xA5, 0x03, 0x80, b'O', b'K']);
    }

    #[test]
    fn rejects_what_no_host_sends() {
        // The curve buffer is write only, and 0x88 is no command at all.
        let curve_read = [0x85, 0x01, 0x02];
        assert_eq!(Request::from_content_bytes(&curve_read).unwrap_err(), Error::UnknownCmd);
        let unknown = [0x88, 0x00, 0x00, 0x01];
        assert_eq!(Request::from_content_bytes(&unknown).unwrap_err(), Error::UnknownCmd);
        // A read without its length.
        let short = [0x83, 0x10, 0x00];
        assert_eq!(Request::from_content_bytes(&short).unwrap_err(), Error::UnexpectedEnd);
        // A bit flipped in the CRC.
        let frame = [0x5A, 0xA5, 0x06, 0x83, 0x00, 0x0F, 0x01, 0xED, 0x91];
        assert_eq!(Request::from_bytes(&frame, Crc::on()).unwrap_err(), Error::BadCrc);
    }

    #[test]
    fn an_empty_write_parses() {
        let Request::Write(addr, payload) = Request::from_content_bytes(&[0x82, 0x10, 0x00]).unwrap() else {
            panic!("expected a write")
        };
        assert_eq!(addr, Address::Word(0x1000));
        assert!(payload.is_empty());
    }

    #[test]
    fn data_cannot_outgrow_the_length_byte() {
        // 3 + 1 + 125 * 2 = 254 content bytes fit without CRC, not with it.
        let words = [0xABCD_u16; 125];
        let buf = &mut [0u8; 300];
        let mut reply = Response::with_slice(buf, Address::Word(0x1000), Data(125), Crc::off()).unwrap();
        reply.push(&words[..]).unwrap();
        assert_eq!(reply.finalize().unwrap().len(), 257);

        let mut reply = Response::with_slice(buf, Address::Word(0x1000), Data(125), Crc::on()).unwrap();
        reply.push(&words[..]).unwrap();
        assert_eq!(reply.finalize().unwrap_err(), request::Error::OversizedFrame);
    }

    #[cfg(feature = "heapless")]
    #[test]
    fn data_to_hvec() {
        let mut reply = Response::with_hvec(Address::Word(0x000F), Data(1), Crc::on()).unwrap();
        reply.push(&0x6322_u16).unwrap();
        let frame: heapless::Vec<u8, 16> = reply.finalize().unwrap();
        assert_eq!(
            frame,
            [0x5A, 0xA5, 0x08, 0x83, 0x00, 0x0F, 0x01, 0x63, 0x22, 0xE5, 0xD5]
        );
    }
}
