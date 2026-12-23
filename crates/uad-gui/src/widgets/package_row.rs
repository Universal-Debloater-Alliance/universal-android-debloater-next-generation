use crate::style;
use crate::theme::Theme;
use crate::views::settings::Settings;
use crate::widgets::app_details::AppDetails;
use crate::widgets::text;
use log::warn;
use uad_core::sync::CorePackage;
use uad_core::uad_lists::{PackageState, Removal, UadList};

use iced::widget::{Space, button, checkbox, rich_text, row, span, text::Wrapping};
use iced::{Alignment, Element, Length, Renderer, Task, alignment};

#[derive(Clone, Debug)]
pub struct PackageRow {
    pub name: String,
    pub description: String,
    pub removal: Removal,
    pub state: PackageState,
    pub list: UadList,
    pub selected: bool,
    pub current: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    PackagePressed,
    ActionPressed,
    ToggleSelection(bool),
}

impl PackageRow {
    #[must_use]
    pub fn new(
        name: &str,
        description: &str,
        removal: Removal,
        state: PackageState,
        list: UadList,
        selected: bool,
        current: bool,
    ) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            removal,
            state,
            list,
            selected,
            current,
        }
    }

    #[allow(
        clippy::unused_self,
        reason = "Consistent component API; may change later"
    )]
    pub fn update(&mut self, _message: &Message) -> Task<Message> {
        Task::none()
    }

    pub fn view<'a>(
        &'a self,
        settings: &Settings,
        theme: Theme,
        app: Option<&'a AppDetails>,
    ) -> Element<'a, Message, Theme, Renderer> {
        //let trash_svg = format!("{}/resources/assets/trash.svg", env!("CARGO_MANIFEST_DIR"));
        //let restore_svg = format!("{}/resources/assets/rotate.svg", env!("CARGO_MANIFEST_DIR"));
        let button_style: fn(&Theme, iced::widget::button::Status) -> iced::widget::button::Style;
        let action_text;
        let action_btn;
        let selection_checkbox;

        match self.state {
            PackageState::Enabled => {
                action_text = if settings.device.disable_mode {
                    "Disable"
                } else {
                    "Uninstall"
                };
                button_style = style::Button::UninstallPackage;
            }
            PackageState::Disabled => {
                action_text = "Enable";
                button_style = style::Button::RestorePackage;
            }
            PackageState::Uninstalled => {
                action_text = "Restore";
                button_style = style::Button::RestorePackage;
            }
            PackageState::All => {
                action_text = "Error";
                button_style = style::Button::RestorePackage;
                warn!("Incredible! Something impossible happened!");
            }
        }
        // Disable any removal action for unsafe packages if expert_mode is disabled
        if self.removal != Removal::Unsafe
            || self.state != PackageState::Enabled
            || settings.general.expert_mode
        {
            selection_checkbox = checkbox(self.selected)
                .on_toggle(Message::ToggleSelection)
                .size(20)
                .style(style::CheckBox::PackageEnabled);

            action_btn = button(
                text(action_text)
                    .align_x(alignment::Horizontal::Center)
                    .width(100),
            )
            .on_press(Message::ActionPressed);
        } else {
            selection_checkbox = checkbox(self.selected)
                .on_toggle(Message::ToggleSelection)
                .size(20)
                .style(style::CheckBox::PackageDisabled);

            action_btn = button(
                text(action_text)
                    .align_x(alignment::Horizontal::Center)
                    .width(100),
            );
        }

        let label: Element<'_, Message, Theme, Renderer> = match app.and_then(|a| a.name.as_deref())
        {
            Some(name) => rich_text([
                span::<(), _>(name),
                span("  "),
                span(&self.name)
                    .size(14)
                    .color(theme.palette().normal.surface),
            ])
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill)
            .into(),
            None => text(&self.name)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .into(),
        };

        let content = row![selection_checkbox];
        #[cfg(feature = "img")]
        let content = match app {
            Some(app) => content.push(app.icon()),
            None => content,
        };

        row![
            button(
                content
                    .push(label)
                    .push(action_btn.style(button_style))
                    .spacing(8)
                    .align_y(Alignment::Center)
            )
            .padding(8)
            .style(if self.current {
                style::Button::SelectedPackage
            } else {
                style::Button::NormalPackage
            })
            .width(Length::Fill)
            .on_press(Message::PackagePressed),
            Space::new().width(Length::Fixed(15.0))
        ]
        .align_y(Alignment::Center)
        .into()
    }
}

// Conversions between PackageRow and CorePackage
impl From<CorePackage> for PackageRow {
    fn from(core: CorePackage) -> Self {
        Self {
            name: core.name.clone(),
            description: core.description,
            removal: core.removal,
            state: core.state,
            list: core.list,
            selected: false, // Default to not selected
            current: false,  // Default to not current
        }
    }
}

impl From<&CorePackage> for PackageRow {
    fn from(core: &CorePackage) -> Self {
        Self {
            name: core.name.clone(),
            description: core.description.clone(),
            removal: core.removal,
            state: core.state,
            list: core.list,
            selected: false,
            current: false,
        }
    }
}

impl From<&PackageRow> for CorePackage {
    fn from(row: &PackageRow) -> Self {
        Self {
            name: row.name.clone(),
            description: row.description.clone(),
            removal: row.removal,
            state: row.state,
            list: row.list,
        }
    }
}

impl From<PackageRow> for CorePackage {
    fn from(row: PackageRow) -> Self {
        Self {
            name: row.name,
            description: row.description,
            removal: row.removal,
            state: row.state,
            list: row.list,
        }
    }
}
