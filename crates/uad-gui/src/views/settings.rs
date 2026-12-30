use crate::helpers::{button_primary, open_folder};
use crate::theme::Theme;
use crate::theme::string_to_theme;
use crate::{
    style,
    views::list::{List as AppsView, PackageInfo},
    widgets::modal::Modal,
    widgets::navigation_menu::ICONS,
    widgets::package_row::PackageRow,
    widgets::text,
};
use chrono;
use iced::widget::{Space, button, checkbox, column, container, pick_list, radio, row, scrollable};
use iced::{Alignment, Element, Length, Renderer, Task, alignment};
use log::{debug, error, info};
use std::path::PathBuf;
use uad_core::i18n::{self, t, t_args};
use uad_core::{
    config::{BackupSettings, Config, DeviceSettings, GeneralSettings},
    save::{backup_phone, list_available_backup_user, list_available_backups, restore_backup},
    sync::{
        AdbError, CorePackage, Phone, User, get_android_sdk, run_adb_shell_action,
        supports_disabling, supports_multi_user,
    },
    utils::{DisplayablePath, Error, NAME, export_packages, generate_backup_name, open_url},
};

#[derive(Debug, Clone)]
pub enum PopUpModal {
    ExportUninstalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LanguageChoice {
    Auto,
    English,
    Russian,
}

impl LanguageChoice {
    const ALL: [Self; 3] = [Self::Auto, Self::English, Self::Russian];

    const fn code(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::English => "en",
            Self::Russian => "ru",
        }
    }

    fn from_code(code: &str) -> Self {
        match code {
            "en" => Self::English,
            "ru" => Self::Russian,
            _ => Self::Auto,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Auto => t("settings.language.auto").to_string(),
            Self::English => "English".to_string(),
            Self::Russian => "Русский".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub general: GeneralSettings,
    pub device: DeviceSettings,
    is_loading: bool,
    modal: Option<PopUpModal>,
}

impl Default for Settings {
    fn default() -> Self {
        let general = Config::load_configuration_file().general;
        i18n::set_language(i18n::resolve(&general.language));
        Self {
            general,
            device: DeviceSettings::default(),
            is_loading: false,
            modal: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    LoadDeviceSettings,
    ExpertMode(bool),
    DisableMode(bool),
    MultiUserMode(bool),
    ApplyTheme(Theme),
    ApplyLanguage(String),
    UrlPressed(PathBuf),
    BackupSelected(DisplayablePath),
    BackupDevice,
    RestoreDevice,
    RestoringDevice(Result<PackageInfo, AdbError>),
    DeviceBackedUp(Result<bool, String>),
    ChooseBackUpFolder,
    FolderChosen(Result<PathBuf, Error>),
    ExportPackages,
    PackagesExported(Result<bool, String>),
    ModalHide,
}

impl Settings {
    pub fn update(
        &mut self,
        phone: &Phone,
        packages: &[Vec<PackageRow>],
        nb_running_async_adb_commands: &mut u32,
        msg: Message,
        selected_user: Option<User>,
    ) -> Task<Message> {
        match msg {
            Message::ModalHide => self.handle_modal_hide(),
            Message::ExpertMode(toggled) => self.handle_expert_mode(phone, toggled),
            Message::DisableMode(toggled) => self.handle_disable_mode(phone, toggled),
            Message::MultiUserMode(toggled) => self.handle_multi_user_mode(phone, toggled),
            Message::ApplyTheme(theme) => self.handle_apply_theme(phone, theme),
            Message::ApplyLanguage(language) => self.handle_apply_language(language),
            Message::UrlPressed(url) => Self::handle_url_pressed(url),
            Message::LoadDeviceSettings => self.handle_load_device_settings(phone),
            Message::BackupSelected(d_path) => self.handle_backup_selected(d_path),
            Message::BackupDevice => self.handle_backup_device(phone, packages),
            Message::DeviceBackedUp(result) => self.handle_device_backed_up(phone, result),
            Message::RestoreDevice => {
                self.handle_restore_device(phone, packages, nb_running_async_adb_commands)
            }
            Message::RestoringDevice(_) => Task::none(),
            Message::FolderChosen(result) => self.handle_folder_chosen(phone, result),
            Message::ChooseBackUpFolder => self.handle_choose_backup_folder(),
            Message::ExportPackages => Self::handle_export_packages(selected_user, packages),
            Message::PackagesExported(result) => self.handle_packages_exported(result),
        }
    }

    fn handle_modal_hide(&mut self) -> Task<Message> {
        self.modal = None;
        Task::none()
    }

    fn handle_expert_mode(&mut self, _phone: &Phone, toggled: bool) -> Task<Message> {
        self.general.expert_mode = toggled;
        debug!("Config change: {self:?}");
        let mut config = Config::load_configuration_file();
        config.save_device_settings(self.device.clone(), self.general.clone());
        Task::none()
    }

    fn handle_disable_mode(&mut self, phone: &Phone, toggled: bool) -> Task<Message> {
        if supports_disabling(phone) {
            self.device.disable_mode = toggled;
            debug!("Config change: {self:?}");
            let mut config = Config::load_configuration_file();
            config.save_device_settings(self.device.clone(), self.general.clone());
        }
        Task::none()
    }

    fn handle_multi_user_mode(&mut self, _phone: &Phone, toggled: bool) -> Task<Message> {
        self.device.multi_user_mode = toggled;
        debug!("Config change: {self:?}");
        let mut config = Config::load_configuration_file();
        config.save_device_settings(self.device.clone(), self.general.clone());
        Task::none()
    }

    fn handle_apply_theme(&mut self, _phone: &Phone, theme: Theme) -> Task<Message> {
        self.general.theme = theme.id().to_string();
        debug!("Config change: {self:?}");
        let mut config = Config::load_configuration_file();
        config.save_device_settings(self.device.clone(), self.general.clone());
        Task::none()
    }

    fn handle_apply_language(&mut self, language: String) -> Task<Message> {
        i18n::set_language(i18n::resolve(&language));
        self.general.language = language;
        debug!("Config change: {self:?}");
        let mut config = Config::load_configuration_file();
        config.save_device_settings(self.device.clone(), self.general.clone());
        Task::none()
    }

    fn handle_url_pressed(url: PathBuf) -> Task<Message> {
        open_url(url);
        Task::none()
    }

    fn handle_load_device_settings(&mut self, phone: &Phone) -> Task<Message> {
        self.load_device_settings(phone);
        Task::none()
    }

    fn load_device_settings(&mut self, phone: &Phone) {
        let backups = list_available_backups(&self.general.backup_folder.join(&phone.adb_id));
        let backup = BackupSettings {
            backups: backups.clone(),
            selected: backups.first().cloned(),
            users: phone.user_list.clone(),
            selected_user: phone.user_list.first().copied(),
            backup_state: String::default(),
        };

        match Config::load_configuration_file()
            .devices
            .iter()
            .find(|d| d.device_id == phone.adb_id)
        {
            Some(device) => {
                self.device.clone_from(device);
                self.device.backup = backup;
            }
            None => {
                self.device = DeviceSettings {
                    device_id: phone.adb_id.clone(),
                    // see FAQ, and GH-issue #1426
                    disable_mode: supports_disabling(phone),
                    multi_user_mode: supports_multi_user(phone),
                    backup,
                };
            }
        }
    }

    fn handle_backup_selected(&mut self, d_path: DisplayablePath) -> Task<Message> {
        self.device.backup.selected = Some(d_path.clone());
        self.device.backup.users = list_available_backup_user(d_path);
        Task::none()
    }

    fn handle_backup_device(
        &mut self,
        phone: &Phone,
        packages: &[Vec<PackageRow>],
    ) -> Task<Message> {
        let core_packages: Vec<Vec<_>> = packages
            .iter()
            .map(|user_packages| user_packages.iter().map(CorePackage::from).collect())
            .collect();
        // Avoid capturing &self and &phone in the future; clone owned data first.
        let user_list = phone.user_list.clone();
        let device_id = self.device.device_id.clone();
        let packages_owned = core_packages;
        Task::perform(
            async move { backup_phone(user_list, device_id, &packages_owned) },
            Message::DeviceBackedUp,
        )
    }

    fn handle_device_backed_up(
        &mut self,
        phone: &Phone,
        result: Result<bool, String>,
    ) -> Task<Message> {
        match result {
            Ok(_) => {
                info!("[BACKUP] Backup successfully created");
                self.device.backup.backups =
                    list_available_backups(&self.general.backup_folder.join(phone.adb_id.clone()));
                self.device.backup.selected = self.device.backup.backups.first().cloned();
            }
            Err(err) => {
                error!("[BACKUP FAILED] Backup creation failed: {err:?}");
            }
        }
        Task::none()
    }

    fn handle_restore_device(
        &mut self,
        phone: &Phone,
        packages: &[Vec<PackageRow>],
        nb_running_async_adb_commands: &mut u32,
    ) -> Task<Message> {
        let core_packages: Vec<Vec<_>> = packages
            .iter()
            .map(|user_packages| user_packages.iter().map(CorePackage::from).collect())
            .collect();
        match restore_backup(phone, &core_packages, &self.device) {
            Ok(restore_result) => {
                let mut commands = vec![];
                *nb_running_async_adb_commands = 0;
                for p in &restore_result.packages {
                    let p_info = PackageInfo {
                        i_user: p.i_user,
                        index: p.index,
                        removal: "RESTORE".to_string(),
                        before_cross_user_states: vec![],
                    };
                    for command in p.commands.clone() {
                        *nb_running_async_adb_commands += 1;
                        let p_info_clone = p_info.clone();
                        let phone_id = phone.adb_id.clone();
                        commands.push(Task::perform(
                            async move {
                                run_adb_shell_action(phone_id, command.as_str())
                                    .map(|_| p_info_clone)
                            },
                            Message::RestoringDevice,
                        ));
                    }
                }
                if restore_result.skipped_count > 0 {
                    self.device.backup.backup_state = t_args(
                        "settings.restore_skipped",
                        &[("count", &restore_result.skipped_count.to_string())],
                    );
                } else if restore_result.packages.is_empty() {
                    if get_android_sdk(&phone.adb_id) == 0 {
                        self.device.backup.backup_state =
                            t("settings.device_not_connected").to_string();
                    } else {
                        self.device.backup.backup_state =
                            t("settings.already_restored").to_string();
                    }
                } else {
                    self.device.backup.backup_state = t("settings.restore_success").to_string();
                }
                info!(
                    "[RESTORE] Restoring backup {}",
                    self.device.backup.selected.as_ref().unwrap()
                );
                Task::batch(commands)
            }
            Err(e) => {
                self.device.backup.backup_state.clone_from(&e);
                if let Some(backup) = &self.device.backup.selected {
                    error!("{backup} - {e}");
                } else {
                    error!("{e}");
                }
                Task::none()
            }
        }
    }

    fn handle_folder_chosen(
        &mut self,
        phone: &Phone,
        result: Result<PathBuf, Error>,
    ) -> Task<Message> {
        self.is_loading = false;

        if let Ok(path) = result {
            self.general.backup_folder = path;
            let mut config = Config::load_configuration_file();
            config.save_device_settings(self.device.clone(), self.general.clone());
            self.load_device_settings(phone);
        }
        Task::none()
    }

    fn handle_choose_backup_folder(&mut self) -> Task<Message> {
        if self.is_loading {
            Task::none()
        } else {
            self.is_loading = true;
            Task::perform(open_folder(), Message::FolderChosen)
        }
    }

    fn handle_export_packages(
        selected_user: Option<User>,
        packages: &[Vec<PackageRow>],
    ) -> Task<Message> {
        let core_packages: Vec<Vec<_>> = packages
            .iter()
            .map(|user_packages| user_packages.iter().map(CorePackage::from).collect())
            .collect();
        Task::perform(
            async move { export_packages(selected_user.unwrap_or_default(), &core_packages) },
            Message::PackagesExported,
        )
    }

    fn handle_packages_exported(&mut self, result: Result<bool, String>) -> Task<Message> {
        match result {
            Ok(_) => self.modal = Some(PopUpModal::ExportUninstalled),
            Err(err) => error!("Failed to export list of uninstalled packages: {err:?}"),
        }
        Task::none()
    }

    pub fn view(
        &self,
        phone: &Phone,
        apps_view: &AppsView,
    ) -> Element<'_, Message, Theme, Renderer> {
        let content = if phone.adb_id.is_empty() {
            self.build_no_device_content()
        } else {
            self.build_device_content(phone, apps_view)
        };

        if let Some(PopUpModal::ExportUninstalled) = self.modal {
            return Self::render_export_modal(content);
        }

        container(scrollable(content))
            .padding(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn build_no_device_content(&self) -> Element<'_, Message, Theme, Renderer> {
        column![
            text(t("settings.title.language")).size(26),
            self.language_container(),
            text(t("settings.title.theme")).size(26),
            self.theme_container(),
            text(t("settings.title.general")).size(26),
            self.general_container(),
            text(t("settings.title.device")).size(26),
            Self::no_device_container(),
            text(t("settings.title.backup")).size(26),
            Self::no_device_container(),
        ]
        .width(Length::Fill)
        .spacing(20)
        .into()
    }

    fn build_device_content(
        &self,
        phone: &Phone,
        apps_view: &AppsView,
    ) -> Element<'_, Message, Theme, Renderer> {
        column![
            text(t("settings.title.language")).size(26),
            self.language_container(),
            text(t("settings.title.theme")).size(26),
            self.theme_container(),
            text(t("settings.title.general")).size(26),
            self.general_container(),
            text(t("settings.title.device")).size(26),
            Self::warning_container(phone),
            self.device_specific_container(phone),
            text(t("settings.title.backup")).size(26),
            self.backup_restore_container(phone, apps_view),
        ]
        .width(Length::Fill)
        .spacing(20)
        .into()
    }

    fn language_container(&self) -> Element<'_, Message, Theme, Renderer> {
        let selected = LanguageChoice::from_code(&self.general.language);
        let options = LanguageChoice::ALL
            .iter()
            .fold(row![].spacing(10), |row, &choice| {
                row.push(
                    radio(
                        choice.label(),
                        choice,
                        Some(selected),
                        |choice: LanguageChoice| Message::ApplyLanguage(choice.code().to_string()),
                    )
                    .size(24),
                )
            });
        container(options)
            .padding(10)
            .width(Length::Fill)
            .height(Length::Shrink)
            .style(style::Container::Frame)
            .into()
    }

    fn theme_container(&self) -> Element<'_, Message, Theme, Renderer> {
        let radio_btn_theme = Theme::ALL
            .iter()
            .fold(row![].spacing(10), |column, option| {
                column.push(
                    radio(
                        format!("{}", option.clone()),
                        *option,
                        Some(string_to_theme(&self.general.theme)),
                        Message::ApplyTheme,
                    )
                    .size(24),
                )
            });

        container(radio_btn_theme)
            .padding(10)
            .width(Length::Fill)
            .height(Length::Shrink)
            .style(style::Container::Frame)
            .into()
    }

    fn general_container(&self) -> Element<'_, Message, Theme, Renderer> {
        let expert_mode_checkbox = checkbox(self.general.expert_mode)
            .label(t("settings.expert.label"))
            .on_toggle(Message::ExpertMode)
            .size(20)
            .style(style::CheckBox::SettingsEnabled);

        let expert_mode_descr = text(t("settings.expert.descr")).style(style::Text::Commentary);

        let choose_backup_descr = text(t("settings.backup_note")).style(style::Text::Commentary);

        let choose_backup_btn = button(text("\u{E930}").font(ICONS))
            .padding([5, 10])
            .on_press(Message::ChooseBackUpFolder)
            .style(style::Button::Primary);

        let choose_backup_row = row![
            choose_backup_btn,
            t("settings.choose_backup_folder"),
            Space::new().width(Length::Fill).height(Length::Shrink),
            t("settings.current_folder"),
            text(self.general.backup_folder.to_string_lossy())
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        container(
            column![
                expert_mode_checkbox,
                expert_mode_descr,
                choose_backup_row,
                choose_backup_descr,
            ]
            .spacing(10),
        )
        .padding(10)
        .width(Length::Fill)
        .height(Length::Shrink)
        .style(style::Container::Frame)
        .into()
    }

    fn warning_container(phone: &Phone) -> Element<'static, Message, Theme, Renderer> {
        container(
            row![
                text(t("settings.device_warning")).style(style::Text::Danger),
                text(phone.model.clone()),
                Space::new().width(Length::Fill).height(Length::Shrink),
                text(phone.adb_id.clone()).style(style::Text::Commentary)
            ]
            .spacing(7),
        )
        .padding(10)
        .width(Length::Fill)
        .style(style::Container::BorderedFrame)
        .into()
    }

    fn device_specific_container(&self, phone: &Phone) -> Element<'_, Message, Theme, Renderer> {
        let multi_user_mode_descr = row![
            text(t("settings.multi_user_descr")).style(style::Text::Commentary),
            text(
                phone
                    .user_list
                    .iter()
                    .filter(|&u| u.protected)
                    .map(|u| u.id.to_string())
                    .collect::<Vec<String>>()
                    .join(", ")
            )
            .style(style::Text::Danger)
        ];

        let multi_user_mode_checkbox = checkbox(self.device.multi_user_mode)
            .label(t("settings.multi_user_checkbox"))
            .on_toggle(Message::MultiUserMode)
            .size(20)
            .style(style::CheckBox::SettingsEnabled);

        let disable_checkbox_style = if supports_disabling(phone) {
            style::CheckBox::SettingsEnabled
        } else {
            style::CheckBox::SettingsDisabled
        };

        let disable_mode_descr = text(t("settings.disable_descr")).style(style::Text::Commentary);

        let unavailable_btn = button(text(t("settings.unavailable")).size(14))
            .on_press(Message::UrlPressed(PathBuf::from(
                "https://github.com/Universal-Debloater-Alliance/universal-android-debloater/wiki/FAQ#\
                    why-is-the-disable-mode-setting-not-available-for-my-device",
            )))
            .height(22)
            .style(style::Button::Unavailable);

        let disable_mode_checkbox = checkbox(self.device.disable_mode)
            .label(t("settings.disable_checkbox"))
            .on_toggle(Message::DisableMode)
            .size(20)
            .style(disable_checkbox_style);

        let disable_setting_row = if supports_disabling(phone) {
            row![
                disable_mode_checkbox,
                Space::new().width(Length::Fill).height(Length::Shrink),
            ]
            .width(Length::Fill)
        } else {
            row![
                disable_mode_checkbox,
                Space::new().width(Length::Fill).height(Length::Shrink),
                unavailable_btn,
            ]
            .width(Length::Fill)
        };

        container(
            column![
                multi_user_mode_checkbox,
                multi_user_mode_descr,
                disable_setting_row,
                disable_mode_descr,
            ]
            .spacing(10),
        )
        .padding(10)
        .width(Length::Fill)
        .height(Length::Shrink)
        .style(style::Container::Frame)
        .into()
    }

    fn backup_restore_container(
        &self,
        phone: &Phone,
        apps_view: &AppsView,
    ) -> Element<'_, Message, Theme, Renderer> {
        let backup_pick_list = pick_list(
            self.device.backup.backups.clone(),
            self.device.backup.selected.clone(),
            Message::BackupSelected,
        )
        .padding(6);

        let backup_btn =
            button_primary(text(t("settings.backup")).align_x(alignment::Horizontal::Center))
                .on_press(Message::BackupDevice)
                .width(120);

        let restore_btn = |enabled| {
            if enabled {
                button(text(t("action.restore")).align_x(alignment::Horizontal::Center))
                    .padding([5, 10])
                    .on_press(Message::RestoreDevice)
                    .width(120)
            } else {
                button(
                    text(t("settings.no_backup"))
                        .align_x(alignment::Horizontal::Center)
                        .align_y(alignment::Vertical::Center),
                )
                .padding([5, 10])
                .width(120)
            }
        };

        let locate_backup_btn = if self.device.backup.backups.is_empty() {
            button_primary(t("settings.open_backup_dir"))
        } else {
            button_primary(t("settings.open_backup_dir")).on_press(Message::UrlPressed(
                self.general.backup_folder.join(phone.adb_id.clone()),
            ))
        };

        let export_btn = button_primary(t("settings.export")).on_press(Message::ExportPackages);

        let backup_row = row![
            backup_btn,
            t("settings.backup_phone"),
            Space::new().width(Length::Fill).height(Length::Shrink),
            locate_backup_btn,
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let restore_row = if self.device.backup.backups.is_empty() {
            row![]
        } else {
            row![
                restore_btn(true),
                t("settings.restore_device"),
                Space::new().width(Length::Fill).height(Length::Shrink),
                text(self.device.backup.backup_state.clone()).style(style::Text::Danger),
                backup_pick_list,
            ]
            .spacing(10)
            .align_y(Alignment::Center)
        };

        let export_row = row![
            export_btn,
            t("settings.export_packages"),
            Space::new().width(Length::Fill).height(Length::Shrink),
            text(t_args(
                "settings.selected_user",
                &[(
                    "id",
                    &apps_view.selected_user.unwrap_or_default().id.to_string()
                )]
            )),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        container(column![backup_row, restore_row, export_row].spacing(10))
            .padding(10)
            .width(Length::Fill)
            .height(Length::Shrink)
            .style(style::Container::Frame)
            .into()
    }

    fn no_device_container() -> Element<'static, Message, Theme, Renderer> {
        container(text(t("settings.no_device")).style(style::Text::Danger))
            .padding(10)
            .width(Length::Fill)
            .style(style::Container::BorderedFrame)
            .into()
    }

    fn render_export_modal<'a>(
        content: Element<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        let title = container(row![text(t("common.success")).size(24)].align_y(Alignment::Center))
            .width(Length::Fill)
            .style(style::Container::Frame)
            .padding([10, 0])
            .center_y(Length::Shrink)
            .center_x(Length::Shrink);

        let text_box =
            row![text(t_args("settings.exported_modal", &[("name", NAME)])).width(Length::Fill),]
                .padding(20);

        let file_row =
            row![text(generate_backup_name(chrono::Local::now())).style(style::Text::Commentary)]
                .padding(20);

        let modal_btn_row = row![
            Space::new().width(Length::Fill).height(Length::Shrink),
            button(text(t("common.close")).width(Length::Shrink))
                .width(Length::Shrink)
                .on_press(Message::ModalHide),
            Space::new().width(Length::Fill).height(Length::Shrink),
        ];

        let ctn = container(column![title, text_box, file_row, modal_btn_row])
            .height(Length::Shrink)
            .width(500)
            .padding(10)
            .style(style::Container::Frame);

        let padded_content: Element<'a, Message, Theme, Renderer> =
            container(content).padding(10).into();

        Modal::new(padded_content, ctn)
            .on_blur(Message::ModalHide)
            .into()
    }
}
