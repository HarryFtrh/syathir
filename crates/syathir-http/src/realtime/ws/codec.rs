use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{max_ws_frame_bytes, Message, WsError};

pub fn encode_frame(msg: &Message) -> Vec<u8> {
    let (opcode, payload) = match msg {
        Message::Text(text) => (0x1u8, text.as_bytes()),
        Message::Binary(bin) => (0x2u8, bin.as_slice()),
        Message::Close => (0x8u8, &[][..]),
        Message::Ping(payload) => (0x9u8, payload.as_slice()),
        Message::Pong(payload) => (0xAu8, payload.as_slice()),
    };

    let mut frame = Vec::with_capacity(10 + payload.len());

    frame.push(0x80 | opcode);

    let len = payload.len();
    if len <= 125 {
        frame.push(len as u8);
    } else if len <= 65535 {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }

    frame.extend_from_slice(payload);
    frame
}

pub fn decode_frame(buf: &[u8]) -> Result<Option<(Message, usize)>, WsError> {
    decode_frame_with_max(buf, max_ws_frame_bytes())
}

pub fn decode_frame_with_max(
    buf: &[u8],
    max_frame_bytes: usize,
) -> Result<Option<(Message, usize)>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }

    let b0 = buf[0];
    let b1 = buf[1];

    if (b0 & 0x70) != 0 {
        return Err(WsError::Protocol(
            "RFC 6455 protocol error: RSV bits must be 0 when no extension is negotiated",
        ));
    }

    let fin = (b0 & 0x80) != 0;
    let opcode = b0 & 0x0F;
    let masked = (b1 & 0x80) != 0;
    let base_len = (b1 & 0x7F) as usize;

    if opcode >= 0x8 && (!fin || base_len > 125) {
        return Err(WsError::Protocol(
            "RFC 6455 control frame must not be fragmented and payload must not exceed 125 bytes",
        ));
    }

    let mut header_size = 2usize;
    let payload_len: usize = if base_len <= 125 {
        base_len
    } else if base_len == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        header_size += 2;
        u16::from_be_bytes([buf[2], buf[3]]) as usize
    } else {
        if buf.len() < 10 {
            return Ok(None);
        }
        header_size += 8;
        let len_u64 = u64::from_be_bytes([
            buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
        ]);
        usize::try_from(len_u64).map_err(|_| WsError::PayloadTooLarge(usize::MAX))?
    };

    if payload_len > max_frame_bytes {
        return Err(WsError::PayloadTooLarge(payload_len));
    }

    let mask_size = if masked { 4usize } else { 0usize };
    let total_size = header_size
        .checked_add(mask_size)
        .and_then(|s| s.checked_add(payload_len))
        .ok_or(WsError::PayloadTooLarge(payload_len))?;

    if buf.len() < total_size {
        return Ok(None);
    }

    let mask_bytes = if masked {
        Some(&buf[header_size..header_size + 4])
    } else {
        None
    };

    let raw_payload = &buf[header_size + mask_size..total_size];
    let mut payload = raw_payload.to_vec();

    if let Some(mask) = mask_bytes {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }

    let message = match opcode {
        0x0 => Message::Binary(payload),
        0x1 => Message::Text(String::from_utf8(payload)?),
        0x2 => Message::Binary(payload),
        0x8 => Message::Close,
        0x9 => Message::Ping(payload),
        0xA => Message::Pong(payload),
        other => return Err(WsError::UnsupportedOpcode(other)),
    };

    Ok(Some((message, total_size)))
}

pub fn decode_client_frame(buf: &[u8]) -> Result<Option<(Message, usize)>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let masked = (buf[1] & 0x80) != 0;
    if !masked {
        return Err(WsError::Protocol(
            "RFC 6455 §5.1 protocol error: client frames must be masked",
        ));
    }
    decode_frame_with_max(buf, max_ws_frame_bytes())
}

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Message>, WsError> {
    read_frame_with_max(reader, max_ws_frame_bytes()).await
}

pub async fn read_frame_with_max<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> Result<Option<Message>, WsError> {
    let mut header = [0u8; 2];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(WsError::Io(e)),
    }

    if (header[0] & 0x70) != 0 {
        return Err(WsError::Protocol(
            "RFC 6455 protocol error: RSV bits must be 0 when no extension is negotiated",
        ));
    }

    let fin = (header[0] & 0x80) != 0;
    let opcode = header[0] & 0x0F;
    let masked = (header[1] & 0x80) != 0;
    let base_len = (header[1] & 0x7F) as usize;

    if opcode >= 0x8 && (!fin || base_len > 125) {
        return Err(WsError::Protocol(
            "RFC 6455 control frame must not be fragmented and payload must not exceed 125 bytes",
        ));
    }

    let payload_len: usize = if base_len <= 125 {
        base_len
    } else if base_len == 126 {
        let mut len_bytes = [0u8; 2];
        reader.read_exact(&mut len_bytes).await?;
        u16::from_be_bytes(len_bytes) as usize
    } else {
        let mut len_bytes = [0u8; 8];
        reader.read_exact(&mut len_bytes).await?;
        let len_u64 = u64::from_be_bytes(len_bytes);
        usize::try_from(len_u64).map_err(|_| WsError::PayloadTooLarge(usize::MAX))?
    };

    if payload_len > max_frame_bytes {
        return Err(WsError::PayloadTooLarge(payload_len));
    }

    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };

    let mut payload = Vec::with_capacity(payload_len.min(64 * 1024));
    (&mut *reader)
        .take(payload_len as u64)
        .read_to_end(&mut payload)
        .await?;
    if payload.len() != payload_len {
        return Err(WsError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "incomplete WebSocket frame payload",
        )));
    }

    if let Some(m) = mask {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= m[i % 4];
        }
    }

    let message = match opcode {
        0x0 => Message::Binary(payload),
        0x1 => Message::Text(String::from_utf8(payload)?),
        0x2 => Message::Binary(payload),
        0x8 => Message::Close,
        0x9 => Message::Ping(payload),
        0xA => Message::Pong(payload),
        other => return Err(WsError::UnsupportedOpcode(other)),
    };

    Ok(Some(message))
}

/// Reads and reassembles a complete client-to-server WebSocket message per RFC 6455:
/// enforces client frame masking (§5.1) and reassembles fragmented frames (`opcode == 0x0`).
pub async fn read_client_message<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut MessageAssembler,
) -> Result<Option<Message>, WsError> {
    let max_frame_bytes = assembler.max_frame_bytes;
    loop {
        let mut header = [0u8; 2];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(WsError::Io(e)),
        }

        if (header[0] & 0x70) != 0 {
            return Err(WsError::Protocol(
                "RFC 6455 protocol error: RSV bits must be 0 when no extension is negotiated",
            ));
        }

        let fin = (header[0] & 0x80) != 0;
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        if !masked {
            return Err(WsError::Protocol(
                "RFC 6455 §5.1 protocol error: client frames must be masked",
            ));
        }
        let base_len = (header[1] & 0x7F) as usize;

        if opcode >= 0x8 && (!fin || base_len > 125) {
            return Err(WsError::Protocol(
                "RFC 6455 control frame must not be fragmented and payload must not exceed 125 bytes",
            ));
        }

        let payload_len: usize = if base_len <= 125 {
            base_len
        } else if base_len == 126 {
            let mut len_bytes = [0u8; 2];
            reader.read_exact(&mut len_bytes).await?;
            u16::from_be_bytes(len_bytes) as usize
        } else {
            let mut len_bytes = [0u8; 8];
            reader.read_exact(&mut len_bytes).await?;
            let len_u64 = u64::from_be_bytes(len_bytes);
            usize::try_from(len_u64).map_err(|_| WsError::PayloadTooLarge(usize::MAX))?
        };

        if payload_len > max_frame_bytes {
            return Err(WsError::PayloadTooLarge(payload_len));
        }

        let mut mask = [0u8; 4];
        reader.read_exact(&mut mask).await?;

        let mut payload = Vec::with_capacity(payload_len.min(64 * 1024));
        (&mut *reader)
            .take(payload_len as u64)
            .read_to_end(&mut payload)
            .await?;
        if payload.len() != payload_len {
            return Err(WsError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "incomplete WebSocket frame payload",
            )));
        }

        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }

        if let Some(msg) = assembler.feed(fin, opcode, payload)? {
            return Ok(Some(msg));
        }
    }
}

#[derive(Debug)]
pub struct MessageAssembler {
    initial_opcode: Option<u8>,
    buffer: Vec<u8>,
    max_frame_bytes: usize,
    fragment_count: usize,
    max_fragments: usize,
}

const DEFAULT_MAX_WS_FRAGMENTS: usize = 128;

impl Default for MessageAssembler {
    fn default() -> Self {
        Self {
            initial_opcode: None,
            buffer: Vec::new(),
            max_frame_bytes: max_ws_frame_bytes(),
            fragment_count: 0,
            max_fragments: DEFAULT_MAX_WS_FRAGMENTS,
        }
    }
}

impl MessageAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_bytes(max_frame_bytes: usize) -> Self {
        Self {
            initial_opcode: None,
            buffer: Vec::new(),
            max_frame_bytes: max_frame_bytes.max(1024),
            fragment_count: 0,
            max_fragments: DEFAULT_MAX_WS_FRAGMENTS,
        }
    }

    pub fn feed(
        &mut self,
        fin: bool,
        opcode: u8,
        payload: Vec<u8>,
    ) -> Result<Option<Message>, WsError> {
        match opcode {
            0x8 => Ok(Some(Message::Close)),
            0x9 => Ok(Some(Message::Ping(payload))),
            0xA => Ok(Some(Message::Pong(payload))),
            0x1 | 0x2 => {
                if self.initial_opcode.is_some() {
                    return Err(WsError::Protocol(
                        "Received new data frame before previous fragmented message completed",
                    ));
                }
                if payload.len() > self.max_frame_bytes {
                    return Err(WsError::PayloadTooLarge(payload.len()));
                }
                if fin {
                    if opcode == 0x1 {
                        Ok(Some(Message::Text(String::from_utf8(payload)?)))
                    } else {
                        Ok(Some(Message::Binary(payload)))
                    }
                } else {
                    self.initial_opcode = Some(opcode);
                    self.buffer = payload;
                    self.fragment_count = 1;
                    Ok(None)
                }
            }
            0x0 => {
                let initial_op = self.initial_opcode.ok_or(WsError::Protocol(
                    "Unexpected continuation frame without initial fragment",
                ))?;
                self.fragment_count = self.fragment_count.saturating_add(1);
                if self.fragment_count > self.max_fragments {
                    self.buffer.clear();
                    self.buffer.shrink_to_fit();
                    self.initial_opcode = None;
                    self.fragment_count = 0;
                    return Err(WsError::Protocol("Too many WebSocket message fragments"));
                }
                let new_len = self.buffer.len().saturating_add(payload.len());
                if new_len > self.max_frame_bytes {
                    self.buffer.clear();
                    self.buffer.shrink_to_fit();
                    self.initial_opcode = None;
                    self.fragment_count = 0;
                    return Err(WsError::PayloadTooLarge(new_len));
                }
                self.buffer.extend_from_slice(&payload);
                if fin {
                    let full = std::mem::take(&mut self.buffer);
                    self.initial_opcode = None;
                    self.fragment_count = 0;
                    if initial_op == 0x1 {
                        Ok(Some(Message::Text(String::from_utf8(full)?)))
                    } else {
                        Ok(Some(Message::Binary(full)))
                    }
                } else {
                    Ok(None)
                }
            }
            other => Err(WsError::UnsupportedOpcode(other)),
        }
    }
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &Message,
) -> Result<(), WsError> {
    let bytes = encode_frame(msg);
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}
