#[cfg(feature = "img")]
use crate::theme::OS_COLOR_SCHEME;
use crate::theme::Theme;
use crate::theme::string_to_theme;
use crate::views::about::{About as AboutView, Message as AboutMessage};
use crate::views::list::{
    List as AppsView, LoadingState as ListLoadingState, Message as AppsMessage,
};
use crate::views::settings::{Message as SettingsMessage, Settings as SettingsView};
use crate::widgets::modal::Modal;
use crate::widgets::navigation_menu::nav_menu;
use crate::{style, widgets::text};
use iced::font;
use iced::widget::{Space, button, column, container, row};
#[cfg(feature = "img")]
use iced::window::icon;
use iced::{Alignment, Element, Length, Settings, Task, alignment, window::Settings as Window};
use iced::{Subscription, event, keyboard};
#[cfg(feature = "img")]
use image::ImageFormat;
#[cfg(feature = "self-update")]
use log::debug;
use log::{error, info};
#[cfg(feature = "self-update")]
use std::path::PathBuf;
use uad_core::adb;
use uad_core::sync::{Phone, get_devices_list, initial_load};
use uad_core::uad_lists::UadListState;
use uad_core::update::{Release, SelfUpdateState, SelfUpdateStatus, get_latest_release};
use uad_core::utils::FULL_NAME;
#[cfg(feature = "self-update")]
use uad_core::utils::NAME;

#[cfg(feature = "self-update")]
use uad_core::update::{BIN_NAME, download_update_to_temp_file, remove_file};

/// must match the basename of the desktop file in `resources/linux`.
const APP_ID: &str =
    "io.github.universal_debloater_alliance.universal-android-debloater-next-generation";

#[derive(Default, Debug, Clone)]
enum View {
    #[default]
    List,
    About,
    Settings,
}

#[derive(Default, Clone)]
pub struct UpdateState {
    pub self_update: SelfUpdateState,
    pub uad_list: UadListState,
}

#[derive(Default)]
pub struct UadGui {
    view: View,
    apps_view: AppsView,
    about_view: AboutView,
    settings_view: SettingsView,
    devices_list: Vec<Phone>,
    /// index of `devices_list`
    selected_device: Option<Phone>,
    update_state: UpdateState,
    nb_running_async_adb_commands: u32,
    adb_satisfied: bool,
    /// Device a pending reboot confirmation was opened for
    reboot_target: Option<Phone>,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Navigation Panel
    AboutPressed,
    SettingsPressed,
    AppsPress,
    DeviceSelected(Phone),
    AboutAction(AboutMessage),
    AppsAction(AppsMessage),
    SettingsAction(SettingsMessage),
    RefreshButtonPressed,
    RebootButtonPressed,
    RebootConfirmed,
    RebootCancelled,
    LoadDevices(Vec<Phone>),
    #[cfg(feature = "self-update")]
    NewReleaseDownloaded(Result<(PathBuf, PathBuf), ()>),
    GetLatestRelease(Result<Option<Release>, ()>),
    FontLoaded(Result<(), iced::font::Error>),
    Nothing,
    ADBSatisfied(bool),
}

impl UadGui {
    #[allow(
        clippy::unused_self,
        reason = "required by iced's Application trait interface"
    )]
    fn title(&self) -> String {
        self.selected_device.as_ref().map_or_else(
            || FULL_NAME.to_string(),
            |device| format!("{FULL_NAME} - {}", device.model),
        )
    }

    fn new() -> (Self, Task<Message>) {
        (
            Self::default(),
            Task::batch([
                // Used in crate::widgets::navigation_menu::ICONS. Name is `icomoon`.
                font::load(include_bytes!("../../../resources/assets/icons.ttf").as_slice())
                    .map(Message::FontLoaded),
                Task::perform(async { initial_load() }, Message::ADBSatisfied),
                Task::perform(async { get_devices_list() }, Message::LoadDevices),
                Task::perform(
                    async move { get_latest_release() },
                    Message::GetLatestRelease,
                ),
            ]),
        )
    }

    #[allow(
        clippy::unused_self,
        reason = "required by iced's Application trait interface"
    )]
    fn subscription(&self) -> Subscription<Message> {
        if self.selected_device.is_some() {
            event::listen_with(Self::keyboard_shortcuts_with_device)
        } else {
            event::listen_with(Self::keyboard_shortcuts_without_device)
        }
    }

    fn keyboard_shortcuts_with_device(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        Self::keyboard_shortcuts(event, true)
    }

    fn keyboard_shortcuts_without_device(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        Self::keyboard_shortcuts(event, false)
    }

    fn keyboard_shortcuts(event: iced::Event, can_control_device: bool) -> Option<Message> {
        match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(c),
                modifiers,
                ..
            }) if modifiers.control() && modifiers.shift() => match c.as_str() {
                "r" if can_control_device => Some(Message::RebootButtonPressed),
                "5" if can_control_device => Some(Message::RefreshButtonPressed),
                "a" => Some(Message::AppsPress),
                "i" => Some(Message::AboutPressed),
                "s" => Some(Message::SettingsPressed),
                _ => None,
            },
            _ => None,
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Root GUI update orchestrates many flows"
    )]
    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::LoadDevices(devices_list) => {
                self.reboot_target = None;
                self.selected_device = match &self.selected_device {
                    Some(s_device) => {
                        // Try to reload last selected phone
                        devices_list
                            .iter()
                            .find(|phone| phone.adb_id == s_device.adb_id)
                            .cloned()
                    }
                    None => devices_list.first().cloned(),
                };
                self.devices_list = devices_list;

                #[expect(unused_must_use, reason = "side-effect")]
                {
                    self.update(Message::SettingsAction(SettingsMessage::LoadDeviceSettings));
                }

                self.update(Message::AppsAction(AppsMessage::LoadUadList))
            }
            Message::AppsPress => {
                self.view = View::List;
                Task::none()
            }
            Message::AboutPressed => {
                self.view = View::About;
                self.apps_view.cancel_pending_row_action();
                self.update_state.self_update = SelfUpdateState::default();
                Task::perform(
                    async move { get_latest_release() },
                    Message::GetLatestRelease,
                )
            }
            Message::SettingsPressed => {
                self.view = View::Settings;
                self.apps_view.cancel_pending_row_action();
                Task::none()
            }
            Message::RefreshButtonPressed => {
                self.apps_view = AppsView::default();
                #[expect(unused_must_use, reason = "side-effect")]
                {
                    self.update(Message::AppsAction(AppsMessage::ADBSatisfied(
                        self.adb_satisfied,
                    )));
                }
                Task::perform(async { get_devices_list() }, Message::LoadDevices)
            }
            Message::RebootButtonPressed => {
                self.reboot_target.clone_from(&self.selected_device);
                Task::none()
            }
            Message::RebootCancelled => {
                self.reboot_target = None;
                Task::none()
            }
            Message::RebootConfirmed => {
                // Only reboot the device the dialog named, and only while it is still selected.
                let Some(target) = self.reboot_target.take() else {
                    return Task::none();
                };
                if self
                    .selected_device
                    .as_ref()
                    .is_none_or(|d| d.adb_id != target.adb_id)
                {
                    return Task::none();
                }
                self.apps_view = AppsView::default();
                self.selected_device = None;
                self.devices_list = vec![];
                let serial = target.adb_id;
                Task::perform(
                    async move { adb::ACommand::new().shell(serial).reboot() },
                    |_| Message::Nothing,
                )
            }
            Message::AppsAction(msg) => self
                .apps_view
                .update(
                    &mut self.settings_view,
                    &mut self.selected_device.clone().unwrap_or_default(),
                    &mut self.update_state.uad_list,
                    msg,
                )
                .map(Message::AppsAction),
            Message::SettingsAction(msg) => {
                match msg {
                    SettingsMessage::RestoringDevice(ref output) => {
                        self.nb_running_async_adb_commands -= 1;
                        self.view = View::List;

                        #[expect(unused_must_use, reason = "side-effect")]
                        {
                            self.apps_view.update(
                                &mut self.settings_view,
                                &mut self.selected_device.clone().unwrap_or_default(),
                                &mut self.update_state.uad_list,
                                AppsMessage::RestoringDevice(output.clone()),
                            );
                        }
                        if self.nb_running_async_adb_commands == 0 {
                            return self.update(Message::RefreshButtonPressed);
                        }
                    }
                    SettingsMessage::MultiUserMode(toggled) if toggled => {
                        for user in self.apps_view.phone_packages.clone() {
                            for (i, _) in user.iter().filter(|&pkg| pkg.selected).enumerate() {
                                for u in self
                                    .selected_device
                                    .as_ref()
                                    .expect("Device should be selected")
                                    .user_list
                                    .iter()
                                    .filter(|&u| !u.protected)
                                {
                                    self.apps_view.phone_packages[u.index][i].selected = true;
                                }
                            }
                        }
                    }
                    _ => (),
                }
                self.settings_view
                    .update(
                        &self.selected_device.clone().unwrap_or_default(),
                        &self.apps_view.phone_packages,
                        &mut self.nb_running_async_adb_commands,
                        msg,
                        self.apps_view.selected_user,
                    )
                    .map(Message::SettingsAction)
            }
            Message::AboutAction(msg) => {
                self.about_view.update(msg.clone());

                match msg {
                    AboutMessage::DoSelfUpdate => {
                        #[cfg(feature = "self-update")]
                        if let Some(release) = self.update_state.self_update.latest_release.as_ref()
                        {
                            self.update_state.self_update.status = SelfUpdateStatus::Updating;
                            self.apps_view.loading_state = ListLoadingState::UpdatingUad;
                            Task::perform(
                                download_update_to_temp_file(BIN_NAME, release.clone()),
                                Message::NewReleaseDownloaded,
                            )
                        } else {
                            Task::none()
                        }
                        #[cfg(not(feature = "self-update"))]
                        Task::none()
                    }
                    AboutMessage::UrlPressed(_) => Task::none(),
                }
            }
            Message::DeviceSelected(s_device) => {
                self.reboot_target = None;
                self.selected_device = Some(s_device.clone());
                self.view = View::List;
                info!("{:-^65}", "-");
                info!(
                    "ANDROID_SDK: {} | DEVICE: {}",
                    s_device.android_sdk, s_device.model
                );
                info!("{:-^65}", "-");
                self.apps_view.loading_state = ListLoadingState::FindingPhones;

                #[expect(unused_must_use, reason = "side-effects")]
                {
                    self.update(Message::SettingsAction(SettingsMessage::LoadDeviceSettings));
                    self.update(Message::AppsAction(AppsMessage::ToggleAllSelected(false)));
                    self.update(Message::AppsAction(AppsMessage::ClearSelectedPackages));
                }
                self.update(Message::AppsAction(AppsMessage::LoadPhonePackages((
                    self.apps_view.uad_lists.clone(),
                    UadListState::Done,
                ))))
            }
            #[cfg(feature = "self-update")]
            Message::NewReleaseDownloaded(res) => {
                debug!("{NAME} update has been downloaded!");

                if let Ok((relaunch_path, cleanup_path)) = res {
                    let mut args: Vec<_> = std::env::args().skip(1).collect();

                    // Remove the `--self-update-temp` arg from args if it exists,
                    // since we need to pass it cleanly. Otherwise new process will
                    // fail during arg parsing.
                    if let Some(idx) = args.iter().position(|a| a == "--self-update-temp") {
                        args.remove(idx);
                        // Remove path passed after this arg
                        args.remove(idx);
                    }

                    match std::process::Command::new(relaunch_path)
                        .args(args)
                        .arg("--self-update-temp")
                        .arg(&cleanup_path)
                        .spawn()
                    {
                        Ok(_) => {
                            if let Err(e) = remove_file(cleanup_path) {
                                error!("Could not remove temp update file: {e}");
                            }
                            std::process::exit(0)
                        }
                        Err(error) => {
                            if let Err(e) = remove_file(cleanup_path) {
                                error!("Could not remove temp update file: {e}");
                            }
                            error!("Failed to update {NAME}: {error}");
                        }
                    }
                } else {
                    error!("Failed to update {NAME}!");
                    #[expect(unused_must_use, reason = "side-effect")]
                    {
                        self.update(Message::AppsAction(AppsMessage::UpdateFailed));
                        self.update_state.self_update.status = SelfUpdateStatus::Failed;
                    }
                }
                Task::none()
            }
            Message::GetLatestRelease(release) => {
                match release {
                    Ok(r) => {
                        self.update_state.self_update.status = SelfUpdateStatus::Done;
                        self.update_state.self_update.latest_release = r;
                    }
                    Err(()) => self.update_state.self_update.status = SelfUpdateStatus::Failed,
                }
                Task::none()
            }
            Message::FontLoaded(result) => {
                if let Err(error) = result {
                    error!("Couldn't load font: {error:?}");
                }

                Task::none()
            }
            Message::ADBSatisfied(result) => {
                self.adb_satisfied = result;
                self.update(Message::AppsAction(AppsMessage::ADBSatisfied(
                    self.adb_satisfied,
                )))
            }
            Message::Nothing => Task::none(),
        }
    }

    fn view(&self) -> Element<'_, Message, Theme> {
        let navigation_container = nav_menu(
            &self.devices_list,
            self.selected_device.clone(),
            &self.apps_view,
            &self.update_state.self_update,
        );

        let selected_device = self.selected_device.clone().unwrap_or_default();
        let main_container = match self.view {
            View::List => self
                .apps_view
                .view(&self.settings_view, &selected_device)
                .map(Message::AppsAction),
            View::About => self
                .about_view
                .view(&self.update_state)
                .map(Message::AboutAction),
            View::Settings => self
                .settings_view
                .view(&selected_device, &self.apps_view)
                .map(Message::SettingsAction),
        };

        let content = column![navigation_container, main_container]
            .width(Length::Fill)
            .align_x(Alignment::Center);

        if let Some(target) = &self.reboot_target {
            let target = format!("{} ({})", target.model, target.adb_id);
            return Modal::new(content, reboot_modal(&target))
                .on_blur(Message::RebootCancelled)
                .into();
        }

        content.into()
    }

    fn theme(&self) -> Theme {
        string_to_theme(&self.settings_view.general.theme)
    }
}

fn reboot_modal<'a>(target: &str) -> Element<'a, Message, Theme> {
    let title = container(text("Reboot device?").size(24))
        .width(Length::Fill)
        .style(style::Container::Frame)
        .padding([10, 0])
        .center_x(Length::Fill);

    let body = text(format!("This will immediately reboot {target}."))
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Center);

    let buttons = row![
        button(text("Cancel")).on_press(Message::RebootCancelled),
        Space::new().width(Length::Fill),
        button(text("Reboot"))
            .on_press(Message::RebootConfirmed)
            .style(style::Button::UninstallPackage),
    ];

    container(column![title, body, buttons].spacing(15))
        .width(450)
        .padding(10)
        .style(style::Container::Background)
        .into()
}

impl UadGui {
    pub fn start() -> iced::Result {
        #[cfg(feature = "img")]
        let logo: &[u8] = match *OS_COLOR_SCHEME {
            // remember to keep `Unspecified` in sync with `src/theme`
            dark_light::Mode::Dark | dark_light::Mode::Unspecified => {
                include_bytes!("../../../resources/assets/logo-dark.png")
            }
            dark_light::Mode::Light => {
                include_bytes!("../../../resources/assets/logo-light.png")
            }
        };

        iced::application(UadGui::new, UadGui::update, UadGui::view)
            .title(UadGui::title)
            .theme(UadGui::theme)
            .subscription(UadGui::subscription)
            .settings(Settings {
                id: Some(APP_ID.into()),
                default_text_size: iced::Pixels(16.0),
                // HACK: avoid glyph clipping on some systems. Details:
                // https://github.com/Universal-Debloater-Alliance/universal-android-debloater-next-generation/pull/1337
                #[cfg(target_os = "linux")]
                default_font: iced::Font {
                    family: iced::font::Family::Name("Adwaita Sans"),
                    ..Default::default()
                },
                ..Settings::default()
            })
            .window(Window {
                size: iced::Size {
                    width: 950.0,
                    height: 700.0,
                },
                resizable: true,
                decorations: true,
                #[cfg(feature = "img")]
                icon: icon::from_file_data(logo, Some(ImageFormat::Png)).ok(),
                // Iced ignores `Settings::id` on Linux
                #[cfg(target_os = "linux")]
                platform_specific: iced::window::settings::PlatformSpecific {
                    application_id: APP_ID.into(),
                    ..Default::default()
                },
                ..iced::window::Settings::default()
            })
            .run()
    }
}
