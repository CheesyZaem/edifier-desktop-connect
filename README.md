# Edifier Desktop Connect

![Edifier Desktop Connect logo](assets/edifier-icon.png)

Edifier Desktop Connect is a Windows desktop companion for Edifier speakers that expose a ConneX BLE control service. It finds a connected Edifier audio device through Windows, matches the BLE control endpoint, and selects a model profile from the GATT service. Custom EQ includes genre presets, named local profiles, and persistent undo/redo history.

## Current state

- Windows device check for connected Edifier Bluetooth devices and their paired BLE endpoints.
- Current verified profiles: MR3 and MR5. The profile supplies its GATT service, EQ band count, and gain scale.
- The Overview includes static product images for MR3, MR4.5, MR5, M60, M90, S880DB MKII, and R2750DB MKII. Image matching is independent of control support; only verified BLE profiles receive commands.
- Speaker volume and sound mode are refreshed from the speaker once per second so physical-control changes appear in the UI.
- Sound mode, volume, custom EQ, low cutoff, filter slope, acoustic space, and desktop control for supported profiles.
- Overview playback buttons use the active Windows media session for playback status and send standard Windows media keys for track transport. The mute button sets the speaker volume to zero and restores its previous level when toggled back on.
- The Equalizer shows a local live spectrum from the Windows default output at up to 30 updates per second while the page is open and the speaker is connected. The output device can be any Windows endpoint, including a PC output feeding the speaker's 3.5 mm input. The regular shade shows captured input; a darker extension estimates positive speaker EQ gain, and a lighter foreground estimates negative gain. This is a dB-based estimate, not a measurement after the speaker's DSP. Audio is analyzed in memory and not saved; the spectrum shows frequency energy, not track identity, and cannot capture audio from an analog source that bypasses the PC output.
- Settings control automatic speaker connection, Windows sign-in startup, and closing to the system tray. Windows sign-in startup opens directly to the tray; the tray menu can reopen or exit the app.
- EQ and acoustic changes are written to the speaker and read back.
- The connect action checks the connected Windows audio endpoint and locates its matching Edifier BLE control beacon. Firmware flashing and power-off are not implemented.

ConneX is not one universal BLE protocol. MR3 and MR5 share command patterns but use different GATT service IDs and EQ ranges, so the app selects a verified profile after service discovery. Other ConneX models can use different frame formats, EQ records, and controls; they are detected as Edifier devices but are not sent unverified commands. New models should be added with a device profile based on tested community documentation or hardware verification.

Bluetooth audio pairing in Windows and the BLE control connection are distinct. The main action queries Windows for a connected Edifier audio endpoint, subscribes to BLE discovery events, then scans for up to 20 seconds for the matching manufacturer data or an `EDIFIER BLE` name. This avoids repeatedly polling the full nearby-device list and gives slower advertisements time to arrive. First setup may require briefly pressing the speaker's Bluetooth button so it advertises the control endpoint.

## Build on Windows

Install the stable Rust toolchain with the MSVC target and Visual Studio C++ build tools, then run:

```powershell
cargo run --release
```

EQ profiles, edit history, and application settings are stored locally in `%APPDATA%\Edifier Desktop Connect\eq-data.txt`.

The app uses Windows Bluetooth device enumeration to find the connected audio endpoint, then `btleplug` to locate its matching BLE control advertisement by Edifier manufacturer data and the Windows audio MAC. The BLE identity may appear as `EDIFIER BLE` or as an unnamed device. Close ConneX on a phone or tablet if it is holding the speaker's BLE control link.

## Protocol research references

- [EDIFIER MR5 product page](https://www.edifier.com/global/p/studio-monitors/mr5)
- [MR5 manual](https://www.edifier.com.my/wp-content/uploads/2026/06/MR5-User-Manual-V1.0.pdf)
- [MR5 BLE protocol research](https://github.com/Devis99/omarchy-edifier-mr5)
- [MR3 BLE protocol re-verification](https://github.com/Saikomantisu/omarchy-edifier-mr3)
- [Edifier Speakers BLE community docs (M60/M90)](https://github.com/kralonur/edifier-speakers-ble)
- [Home Assistant Edifier BLE component (N300)](https://github.com/j1kwen/hass-edifier-ble-component)
- [Flutter Edifier protocol analysis](https://github.com/GlitchPunkWTF/edifier-proto)

The BLE command layer is based on the community MIT reference above. The Windows device-to-advertisement matching and this desktop UI are separate implementations. Verify changes audibly on the speaker; firmware update commands are deliberately omitted.
