use crate::helpers::button_primary;
use crate::theme::Theme;
pub use crate::views::about::Message as AboutMessage;
pub use crate::views::list::{List as AppsView, LoadingState as ListLoadingState};
use crate::{gui::Message, style, widgets::text};
use iced::widget::{Space, button, container, pick_list, row, tooltip};
use iced::{Alignment, Element, Font, Length, Renderer, alignment, font};
use uad_core::i18n::{t, t_args};
pub use uad_core::sync::Phone;
use uad_core::update::{SelfUpdateState, SelfUpdateStatus};
/// resources/assets/icons.ttf, loaded in [`crate::gui::UadGui`]
pub const ICONS: Font = Font {
    family: font::Family::Name("icomoon"),
    ..Font::DEFAULT
};

#[allow(
    clippy::too_many_lines,
    reason = "Navigation layout composes many widgets inline"
)]
pub fn nav_menu<'a>(
    device_list: &'a [Phone],
    selected_device: Option<Phone>,
    apps_view: &AppsView,
    self_update_state: &SelfUpdateState,
) -> Element<'a, Message, Theme, Renderer> {
    let apps_refresh_btn = button_primary(
        text("\u{E900}")
            .font(ICONS)
            .width(22)
            .align_x(alignment::Horizontal::Center),
    )
    .on_press(Message::RefreshButtonPressed);

    let apps_refresh_tooltip = tooltip(
        apps_refresh_btn,
        t("app.refresh_tooltip"),
        tooltip::Position::Bottom,
    )
    .style(style::Container::Tooltip)
    .gap(4);

    let reboot_btn = button_primary(t("app.reboot")).on_press(Message::RebootButtonPressed);

    let reboot_btn = tooltip(
        reboot_btn,
        t("app.reboot_tooltip"),
        tooltip::Position::Bottom,
    )
    .style(style::Container::Tooltip)
    .gap(4);

    let uad_version_text = if let Some(r) = &self_update_state.latest_release {
        match self_update_state.status {
            SelfUpdateStatus::Failed => {
                text(t_args("app.update_failed_to", &[("tag", &r.tag_name)]))
            }
            SelfUpdateStatus::Checking => text(SelfUpdateStatus::Checking.to_string()),
            SelfUpdateStatus::Done => text(t_args(
                "app.update_available",
                &[
                    ("current", env!("CARGO_PKG_VERSION")),
                    ("next", &r.tag_name),
                ],
            )),
            SelfUpdateStatus::Updating => text(t("app.updating_wait")),
        }
    } else {
        text(format!("v{}", env!("CARGO_PKG_VERSION")))
    };

    let update_btn = if self_update_state.latest_release.is_some() {
        button(t("app.update"))
            .on_press(Message::AboutAction(AboutMessage::DoSelfUpdate))
            .padding([5, 10])
            .style(style::Button::SelfUpdate)
    } else {
        button("").height(0).width(0).style(style::Button::Hidden)
    };

    let apps_btn = button_primary(t("app.apps")).on_press(Message::AppsPress);

    let apps_btn = tooltip(apps_btn, "(Ctrl+Shift+A)", tooltip::Position::Bottom)
        .style(style::Container::Tooltip)
        .gap(4);

    let about_btn = button_primary(t("app.about")).on_press(Message::AboutPressed);

    let about_btn = tooltip(about_btn, "(Ctrl+Shift+I)", tooltip::Position::Bottom)
        .style(style::Container::Tooltip)
        .gap(4);

    let settings_btn = button_primary(
        text("\u{E994}")
            .font(ICONS)
            .width(22)
            .align_x(alignment::Horizontal::Center),
    )
    .on_press(Message::SettingsPressed);

    let settings_btn = tooltip(settings_btn, "(Ctrl+Shift+S)", tooltip::Position::Bottom)
        .style(style::Container::Tooltip)
        .gap(4);

    let device_list_text = match apps_view.loading_state {
        ListLoadingState::FindingPhones => text(t("common.finding_devices")),
        _ => text(t("common.no_devices")),
    };

    let row = match selected_device {
        Some(phone) => row![
            reboot_btn,
            apps_refresh_tooltip,
            pick_list(device_list, Some(phone), Message::DeviceSelected,),
            Space::new().width(Length::Fill).height(Length::Shrink),
            uad_version_text,
            update_btn,
            apps_btn,
            about_btn,
            settings_btn,
        ]
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(10),
        None => row![
            reboot_btn,
            apps_refresh_tooltip,
            device_list_text,
            Space::new().width(Length::Fill).height(Length::Shrink),
            uad_version_text,
            update_btn,
            apps_btn,
            about_btn,
            settings_btn,
        ]
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(10),
    };

    container(row)
        .width(Length::Fill)
        .padding(10)
        .style(style::Container::Frame)
        .into()
}
