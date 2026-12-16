// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Podpowiedzi nazw portów szeregowych dla bieżącego systemu.

/// Przykład nazwy portu w pustym polu tekstowym.
pub(crate) const PORT_HINT: &str = if cfg!(target_os = "macos") {
    "/dev/cu.usbserial-0001"
} else {
    "COM3, /dev/ttyUSB0"
};

/// Porty do wyboru z listy. Windows i Linux mają stałe, przewidywalne nazwy.
#[cfg(not(target_os = "macos"))]
pub(crate) fn port_presets(_ctx: &eframe::egui::Context) -> Vec<String> {
    let names: &[&str] = if cfg!(target_os = "windows") {
        &[
            "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "COM10",
            "COM11", "COM12",
        ]
    } else {
        &[
            "/dev/ttyUSB0",
            "/dev/ttyUSB1",
            "/dev/ttyACM0",
            "/dev/ttyACM1",
            "/dev/ttyS0",
        ]
    };
    names.iter().map(ToString::to_string).collect()
}

/// Porty do wyboru z listy. macOS nadaje nazwy według sterownika i numeru seryjnego
/// (`/dev/cu.usbserial-…`, `/dev/cu.SLAB_USBtoUART`), więc listę trzeba odczytać. Wynik jest
/// pamiętany przez kilka sekund, aby otwarta lista nie czytała `/dev` w każdej klatce.
#[cfg(target_os = "macos")]
pub(crate) fn port_presets(ctx: &eframe::egui::Context) -> Vec<String> {
    const REFRESH_SECONDS: f64 = 2.0;
    let id = eframe::egui::Id::new("macos_serial_ports");
    let now = ctx.input(|i| i.time);
    if let Some((read_at, ports)) = ctx.data(|d| d.get_temp::<(f64, Vec<String>)>(id))
        && now - read_at < REFRESH_SECONDS
    {
        return ports;
    }
    let names = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned());
    let ports = callout_ports(names);
    ctx.data_mut(|d| d.insert_temp(id, (now, ports.clone())));
    ports
}

/// Wybiera urządzenia `cu.*` (nie czekają na sygnał DCD, w przeciwieństwie do `tty.*`)
/// i pomija porty systemowe, do których nie podłącza się radia.
#[cfg(target_os = "macos")]
fn callout_ports(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut ports: Vec<String> = names
        .filter(|name| {
            name.starts_with("cu.")
                && ![
                    "cu.Bluetooth-Incoming-Port",
                    "cu.debug-console",
                    "cu.wlan-debug",
                ]
                .contains(&name.as_str())
        })
        .map(|name| format!("/dev/{name}"))
        .collect();
    ports.sort_unstable();
    ports
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn only_callout_devices_of_real_adapters_are_listed() {
        let names = [
            "tty.usbserial-0001",
            "cu.usbserial-0001",
            "cu.SLAB_USBtoUART",
            "cu.Bluetooth-Incoming-Port",
            "cu.debug-console",
            "disk0",
        ];
        assert_eq!(
            callout_ports(names.iter().map(ToString::to_string)),
            ["/dev/cu.SLAB_USBtoUART", "/dev/cu.usbserial-0001"]
        );
    }
}
