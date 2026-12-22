//! Display settings and topology model helpers (owned by display workstream).

use std::collections::BTreeSet;

use farwing_client_core::features::stream_control::controller::handle::{
    DisplayChangeRequest, DisplayResolution, DisplayTopologyAction, RemoteScreen,
    StreamControlHandle,
};

use crate::display_ui::DisplaySettingsAction;

/// Row label: monitor name (or a kind fallback) plus its current size.
pub fn screen_title(screen: &RemoteScreen) -> String {
    let trimmed = screen.name.trim();
    let base = if trimmed.is_empty() {
        if screen.display.is_camera() {
            "摄像头"
        } else {
            "显示器"
        }
    } else {
        trimmed
    };
    let (width, height) = if screen.width > 0 && screen.height > 0 {
        (screen.width, screen.height)
    } else {
        (screen.display.current.width, screen.display.current.height)
    };
    format!("{base}（{width}×{height}）")
}

/// Resolutions offered for a screen, deduplicated by label and value.
/// `FollowLocal` is offered for resizable (virtual/exclusive) screens or
/// when super-screen resolution conversion is allowed.
pub fn resolution_choices(
    screen: &RemoteScreen,
    local_display: (u32, u32),
    allow_super_resolution: bool,
) -> Vec<(DisplayResolution, String)> {
    let mut out: Vec<(DisplayResolution, String)> = Vec::new();
    let mut labels = BTreeSet::new();
    let mut choices: Vec<DisplayResolution> = Vec::new();
    let mut push = |choice: DisplayResolution, label: String| {
        if labels.insert(label.clone()) && !choices.contains(&choice) {
            choices.push(choice);
            out.push((choice, label));
        }
    };
    for mode in &screen.display.modes {
        push(DisplayResolution::Mode(*mode), mode.label());
    }
    if screen.display.initial.is_some() {
        push(DisplayResolution::Initial, "原始分辨率".to_owned());
    }
    let (width, height) = local_display;
    if width > 0 && height > 0 && (screen.display.resizable() || allow_super_resolution) {
        push(
            DisplayResolution::FollowLocal { width, height },
            format!("跟随手机（{width}×{height}）"),
        );
    }
    out
}

/// Sorted, deduplicated scaling percentages (> 0): reported list, current
/// and recommended, capped at 12 values while keeping current/recommended.
pub fn dpi_choices(screen: &RemoteScreen) -> Vec<u32> {
    const MAX: usize = 12;
    let d = &screen.display;
    let all: Vec<u32> = d
        .dpis
        .iter()
        .copied()
        .chain([d.current_dpi, d.recommended_dpi])
        .filter(|v| *v > 0)
        .collect::<BTreeSet<u32>>()
        .into_iter()
        .collect();
    if all.len() <= MAX {
        return all;
    }
    let mut keep = BTreeSet::new();
    for v in [d.current_dpi, d.recommended_dpi]
        .into_iter()
        .filter(|v| *v > 0)
    {
        keep.insert(v);
    }
    for i in 0..MAX {
        if keep.len() >= MAX {
            break;
        }
        let idx = i * (all.len() - 1) / (MAX - 1);
        keep.insert(all[idx]);
    }
    for v in &all {
        if keep.len() >= MAX {
            break;
        }
        keep.insert(*v);
    }
    keep.into_iter().collect()
}

/// Percentage label for a DPI scale (`100` -> `"100%"`).
pub fn dpi_label(dpi: u32) -> String {
    format!("{dpi}%")
}

/// How a display change must be sent so the host does not refuse it.
#[derive(Clone, Debug, PartialEq)]
pub enum DisplayRequestPlan {
    Direct(DisplayChangeRequest),
    Topology(DisplayTopologyAction),
}

/// Mirror the desktop viewer's display request decision
/// (`src/application/viewer/stream_menu/display_menu.rs` and
/// `topology_menu.rs`): a choice `screen.display.shows` goes straight to
/// `DisplayChangeRequest`; one it cannot show goes to a super-screen
/// `DisplayTopologyAction::Resolution` when `allow_topology_resolution`.
/// DPI-only changes are always `Direct` with `resolution: None`.
///
/// Desktop never combines resolution and DPI in one request because
/// `StreamControlHandle::apply_display_change` rejects `(Some, Some)` with
/// `stream_resolution_and_dpi_together`; resolution branches therefore
/// carry `dpi: None` and topology `Resolution` leaves scale unchanged (0).
pub fn plan_display_request(
    _origin_screen: i32,
    screen: &RemoteScreen,
    resolution: Option<DisplayResolution>,
    dpi: Option<u32>,
    allow_topology_resolution: bool,
) -> DisplayRequestPlan {
    match resolution {
        None => DisplayRequestPlan::Direct(DisplayChangeRequest {
            resolution: None,
            dpi,
        }),
        Some(choice) => {
            if screen.display.shows(choice) || !allow_topology_resolution {
                DisplayRequestPlan::Direct(DisplayChangeRequest {
                    resolution: Some(choice),
                    dpi: None,
                })
            } else {
                DisplayRequestPlan::Topology(DisplayTopologyAction::Resolution {
                    screen_id: screen.id,
                    choice,
                })
            }
        }
    }
}

/// Execute a `DisplaySettingsAction` on the shared controller handle.
/// Local-only cancels/dismissals always return `Ok(())`; protocol errors
/// are formatted with `{e:#}` so context chains are preserved.
pub fn apply_display_action(
    handle: &StreamControlHandle,
    action: &DisplaySettingsAction,
) -> Result<(), String> {
    match action {
        DisplaySettingsAction::Apply { screen_id, request } => handle
            .apply_display_change(*screen_id, *request)
            .map_err(|e| format!("{e:#}")),
        DisplaySettingsAction::ApplyTopology { origin, action } => handle
            .apply_display_topology(*origin, *action)
            .map_err(|e| format!("{e:#}")),
        DisplaySettingsAction::CancelChange { screen_id } => {
            handle.cancel_display_change(*screen_id);
            Ok(())
        }
        DisplaySettingsAction::DismissTopology => {
            handle.dismiss_display_topology();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, OutgoingControlMessage, RemoteDisplayInfo, RemoteDisplayMode,
    };
    use farwing_client_core::features::stream_control::wire::DisplayKind;
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::peer;

    fn mode(width: u32, height: u32) -> RemoteDisplayMode {
        RemoteDisplayMode { width, height }
    }

    fn info(kind: DisplayKind) -> RemoteDisplayInfo {
        RemoteDisplayInfo {
            kind,
            preferred: None,
            current: mode(1920, 1080),
            initial: Some(mode(3840, 2160)),
            modes: vec![mode(1280, 720), mode(1920, 1080), mode(3840, 2160)],
            current_dpi: 100,
            recommended_dpi: 125,
            dpis: vec![100, 125],
            hdr: false,
            hdr_available: true,
            orientation: Default::default(),
        }
    }

    fn screen(id: i32, name: &str, kind: DisplayKind) -> RemoteScreen {
        RemoteScreen {
            id,
            name: name.to_owned(),
            primary: id == 1,
            video_track_index: 0,
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            display: info(kind),
        }
    }

    #[test]
    fn screen_title_falls_back_by_kind_and_always_has_size() {
        let named = screen(1, "Studio Monitor", DisplayKind::Physical);
        let title = screen_title(&named);
        assert!(title.contains("Studio Monitor"));
        assert!(title.contains("1920") && title.contains("1080"));

        let unnamed = screen(2, "   ", DisplayKind::Physical);
        let title = screen_title(&unnamed);
        assert!(title.contains("显示器") && title.contains("1920"));

        let cam = screen(9, "", DisplayKind::Camera);
        assert!(screen_title(&cam).contains("摄像头"));
        assert!(!screen_title(&cam).is_empty());
    }

    #[test]
    fn resolution_choices_offer_modes_initial_and_follow_local_by_capability() {
        let local = (1080, 2400);
        let phys = screen(1, "Main", DisplayKind::Physical);
        let choices = resolution_choices(&phys, local, false);
        assert!(choices.contains(&(
            DisplayResolution::Mode(mode(1920, 1080)),
            "1920 × 1080".to_owned(),
        )));
        assert!(choices.contains(&(DisplayResolution::Initial, "原始分辨率".to_owned())));
        assert!(
            !choices
                .iter()
                .any(|(c, _)| matches!(c, DisplayResolution::FollowLocal { .. })),
            "physical display without conversion must not offer FollowLocal",
        );

        let with_super = resolution_choices(&phys, local, true);
        assert!(with_super.contains(&(
            DisplayResolution::FollowLocal {
                width: 1080,
                height: 2400
            },
            "跟随手机（1080×2400）".to_owned(),
        )));

        let virt = screen(2, "Virtual", DisplayKind::Virtual);
        let vchoices = resolution_choices(&virt, local, false);
        assert!(
            vchoices
                .iter()
                .any(|(c, _)| matches!(c, DisplayResolution::FollowLocal { .. }))
        );

        let excl = screen(3, "Super", DisplayKind::Exclusive);
        let echoices = resolution_choices(&excl, local, false);
        assert!(
            echoices
                .iter()
                .any(|(c, _)| matches!(c, DisplayResolution::FollowLocal { .. }))
        );

        let mut no_initial = screen(4, "NoInit", DisplayKind::Physical);
        no_initial.display.initial = None;
        assert!(
            !resolution_choices(&no_initial, local, true)
                .iter()
                .any(|(c, _)| *c == DisplayResolution::Initial)
        );

        let zero_local = resolution_choices(&virt, (0, 0), true);
        assert!(
            !zero_local
                .iter()
                .any(|(c, _)| matches!(c, DisplayResolution::FollowLocal { .. }))
        );
    }

    #[test]
    fn resolution_choices_deduplicate_labels() {
        let mut s = screen(1, "Dup", DisplayKind::Physical);
        s.display.modes = vec![mode(1920, 1080), mode(1920, 1080), mode(1280, 720)];
        let choices = resolution_choices(&s, (1920, 1080), true);
        let labels: BTreeSet<_> = choices.iter().map(|(_, l)| l.clone()).collect();
        assert_eq!(labels.len(), choices.len());
        let values: Vec<_> = choices.iter().map(|(c, _)| *c).collect();
        for pair in values.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }

    #[test]
    fn dpi_choices_are_sorted_positive_deduped_and_capped() {
        let mut s = screen(1, "Main", DisplayKind::Physical);
        s.display.dpis = vec![150, 100, 125, 100, 0];
        s.display.current_dpi = 100;
        s.display.recommended_dpi = 175;
        assert_eq!(dpi_choices(&s), vec![100, 125, 150, 175]);
        assert_eq!(dpi_label(125), "125%");

        s.display.dpis = (1..=30).map(|i| i * 25).collect();
        s.display.current_dpi = 111;
        s.display.recommended_dpi = 222;
        let capped = dpi_choices(&s);
        assert!(capped.len() <= 12 && !capped.is_empty());
        assert!(capped.windows(2).all(|w| w[0] < w[1]));
        assert!(capped.contains(&111) && capped.contains(&222));

        s.display.dpis = vec![0];
        s.display.current_dpi = 0;
        s.display.recommended_dpi = 0;
        assert!(dpi_choices(&s).is_empty());
    }

    #[test]
    fn plan_display_request_matches_desktop_super_screen_decision() {
        let phys = screen(7, "Main", DisplayKind::Physical);
        let listed = DisplayResolution::Mode(mode(1920, 1080));
        let unlisted = DisplayResolution::Mode(mode(2560, 1440));

        assert_eq!(
            plan_display_request(7, &phys, Some(listed), None, true),
            DisplayRequestPlan::Direct(DisplayChangeRequest {
                resolution: Some(listed),
                dpi: None,
            }),
        );
        assert_eq!(
            plan_display_request(7, &phys, Some(unlisted), None, true),
            DisplayRequestPlan::Topology(DisplayTopologyAction::Resolution {
                screen_id: 7,
                choice: unlisted,
            }),
        );
        // Without conversion desktop only lists choices `shows()` accepts;
        // fallback stays Direct so handle's typed error explains it.
        assert_eq!(
            plan_display_request(7, &phys, Some(unlisted), None, false),
            DisplayRequestPlan::Direct(DisplayChangeRequest {
                resolution: Some(unlisted),
                dpi: None,
            }),
        );

        // Initial present in modes -> Direct; absent from modes -> Topology.
        let mut narrow = phys.clone();
        narrow.display.initial = Some(mode(2560, 1440));
        assert!(matches!(
            plan_display_request(7, &narrow, Some(DisplayResolution::Initial), None, true),
            DisplayRequestPlan::Topology(_)
        ));
        assert!(matches!(
            plan_display_request(7, &phys, Some(DisplayResolution::Initial), None, true),
            DisplayRequestPlan::Direct(_)
        ));

        // FollowLocal on physical without conversion is not shown; with
        // conversion it goes to super screen, while virtual shows it directly.
        let follow = DisplayResolution::FollowLocal {
            width: 1080,
            height: 2400,
        };
        assert!(matches!(
            plan_display_request(7, &phys, Some(follow), None, true),
            DisplayRequestPlan::Topology(_)
        ));
        for kind in [DisplayKind::Virtual, DisplayKind::Exclusive] {
            let s = screen(8, "V", kind);
            assert!(s.display.resizable() && s.display.shows(follow));
            assert_eq!(
                plan_display_request(8, &s, Some(follow), None, false),
                DisplayRequestPlan::Direct(DisplayChangeRequest {
                    resolution: Some(follow),
                    dpi: None,
                }),
            );
        }

        // DPI-only is always Direct with resolution None.
        for kind in [
            DisplayKind::Physical,
            DisplayKind::Virtual,
            DisplayKind::Exclusive,
        ] {
            let s = screen(9, "D", kind);
            assert_eq!(
                plan_display_request(9, &s, None, Some(125), true),
                DisplayRequestPlan::Direct(DisplayChangeRequest {
                    resolution: None,
                    dpi: Some(125),
                }),
            );
        }
    }

    fn test_handle() -> (
        StreamControlHandle,
        tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        StreamControlHandle::new(
            profile,
            PerformanceMonitor::new(""),
            ControlEndpoints::watching(),
            peer::hello(&[]),
        )
    }

    #[test]
    fn apply_display_action_routes_and_maps_errors() {
        let (handle, _outgoing, _replies) = test_handle();
        assert_eq!(
            apply_display_action(
                &handle,
                &DisplaySettingsAction::CancelChange { screen_id: 7 }
            ),
            Ok(()),
        );
        assert_eq!(
            apply_display_action(&handle, &DisplaySettingsAction::DismissTopology),
            Ok(()),
        );
        assert!(handle.snapshot().topology.dismissed);

        // A fresh, unready handle refuses Apply rather than panicking.
        let err = apply_display_action(
            &handle,
            &DisplaySettingsAction::Apply {
                screen_id: 7,
                request: DisplayChangeRequest {
                    resolution: None,
                    dpi: Some(100),
                },
            },
        )
        .unwrap_err();
        assert!(!err.is_empty());

        let err = apply_display_action(
            &handle,
            &DisplaySettingsAction::ApplyTopology {
                origin: 7,
                action: DisplayTopologyAction::Create {
                    width: 1920,
                    height: 1080,
                },
            },
        )
        .unwrap_err();
        assert!(!err.is_empty());
    }
}
