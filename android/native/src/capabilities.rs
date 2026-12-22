//! Decoder and display HDR capability probing.
//!
//! Offers only decoders that actually exist on this device: H.264 4:2:0 8-bit
//! MediaCodec, probed H.265/AV1 8-bit 4:2:0, probed HEVC Main10 10-bit hardware
//! decode (only when `allow_10bit`), and farwing-h264 4:4:4 8-bit software decode
//! (only when `allow_444_software`). Off Android all MediaCodec probes are empty.

use farwing_protocol::session::{Codec, Decoder};

pub(crate) fn build_decoder_offer(
    width: u32,
    height: u32,
    h264_hardware: bool,
    probed_8bit: &[(Codec, bool)],
    main10_hardware: bool,
    allow_10bit: bool,
    allow_444_software: bool,
) -> Vec<Decoder> {
    let mut out = Vec::new();
    // H.264 4:2:0 8-bit: MediaCodec on Android, farwing-h264 elsewhere.
    out.push(Decoder {
        codec: Codec::H264,
        chroma444: false,
        bit10: false,
        width,
        height,
        hardware: h264_hardware,
        av1_visible_size: false,
    });

    for codec in [Codec::Hevc, Codec::Av1] {
        let chosen = probed_8bit
            .iter()
            .find(|(c, hardware)| *c == codec && *hardware)
            .or_else(|| probed_8bit.iter().find(|(c, _)| *c == codec));
        if let Some(&(_, hardware)) = chosen {
            out.push(Decoder {
                codec,
                chroma444: false,
                bit10: false,
                width,
                height,
                hardware,
                av1_visible_size: true,
            });
        }
    }

    if allow_10bit && main10_hardware {
        out.push(Decoder {
            codec: Codec::Hevc,
            chroma444: false,
            bit10: true,
            width,
            height,
            hardware: true,
            av1_visible_size: false,
        });
    }

    if allow_444_software {
        out.push(Decoder {
            codec: Codec::H264,
            chroma444: true,
            bit10: false,
            width,
            height,
            hardware: false,
            av1_visible_size: false,
        });
    }

    out
}

/// Whether `getSupportedHdrTypes()` reports HDR10 or HLG support.
pub(crate) fn has_hdr_type(supported: &[i32], type_hdr10: i32, type_hlg: i32) -> bool {
    supported.iter().any(|t| *t == type_hdr10 || *t == type_hlg)
}

/// Whether a `CodecProfileLevel` profile list or codec name indicates HEVC Main10.
pub(crate) fn main10_supported(profiles: &[i32], main10_profiles: &[i32], name: &str) -> bool {
    (!main10_profiles.is_empty() && profiles.iter().any(|p| main10_profiles.contains(p)))
        || name.to_ascii_lowercase().contains("main10")
}

pub fn media_decoders(
    width: u32,
    height: u32,
    allow_10bit: bool,
    allow_444_software: bool,
) -> Vec<Decoder> {
    let (width, height) = crate::net::decode_geometry((width, height));
    #[cfg(target_os = "android")]
    {
        let probe = android_probe::probe(width, height);
        return build_decoder_offer(
            width,
            height,
            true,
            &probe.eight_bit,
            probe.main10_hardware,
            allow_10bit,
            allow_444_software,
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        build_decoder_offer(
            width,
            height,
            false,
            &[],
            false,
            allow_10bit,
            allow_444_software,
        )
    }
}

/// Whether the display's `HdrCapabilities.getSupportedHdrTypes()` includes
/// `TYPE_HDR10` or `TYPE_HLG`. Always false off Android or when unavailable.
pub fn display_hdr() -> bool {
    #[cfg(target_os = "android")]
    {
        android_probe::display_hdr()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// `HEVCProfileMain10` constant read reflectively, for MediaCodec `profile` hint.
pub(crate) fn hevc_main10_profile() -> Option<i32> {
    #[cfg(target_os = "android")]
    {
        android_probe::hevc_main10_profile()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Name of a hardware HEVC decoder supporting Main10 at `width`x`height`, used
/// by MediaCodec 10-bit decoding to pick a decoder that definitely has Main10.
pub(crate) fn hevc_main10_codec_name(width: u32, height: u32) -> Option<String> {
    #[cfg(target_os = "android")]
    {
        android_probe::hevc_main10_codec_name(width, height)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (width, height);
        None
    }
}

#[cfg(target_os = "android")]
mod android_probe {
    use super::{Codec, main10_supported};
    use jni::objects::{JObject, JObjectArray, JString, JValue};
    use std::sync::OnceLock;

    macro_rules! static_i32_opt {
        ($env:expr, $class:literal, $field:literal) => {{
            match $env.get_static_field(
                jni::jni_str!($class),
                jni::jni_str!($field),
                jni::jni_sig!("I"),
            ) {
                Ok(value) => value.i().ok(),
                Err(_) => {
                    $env.exception_clear();
                    None
                }
            }
        }};
    }

    pub(super) struct Probe {
        pub eight_bit: Vec<(Codec, bool)>,
        pub main10_hardware: bool,
        pub main10_name: Option<String>,
    }

    fn read_main10_profiles(env: &mut jni::Env<'_>) -> Vec<i32> {
        let mut out = Vec::new();
        for value in [
            static_i32_opt!(
                env,
                "android/media/MediaCodecInfo$CodecProfileLevel",
                "HEVCProfileMain10"
            ),
            static_i32_opt!(
                env,
                "android/media/MediaCodecInfo$CodecProfileLevel",
                "HEVCProfileMain10HDR10"
            ),
            static_i32_opt!(
                env,
                "android/media/MediaCodecInfo$CodecProfileLevel",
                "HEVCProfileMain10HDR10Plus"
            ),
        ]
        .into_iter()
        .flatten()
        {
            if !out.contains(&value) {
                out.push(value);
            }
        }
        out
    }

    pub(super) fn hevc_main10_profile() -> Option<i32> {
        static PROFILE: OnceLock<Option<i32>> = OnceLock::new();
        *PROFILE.get_or_init(|| {
            let native = crate::intent::installed();
            if native.vm.is_null() {
                return None;
            }
            let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast::<jni::sys::JavaVM>()) };
            vm.attach_current_thread(|env| -> jni::errors::Result<Option<i32>> {
                Ok(static_i32_opt!(
                    env,
                    "android/media/MediaCodecInfo$CodecProfileLevel",
                    "HEVCProfileMain10"
                ))
            })
            .ok()
            .flatten()
        })
    }

    pub(super) fn probe(width: u32, height: u32) -> Probe {
        probe_inner(width, height).unwrap_or(Probe {
            eight_bit: Vec::new(),
            main10_hardware: false,
            main10_name: None,
        })
    }

    pub(super) fn hevc_main10_codec_name(width: u32, height: u32) -> Option<String> {
        probe_inner(width.clamp(320, 3840), height.clamp(240, 2160)).and_then(|p| p.main10_name)
    }

    fn probe_inner(width: u32, height: u32) -> Option<Probe> {
        let native = crate::intent::installed();
        if native.vm.is_null() || native.activity.is_null() {
            return None;
        }
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast::<jni::sys::JavaVM>()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<Probe> {
            let r = run_probe(env, width, height);
            if r.is_err() {
                env.exception_clear();
            }
            r
        });
        match result {
            Ok(p) => Some(p),
            Err(error) => {
                log::debug!("MediaCodec decoder probe failed: {error:?}");
                None
            }
        }
    }

    fn run_probe(env: &mut jni::Env<'_>, width: u32, height: u32) -> jni::errors::Result<Probe> {
        let main10_profiles = read_main10_profiles(env);
        let list_class = env.find_class(jni::jni_str!("android/media/MediaCodecList"))?;
        let list = env.new_object(list_class, jni::jni_sig!("(I)V"), &[JValue::Int(0)])?;
        let infos = env
            .call_method(
                &list,
                jni::jni_str!("getCodecInfos"),
                jni::jni_sig!("()[Landroid/media/MediaCodecInfo;"),
                &[] as &[JValue],
            )?
            .l()?;
        let infos = env.cast_local::<JObjectArray>(infos)?;
        let count = infos.len(env)?;
        let mut eight_bit: Vec<(Codec, bool)> = Vec::new();
        let mut main10_hardware = false;
        let mut main10_name = None;

        for index in 0..count {
            let info = infos.get_element(env, index)?;
            let encoder = env
                .call_method(
                    &info,
                    jni::jni_str!("isEncoder"),
                    jni::jni_sig!("()Z"),
                    &[] as &[JValue],
                )?
                .z()?;
            if encoder {
                continue;
            }
            let name = env
                .call_method(
                    &info,
                    jni::jni_str!("getName"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[] as &[JValue],
                )?
                .l()?;
            let name: JString = env.cast_local::<JString>(name)?;
            let name = name.try_to_string(env)?;
            let hardware = match env.call_method(
                &info,
                jni::jni_str!("isHardwareAccelerated"),
                jni::jni_sig!("()Z"),
                &[] as &[JValue],
            ) {
                Ok(value) => value.z().unwrap_or(true),
                Err(_) => {
                    env.exception_clear();
                    !name.starts_with("OMX.google.") && !name.starts_with("c2.android.")
                }
            };
            let types = env
                .call_method(
                    &info,
                    jni::jni_str!("getSupportedTypes"),
                    jni::jni_sig!("()[Ljava/lang/String;"),
                    &[] as &[JValue],
                )?
                .l()?;
            let types = env.cast_local::<JObjectArray>(types)?;
            let type_count = types.len(env)?;
            for t in 0..type_count {
                let ty = types.get_element(env, t)?;
                let ty: JString = env.cast_local::<JString>(ty)?;
                let ty_name = ty.try_to_string(env)?;
                let codec = match ty_name.as_str() {
                    "video/hevc" => Some(Codec::Hevc),
                    "video/av01" => Some(Codec::Av1),
                    _ => None,
                };
                let want_main10 = ty_name == "video/hevc" && hardware && !main10_hardware;
                if codec.is_none() && !want_main10 {
                    continue;
                }
                let need_8bit =
                    codec.is_some_and(|c| !eight_bit.iter().any(|(seen, _)| *seen == c));
                if !need_8bit && !want_main10 {
                    continue;
                }
                let caps = env
                    .call_method(
                        &info,
                        jni::jni_str!("getCapabilitiesForType"),
                        jni::jni_sig!(
                            "(Ljava/lang/String;)Landroid/media/MediaCodecInfo$CodecCapabilities;"
                        ),
                        &[JValue::Object(&ty)],
                    )?
                    .l()?;
                if caps.is_null() {
                    continue;
                }
                let video = env
                    .call_method(
                        &caps,
                        jni::jni_str!("getVideoCapabilities"),
                        jni::jni_sig!("()Landroid/media/MediaCodecInfo$VideoCapabilities;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                if video.is_null() {
                    continue;
                }
                let supported = env
                    .call_method(
                        &video,
                        jni::jni_str!("isSizeSupported"),
                        jni::jni_sig!("(II)Z"),
                        &[JValue::Int(width as i32), JValue::Int(height as i32)],
                    )?
                    .z()?;
                if !supported {
                    continue;
                }
                if let Some(codec) = codec {
                    if need_8bit {
                        eight_bit.push((codec, hardware));
                    }
                }
                if want_main10 {
                    let levels_obj = env
                        .call_method(
                            &caps,
                            jni::jni_str!("getProfileLevels"),
                            jni::jni_sig!("()[Landroid/media/MediaCodecInfo$CodecProfileLevel;"),
                            &[] as &[JValue],
                        )?
                        .l()?;
                    let mut profiles = Vec::new();
                    if !levels_obj.is_null() {
                        let levels = env.cast_local::<JObjectArray>(levels_obj)?;
                        let n = levels.len(env)?.min(256);
                        for i in 0..n {
                            let pl = levels.get_element(env, i)?;
                            let profile = env
                                .get_field(&pl, jni::jni_str!("profile"), jni::jni_sig!("I"))?
                                .i()?;
                            profiles.push(profile);
                        }
                    }
                    if main10_supported(&profiles, &main10_profiles, &name) {
                        main10_hardware = true;
                        main10_name = Some(name.clone());
                    }
                }
            }
        }
        Ok(Probe {
            eight_bit,
            main10_hardware,
            main10_name,
        })
    }

    pub(super) fn display_hdr() -> bool {
        let native = crate::intent::installed();
        if native.vm.is_null() || native.activity.is_null() {
            return false;
        }
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast::<jni::sys::JavaVM>()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
            let r = run_hdr_probe(env, native.activity);
            if r.is_err() {
                env.exception_clear();
            }
            r
        });
        result.unwrap_or(false)
    }

    fn run_hdr_probe(
        env: &mut jni::Env<'_>,
        activity_ptr: *mut std::ffi::c_void,
    ) -> jni::errors::Result<bool> {
        // SAFETY: activity pointer comes from AndroidApp and stays valid for app lifetime.
        let activity = unsafe { JObject::from_raw(env, activity_ptr.cast::<jni::sys::_jobject>()) };
        let display = match env.call_method(
            &activity,
            jni::jni_str!("getDisplay"),
            jni::jni_sig!("()Landroid/view/Display;"),
            &[] as &[JValue],
        ) {
            Ok(value) => value.l()?,
            Err(_) => {
                env.exception_clear();
                let wm = env
                    .call_method(
                        &activity,
                        jni::jni_str!("getWindowManager"),
                        jni::jni_sig!("()Landroid/view/WindowManager;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                env.call_method(
                    &wm,
                    jni::jni_str!("getDefaultDisplay"),
                    jni::jni_sig!("()Landroid/view/Display;"),
                    &[] as &[JValue],
                )?
                .l()?
            }
        };
        if display.is_null() {
            return Ok(false);
        }
        let hdr = env
            .call_method(
                &display,
                jni::jni_str!("getHdrCapabilities"),
                jni::jni_sig!("()Landroid/view/Display$HdrCapabilities;"),
                &[] as &[JValue],
            )?
            .l()?;
        if hdr.is_null() {
            return Ok(false);
        }
        let Some(hdr10) =
            static_i32_opt!(env, "android/view/Display$HdrCapabilities", "TYPE_HDR10")
        else {
            return Ok(false);
        };
        let Some(hlg) = static_i32_opt!(env, "android/view/Display$HdrCapabilities", "TYPE_HLG")
        else {
            return Ok(false);
        };
        let types = env
            .call_method(
                &hdr,
                jni::jni_str!("getSupportedHdrTypes"),
                jni::jni_sig!("()[I"),
                &[] as &[JValue],
            )?
            .l()?;
        if types.is_null() {
            return Ok(false);
        }
        let arr = env.cast_local::<jni::objects::JIntArray>(types)?;
        let len = arr.len(env)?.min(64);
        let mut buf = vec![0i32; len];
        arr.get_region(env, 0, &mut buf)?;
        Ok(super::has_hdr_type(&buf, hdr10, hlg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_is_honest_about_flags_and_probe_results() {
        let base = build_decoder_offer(1920, 1080, true, &[], false, false, false);
        assert_eq!(base.len(), 1);
        assert_eq!(base[0].codec, Codec::H264);
        assert!(!base[0].chroma444 && base[0].hardware && !base[0].bit10);

        // allow_10bit without Main10 hardware probe must NOT advertise 10-bit.
        let no_hw10 =
            build_decoder_offer(1920, 1080, true, &[(Codec::Hevc, true)], false, true, true);
        assert!(!no_hw10.iter().any(|d| d.bit10));

        let probed = vec![
            (Codec::Hevc, false),
            (Codec::Hevc, true),
            (Codec::Av1, true),
            (Codec::Hevc, true),
        ];
        let full = build_decoder_offer(1280, 720, true, &probed, true, true, true);
        assert!(
            full.iter()
                .any(|d| d.codec == Codec::H264 && !d.chroma444 && d.hardware)
        );
        assert!(
            full.iter()
                .any(|d| d.codec == Codec::Hevc && !d.bit10 && !d.chroma444 && d.hardware)
        );
        assert!(
            full.iter()
                .any(|d| d.codec == Codec::Av1 && !d.bit10 && d.hardware)
        );
        assert!(
            full.iter()
                .any(|d| d.codec == Codec::Hevc && d.bit10 && !d.chroma444 && d.hardware)
        );
        assert!(full.iter().any(|d| d.codec == Codec::H264
            && d.chroma444
            && !d.hardware
            && !d.bit10
            && !d.av1_visible_size));
        // Only one 8-bit Hevc (prefer hardware over software probe entry) and no duplicates.
        let hevc8: Vec<_> = full
            .iter()
            .filter(|d| d.codec == Codec::Hevc && !d.bit10)
            .collect();
        assert_eq!(hevc8.len(), 1);
        assert!(hevc8[0].hardware);
        assert_eq!(full.len(), 5);
        for (i, a) in full.iter().enumerate() {
            assert!(
                !full[i + 1..].iter().any(|b| a == b),
                "duplicate decoder {a:?}"
            );
        }
        for d in &full {
            assert_eq!((d.width, d.height), (1280, 720));
        }
    }

    #[test]
    fn hdr_and_main10_decision_helpers() {
        assert!(has_hdr_type(&[1, 2], 2, 3));
        assert!(has_hdr_type(&[3], 2, 3));
        assert!(!has_hdr_type(&[1, 4], 2, 3));
        assert!(!has_hdr_type(&[], 2, 3));

        assert!(main10_supported(&[2, 3], &[3], "c2.qti.hevc.decoder"));
        assert!(!main10_supported(&[1, 2], &[3], "c2.qti.hevc.decoder"));
        // Name fallback when getProfileLevels omits Main10 (common vendor quirk).
        assert!(main10_supported(&[], &[], "c2.vendor.Main10.decoder"));
        assert!(main10_supported(&[1], &[3], "OMX.Main10.decoder"));
    }

    #[test]
    fn off_android_media_decoders_and_hdr_are_honest() {
        #[cfg(not(target_os = "android"))]
        {
            assert!(!display_hdr());
            let list = media_decoders(1920, 1080, true, false);
            assert!(list.iter().all(|d| !d.bit10));
            assert!(
                !list
                    .iter()
                    .any(|d| d.codec == Codec::Hevc || d.codec == Codec::Av1)
            );
        }
    }
}
