//! HTTP/2 frame constants and the frame types the raw writer reads.

pub const FRAME_DATA: u8 = 0x0;
pub const FRAME_HEADERS: u8 = 0x1;
pub const FRAME_RST_STREAM: u8 = 0x3;
pub const FRAME_SETTINGS: u8 = 0x4;
pub const FRAME_PING: u8 = 0x6;
pub const FRAME_GOAWAY: u8 = 0x7;
pub const FRAME_WINDOW_UPDATE: u8 = 0x8;

pub const FLAG_END_STREAM: u8 = 0x1;
pub const FLAG_END_HEADERS: u8 = 0x4;
pub const FLAG_ACK: u8 = 0x1;

/// The HTTP/2 connection preface that precedes the first frame.
pub const CONNECTION_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// The 31 bits of a stream id or a window increment. The top bit is reserved.
pub const STREAM_ID_MASK: u32 = 0x7fff_ffff;

/// One HTTP/2 frame as [`RawH2::read_frame`] returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub kind: u8,
    pub flags: u8,
    pub stream_id: u32,
    pub payload: Vec<u8>,
}

impl RawFrame {
    pub fn has_flag(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// True for a DATA frame on `stream_id` that ends the stream.
    pub fn ends_data_on(&self, stream_id: u32) -> bool {
        self.kind == FRAME_DATA && self.stream_id == stream_id && self.has_flag(FLAG_END_STREAM)
    }

    /// The error code of a RST_STREAM frame.
    pub fn reset_reason(&self) -> h2::Reason {
        h2::Reason::from(self.payload_u32(0))
    }

    /// The last stream id and the error code of a GOAWAY frame.
    pub fn goaway_fields(&self) -> (u32, h2::Reason) {
        (
            self.payload_u32(0) & STREAM_ID_MASK,
            h2::Reason::from(self.payload_u32(4)),
        )
    }

    /// The increment of a WINDOW_UPDATE frame.
    pub fn window_increment(&self) -> u32 {
        self.payload_u32(0) & STREAM_ID_MASK
    }

    /// The id and value pairs of a SETTINGS frame.
    pub fn settings(&self) -> Vec<(u16, u32)> {
        self.payload
            .as_chunks::<6>()
            .0
            .iter()
            .map(|[a, b, c, d, e, f]| {
                (
                    u16::from_be_bytes([*a, *b]),
                    u32::from_be_bytes([*c, *d, *e, *f]),
                )
            })
            .collect()
    }

    fn payload_u32(&self, offset: usize) -> u32 {
        let bytes = self.payload.get(offset..offset + 4).unwrap_or_else(|| {
            panic!(
                "frame type {} carries {} payload bytes, too few for a field at offset {offset}",
                self.kind,
                self.payload.len()
            )
        });
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
}

/// How the server ended the stream or the connection that a raw client
/// opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerEnding {
    StreamReset {
        stream_id: u32,
        reason: h2::Reason,
    },
    GoAway {
        last_stream_id: u32,
        reason: h2::Reason,
    },
    Closed,
    TimedOut,
}
