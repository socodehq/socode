//! MobileEmulatorPage (task.md E1, E2, B15): turning the emulator on and
//! off, what this Mac can run (Xcode, the Android SDK), what a new emulator
//! opens and where, the tools agents get, and prompts to try. Adapted from
//! Orca's `MobileEmulatorSettingsPane`.
use crate::emulator::availability::{self, Availability};
use crate::emulator::copy;
use crate::settings::SettingsView;
use crate::settings::widgets::{icon_action, note, secondary_button};
use crate::theme::content;
use gpui::{
    AnyElement, App, Context, Global, PathPromptOptions, SharedString, div, prelude::*, px,
};
use socode_emulator::contract::Platform;
use std::path::Path;
use std::time::{Duration, Instant};

const ANDROID_STUDIO_URL: &str = "https://developer.android.com/studio";

/// What agents can call, shown on the page.
const AGENT_TOOLS: [&str; 5] = [
    "emulator_devices",
    "emulator_attach",
    "emulator_tap",
    "emulator_type",
    "emulator_screenshot",
];

/// E2: prompts the user can copy into a conversation.
pub(crate) const EXAMPLE_PROMPTS: [&str; 3] = [
    "Attach to the iPhone simulator, sign in with the test account, complete onboarding, take a screenshot of each screen, and tell me where the flow feels confusing.",
    "Run through the mobile checkout flow from product search to confirmation on the emulator, screenshot any broken screen, and summarize the exact step that fails.",
    "Build and install the app on the Android emulator, grant it location permission, open the deep link myapp://orders/42, and report from the screen and the logs whether the order page loads.",
];

/// "When opening": (value, label).
const OPENING: [(&str, &str); 3] = [
    ("last-used", "Last used"),
    ("ask", "Ask every time"),
    ("specific", "Specific device"),
];

/// "Open emulator in" (B15): (value, label).
const PLACEMENT: [(&str, &str); 2] = [
    ("pane", "Pane beside the conversation"),
    ("window", "Separate window"),
];

/// The page's own passing state: the last copied prompt and a rejected
/// SDK folder.
#[derive(Default)]
struct PageState {
    copied: Option<(usize, Instant)>,
    sdk_error: Option<String>,
}

impl Global for PageState {}

fn page_state(cx: &mut App) -> &mut PageState {
    if !cx.has_global::<PageState>() {
        cx.set_global(PageState::default());
    }
    cx.global_mut::<PageState>()
}

/// Why `folder` is not an Android SDK, if it is not: it must hold
/// `platform-tools/adb`.
pub(crate) fn sdk_folder_problem(folder: &Path) -> Option<String> {
    if folder.join("platform-tools").join("adb").is_file() {
        return None;
    }
    Some(format!(
        "{} has no platform-tools/adb. Choose the folder Android Studio shows under Settings \u{2192} Android SDK.",
        folder.display()
    ))
}

/// The saved opening mode as the menu shows it (Orca's rule for an empty
/// value: "specific" when a default device is set).
fn opening_value(saved: &str, device: Option<&str>) -> &'static str {
    socode_emulator::hub::OpeningMode::from_saved((!saved.is_empty()).then_some(saved), device)
        .as_str()
}

impl SettingsView {
    pub(super) fn mobile_emulator_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.prefs.clone();
        let state = availability::current(cx);
        if !state.checked && !state.checking && p.mobile_emulator_enabled {
            cx.spawn(async move |_, cx| {
                cx.update(availability::refresh);
            })
            .detach();
        }
        let mut rows = vec![
            self.row(
                Some("mobile-emulator-enabled"),
                true,
                "Enable mobile emulator",
                Some("Shows the New Mobile Emulator action and allows agents to attach to the active emulator.".into()),
                vec![self.toggle(
                    "mobile-emulator-enabled",
                    "Enable mobile emulator",
                    p.mobile_emulator_enabled,
                    false,
                    cx,
                    |this, on, cx| this.update(cx, |p| p.mobile_emulator_enabled = on),
                )],
            ),
            self.availability_row(&state, p.mobile_emulator_enabled, cx),
            self.android_sdk_row(&state, p.android_sdk_path.as_deref(), cx),
            self.ios_row(&state),
        ];
        let opening = opening_value(
            &p.mobile_emulator_opening,
            p.mobile_emulator_device.as_deref(),
        );
        rows.push(self.row(
            Some("mobile-emulator-opening"),
            false,
            "When opening",
            Some("Applies to new emulator tabs on this computer. Existing workspace sessions stay connected.".into()),
            vec![self.select(
                "mobile-emulator-opening",
                "When opening",
                opening,
                OPENING
                    .iter()
                    .map(|(value, label)| (value.to_string(), SharedString::from(*label), None))
                    .collect(),
                Some(170.),
                cx,
                |this, value, cx| this.update(cx, |p| p.mobile_emulator_opening = value),
            )],
        ));
        if opening == "specific" {
            rows.push(self.default_device_row(&state, p.mobile_emulator_device.as_deref(), cx));
        }
        let placement = if p.emulator_in_window() {
            "window"
        } else {
            "pane"
        };
        rows.push(self.row(
            Some("mobile-emulator-placement"),
            false,
            "Open emulator in",
            Some("A pane splits to the right of the conversation, as a tab. A separate window holds the same live device; any emulator tab can move there and back from its menu.".into()),
            vec![self.select(
                "mobile-emulator-placement",
                "Open emulator in",
                placement,
                PLACEMENT
                    .iter()
                    .map(|(value, label)| (value.to_string(), SharedString::from(*label), None))
                    .collect(),
                Some(220.),
                cx,
                |this, value, cx| this.update(cx, |p| p.mobile_emulator_placement = value),
            )],
        ));
        let agents = vec![self.row(
            None,
            true,
            "Tools",
            Some("Commands target the active emulator for the current worktree. Coordinates are normalized from 0..1.".into()),
            AGENT_TOOLS
                .iter()
                .map(|tool| {
                    div()
                        .px_1p5()
                        .py(px(1.))
                        .rounded_md()
                        .bg(content(0.06))
                        .text_size(px(11.))
                        .font_family("Menlo")
                        .text_color(content(0.7))
                        .child(*tool)
                        .into_any_element()
                })
                .collect(),
        )];
        let examples = self.example_rows(cx);
        vec![
            self.group(
                Some("mobile-emulator"),
                true,
                "Mobile emulator",
                Some("Configure mobile emulator support for SOCode and coding agents.".into()),
                None,
                rows,
            ),
            self.group(
                None,
                false,
                "Agent mobile emulator control",
                Some("Let coding agents see and drive the active mobile emulator through SOCode's emulator tools.".into()),
                None,
                agents,
            ),
            self.group(
                None,
                false,
                "Try it \u{2014} example prompts",
                Some("Paste any of these into a SOCode conversation.".into()),
                None,
                examples,
            ),
        ]
    }

    fn availability_row(
        &mut self,
        state: &Availability,
        enabled: bool,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let (badge, line) = availability::summary(state, enabled);
        let ready = badge == "Ready";
        let busy = state.checking || !enabled;
        self.row(
            Some("mobile-emulator-availability"),
            false,
            "Availability",
            Some(line.into()),
            vec![
                div()
                    .px_2()
                    .py(px(1.))
                    .rounded_full()
                    .text_size(px(11.))
                    .border_1()
                    .border_color(content(0.12))
                    .text_color(if ready {
                        gpui::rgb(0x22c55e).into()
                    } else {
                        content(0.6)
                    })
                    .child(badge)
                    .into_any_element(),
                icon_action(
                    "mobile-emulator-refresh",
                    "Refresh emulator availability",
                    "refresh-cw",
                    24.,
                    14.,
                    0.6,
                    busy,
                )
                .tooltip(crate::theme::tip("Refresh emulator availability"))
                .when(!busy, |d| d.on_click(|_, _, cx| availability::refresh(cx)))
                .into_any_element(),
            ],
        )
    }

    fn android_sdk_row(
        &mut self,
        state: &Availability,
        configured: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let android = state.platform(Platform::Android);
        let detected = android.and_then(|a| a.sdk_path.clone());
        let error = cx
            .try_global::<PageState>()
            .and_then(|s| s.sdk_error.clone());
        let line: String = match (&error, configured, &detected) {
            (Some(error), _, _) => error.clone(),
            (None, Some(path), _) => format!("Using configured path {path}"),
            (None, None, Some(path)) => format!("Detected at {}", path.display()),
            (None, None, None) if !state.checked => "Looking for the Android SDK\u{2026}".into(),
            (None, None, None) => {
                "Not found. Install Android Studio, then create a Virtual Device.".into()
            }
        };
        let mut controls = Vec::new();
        if configured.is_none() && detected.is_none() && state.checked {
            controls.push(
                secondary_button("android-studio", "Download Android Studio", false, false)
                    .child("Download Android Studio")
                    .on_click(|_, _, cx| cx.open_url(ANDROID_STUDIO_URL))
                    .into_any_element(),
            );
        }
        let view = cx.entity().downgrade();
        controls.push(
            secondary_button("android-sdk-locate", "Locate SDK folder", false, false)
                .child("Locate SDK folder")
                .on_click(move |_, _, cx| {
                    let picker = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("Choose".into()),
                    });
                    let view = view.clone();
                    cx.spawn(async move |cx| {
                        let Ok(Ok(Some(paths))) = picker.await else {
                            return;
                        };
                        let Some(folder) = paths.into_iter().next() else {
                            return;
                        };
                        cx.update(|cx| {
                            let problem = sdk_folder_problem(&folder);
                            page_state(cx).sdk_error = problem.clone();
                            if problem.is_none() {
                                let path = folder.to_string_lossy().into_owned();
                                let _ = view.update(cx, |this, cx| {
                                    this.update(cx, |p| p.android_sdk_path = Some(path))
                                });
                                availability::refresh(cx);
                            }
                            cx.refresh_windows();
                        });
                    })
                    .detach();
                })
                .into_any_element(),
        );
        if configured.is_some() || error.is_some() {
            controls.push(
                secondary_button("android-sdk-clear", "Clear", false, false)
                    .child("Clear")
                    .on_click(cx.listener(|this, _, _, cx| {
                        page_state(cx).sdk_error = None;
                        this.update(cx, |p| p.android_sdk_path = None);
                        availability::refresh(cx);
                    }))
                    .into_any_element(),
            );
        }
        self.row(
            Some("android-sdk"),
            false,
            "Android SDK",
            Some(line.into()),
            controls,
        )
    }

    fn ios_row(&mut self, state: &Availability) -> AnyElement {
        let line = match state.platform(Platform::Ios) {
            Some(ios) => match &ios.problem {
                Some(problem) => problem.message.clone(),
                None => "Ready".to_string(),
            },
            None if !state.checked => "Checking Xcode\u{2026}".to_string(),
            None => "Install Xcode and add an iOS Simulator runtime.".to_string(),
        };
        self.row(
            None,
            false,
            "iOS Simulator (Xcode)",
            Some(line.into()),
            Vec::new(),
        )
    }

    fn default_device_row(
        &mut self,
        state: &Availability,
        saved: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut options: Vec<(String, SharedString, Option<AnyElement>)> = state
            .devices()
            .into_iter()
            .map(|(id, name)| (id, name.into(), None))
            .collect();
        if let Some(saved) = saved
            && !options
                .iter()
                .any(|(id, name, _)| id == saved || name == saved)
        {
            options.push((
                saved.to_string(),
                format!("{saved} \u{b7} Not found").into(),
                None,
            ));
        }
        let value = saved.unwrap_or_default().to_string();
        self.row(
            None,
            false,
            "Default device",
            Some("Choose an existing device. A missing or unavailable device prompts for another selection instead of starting a different platform.".into()),
            vec![self.select(
                "mobile-emulator-device",
                "Default device",
                &value,
                options,
                Some(220.),
                cx,
                |this, value, cx| this.update(cx, |p| p.mobile_emulator_device = Some(value)),
            )],
        )
    }

    fn example_rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let copied = cx
            .try_global::<PageState>()
            .and_then(|s| s.copied)
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
            .map(|(ix, _)| ix);
        EXAMPLE_PROMPTS
            .iter()
            .enumerate()
            .map(|(ix, prompt)| {
                let label = if copied == Some(ix) {
                    "Copied prompt."
                } else {
                    "Copy example prompt"
                };
                let button = icon_action(
                    ("mobile-emulator-example", ix),
                    label,
                    if copied == Some(ix) {
                        "check"
                    } else {
                        "copy-01"
                    },
                    24.,
                    14.,
                    0.6,
                    false,
                )
                .tooltip(crate::theme::tip(label))
                .on_click(move |_, _, cx| {
                    crate::emulator::EmulatorView::copy_text(prompt, cx);
                    page_state(cx).copied = Some((ix, Instant::now()));
                    cx.refresh_windows();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        cx.update(|cx| cx.refresh_windows());
                    })
                    .detach();
                });
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .px_4()
                    .py(px(12.))
                    .when(ix > 0, |d| d.border_t_1().border_color(content(0.05)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(content(0.75))
                            .child(*prompt),
                    )
                    .child(button)
                    .into_any_element()
            })
            .chain(std::iter::once(note(copy::CAPTURE_HINT_SETTINGS)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_opening_mode_follows_the_default_device() {
        assert_eq!(opening_value("", None), "last-used");
        assert_eq!(opening_value("", Some("A1")), "specific");
        assert_eq!(opening_value("ask", Some("A1")), "ask");
    }

    #[test]
    fn a_folder_without_adb_is_not_an_sdk() {
        let dir = tempfile::tempdir().unwrap();
        assert!(sdk_folder_problem(dir.path()).is_some());
        std::fs::create_dir_all(dir.path().join("platform-tools")).unwrap();
        std::fs::write(dir.path().join("platform-tools/adb"), b"").unwrap();
        assert_eq!(sdk_folder_problem(dir.path()), None);
    }

    #[test]
    fn the_examples_are_the_three_prompts() {
        assert_eq!(EXAMPLE_PROMPTS.len(), 3);
        assert!(EXAMPLE_PROMPTS[2].contains("myapp://orders/42"));
    }
}
