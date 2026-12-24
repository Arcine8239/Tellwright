//! The echo-cancelled mic capture for meetings, through
//! `IAcousticEchoCancellationControl::SetEchoCancellationRenderEndpoint` where the OS and driver offer
//! it. `mic.rs` stays t6 Task 3's.

use super::loopback::imp::Capture;
use super::loopback::StreamLost;
use super::Frame;
use crossbeam_channel::Sender;
use std::time::Instant;

/// A running echo-cancelled mic capture; dropping it stops the capture.
pub struct MicAec {
    _capture: Capture,
}

impl MicAec {
    /// Starts the default mic (dictation's: `start_on`), cancelling the echo of `render_endpoint` (an endpoint
    /// id; `None` is the default output). The bool says whether echo cancellation is active; a mic
    /// without it still records. Frames are stamped in ms since `origin`, the meeting's start, the
    /// same clock as the call track.
    pub fn start(
        render_endpoint: Option<String>,
        origin: Instant,
        tx: Sender<Frame>,
    ) -> anyhow::Result<(MicAec, bool)> {
        MicAec::start_on(None, render_endpoint, origin, tx, None)
            .map(|(mic, active, _)| (mic, active))
    }

    /// `start` on a picked mic (decision 78 (d)): `device` is a Windows endpoint id; `None` is the
    /// Windows default mic, the same one dictation records with (`imp::DEFAULT_MIC_ROLE`). Also
    /// returns the opened mic's name, when Windows gives one. `lost` is told if the mic's stream
    /// stops by itself (unplugged, or a headset dropped).
    pub fn start_on(
        device: Option<String>,
        render_endpoint: Option<String>,
        origin: Instant,
        tx: Sender<Frame>,
        lost: Option<StreamLost>,
    ) -> anyhow::Result<(MicAec, bool, Option<String>)> {
        let name = imp::mic_name(device.as_deref());
        let (capture, active) = Capture::start(
            "meeting mic",
            move || imp::open_mic(device, render_endpoint),
            origin,
            tx,
            lost,
        )?;
        Ok((MicAec { _capture: capture }, active, name))
    }
}

#[cfg(windows)]
mod imp {
    use crate::audio::loopback::imp::{format, mode};
    use wasapi::{
        AudioClient, AudioClientProperties, DeviceEnumerator, Direction, Role, StreamCategory,
    };

    /// The default mic's role when none is picked: the console default, the one dictation opens
    /// (cpal's default input), so one mic choice means one mic (decision 78 (d), VB L3). Not the
    /// communications default, which Windows lets the user set to another mic.
    pub(super) const DEFAULT_MIC_ROLE: Role = Role::Console;

    pub(super) fn open_mic(
        device: Option<String>,
        render_endpoint: Option<String>,
    ) -> anyhow::Result<(AudioClient, bool)> {
        let devices = DeviceEnumerator::new()?;
        let mic = match &device {
            Some(id) => devices.get_device(id)?,
            None => devices.get_default_device_for_role(Direction::Capture, DEFAULT_MIC_ROLE)?,
        };
        let mut client = mic.get_iaudioclient()?;
        // The communications category is what lets the driver apply its echo cancellation. It can
        // also trigger Windows' communications ducking ("reduce other sounds", 80% by default) of
        // the user's other audio while the meeting records; M2-SPIKE checks whether it does here.
        let category = AudioClientProperties::new().set_category(StreamCategory::Communications);
        if let Err(e) = client.set_properties(category) {
            log::warn!("meeting mic: no communications category: {e}");
        }
        client.initialize_client(&format(), Direction::Capture, mode(), None)?;
        let active = echo_cancellation(&client, &devices, render_endpoint).unwrap_or_else(|e| {
            log::warn!("meeting mic: echo cancellation unavailable: {e:#}");
            false
        });
        Ok((client, active))
    }

    /// The name Windows shows for the mic `open_mic` opens (`None` when it won't say).
    pub(super) fn mic_name(device: Option<&str>) -> Option<String> {
        let devices = DeviceEnumerator::new().ok()?;
        let mic = match device {
            Some(id) => devices.get_device(id).ok()?,
            None => devices
                .get_default_device_for_role(Direction::Capture, DEFAULT_MIC_ROLE)
                .ok()?,
        };
        mic.get_friendlyname().ok()
    }

    fn echo_cancellation(
        client: &AudioClient,
        devices: &DeviceEnumerator,
        render_endpoint: Option<String>,
    ) -> anyhow::Result<bool> {
        if !client.is_aec_supported()? {
            return Ok(false);
        }
        let endpoint = match render_endpoint {
            Some(id) => id,
            None => devices.get_default_device(Direction::Render)?.get_id()?,
        };
        client
            .get_aec_control()?
            .set_echo_cancellation_render_endpoint(Some(endpoint))?;
        Ok(true)
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn open_mic(
        _device: Option<String>,
        _render_endpoint: Option<String>,
    ) -> anyhow::Result<((), bool)> {
        anyhow::bail!("meeting capture needs Windows")
    }

    pub(super) fn mic_name(_device: Option<&str>) -> Option<String> {
        None
    }
}

#[cfg(all(test, windows))]
mod tests {
    /// VB L3 (decision 78 (d), one mic choice): with no mic picked, a meeting records the Windows
    /// console default, the mic dictation records with, not the communications default.
    #[test]
    fn with_no_pick_meetings_record_dictations_default_mic() {
        assert!(matches!(
            super::imp::DEFAULT_MIC_ROLE,
            wasapi::Role::Console
        ));
    }
}
