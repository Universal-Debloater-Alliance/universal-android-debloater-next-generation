#[cfg(feature = "img")]
use crate::{theme::Theme, widgets::package_row::Message};
#[cfg(feature = "img")]
use iced::{Element, Renderer, widget::image::Handle};
use std::collections::HashMap;
use uad_core::app_info::{AppInfo, fetch_app_info};

/// Twice the displayed size, for high-DPI screens
#[cfg(feature = "img")]
const ICON_SIZE: u32 = 48;

/// Package name -> app details
pub type AppDetailsMap = HashMap<String, AppDetails>;

/// `AppInfo` with its icon decoded
#[derive(Clone, Debug, Default)]
pub struct AppDetails {
    pub name: Option<String>,
    #[cfg(feature = "img")]
    icon: Option<Handle>,
}

impl AppDetails {
    pub fn fetch_all(device_serial: &str) -> Result<AppDetailsMap, String> {
        #[cfg(feature = "img")]
        let icon_size = Some(ICON_SIZE);
        #[cfg(not(feature = "img"))]
        let icon_size = None;

        let apps = fetch_app_info(device_serial, icon_size)?;
        Ok(apps
            .into_iter()
            .map(|(package, app)| (package, app.into()))
            .collect())
    }

    /// Leaves a blank space if there is no icon, to keep names aligned.
    #[cfg(feature = "img")]
    pub fn icon(&self) -> Element<'_, Message, Theme, Renderer> {
        const DISPLAY_SIZE: f32 = 24.0;
        match &self.icon {
            Some(icon) => iced::widget::image(icon)
                .width(DISPLAY_SIZE)
                .height(DISPLAY_SIZE)
                .into(),
            None => iced::widget::Space::new().width(DISPLAY_SIZE).into(),
        }
    }
}

impl From<AppInfo> for AppDetails {
    fn from(app: AppInfo) -> Self {
        Self {
            name: app.name,
            #[cfg(feature = "img")]
            icon: app.icon.as_deref().and_then(decode_icon),
        }
    }
}

#[cfg(feature = "img")]
fn decode_icon(png: &[u8]) -> Option<Handle> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ICON_SIZE);
    limits.max_image_height = Some(ICON_SIZE);
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    reader.limits(limits);
    let icon = reader.decode().ok()?.into_rgba8();
    Some(Handle::from_rgba(
        icon.width(),
        icon.height(),
        icon.into_raw(),
    ))
}

#[cfg(all(test, feature = "img"))]
mod tests {
    use super::*;

    fn png(size: u32) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(size, size)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[test]
    fn invalid_and_oversized_icons_are_rejected() {
        assert!(decode_icon(&png(ICON_SIZE)).is_some());
        assert!(decode_icon(&png(ICON_SIZE + 1)).is_none());
        assert!(decode_icon(b"not a png").is_none());
    }
}
