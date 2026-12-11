//! H.264 RTP packetization mode 1 (RFC 6184): single NAL, STAP-A and FU-A.
//! Parsing only: access-unit boundaries and loss recovery belong to receivers.

/// The payload of one RTP packet. FU-A carries a reconstructed NAL header
/// separately from the fragment bytes; write the header only at the start.
#[derive(Debug, PartialEq, Eq)]
pub enum Payload<'a> {
    Single(&'a [u8]),
    StapA(Vec<&'a [u8]>),
    FuA {
        header: u8,
        start: bool,
        end: bool,
        data: &'a [u8],
    },
}

pub fn parse(payload: &[u8]) -> Option<Payload<'_>> {
    let (&header, rest) = payload.split_first()?;
    match header & 31 {
        1..=23 => Some(Payload::Single(payload)),
        24 => {
            let mut units = Vec::new();
            let mut rest = rest;
            while !rest.is_empty() {
                let length = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
                let unit = rest.get(2..2 + length)?;
                if !(1..=23).contains(&(*unit.first()? & 31)) {
                    return None;
                }
                units.push(unit);
                rest = &rest[2 + length..];
            }
            (!units.is_empty()).then_some(Payload::StapA(units))
        }
        28 => {
            let (&fu, data) = rest.split_first()?;
            let kind = fu & 31;
            let start = fu & 0x80 != 0;
            let end = fu & 0x40 != 0;
            if (start && end) || !(1..=23).contains(&kind) {
                return None;
            }
            Some(Payload::FuA {
                header: (header & 0xe0) | kind,
                start,
                end,
                data,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_aggregated_and_fragmented_nals() {
        let single = [0x65, 0x01];
        assert_eq!(parse(&single), Some(Payload::Single(&single)));
        assert_eq!(
            parse(&[0x78, 0, 2, 0x67, 0x01, 0, 1, 0x68]),
            Some(Payload::StapA(vec![&[0x67, 0x01], &[0x68]])),
        );
        assert_eq!(
            parse(&[0x7c, 0x85, 0x01]),
            Some(Payload::FuA {
                header: 0x65,
                start: true,
                end: false,
                data: &[0x01],
            }),
        );
        // RFC 6184 allows an empty fragment, including an empty end.
        assert_eq!(
            parse(&[0x7c, 0x45]),
            Some(Payload::FuA {
                header: 0x65,
                start: false,
                end: true,
                data: &[],
            }),
        );
    }

    #[test]
    fn rejects_truncated_and_unsupported_packetization() {
        for payload in [
            &[][..],
            &[0x00],
            &[0x79, 1],
            &[0x7c],
            &[0x7c, 0xc5],
            &[0x7c, 0x98],
            &[0x78],
            &[0x78, 0, 0],
            &[0x78, 0, 2, 0x67],
            &[0x78, 0, 1, 0x67, 0],
            &[0x78, 0, 1, 0x7c],
        ] {
            assert_eq!(parse(payload), None, "{payload:02x?}");
        }
    }
}
