//! Audio output devices: listing them for the UI and finding the one to open.
//!
//! A device is identified by cpal's `host:device` id, which stays the same across
//! restarts and reconnects. Everything here talks to the system's audio service and can
//! block for a moment: call [`list_devices`] from a blocking thread, not the UI.

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{DeviceType, InterfaceType};

/// Rough category of an output, for its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputKind {
    #[default]
    Speaker,
    Headphones,
    Bluetooth,
    /// HDMI / DisplayPort: a monitor or TV.
    Display,
    Virtual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub kind: OutputKind,
    /// The system's current default output.
    pub is_default: bool,
}

fn kind_of(device: DeviceType, interface: InterfaceType) -> OutputKind {
    match (device, interface) {
        (_, InterfaceType::Bluetooth) => OutputKind::Bluetooth,
        (_, InterfaceType::Hdmi | InterfaceType::DisplayPort) => OutputKind::Display,
        (DeviceType::Headphones | DeviceType::Headset | DeviceType::Handset, _) => {
            OutputKind::Headphones
        }
        (DeviceType::Virtual, _) | (_, InterfaceType::Virtual) => OutputKind::Virtual,
        _ => OutputKind::Speaker,
    }
}

fn id_of(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// The name the system's own sound settings show.
fn display_name(description: &cpal::DeviceDescription) -> String {
    // On Windows the plain name is only "Speakers"; the full one, "Speakers (Realtek
    // Audio)", tells two of them apart and comes as the first extra line.
    let full = cfg!(target_os = "windows")
        .then(|| description.extended().first())
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    full.unwrap_or(description.name().trim()).to_string()
}

/// Every output the system offers, the default one first, the rest by name.
pub fn list_devices() -> Result<Vec<OutputDevice>, String> {
    let host = cpal::default_host();
    let default_id = host.default_output_device().as_ref().and_then(id_of);
    let mut found: Vec<OutputDevice> = host
        .output_devices()
        .map_err(|e| format!("cannot list audio outputs: {e}"))?
        .filter_map(|device| {
            let id = id_of(&device)?;
            let description = device.description().ok()?;
            Some(OutputDevice {
                name: display_name(&description),
                kind: kind_of(description.device_type(), description.interface_type()),
                is_default: default_id.as_deref() == Some(id.as_str()),
                id,
            })
        })
        .collect();
    sort_devices(&mut found);
    Ok(found)
}

fn sort_devices(devices: &mut Vec<OutputDevice>) {
    devices.sort_by_cached_key(|d| (!d.is_default, d.name.to_lowercase(), d.id.clone()));
    // Some backends list one device several times.
    devices.dedup_by(|a, b| a.id == b.id);
}

/// The device to open for `wanted`, and its id. Falls back to the system default when the
/// wanted one is not connected, so pulling the headphones never silences the player.
pub(crate) fn pick_device(wanted: Option<&str>) -> Result<(cpal::Device, Option<String>), String> {
    let host = cpal::default_host();
    let device = wanted
        .and_then(|id| id.parse::<cpal::DeviceId>().ok())
        .and_then(|id| host.device_by_id(&id))
        .filter(|device| device.supports_output())
        .or_else(|| host.default_output_device())
        .ok_or_else(|| "no output device available".to_string())?;
    let id = id_of(&device);
    Ok((device, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, is_default: bool) -> OutputDevice {
        OutputDevice {
            id: id.into(),
            name: name.into(),
            kind: OutputKind::Speaker,
            is_default,
        }
    }

    #[test]
    fn default_comes_first_then_by_name_without_duplicates() {
        let mut list = vec![
            device("w:3", "TV", false),
            device("w:1", "headset", false),
            device("w:1", "headset", false),
            device("w:2", "Speakers", true),
        ];
        sort_devices(&mut list);
        let names: Vec<_> = list.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Speakers", "headset", "TV"]);
    }

    #[test]
    fn same_name_on_two_devices_keeps_both() {
        let mut list = vec![
            device("w:1", "Monitor", false),
            device("w:2", "Monitor", false),
        ];
        sort_devices(&mut list);
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn connection_decides_the_icon_before_the_form_factor() {
        assert_eq!(
            kind_of(DeviceType::Headphones, InterfaceType::Bluetooth),
            OutputKind::Bluetooth
        );
        assert_eq!(
            kind_of(DeviceType::Speaker, InterfaceType::Hdmi),
            OutputKind::Display
        );
        assert_eq!(
            kind_of(DeviceType::Headset, InterfaceType::Usb),
            OutputKind::Headphones
        );
        assert_eq!(
            kind_of(DeviceType::Unknown, InterfaceType::Unknown),
            OutputKind::Speaker
        );
    }
}
