//! Text-only, controller → Windows. A submission offers CF_UNICODETEXT; the
//! peer fetches it on demand. Never read or sync either system clipboard here.
use farwing_client_core::features::clipboard::wire::{self, Body, Data, Format, INLINE, Offer};
use farwing_protocol::peer;
use std::time::{Duration, Instant};

const UNICODE: u32 = 13;

#[derive(Default)]
pub struct TextOffer {
    seq: u32,
    bytes: Vec<u8>,
    paste_at: Option<Instant>,
}

impl TextOffer {
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.paste_at = None;
    }

    pub fn offer(&mut self, text: &str, now: Instant) -> Option<Vec<u8>> {
        if text.is_empty() || text.contains('\0') || text.encode_utf16().count() >= INLINE / 2 {
            return None;
        }
        let bytes: Vec<_> = text
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        if bytes.len() > INLINE {
            return None;
        }
        self.bytes = bytes;
        self.seq = self.seq.wrapping_add(1).max(1);
        // The host installs the delayed-rendering offer asynchronously,
        // on a different channel from INPUT. Same grace as the Web viewer.
        self.paste_at = Some(now + Duration::from_millis(150));
        Some(wire::push(Body::Offer(Offer {
            offer: self.seq,
            formats: vec![Format {
                id: UNICODE,
                name: String::new(),
            }],
        })))
    }

    pub fn pending(&self) -> bool {
        self.paste_at.is_some()
    }

    pub fn paste_due(&mut self, now: Instant) -> bool {
        if let Some(at) = self.paste_at
            && now >= at
        {
            self.paste_at = None;
            return now.duration_since(at) < Duration::from_secs(1);
        }
        false
    }

    pub fn receive(&mut self, header: &peer::Header, body: &[u8]) -> Option<Vec<u8>> {
        let (id, payload) = match wire::decode(header, body).ok()? {
            wire::Received::Push(Body::Offer(_)) => {
                self.clear();
                return None;
            }
            wire::Received::Request(id, payload) => (id, payload),
            _ => return None,
        };
        if let Body::Fetch(fetch) = payload
            && !self.bytes.is_empty()
            && fetch.offer == self.seq
            && fetch
                .format
                .is_some_and(|f| f.id == UNICODE && f.name.is_empty())
        {
            let data = Data {
                size: self.bytes.len() as u64,
                inline: self.bytes.clone(),
            };
            // The inline cap is below one FPP fragment.
            return wire::response(id, Body::Data(data)).pop();
        }
        Some(wire::failure(id, peer::error_code::NOT_FOUND, ""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use wire::{ClipboardMessage as Clipboard, Fetch};
    #[test]
    fn only_the_latest_explicit_submission_can_be_fetched() {
        let mut clip = TextOffer::default();
        let now = Instant::now();
        let frame = clip.offer("中\n🙂", now).unwrap();
        let (header, data) = peer::decode(&frame).unwrap();
        assert_eq!(header.request_id, 0);
        assert!(matches!(
            Clipboard::decode(data).unwrap().body,
            Some(Body::Offer(Offer { offer: 1, .. }))
        ));
        assert!(!clip.paste_due(now));
        assert!(clip.paste_due(now + Duration::from_millis(151)));
        assert!(!clip.paste_due(now + Duration::from_millis(152)));
        let fetch = Clipboard {
            body: Some(Body::Fetch(Fetch {
                offer: 1,
                stream: 0,
                format: Some(Format {
                    id: 13,
                    name: String::new(),
                }),
            })),
        }
        .encode_to_vec();
        let request = peer::encode(peer::FrameType::Clipboard, 0, 5, &fetch);
        let (fetch_header, body) = peer::decode(&request).unwrap();
        let reply = clip.receive(&fetch_header, body).unwrap();
        let (header, data) = peer::decode(&reply).unwrap();
        assert_eq!(header.request_id, 5);
        assert!(header.is_response());
        let Some(Body::Data(data)) = Clipboard::decode(data).unwrap().body else {
            panic!()
        };
        assert_eq!(
            data.inline,
            [0x2d, 0x4e, 13, 0, 10, 0, 0x3d, 0xd8, 0x42, 0xde, 0, 0]
        );
        assert_eq!(data.size, 12);
        clip.offer("新文本", now).unwrap();
        assert!(
            peer::decode(&clip.receive(&fetch_header, body).unwrap())
                .unwrap()
                .0
                .is_error()
        );
        clip.clear();
        assert!(!clip.pending());
        assert!(clip.offer(&"x".repeat(INLINE / 2), now).is_none());
        assert!(clip.offer("x\0y", now).is_none());
    }
}
