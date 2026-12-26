//! Finding and opening Windows audio endpoints.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Capture,
    Playback,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Capture => "capture",
            Kind::Playback => "playback",
        }
    }
}

fn enumerate(kind: Kind) -> Result<Vec<(String, Device)>> {
    let host = cpal::default_host();
    let devices: Vec<Device> = match kind {
        Kind::Capture => host.input_devices()?.collect(),
        Kind::Playback => host.output_devices()?.collect(),
    };
    Ok(devices
        .into_iter()
        .map(|d| (d.description().map_or_else(|e| format!("<{e}>"), |x| x.name().into()), d))
        .collect())
}

fn default_config(kind: Kind, d: &Device) -> Result<SupportedStreamConfig, cpal::Error> {
    match kind {
        Kind::Capture => d.default_input_config(),
        Kind::Playback => d.default_output_config(),
    }
}

fn format_text(c: &SupportedStreamConfig) -> String {
    format!("{} Hz, {} ch, {}", c.sample_rate(), c.channels(), c.sample_format())
}

pub fn list() -> Result<()> {
    let host = cpal::default_host();
    for (kind, default) in [
        (Kind::Capture, host.default_input_device()),
        (Kind::Playback, host.default_output_device()),
    ] {
        let default = default.and_then(|d| d.id().ok());
        println!("{} devices:", kind.label());
        for (i, (name, d)) in enumerate(kind)?.iter().enumerate() {
            let format = default_config(kind, d)
                .map_or_else(|e| format!("format unavailable: {e}"), |c| format_text(&c));
            let mark = if default.is_some() && d.id().ok() == default { " (default)" } else { "" };
            println!("  {i:>2}  {name}{mark}\n      {format}");
        }
    }
    Ok(())
}

/// Names of the devices present now. A second device with the same name gets a number.
pub fn names(kind: Kind) -> Result<Vec<String>> {
    Ok(numbered(enumerate(kind)?).into_iter().map(|(n, _)| n).collect())
}

/// The same devices: name here, name in Windows, and Windows' id.
pub fn with_ids(kind: Kind) -> Result<Vec<(String, String, String)>> {
    let devices = numbered(enumerate(kind)?).into_iter();
    Ok(devices
        .filter_map(|(name, d)| {
            let windows = d.description().map_or(name.clone(), |x| x.name().into());
            Some((name, windows, d.id().ok()?.id().to_string()))
        })
        .collect())
}

fn numbered(devices: Vec<(String, Device)>) -> Vec<(String, Device)> {
    let mut out: Vec<(String, Device)> = vec![];
    for (name, d) in devices {
        let mut unique = name.clone();
        let mut n = 2;
        while out.iter().any(|(o, _)| *o == unique) {
            unique = format!("{name} #{n}");
            n += 1;
        }
        out.push((unique, d));
    }
    out
}

/// Opens the device with exactly this name from `names`.
pub fn find_exact(kind: Kind, name: &str) -> Result<Endpoint> {
    let found = numbered(enumerate(kind)?).into_iter().find(|(n, _)| n == name);
    let (name, device) = found.with_context(|| format!("\"{name}\" is not connected"))?;
    let config =
        default_config(kind, &device).with_context(|| format!("cannot use \"{name}\""))?;
    Ok(Endpoint { device, config, name })
}

pub struct Endpoint {
    device: Device,
    config: SupportedStreamConfig,
    pub name: String,
}

/// Finds a device by index, exact name, or a name fragment that matches only one device.
pub fn find(kind: Kind, spec: &str) -> Result<Endpoint> {
    let mut all = enumerate(kind)?;
    let wanted = spec.to_lowercase();
    let index = if let Ok(i) = spec.parse::<usize>() {
        if i >= all.len() {
            bail!("no {} device with index {i}; run `shackpatch devices`", kind.label());
        }
        i
    } else if let Some(i) = all.iter().position(|(n, _)| n.to_lowercase() == wanted) {
        i
    } else {
        let hits: Vec<usize> = (0..all.len())
            .filter(|&i| !wanted.is_empty() && all[i].0.to_lowercase().contains(&wanted))
            .collect();
        match hits[..] {
            [i] => i,
            [] => bail!("no {} device matches \"{spec}\"; run `shackpatch devices`", kind.label()),
            _ => {
                let names: Vec<_> = hits.iter().map(|&i| format!("  {i}  {}", all[i].0)).collect();
                bail!("\"{spec}\" matches several devices, use the index:\n{}", names.join("\n"))
            }
        }
    };
    let (name, device) = all.swap_remove(index);
    let config =
        default_config(kind, &device).with_context(|| format!("cannot use device \"{name}\""))?;
    Ok(Endpoint { device, config, name })
}

/// What went wrong on an audio stream, reported from its own thread.
#[derive(Default)]
pub struct Health {
    /// Glitches reported by Windows (capture only; Windows does not report playback ones).
    pub glitches: AtomicU64,
    fatal: Mutex<Option<String>>,
}

impl Health {
    fn report(&self, e: cpal::Error) {
        match e.kind() {
            ErrorKind::Xrun => {
                self.glitches.fetch_add(1, Relaxed);
            }
            ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            _ => {
                if let Ok(mut f) = self.fatal.lock() {
                    f.get_or_insert(e.to_string());
                }
            }
        }
    }

    pub fn check(&self) -> Result<()> {
        match &*self.fatal.lock().unwrap() {
            Some(e) => bail!("the audio device stopped: {e}"),
            None => Ok(()),
        }
    }
}

const OPEN_TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

/// Calls `$body` with `$t` bound to the device's sample type.
macro_rules! for_format {
    ($format:expr, $t:ident => $body:expr) => {
        match $format {
            SampleFormat::F32 => { type $t = f32; $body }
            SampleFormat::I16 => { type $t = i16; $body }
            SampleFormat::I24 => { type $t = cpal::I24; $body }
            SampleFormat::I32 => { type $t = i32; $body }
            SampleFormat::U8 => { type $t = u8; $body }
            other => bail!("unsupported device sample format {other}"),
        }
    };
}

impl Endpoint {
    pub fn rate(&self) -> u32 {
        self.config.sample_rate()
    }

    pub fn channels(&self) -> u16 {
        self.config.channels()
    }

    pub fn describe(&self) -> String {
        format!("{} [{}]", self.name, format_text(&self.config))
    }

    /// Starts capturing. `on_frame` gets front left and right, on the audio
    /// thread; a mono device gives the same sample twice.
    /// On a playback device this captures what the device is playing.
    pub fn capture(
        &self,
        health: Arc<Health>,
        on_frame: impl FnMut([f32; 2]) + Send + 'static,
    ) -> Result<Stream> {
        let stream = for_format!(self.config.sample_format(), T => self.capture_as::<T>(health, on_frame))
            .with_context(|| format!("cannot open \"{}\" for capture", self.name))?;
        stream.play().context("cannot start capture")?;
        Ok(stream)
    }

    fn capture_as<T: SizedSample>(
        &self,
        health: Arc<Health>,
        mut on_frame: impl FnMut([f32; 2]) + Send + 'static,
    ) -> Result<Stream, cpal::Error>
    where
        f32: FromSample<T>,
    {
        let channels = self.config.channels() as usize;
        self.device.build_input_stream(
            self.config.config(),
            move |data: &[T], _: &_| {
                for frame in data.chunks_exact(channels) {
                    let left = f32::from_sample_(frame[0]);
                    on_frame([left, frame.get(1).map_or(left, |&s| f32::from_sample_(s))]);
                }
            },
            move |e| health.report(e),
            OPEN_TIMEOUT,
        )
    }

    /// Starts playback. `render` runs on the audio thread.
    pub fn play(&self, health: Arc<Health>, render: impl Render) -> Result<Stream> {
        let stream = for_format!(self.config.sample_format(), T => self.play_as::<T>(health, render))
            .with_context(|| format!("cannot open \"{}\" for playback", self.name))?;
        stream.play().context("cannot start playback")?;
        Ok(stream)
    }

    fn play_as<T: SizedSample + FromSample<f32>>(
        &self,
        health: Arc<Health>,
        mut render: impl Render,
    ) -> Result<Stream, cpal::Error> {
        let channels = self.config.channels() as usize;
        self.device.build_output_stream(
            self.config.config(),
            move |data: &mut [T], _: &_| {
                render.begin_block();
                for frame in data.chunks_exact_mut(channels) {
                    // Front left and right only; other channels stay silent.
                    let s = T::from_sample_(render.next());
                    frame.iter_mut().take(2).for_each(|c| *c = s);
                }
            },
            move |e| health.report(e),
            OPEN_TIMEOUT,
        )
    }

    /// Plays silence on this device. Loopback capture delivers nothing while no program is
    /// playing, and this keeps it running.
    pub fn keep_awake(&self, health: Arc<Health>) -> Result<Stream> {
        struct Silence;
        impl Render for Silence {
            fn begin_block(&mut self) {}
            fn next(&mut self) -> f32 {
                0.0
            }
        }
        self.play(health, Silence)
    }
}

/// Produces mono audio for a playback device.
pub trait Render: Send + 'static {
    fn begin_block(&mut self);
    fn next(&mut self) -> f32;
}
