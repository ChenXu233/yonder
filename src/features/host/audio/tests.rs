use super::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use farwing_client_core::features::host::audio::Backend;
use farwing_client_core::media::audio::source::Source;
use farwing_net::send;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[test]
fn fixed_endpoints_cannot_silently_bypass_an_exclusion() -> Result<()> {
    let mut selection = audio::Selection {
        device: Some(Device {
            id: "test".into(),
            name: "test".into(),
        }),
        excluded_app: Some("voice.exe".into()),
    };
    assert!(Windows::exclusion(&selection, true).is_err());
    selection.excluded_app = None;
    assert_eq!(
        Windows::exclusion(&selection, false)?,
        loopback::Leave::Nothing
    );
    assert_eq!(
        Windows::exclusion(&selection, true)?,
        loopback::Leave::Calls
    );
    Ok(())
}

const VOICE: f32 = 900.0;
const GAME: f32 = 1800.0;

fn tone(device: &cpal::Device, hz: f32) -> Result<cpal::Stream> {
    let config = device.default_output_config()?;
    ensure!(config.sample_format() == cpal::SampleFormat::F32);
    let channels = usize::from(config.channels());
    let step = hz / config.sample_rate() as f32;
    let mut phase = 0f32;
    let stream = device.build_output_stream(
        config.config(),
        move |samples: &mut [f32], _| {
            for frame in samples.chunks_exact_mut(channels) {
                frame.fill(0.001 * (phase * std::f32::consts::TAU).sin());
                phase = (phase + step).fract();
            }
        },
        |_| {},
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

// Measure only the two test frequencies. Never store audio from the desktop.
#[derive(Default)]
struct Meter {
    voice: f64,
    game: f64,
    blocks: usize,
}

impl Meter {
    fn add(&mut self, pcm: &[f32]) {
        let energy = |hz: f32| {
            let (mut x, mut y) = (0.0, 0.0);
            for (i, pair) in pcm.chunks_exact(2).enumerate() {
                let (sin, cos) = (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin_cos();
                x += pair[0] * sin;
                y += pair[0] * cos;
            }
            f64::from(x * x + y * y)
        };
        self.voice += energy(VOICE);
        self.game += energy(GAME);
        self.blocks += 1;
    }
}

fn source(owner: impl AudioOwner + 'static, cancel: &CancellationToken) -> Result<Audio> {
    let transport = send::Transport::for_owner(
        Arc::new(|| true),
        cancel.clone(),
        send::Bounds {
            reservation: 250_000,
            maximum: 4_000_000,
            initial: 1_000_000,
            probe: 4_000_000,
        },
        send::Config {
            network_floor: 250_000,
            startup_ceiling: 1_500_000,
            probe_timer: None,
        },
    );
    let source = Audio::new(
        Arc::new(owner),
        cancel.clone(),
        Arc::new(AtomicBool::new(true)),
        transport,
    );
    source.configure(Some(crate::media::audio::encoder::Config::negotiated(
        "maxaveragebitrate=160000",
        Some(20),
    )?));
    Ok(source)
}

#[test]
#[ignore = "plays two quiet generated tones on a Windows output and measures their loopback levels"]
fn isolate_one_application_without_muting_local_playback() -> Result<()> {
    use anyhow::Context;
    const DEVICE: &str = "FARWING_TEST_AUDIO_OUTPUT";
    let host = cpal::default_host();
    if let Ok(id) = std::env::var(DEVICE) {
        let output = host
            .output_devices()?
            .find(|d| d.id().is_ok_and(|v| v.id() == id))
            .context("test output unavailable")?;
        let _tone = tone(&output, VOICE)?;
        let _ = std::io::stdin().read(&mut [0]);
        return Ok(());
    }
    ensure!(process_loopback::supported());
    let devices = loopback::Devices::new()?;
    let output = host
        .output_devices()?
        .find(|d| {
            d.description().is_ok_and(|v| {
                let name = v.name().to_ascii_lowercase();
                ["farwing", "oculus", "cable input"]
                    .iter()
                    .any(|s| name.contains(s))
            })
        })
        .or_else(|| host.default_output_device())
        .context("no audio output")?;
    let id = output.id()?;
    let endpoint = devices
        .endpoint(Some(id.id()))?
        .context("no loopback endpoint")?;
    let _game = tone(&output, GAME)?;
    let name = format!("FarwingVoiceTest-{}.exe", uuid::Uuid::new_v4().simple());
    let copy = std::env::temp_dir().join(&name);
    std::fs::copy(std::env::current_exe()?, &copy)?;
    let owner = super::super::access::Handle::default();
    owner.set_allowed(true);
    let request = owner.subscribe().borrow().unwrap();
    let lease = owner
        .lease(&request)
        .with_grants(vec!["view".into(), "audio".into()]);
    let cancel = CancellationToken::new();
    let direct = source(lease, &cancel)?;
    let forwarded = source(HostAudio(owner.clone()), &cancel)?;
    let result = std::thread::scope(|threads| -> Result<()> {
        let _stop = cancel.clone().drop_guard();
        threads.spawn(|| direct.run());
        threads.spawn(|| forwarded.run());
        let raw = Arc::new(Mutex::new(Meter::default()));
        let meter = raw.clone();
        let _reference = loopback::subscribe(
            &endpoint,
            loopback::Leave::Nothing,
            Arc::new(move |pcm, _| meter.lock().unwrap().add(&pcm)),
        )?;
        let selection = audio::Selection {
            device: None,
            excluded_app: Some(name.clone()),
        };
        let mut previous = None;
        for calls in [true, false] {
            let mut voice = Command::new(&copy)
                .args([
                    "--ignored",
                    "isolate_one_application_without_muting_local_playback",
                ])
                .env(DEVICE, id.id())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .creation_flags(0x08000000)
                .spawn()?;
            let checked = (|| -> Result<()> {
                let pid = voice.id();
                assert_ne!(previous, Some(pid));
                owner.set_exclude_calls(calls)?;
                if previous.is_none() {
                    owner.set_audio_selection(selection.clone())?;
                }
                // On the second launch there is no new selection. Both live
                // audio sources must find the new process themselves.
                previous = Some(pid);
                let mode = Windows::exclusion(&selection, calls)?;
                assert_eq!(
                    mode,
                    loopback::Leave::Process {
                        pid,
                        cancel_calls: calls
                    }
                );
                std::thread::sleep(Duration::from_millis(950));
                let apps = loopback::applications::list(&devices.list()?)?.unwrap();
                assert!(
                    apps.iter()
                        .any(|a| a.name == name && a.playing && !a.multiple)
                );
                *raw.lock().unwrap() = Meter::default();
                for source in [&direct, &forwarded] {
                    while source.frames().pop().is_some() {}
                }
                let mut meters = [Meter::default(), Meter::default()];
                let start = std::time::Instant::now();
                while start.elapsed() < Duration::from_secs(1) {
                    for (source, meter) in [&direct, &forwarded].into_iter().zip(&mut meters) {
                        while let Some(frame) = source.frames().pop() {
                            if source.current(frame.generation) {
                                meter.add(&frame.samples);
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let raw = raw.lock().unwrap();
                ensure!(
                    raw.blocks >= 60 && raw.voice > 1e-8 && raw.game > 1e-8,
                    "missing source tones"
                );
                for (path, filtered) in ["direct", "forwarded"].into_iter().zip(&meters) {
                    ensure!(filtered.blocks >= 60, "filtered audio not delivered");
                    let change =
                        10.0 * ((filtered.voice / filtered.game) / (raw.voice / raw.game)).log10();
                    let retained = 10.0
                        * ((filtered.game / filtered.blocks as f64)
                            / (raw.game / raw.blocks as f64))
                            .log10();
                    println!(
                        "{path}, cancel calls={calls}, voice/game change={change:.1} dB, game change={retained:.1} dB, blocks={}",
                        filtered.blocks
                    );
                    ensure!(
                        filtered.game > 1e-8 && change < -24.0,
                        "application not isolated"
                    );
                }
                Ok(())
            })();
            drop(voice.stdin.take());
            let status = voice.wait()?;
            checked?;
            ensure!(status.success(), "test tone failed");
            assert_eq!(
                Windows::exclusion(&selection, false)?,
                loopback::Leave::Nothing
            );
        }
        Ok(())
    });
    std::fs::remove_file(copy)?;
    result
}
