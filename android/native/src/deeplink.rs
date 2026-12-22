//! `yonder://` links open a device with a stream already chosen.
//! Existing `farwing://` shortcuts remain valid.
//!
//! A link carries what the viewing settings page carries — the tier, the frame
//! rate, what gives way on a weak link, the cursor and a custom bitrate — so a
//! shortcut, a note or a message can say "watch the workstation in 高清, 30 fps"
//! and the phone opens exactly that, saving it for the device as it goes.
//!
//! ```text
//! yonder://watch/<device-id>?quality=high&fps=30&weak=frame&cursor=1
//! ```
//!
//! Every field is optional: a link with only a device id opens the device's
//! page, and a link with no device at all only changes the defaults.

use crate::prefs::{self, MAX_CUSTOM_MBPS};
use farwing_protocol::session::{Quality, StreamSettings, WeakNetwork};

const PREFIX: &str = "yonder://";

/// What a link asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// The device to open; empty for "just the settings".
    pub device_id: String,
    /// The fields the link states. Absent fields keep whatever the device
    /// already had.
    pub stream: Option<StreamSettings>,
    /// Open the viewer rather than the device's page.
    pub watch: bool,
}

/// Why a link could not be used, in the interface language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkError(pub String);

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Parse a Yonder link or a compatible Farwing shortcut.
pub fn parse(text: &str) -> Result<Link, LinkError> {
    let text = text.trim();
    let rest = text
        .strip_prefix(PREFIX)
        .or_else(|| text.strip_prefix("farwing://"))
        .or_else(|| text.strip_prefix("https://farwing/"))
        .ok_or_else(|| LinkError("不是 Yonder 链接".to_owned()))?;
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query),
        None => (rest, ""),
    };
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let first = segments.next().unwrap_or_default();
    let device_id = match first {
        "watch" | "view" => segments.next().unwrap_or_default(),
        // `yonder://<device-id>` is the short form.
        other => other,
    };
    let device_id = if device_id.is_empty() {
        String::new()
    } else if farwing_protocol::ids::is_device_id(&device_id.to_ascii_lowercase()) {
        // A link pasted from a page or typed by hand may be upper case; the
        // server's id is lower case, and an override saved under the upper-case
        // spelling would never be read back.
        device_id.to_ascii_lowercase()
    } else {
        return Err(LinkError("链接里的设备 ID 格式不对".to_owned()));
    };

    let mut link = Link {
        device_id,
        stream: None,
        watch: matches!(first, "watch" | "view"),
    };
    let mut stream = prefs::default_stream();
    let mut touched = false;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = percent_decode(value);
        match key {
            "quality" | "tier" => {
                stream.quality = tier(&value).ok_or_else(|| {
                    LinkError(format!(
                        "未知的画质「{value}」，可选自动/流畅/高清/超清/原画/自定义"
                    ))
                })?;
                touched = true;
            }
            "bitrate" | "mbps" => {
                let mbps: u32 = value
                    .parse()
                    .map_err(|_| LinkError(format!("码率「{value}」不是数字")))?;
                if !(1..=MAX_CUSTOM_MBPS).contains(&mbps) {
                    return Err(LinkError(format!("码率需在 1–{MAX_CUSTOM_MBPS} Mbps 之间")));
                }
                stream.bitrate_kbps = mbps * 1_000;
                stream.quality = Quality::Custom;
                touched = true;
            }
            "fps" | "rate" => {
                let fps: u32 = value
                    .parse()
                    .map_err(|_| LinkError(format!("帧率「{value}」不是数字")))?;
                if fps > 240 {
                    return Err(LinkError("帧率最高 240".to_owned()));
                }
                stream.fps = fps;
                touched = true;
            }
            "weak" => {
                stream.weak_network = match value.as_str() {
                    "frame" | "fps" | "framerate" | "帧率" => WeakNetwork::FrameRate,
                    "bitrate" | "码率" => WeakNetwork::Bitrate,
                    other => {
                        return Err(LinkError(format!(
                            "未知的弱网策略「{other}」，可选 frame 或 bitrate"
                        )));
                    }
                };
                touched = true;
            }
            "cursor" => {
                stream.cursor = matches!(value.as_str(), "1" | "on" | "true" | "yes");
                touched = true;
            }
            "watch" => link.watch = matches!(value.as_str(), "1" | "on" | "true" | "yes"),
            // Unknown keys are ignored: a newer link on an older build should
            // still open the device rather than fail outright.
            _ => {}
        }
    }
    if touched {
        link.stream = Some(prefs::sane(stream));
    }
    Ok(link)
}

/// A tier by its link name; also its Chinese label, because a link someone
/// writes by hand is as likely to say 高清 as `high`.
fn tier(value: &str) -> Option<Quality> {
    match value.to_ascii_lowercase().as_str() {
        "auto" | "自动" => Some(Quality::Auto),
        "low" | "smooth" | "流畅" => Some(Quality::Low),
        "standard" | "clear" | "高清" => Some(Quality::Standard),
        "high" | "超清" => Some(Quality::High),
        "ultra" | "original" | "原画" => Some(Quality::Ultra),
        "custom" | "自定义" => Some(Quality::Custom),
        // Lossless needs a 4:4:4 / 10-bit decoder this controller does not
        // offer; the host serves 原画 instead, so a shared link asks for that.
        "lossless" | "无损" => Some(Quality::Lossless),
        _ => None,
    }
}

/// `%XX` escapes, and `+` as a space: a link is often copied out of a page.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The pending action after applying the link’s settings to an offline device.
pub fn watch_link(device_id: &str) -> String {
    format!("{PREFIX}watch/{device_id}")
}

/// The link that reproduces `stream` on `device_id`, so a chosen setup can be
/// handed to someone else or kept as a shortcut.
pub fn format(device_id: &str, stream: StreamSettings) -> String {
    let quality = match stream.quality {
        Quality::Auto => "auto",
        Quality::Low => "low",
        Quality::Standard => "standard",
        Quality::High => "high",
        Quality::Ultra => "ultra",
        Quality::Custom => "custom",
        Quality::Lossless => "lossless",
    };
    let weak = match stream.weak_network {
        WeakNetwork::FrameRate => "frame",
        WeakNetwork::Bitrate => "bitrate",
    };
    let mut link = format!(
        "{}?quality={quality}&fps={}&weak={weak}&cursor={}",
        watch_link(device_id),
        stream.fps,
        u8::from(stream.cursor)
    );
    if stream.quality == Quality::Custom {
        link.push_str(&format!("&bitrate={}", stream.bitrate_kbps / 1_000));
    }
    link
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_links_open_the_same_view_and_are_shared_as_yonder() {
        let shared = "yonder://watch/a2b3c4d5e6f7g2h3?quality=high&fps=30&weak=bitrate&cursor=0";
        let expected = parse(shared).expect("a Yonder link");
        assert!(expected.watch);
        for prefix in ["farwing://", "https://farwing/"] {
            let link = parse(&shared.replace("yonder://", prefix)).expect("a legacy link");
            assert_eq!(link, expected);
            assert_eq!(format(&link.device_id, link.stream.unwrap()), shared);
        }
    }

    #[test]
    fn yonder_shortcuts_validate_the_device_before_opening_its_page() {
        let link = parse("yonder://A2B3C4D5E6F7G2H3").expect("device shortcut");
        assert_eq!(link.device_id, "a2b3c4d5e6f7g2h3");
        assert!(!link.watch);
        assert_eq!(link.stream, None);
        assert!(parse("yonder://watch/not-a-device").is_err());
        assert!(parse("yonder://watch/a2b3c4d5e6f7g2h3?fps=241").is_err());
        assert!(parse("other://watch/a2b3c4d5e6f7g2h3").is_err());
    }

    /// A full link sets every field the settings page has.
    #[test]
    fn a_full_link_states_every_setting() {
        let link =
            parse("farwing://watch/a2b3c4d5e6f7g2h3?quality=high&fps=30&weak=bitrate&cursor=0")
                .expect("a valid link");
        assert_eq!(link.device_id, "a2b3c4d5e6f7g2h3");
        assert!(link.watch);
        let stream = link.stream.expect("settings");
        assert_eq!(stream.quality, Quality::High);
        assert_eq!(stream.fps, 30);
        assert_eq!(stream.weak_network, WeakNetwork::Bitrate);
        assert!(!stream.cursor);
        assert_eq!(stream.bitrate_kbps, 0, "a tier link carries no bitrate");
    }

    /// A link that only names a device opens the device and changes nothing.
    #[test]
    fn a_link_without_settings_keeps_what_the_device_had() {
        let link = parse("farwing://watch/a2b3c4d5e6f7g2h3").expect("a valid link");
        assert_eq!(link.device_id, "a2b3c4d5e6f7g2h3");
        assert_eq!(link.stream, None);
        assert!(link.watch);
    }

    /// A bitrate means the custom tier: the two only make sense together.
    #[test]
    fn a_bitrate_selects_the_custom_tier() {
        let link = parse("farwing://watch/a2b3c4d5e6f7g2h3?bitrate=35").expect("a valid link");
        let stream = link.stream.expect("settings");
        assert_eq!(stream.quality, Quality::Custom);
        assert_eq!(stream.bitrate_kbps, 35_000);
    }

    /// A hand-written link may name the tier in Chinese, and a page may
    /// percent-encode it.
    #[test]
    fn a_tier_may_be_written_in_chinese_or_escaped() {
        let chinese = parse("farwing://watch/a2b3c4d5e6f7g2h3?quality=高清").expect("a link");
        assert_eq!(chinese.stream.expect("settings").quality, Quality::Standard);

        let escaped =
            parse("farwing://watch/a2b3c4d5e6f7g2h3?quality=%E8%B6%85%E6%B8%85").expect("a link");
        assert_eq!(escaped.stream.expect("settings").quality, Quality::High);
    }

    /// A setting the host could not act on is refused with a reason, not
    /// silently dropped.
    #[test]
    fn an_impossible_setting_is_refused_with_a_reason() {
        let too_much = parse("farwing://watch/a2b3c4d5e6f7g2h3?bitrate=9000").unwrap_err();
        assert!(too_much.0.contains("1–500"), "{}", too_much.0);

        let unknown = parse("farwing://watch/a2b3c4d5e6f7g2h3?quality=8k").unwrap_err();
        assert!(unknown.0.contains("画质"), "{}", unknown.0);

        let not_a_link = parse("https://example.com/watch").unwrap_err();
        assert!(!not_a_link.0.is_empty());
    }

    /// A key this build does not know must not stop the link from opening the
    /// device: a newer build's link still reaches what this one understands.
    #[test]
    fn an_unknown_key_is_ignored() {
        let link = parse("farwing://watch/a2b3c4d5e6f7g2h3?hdr=1&fps=90").expect("a link");
        assert_eq!(link.stream.expect("settings").fps, 90);
    }

    /// The short form names the device in the first segment.
    #[test]
    fn the_short_form_names_the_device_directly() {
        let link = parse("farwing://a2b3c4d5e6f7g2h3?quality=low").expect("a link");
        assert_eq!(link.device_id, "a2b3c4d5e6f7g2h3");
        assert!(!link.watch, "only watch/view asks for the viewer");
    }

    /// A device id that is not the server's shape is refused before it is used
    /// as a request target.
    #[test]
    fn a_malformed_device_id_is_refused() {
        assert!(parse("farwing://watch/../etc/passwd").is_err());
        assert!(parse("farwing://watch/not-hex-at-all").is_err());
        // 16 characters, but `0`, `1`, `8` and `9` are outside the server's
        // base32 alphabet.
        assert!(parse("farwing://watch/0189018901890189").is_err());
    }

    /// The ids the server mints are 16 characters of lower-case base32 — the
    /// link the app itself copies out has to parse back.
    #[test]
    fn the_servers_own_device_ids_round_trip() {
        let key = farwing_protocol::crypto::DeviceKey::generate();
        let id = farwing_protocol::crypto::local_device_id(&key.public_key()).expect("a device id");
        let link = format(&id, prefs::default_stream());
        assert_eq!(parse(&link).expect("a valid link").device_id, id);

        let upper = id.to_ascii_uppercase();
        let typed = parse(&format!("farwing://watch/{upper}")).expect("a link typed in caps");
        assert_eq!(
            typed.device_id, id,
            "case is folded to the server's spelling"
        );
    }

    /// 自动 (0 frames per second) survives the link: it is a setting, not an
    /// error, and it must not come back as "1 fps".
    #[test]
    fn following_the_screen_survives_a_link() {
        let mut stream = prefs::default_stream();
        stream.fps = 0;
        let parsed = parse(&format("a2b3c4d5e6f7g2h3", stream)).expect("a valid link");
        assert_eq!(parsed.stream.expect("settings").fps, 0);
    }

    /// The link a device's settings produce carries them back unchanged: the
    /// format and the parser agree.
    #[test]
    fn a_link_round_trips_the_settings_it_was_generated_from() {
        let mut stream = prefs::default_stream();
        stream.quality = Quality::High;
        stream.fps = 30;
        stream.weak_network = WeakNetwork::Bitrate;
        stream.cursor = false;
        let link = format("a2b3c4d5e6f7g2h3", stream);
        assert_eq!(
            link,
            "yonder://watch/a2b3c4d5e6f7g2h3?quality=high&fps=30&weak=bitrate&cursor=0"
        );
        let parsed = parse(&link).expect("a valid link");
        assert_eq!(parsed.stream.expect("settings"), stream);
    }

    /// A custom bitrate survives the round trip too.
    #[test]
    fn a_custom_bitrate_round_trips() {
        let mut stream = prefs::default_stream();
        stream.quality = Quality::Custom;
        stream.bitrate_kbps = 35_000;
        let parsed = parse(&format("a2b3c4d5e6f7g2h3", stream)).expect("a valid link");
        let round = parsed.stream.expect("settings");
        assert_eq!(round.quality, Quality::Custom);
        assert_eq!(round.bitrate_kbps, 35_000);
    }

    /// Lossless links survive both directions as 4:4:4 lossless.
    #[test]
    fn a_lossless_link_round_trips_lossless() {
        let link = parse("farwing://watch/a2b3c4d5e6f7g2h3?quality=lossless").expect("a link");
        assert_eq!(link.stream.expect("settings").quality, Quality::Lossless);
        let mut stream = prefs::default_stream();
        stream.quality = Quality::Lossless;
        stream.chroma444 = true;
        assert!(format("a2b3c4d5e6f7g2h3", stream).contains("quality=lossless"));
    }
}
